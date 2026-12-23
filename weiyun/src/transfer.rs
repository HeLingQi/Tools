use crate::remote::{Entry, Remote, same_origin};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use md5::{Digest, Md5};
use reqwest::{
    Url,
    blocking::{Client, Response},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read},
    net::{IpAddr, ToSocketAddrs},
    os::unix::fs::FileExt,
    path::Path,
    time::Duration,
};

pub fn hashes(file: &File, size: u64) -> Result<Value> {
    ensure!(size > 0, "微云不支持上传空文件");
    let mut md5 = Md5::new();
    let mut sha = sha1::Sha1::new();
    let mut state = [
        0x67452301u32,
        0xefcdab89,
        0x98badcfe,
        0x10325476,
        0xc3d2e1f0,
    ];
    let mut blocks = Vec::new();
    let mut buf = vec![0u8; 512 * 1024];
    let mut off = 0;
    let tail = (size - 1) % 128 + 1;
    // Intermediate SHA-1 chaining words are little endian, without final padding.
    let snapshot =
        |s: [u32; 5]| hex::encode(s.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>());
    while off < size - tail {
        let n = (size - tail - off).min(buf.len() as u64) as usize;
        file.read_exact_at(&mut buf[..n], off)?;
        let data = &buf[..n];
        md5.update(data);
        sha.update(data);
        for block in data.chunks_exact(64) {
            sha1::compress(&mut state, std::slice::from_ref(block.into()));
        }
        off += n as u64;
        if n == buf.len() {
            blocks.push(snapshot(state));
        }
    }
    let last = &mut buf[..tail as usize];
    file.read_exact_at(last, off)?;
    md5.update(&*last);
    sha.update(&*last);
    let digest = hex::encode(sha.finalize());
    blocks.push(digest.clone());
    Ok(
        json!({"file_size":size,"file_md5":hex::encode(md5.finalize()),"file_sha":digest,"check_sha":snapshot(state),"check_data":B64.encode(last),"block_sha_list":blocks}),
    )
}
pub fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let [a, b, _, _] = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_documentation()
                || v.is_broadcast()
                || a == 0
                || a >= 224
                || a == 100 && (64..128).contains(&b)
                || a == 198 && (18..=19).contains(&b))
        }
        IpAddr::V6(v) => v.segments()[0] & 0xe000 == 0x2000 && v.segments()[..2] != [0x2001, 0xdb8],
    }
}
fn request(raw: &str, cookie: &str, range: Option<(u64, u64)>) -> Result<Response> {
    let url = Url::parse(raw).map_err(|_| anyhow!("无效下载链接"))?;
    ensure!(
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
        "不安全下载地址"
    );
    let host = url.host_str().context("缺少主机")?.trim_matches(['[', ']']);
    ensure!(
        host != "localhost" && !host.ends_with(".localhost"),
        "不安全下载地址"
    );
    let addrs: Vec<_> = (host, url.port().unwrap_or(443))
        .to_socket_addrs()?
        .collect();
    ensure!(
        !addrs.is_empty() && addrs.iter().all(|v| public(v.ip())),
        "不安全下载地址"
    );
    // Pin the validated addresses so a second DNS lookup cannot change the destination.
    let client = Client::builder()
        .no_proxy()
        .resolve_to_addrs(host, &addrs)
        .redirect(same_origin())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(if range.is_some() {
            120
        } else {
            1800
        }))
        .build()?;
    let mut req = client.get(url);
    if !cookie.is_empty() {
        req = req.header("Cookie", cookie)
    }
    if let Some((start, end)) = range {
        req = req.header("Range", format!("bytes={start}-{end}"))
    }
    req.send().map_err(|_| anyhow!("下载连接失败"))
}
const MAX_TRANSIENT: u32 = 8;

fn is_transient(err: &anyhow::Error) -> bool {
    let msg = err.to_string();
    msg.contains("117406")
        || msg.starts_with("微云 HTTP 5")
        || msg == "微云 HTTP 429"
        || msg == "微云连接失败"
        || msg == "读取微云响应失败"
}

fn backoff(attempt: u32) -> Duration {
    if cfg!(test) {
        Duration::from_millis(1)
    } else {
        Duration::from_secs(2u64.saturating_pow(attempt.min(5)).min(30))
    }
}

