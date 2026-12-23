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
    io::{self, Read, Write},
    net::{IpAddr, ToSocketAddrs},
    os::unix::fs::FileExt,
    path::Path,
    time::{Duration, Instant},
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
    let mut builder = Client::builder()
        .no_proxy()
        .resolve_to_addrs(host, &addrs)
        .redirect(same_origin())
        .connect_timeout(Duration::from_secs(15));
    builder = if range.is_some() {
        builder.timeout(Duration::from_secs(120))
    } else {
        builder
            .timeout(Duration::from_secs(7200))
            .tcp_keepalive(Duration::from_secs(30))
            .tcp_keepalive_interval(Duration::from_secs(10))
            .tcp_keepalive_retries(3)
            .tcp_user_timeout(Duration::from_secs(60))
    };
    let client = builder.build()?;
    let mut req = client.get(url);
    if !cookie.is_empty() {
        req = req.header("Cookie", cookie)
    }
    if let Some((start, end)) = range {
        req = req.header("Range", format!("bytes={start}-{end}"))
    }
    req.send().map_err(|_| anyhow!("下载连接失败"))
}
pub(crate) fn fmt_rate(bytes: u64, secs: f64) -> String {
    let bps = if secs > 0.0 {
        bytes as f64 / secs
    } else {
        0.0
    };
    if bps < 1024.0 * 1024.0 {
        format!("{:.1} KiB/s", bps / 1024.0)
    } else {
        format!("{:.2} MiB/s", bps / (1024.0 * 1024.0))
    }
}

