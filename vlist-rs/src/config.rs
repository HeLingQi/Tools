use regex::RegexSet;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
use url::Url;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Config {
    work_folder: String,
    endpoint: String,
    folder_size: bool,
    auth_item: String,
    redirect_item: String,
    ignore_file: String,
    ignore_folder: String,
    hide_file: String,
    hide_folder: String,
    #[serde(rename = "WebDAV")]
    webdav: bool,
}

pub struct Settings {
    pub bind: String,
    pub port: u16,
    pub cert: PathBuf,
    pub key: PathBuf,
    pub background: bool,
    pub quiet: bool,
    pub webdav: bool,
    pub index: Option<String>,
    pub root: PathBuf,
    pub endpoint: String,
    pub size: bool,
    pub hide_dot: bool,
    pub auth: Vec<(String, String)>,
    pub redirects: BTreeMap<String, String>,
    pub hidden: [RegexSet; 2],
    pub ignored: [RegexSet; 2],
    pub started: SystemTime,
}

pub fn clean(path: &str) -> Option<String> {
    let mut out = String::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return None,
            _ if part.contains('\0') => return None,
            _ => {
                out.push('/');
                out.push_str(part);
            }
        }
    }
    if out.is_empty() {
        out.push('/')
    }
    Some(out)
}

pub fn under<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    if base == "/" {
        return Some(path);
    }
    match path.strip_prefix(base)? {
        "" => Some("/"),
        rest if rest.starts_with('/') => Some(rest),
        _ => None,
    }
}
fn items(s: &str) -> impl Iterator<Item = &str> {
    s.split('|').map(str::trim).filter(|v| !v.is_empty())
}
fn patterns(s: &str) -> Result<RegexSet> {
    Ok(RegexSet::new(items(s))?)
}
fn beside(name: &str) -> Result<PathBuf> {
    if Path::new(name).components().count() == 1 && !name.contains('/') {
        Ok(env::current_exe()?.with_file_name(name))
    } else {
        Ok(name.into())
    }
}
fn boolean(s: &str) -> Result<bool> {
    match s {
        "1" | "true" | "t" => Ok(true),
        "0" | "false" | "f" => Ok(false),
        _ => Err("invalid boolean".into()),
    }
}

pub fn load() -> Result<Settings> {
    let mut flags = BTreeMap::new();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let flag = arg
            .strip_prefix('-')
            .ok_or("expected a flag")?
            .trim_start_matches('-');
        let (k, v) = flag
            .split_once('=')
            .map_or((flag, None), |(k, v)| (k, Some(v.to_owned())));
        let value = match k {
            "h" | "help" => {
                println!(
                    "vlist [-bind 127.0.0.1] [-port 8888] [-w DIR] [-s ENDPOINT] [-c config.json] [-i index.html] [-a USER:PASS@/PATH] [-hFile RE] [-hFolder RE] [-iFile RE] [-iFolder RE] [-hide=true] [-size] [-webdav=true] [-cert PEM] [-key PEM] [-q] [-d]"
                );
                std::process::exit(0)
            }
            "hide" | "size" | "webdav" | "q" | "d" => v.unwrap_or_else(|| "true".into()),
            "bind" | "port" | "w" | "s" | "c" | "i" | "a" | "hFile" | "hFolder" | "iFile"
            | "iFolder" | "cert" | "key" => v
                .or_else(|| args.next())
                .ok_or_else(|| format!("missing value for -{k}"))?,
            _ => return Err(format!("unknown flag: {k}").into()),
        };
        flags.insert(k.to_owned(), value);
    }
    let get = |k: &str, default: &str| flags.get(k).cloned().unwrap_or_else(|| default.to_owned());
    let file = beside(&get("c", "config.json"))?;
    let cfg: Config = if file.try_exists()? || flags.contains_key("c") {
        serde_json::from_slice(&fs::read(file)?)?
    } else {
        Config {
            webdav: true,
            ..Default::default()
        }
    };
    let work = get("w", &cfg.work_folder);
    let root = fs::canonicalize(if work.is_empty() { "." } else { &work })?;
    if !root.is_dir() {
        return Err("invalid work directory".into());
    }
    let index = match get("i", "index.html").as_str() {
        "" => None,
        name => {
            let path = beside(name)?;
            Some(if flags.contains_key("i") || path.try_exists()? {
                fs::read_to_string(path)?
            } else {
                include_str!("../index.html").to_owned()
            })
        }
    };
    let mut auth = vec![];
    for rule in items(&get("a", &cfg.auth_item)) {
        let (pair, path) = rule.split_once('@').unwrap_or((rule, "/"));
        let (user, pass) = pair.split_once(':').ok_or("invalid AuthItem")?;
        if user.trim().is_empty() || pass.trim().is_empty() {
            return Err("empty AuthItem credential".into());
        }
        auth.push((
            clean(path.trim()).ok_or("invalid auth path")?,
            format!("{}:{}", user.trim(), pass.trim()),
        ));
    }
    let mut redirects = BTreeMap::new();
    for rule in items(&cfg.redirect_item) {
        let (name, target) = rule.split_once(';').ok_or("invalid RedirectItem")?;
        let path = clean(name.trim()).ok_or("invalid redirect path")?;
        let url = Url::parse(target.trim())?;
        if path == "/"
            || !matches!(url.scheme(), "http" | "https" | "ftp" | "ftps")
            || !url.has_host()
        {
            return Err("invalid redirect".into());
        }
        redirects.insert(path, url.to_string());
    }
    let background = boolean(&get("d", "false"))?;
    let cert = PathBuf::from(get("cert", "server.cert.pem"));
    let key = PathBuf::from(get("key", "server.key.pem"));
    if (flags.contains_key("cert") || flags.contains_key("key") || cert.exists() || key.exists())
        && !(cert.is_file() && key.is_file())
    {
        return Err("both TLS certificate and key are required".into());
    }
    Ok(Settings {
        bind: get("bind", "127.0.0.1"),
        port: get("port", "8888").parse()?,
        cert,
        key,
        background,
        quiet: background || boolean(&get("q", "false"))?,
        webdav: boolean(&get("webdav", &cfg.webdav.to_string()))?,
        index,
        root,
        endpoint: clean(&get("s", &cfg.endpoint)).ok_or("invalid endpoint")?,
        size: boolean(&get("size", &cfg.folder_size.to_string()))?,
        hide_dot: boolean(&get("hide", "true"))?,
        auth,
        redirects,
        hidden: [
            patterns(&get("hFile", &cfg.hide_file))?,
            patterns(&get("hFolder", &cfg.hide_folder))?,
        ],
        ignored: [
            patterns(&get("iFile", &cfg.ignore_file))?,
            patterns(&get("iFolder", &cfg.ignore_folder))?,
        ],
        started: SystemTime::now(),
    })
}
