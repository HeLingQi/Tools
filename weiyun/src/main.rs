mod cache;
mod mount;
mod remote;
#[cfg(test)]
mod tests;
mod transfer;
use anyhow::{Context, Result, bail, ensure};
use remote::{Remote, child, normalize, valid};
use serde::Deserialize;
use std::{
    env,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    token: String,
    #[serde(default)]
    cookie: String,
}
fn home(kind: &str) -> Result<PathBuf> {
    if let Some(p) = env::var_os(format!("XDG_{}_HOME", kind.to_uppercase()))
        .filter(|p| Path::new(p).is_absolute())
    {
        return Ok(p.into());
    }
    Ok(PathBuf::from(env::var_os("HOME").context("未设置 HOME")?).join(format!(".{kind}")))
}
fn config(path: &Path) -> Result<Config> {
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    ensure!(
        m.is_file() && m.mode() & 0o177 == 0,
        "配置必须是 0600 或更严格的普通文件"
    );
    let mut data = String::new();
    file.read_to_string(&mut data)?;
    let mut cfg: Config = toml::from_str(&data).map_err(|_| anyhow::anyhow!("无效 TOML 配置"))?;
    cfg.token = cfg.token.trim().into();
    cfg.cookie = cfg.cookie.trim().to_owned();
    ensure!(!cfg.token.is_empty(), "缺少 token");
    Ok(cfg)
}
fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    let mut positional = vec![];
    let mut cfg = None;
    let mut cache = None;
    let mut permanent = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "微云 CLI\nweiyun [--config 文件] ls|mkdir|share wy:/路径\nweiyun cp 本地文件 wy:/目标 或 cp wy:/文件 本地目标\nweiyun mv wy:/源 wy:/目标\nweiyun rm [-f] wy:/路径（默认回收站，永久删除需终端输入 DELETE）\nweiyun mount wy:/目录 /空目录 [--cache-dir 目录]\n路径以 - 开头时请使用 --"
                );
                return Ok(());
            }
            "--config" if cfg.is_none() => {
                cfg = Some(PathBuf::from(args.next().context("缺少配置路径")?))
            }
            "--cache-dir" if cache.is_none() => {
                cache = Some(PathBuf::from(args.next().context("缺少缓存目录")?))
            }
            "-f" if !permanent => permanent = true,
            "--" => {
                positional.extend(args);
                break;
            }
            s if s.starts_with('-') => bail!("未知选项"),
            _ => positional.push(arg),
        }
    }
    let [cmd, a, rest @ ..] = positional.as_slice() else {
        bail!("请使用 --help 查看用法")
    };
    ensure!(!permanent || cmd == "rm", "-f 仅用于 rm");
    ensure!(
        cache.is_none() || cmd == "mount",
        "--cache-dir 仅用于 mount"
    );
    let extra = matches!(cmd.as_str(), "mount" | "mv" | "cp");
    ensure!(rest.len() == usize::from(extra), "参数数量错误");
    let b = rest.first().map_or("", String::as_str);
    let upload = cmd == "cp" && !a.starts_with("wy:/");
    let path = normalize(if upload { b } else { a })?;
    if cmd == "rm" {
        remote::split(&path)?;
        if permanent {
            ensure!(io::stdin().is_terminal(), "永久删除需真实终端");
            eprint!("永久删除 wy:{path:?}，不可恢复。输入 DELETE 确认: ");
            io::stderr().flush()?;
            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            ensure!(answer == "DELETE\n" || answer == "DELETE\r\n", "已取消")
        }
    }
    let config_path = match cfg {
        Some(p) => p,
        None => home("config")?.join("weiyun/config.toml"),
    };
    let cfg = config(&config_path)?;
    if cmd == "mount" {
        return mount::run(cfg, path, Path::new(b), cache);
    }
    let mut r = Remote::new(cfg)?;
    match cmd.as_str() {
        "ls" => {
            let listing = r.list(&path)?;
            let mut list: Vec<_> = listing.entries.iter().collect();
            list.sort_by_key(|e| !e.dir);
            let mut out = io::stdout().lock();
            for e in list {
                if e.dir {
                    writeln!(out, "d\t{}/", e.name)?
                } else {
                    writeln!(out, "f\t{}\t{}", e.size, e.name)?
                }
            }
        }
        "mkdir" => {
            r.mkdir(&path)?;
            println!("wy:{path}")
        }
        "share" => println!("{}", r.share(&path)?),
        "rm" => {
            let e = r.get(&path)?;
            r.delete(&e, permanent)?;
        }
        "mv" => r.mv(&path, &normalize(b)?)?,
        "cp" if upload => {
            let f = File::open(a)?;
            ensure!(f.metadata()?.is_file(), "仅支持普通文件");
            let target = if path == "/" || r.lookup(&path)?.is_some_and(|e| e.dir) {
                let n = Path::new(a)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| valid(n))
                    .context("无效文件名")?;
                child(&path, n)
            } else {
                path
            };
            r.put(&target, &f, None)?;
        }
        "cp" => {
            ensure!(!b.starts_with("wy:/"), "cp 必须指定一个本地路径");
            r.download(&path, Path::new(b))?
        }
        _ => bail!("未知命令"),
    };
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("错误：{e}");
        std::process::exit(1)
    }
}