pub(crate) fn fmt_eta(rem_bytes: u64, bytes_per_sec: f64) -> String {
    if bytes_per_sec <= 0.0 {
        return "--".into();
    }
    let s = (rem_bytes as f64 / bytes_per_sec).ceil() as u64;
    if s >= 3600 {
        format!("{}h{}m{}s", s / 3600, (s % 3600) / 60, s % 60)
    } else if s >= 60 {
        format!("{}m{}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

const MAX_TRANSIENT: u32 = 8;
const MAX_CONCURRENT_CHUNKS: usize = 4;

fn extract_channels(v: &Value, size: u64) -> Result<Vec<(u64, u64, u64)>> {
    let mut out = Vec::new();
    let Some(arr) = v["channel_list"].as_array() else {
        return Ok(out);
    };
    for c in arr {
        let len = c["len"].as_u64().unwrap_or(0);
        if len == 0 {
            continue;
        }
        let off = c["offset"].as_u64().unwrap_or(0);
        let id = c["id"].as_u64().unwrap_or(0);
        ensure!(
            len <= 16 * 1024 * 1024 && off <= size && len <= size - off,
            "无效上传范围"
        );
        out.push((id, off, len));
    }
    Ok(out)
}

fn finish_upload(v: &Value, name: &str) -> Result<Option<String>> {
    if let Some(s) = v["filename"].as_str() {
        ensure!(s.is_empty() || s == name, "上游改名为 {s}")
    }
    Ok(v["file_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned))
}

fn contains_code(text: &str, code: &str) -> bool {
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(rel) = text[start..].find(code) {
        let pos = start + rel;
        let end = pos + code.len();
        let before_ok = pos == 0 || !bytes[pos - 1].is_ascii_digit();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_digit();
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn is_transient(err: &anyhow::Error) -> bool {
    let msg = err.to_string();
    if msg.starts_with("微云 HTTP 4") && msg != "微云 HTTP 408" && msg != "微云 HTTP 429" {
        return false;
    }
    for code in [
        "1192", "117401", "117402", "117403", "117404", "117405", "117407", "-6014", "-20001",
        "-44001", "-44003", "-44010",
    ] {
        if contains_code(&msg, code) {
            return false;
        }
    }
    for kw in [
        "ERR_RATE_LIMIT",
        "ERR_MCP_TOKEN_INVALID",
        "ERR_MCP_TOKEN_DISABLED",
        "ERR_MCP_PARAM_EMPTY",
        "ERR_MCP_PARAM_INVALID",
        "ERR_MCP_PERMISSION_DENIED",
        "目标已存在",
        "远端版本变化",
        "上游改名",
        "无效上传范围",
        "上传分片未推进",
        "不支持上传空文件",
        "无效路径",
        "响应过大",
        "无效 MCP 响应",
        "缺少微云响应",
        "无效微云响应",
        "不安全下载地址",
        "无效下载链接",
        "下载长度不匹配",
    ] {
        if msg.contains(kw) {
            return false;
        }
    }
    true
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
        init["req_header"] = json!({"qua":"LINUX_SERVER_TENCENTWEIYUNGO_0.1.0","version":"1.0.3"});
        let init_raw = serde_json::to_string(&init)?;
        let trace = std::env::var_os("WEIYUN_TRACE_UPLOAD").is_some();
        let show_progress = std::env::var_os("WEIYUN_PROGRESS").is_some();
        let start_at = Instant::now();
        let mut last_print = start_at
            .checked_sub(Duration::from_secs(10))
            .unwrap_or(start_at);
        let mut sent_bytes = 0u64;
        let mut done_bytes = 0u64;
        let mut seen = HashSet::new();
        let mut stalls = 0u32;
        let mut transient = 0u32;
        let mut pending: Option<Value> = None;
        loop {
            ensure!(stalls < 8, "上传分片未推进");
            let round_t0 = Instant::now();
            let v = if let Some(next) = pending.take() {
                next
            } else {
                let t0 = Instant::now();
                let resp = match self.call_raw_args("upload", &init_raw) {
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
                if trace {
                    let lens: Vec<String> = resp["channel_list"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| c["len"].as_u64().unwrap_or(0).to_string())
                        .collect();
                    eprintln!(
                        "[upload] preflight {}ms state={} exist={} channels={} lens=[{}]",
                        t0.elapsed().as_millis(),
                        resp["upload_state"],
                        resp["file_exist"],
                        lens.len(),
                        lens.join(",")
                    );
                }
                resp
            };
            if v["file_exist"] == true || v["upload_state"] == 2 {
                if show_progress {
                    let total_mib = size as f64 / (1024.0 * 1024.0);
                    if v["file_exist"] == true {
                        eprintln!("[上传] 秒传完成 {total_mib:.1} MiB");
                    } else {
                        let elapsed = start_at.elapsed().as_secs_f64();
                        eprintln!(
                            "[上传] {total_mib:.1}/{total_mib:.1} MiB (100.0%) | 均速 {} | 用时 {}",
                            fmt_rate(sent_bytes, elapsed),
                            fmt_eta((elapsed * 1000.0) as u64, 1000.0)
                        );
                    }
                }
                return finish_upload(&v, name);
            }
            let channels = extract_channels(&v, size)?;
            if channels.is_empty() {
                stalls += 1;
                std::thread::sleep(backoff(stalls - 1));
                continue;
            }
            if let Some(min_off) = channels.iter().map(|c| c.1).min() {
                done_bytes = done_bytes.max(min_off);
            }
            let mut todo: Vec<(u64, u64, u64)> = channels
                .iter()
                .copied()
                .filter(|c| !seen.contains(c))
                .collect();
            if todo.is_empty() {
                todo.push(channels[0]);
                stalls += 1;
            } else {
                for &c in &todo {
                    seen.insert(c);
                }
                stalls = 0;
            }
            let send_chunk = |(id, off, len): (u64, u64, u64)| -> Result<Value> {
                let mut data = vec![0; len as usize];
                file.read_exact_at(&mut data, off)?;
                let mut args = json!({"filename":name,"file_size":size,"file_sha":init["file_sha"],"check_sha":init["check_sha"],"block_sha_list":[],"channel_list":v["channel_list"],"channel_id":id,"file_data":B64.encode(data)});
                for k in ["upload_key", "ex"] {
                    if let Some(s) = v[k].as_str() {
                        args[k] = json!(s)
                    }
                }
                self.call_shared("upload", args)
            };
            let t0 = Instant::now();
            let mut total_ok = 0usize;
            let mut round_ok_bytes = 0u64;
            let mut last_ok: Option<Value> = None;
            let mut last_transient: Option<anyhow::Error> = None;
            for batch in todo.chunks(MAX_CONCURRENT_CHUNKS) {
                let results: Vec<((u64, u64, u64), Result<Value>)> = if batch.len() == 1 {
                    let c = batch[0];
                    vec![(c, send_chunk(c))]
                } else {
                    std::thread::scope(|s| {
                        let handles: Vec<_> = batch
                            .iter()
                            .copied()
                            .map(|c| (c, s.spawn(move || send_chunk(c))))
                            .collect();
                        handles
                            .into_iter()
                            .map(|(c, h)| {
                                (c, h.join().unwrap_or_else(|_| Err(anyhow!("上传线程异常"))))
                            })
                            .collect()
                    })
                };
                let mut batch_ok = 0usize;
                for (c, res) in results {
                    match res {
                        Ok(resp) => {
                            round_ok_bytes += c.2;
                            sent_bytes += c.2;
                            if resp["upload_state"] == 2 {
                                if trace {
                                    eprintln!(
                                        "[upload] batch={} done {}ms state=2",
                                        batch.len(),
                                        t0.elapsed().as_millis()
                                    );
                                }
                                if show_progress {
                                    let total_mib = size as f64 / (1024.0 * 1024.0);
                                    let elapsed = start_at.elapsed().as_secs_f64();
                                    let cur_secs = round_t0.elapsed().as_secs_f64();
                                    eprintln!(
                                        "[上传] {total_mib:.1}/{total_mib:.1} MiB (100.0%) | 实时 {} | 均速 {} | 预计剩余 0s",
                                        fmt_rate(round_ok_bytes, cur_secs),
                                        fmt_rate(sent_bytes, elapsed)
                                    );
                                }
                                return finish_upload(&resp, name);
                            }
                            batch_ok += 1;
                            total_ok += 1;
                            last_ok = Some(resp);
                        }
                        Err(e) if is_transient(&e) => {
                            seen.remove(&c);
                            last_transient = Some(e);
                        }
                        Err(e) => return Err(e),
                    }
                }
                if batch_ok == 0 {
                    break;
                }
            }
            if total_ok == 0 {
                let e = last_transient.unwrap();
                transient += 1;
                if transient > MAX_TRANSIENT {
                    return Err(e);
                }
                std::thread::sleep(backoff(transient - 1));
                continue;
            }
            done_bytes = done_bytes.saturating_add(round_ok_bytes).min(size);
            if show_progress && last_print.elapsed() >= Duration::from_secs(2) {
                let elapsed = start_at.elapsed().as_secs_f64();
                let cur_secs = round_t0.elapsed().as_secs_f64();
                let avg_bps = if elapsed > 0.0 {
                    sent_bytes as f64 / elapsed
                } else {
                    0.0
                };
                let pct = (done_bytes as f64 / size as f64) * 100.0;
                eprintln!(
                    "[上传] {:.1}/{:.1} MiB ({:.1}%) | 实时 {} | 均速 {} | 预计剩余 {}",
                    done_bytes as f64 / (1024.0 * 1024.0),
                    size as f64 / (1024.0 * 1024.0),
                    pct,
                    fmt_rate(round_ok_bytes, cur_secs),
                    fmt_rate(sent_bytes, elapsed),
                    fmt_eta(size.saturating_sub(done_bytes), avg_bps)
                );
                last_print = Instant::now();
            }
            transient = 0;
            let mut next_channels = 0usize;
            let mut last_state = Value::Null;
            if let Some(mut next_v) = last_ok {
                last_state = next_v["upload_state"].clone();
                if total_ok == todo.len()
                    && let Ok(next_list) = extract_channels(&next_v, size)
                {
                    next_channels = next_list.len();
                    if next_list.iter().any(|c| !seen.contains(c)) {
                        for k in ["upload_key", "ex"] {
                            if next_v[k].is_null()
                                && let Some(s) = v[k].as_str()
                            {
                                next_v[k] = json!(s);
                            }
                        }
                        pending = Some(next_v);
                    }
                }
            }
            if trace {
                eprintln!(
                    "[upload] total={} ok={} {}ms state={} next_channels={}",
                    todo.len(),
                    total_ok,
                    t0.elapsed().as_millis(),
                    last_state,
                    next_channels
                );
            }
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
        let parent = dest.parent().context("无效目标")?;
        let show_progress = std::env::var_os("WEIYUN_PROGRESS").is_some();
        for attempt in 0..=2u32 {
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            let res = (|| -> Result<()> {
                let (url, cookie) = self.source(&e)?;
                let resp = request(&url, &cookie, None)?;
                ensure!(resp.status().is_success(), "下载状态 {}", resp.status());
                let mut src = resp.take(e.size.saturating_add(1));
                let n = if show_progress {
                    let start_at = Instant::now();
                    let mut last_print = start_at;
                    let mut buf = vec![0u8; 64 * 1024];
                    let mut total = 0u64;
                    loop {
                        let k = src.read(&mut buf).map_err(|_| anyhow!("下载写入失败"))?;
                        if k == 0 {
                            break;
                        }
                        temp.write_all(&buf[..k])
                            .map_err(|_| anyhow!("下载写入失败"))?;
                        total += k as u64;
                        if last_print.elapsed() >= Duration::from_secs(2) {
                            let elapsed = start_at.elapsed().as_secs_f64();
                            let avg_bps = if elapsed > 0.0 {
                                total as f64 / elapsed
                            } else {
                                0.0
                            };
                            let pct = if e.size > 0 {
                                (total as f64 / e.size as f64) * 100.0
                            } else {
                                100.0
                            };
                            eprintln!(
                                "[下载] {:.1}/{:.1} MiB ({:.1}%) | 均速 {} | 预计剩余 {}",
                                total as f64 / (1024.0 * 1024.0),
                                e.size as f64 / (1024.0 * 1024.0),
                                pct,
                                fmt_rate(total, elapsed),
                                fmt_eta(e.size.saturating_sub(total), avg_bps)
                            );
                            last_print = Instant::now();
                        }
                    }
                    let elapsed = start_at.elapsed().as_secs_f64();
                    eprintln!(
                        "[下载] {:.1}/{:.1} MiB (100.0%) | 均速 {} | 预计剩余 0s",
                        total as f64 / (1024.0 * 1024.0),
                        e.size as f64 / (1024.0 * 1024.0),
                        fmt_rate(total, elapsed)
                    );
                    total
                } else {
                    io::copy(&mut src, &mut temp).map_err(|_| anyhow!("下载写入失败"))?
                };
                ensure!(n == e.size, "下载长度不匹配");
                temp.as_file().sync_all()?;
                Ok(())
            })();
            match res {
                Ok(()) => {
                    temp.persist_noclobber(dest)?;
                    return Ok(());
                }
                Err(err) if attempt < 2 && is_transient(&err) => {
                    self.links.remove(&e);
                    std::thread::sleep(backoff(attempt));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    }
}