impl Remote {
    pub fn upload(
        &mut self,
        file: &File,
        name: &str,
        parent: &str,
        mut init: Value,
    ) -> Result<Option<String>> {
        let size = init["file_size"].as_u64().unwrap();
        init["filename"] = json!(name);
        init["pdir_key"] = json!(parent);
        let mut seen = HashSet::new();
        let mut stalls = 0u32;
        let mut transient = 0u32;
        loop {
            ensure!(stalls < 8, "上传分片未推进");
            let mut v = match self.call("upload", init.clone()) {
                Ok(v) => v,
                Err(e) if is_transient(&e) => {
                    transient += 1;
                    if transient > MAX_TRANSIENT {
                        return Err(e);
                    }
                    std::thread::sleep(backoff(transient - 1));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if v["file_exist"] != true && v["upload_state"] != 2 {
                let Some(c) = v["channel_list"]
                    .as_array()
                    .and_then(|a| a.iter().find(|c| c["len"].as_u64().unwrap_or(0) > 0))
                else {
                    stalls += 1;
                    std::thread::sleep(backoff(stalls - 1));
                    continue;
                };
                let off = c["offset"].as_u64().unwrap_or(0);
                let len = c["len"].as_u64().unwrap();
                let id = c["id"].as_u64().unwrap_or(0);
                ensure!(
                    len <= 16 * 1024 * 1024 && off <= size && len <= size - off,
                    "无效上传范围"
                );
                if seen.insert((id, off, len)) {
                    stalls = 0
                } else {
                    stalls += 1
                }
                let mut data = vec![0; len as usize];
                file.read_exact_at(&mut data, off)?;
                let mut args = json!({"filename":name,"file_size":size,"file_sha":init["file_sha"],"check_sha":init["check_sha"],"block_sha_list":[],"channel_list":v["channel_list"],"channel_id":id,"file_data":B64.encode(data)});
                for k in ["upload_key", "ex"] {
                    if let Some(s) = v[k].as_str() {
                        args[k] = json!(s)
                    }
                }
                v = match self.call("upload", args) {
                    Ok(v) => {
                        transient = 0;
                        v
                    }
                    Err(e) if is_transient(&e) => {
                        transient += 1;
                        if transient > MAX_TRANSIENT {
                            return Err(e);
                        }
                        seen.remove(&(id, off, len));
                        std::thread::sleep(backoff(transient - 1));
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if v["upload_state"] != 2 {
                    continue;
                }
            }
            if let Some(s) = v["filename"].as_str() {
                ensure!(s.is_empty() || s == name, "上游改名为 {s}")
            }
            return Ok(v["file_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned));
        }
    }
    pub fn read_range(&mut self, e: &Entry, off: u64, dest: &mut [u8]) -> Result<()> {
        if dest.is_empty() {
            return Ok(());
        }
        let end = off.checked_add(dest.len() as u64 - 1).context("越界")?;
        ensure!(end < e.size, "范围越界");
        for attempt in 0..2 {
            let (url, cookie) = self.source(e)?;
            let mut resp = request(&url, &cookie, Some((off, end)))?;
            match resp.status().as_u16() {
                206 => {
                    let range = resp
                        .headers()
                        .get("content-range")
                        .and_then(|v| v.to_str().ok());
                    ensure!(
                        range == Some(format!("bytes {off}-{end}/{}", e.size).as_str()),
                        "下载范围不匹配"
                    )
                }
                200 if off == 0 => (),
                401 | 403 | 404 if attempt == 0 => {
                    self.links.remove(e);
                    continue;
                }
                status => bail!("下载状态 {status}"),
            }
            resp.read_exact(dest).map_err(|_| anyhow!("下载数据不足"))?;
            return Ok(());
        }
        bail!("下载失败")
    }
    pub fn download(&mut self, path: &str, target: &Path) -> Result<()> {
        let e = self.get(path)?;
        ensure!(!e.dir, "仅支持下载文件");
        let dest = if target.is_dir() {
            target.join(&e.name)
        } else {
            target.to_owned()
        };
        ensure!(dest.symlink_metadata().is_err(), "目标已存在");
        let mut temp = tempfile::NamedTempFile::new_in(dest.parent().context("无效目标")?)?;
        let (url, cookie) = self.source(&e)?;
        let resp = request(&url, &cookie, None)?;
        ensure!(resp.status().is_success(), "下载状态 {}", resp.status());
        let n = io::copy(&mut resp.take(e.size.saturating_add(1)), &mut temp)
            .map_err(|_| anyhow!("下载写入失败"))?;
        ensure!(n == e.size, "下载长度不匹配");
        temp.as_file().sync_all()?;
        temp.persist_noclobber(dest)?;
        Ok(())
    }
}
