use crate::{Config, transfer};
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::{blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub fn normalize(s: &str) -> Result<String> {
    let mut parts = Vec::new();
    for part in s
        .strip_prefix("wy:/")
        .context("需要 wy:/ 远端路径")?
        .split('/')
    {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop().context("路径越界")?;
            }
            x => {
                ensure!(valid(x), "无效路径");
                parts.push(x)
            }
        }
    }
    Ok(format!("/{}", parts.join("/")))
}
pub fn valid(s: &str) -> bool {
    !matches!(s, "" | "." | "..") && !s.contains(['/', '\0'])
}
pub fn child(parent: &str, name: &str) -> String {
    format!("{}/{name}", parent.trim_end_matches('/'))
}
pub fn split(path: &str) -> Result<(&str, &str)> {
    let (p, n) = path.rsplit_once('/').context("无效路径")?;
    ensure!(valid(n), "禁止操作根目录");
    Ok((if p.is_empty() { "/" } else { p }, n))
}

fn extract_code(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    if let Some(obj) = v.as_object() {
        for key in ["code", "retcode", "ret", "errcode", "errno", "error_code"] {
            if let Some(val) = obj.get(key) {
                if let Some(n) = val.as_i64() {
                    return Some(n);
                }
                if let Some(n) = val
                    .as_str()
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .filter(|n| (1..=999_999_999).contains(&n.abs()))
                {
                    return Some(n);
                }
            }
        }
        return None;
    }
    if let Some(s) = v.as_str() {
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let neg = bytes[i] == b'-';
            let start = if neg { i + 1 } else { i };
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok && start < bytes.len() && bytes[start].is_ascii_digit() {
                let mut end = start;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                let next_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
                let digits = end - start;
                if next_ok
                    && (2..=9).contains(&digits)
                    && let Ok(n) = s[i..end].parse::<i64>()
                {
                    return Some(n);
                }
                i = end;
                continue;
            }
            i += 1;
        }
    }
    None
}

fn sanitize_err_msg(s: &str) -> Option<String> {
    let mut parts = Vec::new();
    for word in s.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        let has_secret_kw = [
            "http://", "https://", "token", "cookie", "skey", "wy_", "bearer",
        ]
        .iter()
        .any(|k| lower.contains(k));
        let mut run = 0usize;
        let has_long_blob = word.chars().any(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '=' | '/' | '+') {
                run += 1;
                run >= 20
            } else {
                run = 0;
                false
            }
        });
        if has_secret_kw || has_long_blob {
            parts.push("[redacted]");
        } else {
            parts.push(word);
        }
    }
    let joined: String = parts.join(" ").chars().take(180).collect();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn payload_error_detail(v: &Value) -> Option<String> {
    let code = extract_code(v);
    let msg = if let Some(obj) = v.as_object() {
        ["msg", "message", "err_msg", "error_msg", "detail"]
            .into_iter()
            .find_map(|k| obj.get(k).and_then(Value::as_str).and_then(sanitize_err_msg))
    } else {
        v.as_str().and_then(sanitize_err_msg)
    };
    match (code, msg) {
        (Some(c), Some(m)) if m != c.to_string() => Some(format!("{c}: {m}")),
        (Some(c), _) => Some(c.to_string()),
        (None, Some(m)) => Some(m),
        (None, None) => None,
    }
}

pub fn decode(body: &str) -> Result<Value> {
    let rpc: Value = serde_json::from_str(body)
        .ok()
        .or_else(|| {
            body.replace("\r\n", "\n")
                .split("\n\n")
                .filter_map(|event| {
                    let data = event
                        .lines()
                        .filter_map(|s| s.strip_prefix("data:").map(str::trim))
                        .collect::<Vec<_>>()
                        .join("\n");
                    serde_json::from_str(&data).ok()
                })
                .last()
        })
        .context("无效 MCP 响应")?;
    let result = &rpc["result"];
    if !rpc["error"].is_null() || result["isError"] == true {
        let code = rpc["error"]["code"].as_i64().unwrap_or_else(|| {
            if result.to_string().contains("117406") {
                117406
            } else {
                result["content"]
                    .as_array()
                    .and_then(|arr| {
                        arr.iter()
                            .filter_map(|v| v["text"].as_str())
                            .find_map(|t| extract_code(&Value::String(t.to_owned())))
                    })
                    .unwrap_or(0)
            }
        });
        if !rpc["error"].is_null()
            && let Some(msg) = rpc["error"]["message"].as_str().and_then(sanitize_err_msg)
        {
            bail!("微云请求失败 ({code}: {msg})")
        }
        bail!("微云请求失败 ({code})")
    }
    let payload = result
        .get("structuredContent")
        .cloned()
        .or_else(|| {
            result["content"]
                .as_array()?
                .iter()
                .filter(|v| v["type"] == "text")
                .find_map(|v| serde_json::from_str(v["text"].as_str()?).ok())
        })
        .context("缺少微云响应")?;
    ensure!(payload.is_object(), "无效微云响应");
    if !payload["error"].is_null() && payload["error"] != "" {
        if payload["error"].to_string().contains("117406") {
            bail!("微云请求失败 (117406)")
        }
        if let Some(detail) = payload_error_detail(&payload["error"]) {
            bail!("微云操作失败 ({detail})")
        }
        bail!("微云操作失败")
    }
    Ok(payload)
}
pub fn same_origin() -> Policy {
    Policy::custom(|a| {
        if a.previous().len() < 10
            && a.previous()
                .first()
                .is_some_and(|u| u.origin() == a.url().origin())
        {
            a.follow()
        } else {
            a.stop()
        }
    })
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Entry {
    #[serde(rename = "FileID")]
    pub id: String,
    pub parent_key: String,
    pub name: String,
    pub size: u64,
    #[serde(rename = "MTime")]
    pub mtime: i64,
    #[serde(skip)]
    pub dir: bool,
}
impl Entry {
    fn item(&self) -> Value {
        if self.dir {
            json!({"dir_key":self.id,"pdir_key":self.parent_key})
        } else {
            json!({"file_id":self.id,"pdir_key":self.parent_key})
        }
    }
    fn selection(&self) -> Value {
        if self.dir {
            json!({"dir_list":[self.item()]})
        } else {
            json!({"file_list":[self.item()]})
        }
    }
}
#[derive(Clone)]
pub struct Listing {
    pub key: String,
    pub entries: Vec<Entry>,
    names: HashMap<String, usize>,
}
impl Listing {
    pub fn get(&self, n: &str) -> Option<Entry> {
        self.names.get(n).map(|&i| self.entries[i].clone())
    }
}

pub struct Remote {
    cfg: Config,
    client: Client,
    seq: AtomicU64,
    #[cfg(test)]
    pub endpoint: String,
    dirs: HashMap<String, (Instant, Arc<Listing>)>,
    pub links: HashMap<Entry, (Instant, String, String)>,
}
impl Remote {
    pub fn new(cfg: Config) -> Result<Self> {
        Ok(Self {
            cfg,
            client: Client::builder()
                .timeout(Duration::from_secs(120))
                .redirect(same_origin())
                .build()?,
            seq: AtomicU64::new(0),
            dirs: HashMap::new(),
            links: HashMap::new(),
            #[cfg(test)]
            endpoint: String::new(),
        })
    }
    fn post_rpc(&self, payload: String) -> Result<Value> {
        let endpoint = "https://www.weiyun.com/api/v3/mcpserver";
        #[cfg(test)]
        let endpoint = if self.endpoint.is_empty() {
            endpoint
        } else {
            &self.endpoint
        };
        let mut req = self
            .client
            .post(endpoint)
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .header("WyHeader", format!("{}={}", "mcp_token", self.cfg.token));
        if !self.cfg.cookie.is_empty() {
            req = req.header("Cookie", &self.cfg.cookie)
        }
        let mut body = String::new();
        let resp = req.body(payload).send().map_err(|_| anyhow!("微云连接失败"))?;
        ensure!(
            resp.status().is_success(),
            "微云 HTTP {}",
            resp.status().as_u16()
        );
        resp.take(1048577)
            .read_to_string(&mut body)
            .map_err(|_| anyhow!("读取微云响应失败"))?;
        ensure!(body.len() <= 1048576, "响应过大");
        decode(&body)
    }
    pub fn call_raw_args(&self, name: &str, raw_args: &str) -> Result<Value> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let payload = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"weiyun.{name}","arguments":{raw_args}}}}}"#
        );
        self.post_rpc(payload)
    }
    pub fn call_shared(&self, name: &str, mut args: Value) -> Result<Value> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        args["req_header"] = json!({"qua":"LINUX_SERVER_TENCENTWEIYUNGO_0.1.0","version":"1.0.3"});
        let payload = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": format!("weiyun.{name}"), "arguments": args}
        }))?;
        self.post_rpc(payload)
    }
    pub fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        self.call_shared(name, args)
    }
    fn fetch(&mut self, dir: &str, parent: &str) -> Result<Listing> {
        let mut entries = vec![];
        let mut names = HashMap::new();
        let mut key = None;
        loop {
            let mut args = json!({"limit":50});
            if !dir.is_empty() {
                args["dir_key"] = json!(dir);
                args["pdir_key"] = json!(parent)
            }
            let start = entries.len();
            if start > 0 {
                args["offset"] = json!(start)
            }
            let data = self.call("list", args)?;
            let k = data["pdir_key"].as_str().context("缺少父目录标识")?;
            ensure!(key.get_or_insert_with(|| k.to_owned()) == k, "分页目录变化");
            for (is_dir, list, id, name, mtime) in [
                (true, "dir_list", "dir_key", "dir_name", "dir_mtime"),
                (false, "file_list", "file_id", "filename", "file_mtime"),
            ] {
                if data[list].is_null() {
                    continue;
                }
                for v in data[list].as_array().context("无效文件列表")? {
                    let n = v[name].as_str().context("缺少文件名")?;
                    ensure!(
                        valid(n) && names.insert(n.to_owned(), entries.len()).is_none(),
                        "远程名称无效、重名或重复分页"
                    );
                    let id = v[id]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .context("缺少文件标识")?;
                    entries.push(Entry {
                        id: id.into(),
                        parent_key: k.into(),
                        name: n.into(),
                        size: if is_dir {
                            0
                        } else {
                            v["file_size"].as_u64().unwrap_or(0)
                        },
                        mtime: v[mtime].as_i64().unwrap_or(0),
                        dir: is_dir,
                    });
                }
            }
            if data["finish_flag"] == true {
                return Ok(Listing {
                    key: k.into(),
                    entries,
                    names,
                });
            }
            ensure!(entries.len() > start, "分页未推进");
        }
    }
    pub fn invalidate(&mut self) {
        self.dirs.clear();
    }
    pub fn list(&mut self, path: &str) -> Result<Arc<Listing>> {
        if let Some((t, v)) = self.dirs.get(path)
            && t.elapsed().as_secs() < 60
        {
            return Ok(v.clone());
        }
        let listing = if path == "/" {
            self.fetch("", "")?
        } else {
            let e = self.get(path)?;
            ensure!(e.dir, io::Error::from_raw_os_error(libc::ENOTDIR));
            self.fetch(&e.id, &e.parent_key)?
        };
        let listing = Arc::new(listing);
        self.dirs.retain(|_, (t, _)| t.elapsed().as_secs() < 60);
        self.dirs
            .insert(path.into(), (Instant::now(), listing.clone()));
        Ok(listing)
    }
    pub fn lookup(&mut self, path: &str) -> Result<Option<Entry>> {
        let (p, n) = split(path)?;
        Ok(self.list(p)?.get(n))
    }
    pub fn get(&mut self, path: &str) -> Result<Entry> {
        self.lookup(path)?
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT).into())
    }
    fn vacant(&mut self, path: &str) -> Result<String> {
        let (p, n) = split(path)?;
        let l = self.list(p)?;
        ensure!(
            l.get(n).is_none(),
            io::Error::from_raw_os_error(libc::EEXIST)
        );
        Ok(l.key.clone())
    }
    pub fn mkdir(&mut self, path: &str) -> Result<()> {
        self.dirs.clear();
        let key = self.vacant(path)?;
        let n = split(path)?.1;
        self.dirs.clear();
        let r = self.call("create_dir", json!({"dir_name":n,"pdir_key":key}))?;
        ensure!(r["dir_name"] == n, "上游返回目录名不一致");
        Ok(())
    }
    pub fn delete(&mut self, entry: &Entry, permanent: bool) -> Result<()> {
        // Delete the ID we checked, not a replacement that appeared at the same path.
        let mut a = if entry.dir {
            json!({"dir_list":[{"dir_key":entry.id,"pdir_key":entry.parent_key,"dir_name":entry.name}]})
        } else {
            entry.selection()
        };
        if permanent {
            a["delete_completely"] = json!(true)
        }
        self.dirs.clear();
        self.call("delete", a)?;
        Ok(())
    }
    pub fn share(&mut self, path: &str) -> Result<String> {
        let e = self.get(path)?;
        let mut a = e.selection();
        a["share_name"] = json!(e.name);
        let v = self.call("gen_share_link", a)?;
        Ok(v["short_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("缺少分享链接")?
            .into())
    }
    pub fn mv(&mut self, src: &str, dst: &str) -> Result<()> {
        self.dirs.clear();
        let e = self.get(src)?;
        if src == dst {
            return Ok(());
        }
        let (a, _) = split(src)?;
        let (b, n) = split(dst)?;
        ensure!(
            !b.starts_with(&format!("{src}/")) && src != b,
            "不能移入自身"
        );
        ensure!(
            a == b || n == e.name,
            io::Error::from_raw_os_error(libc::EXDEV)
        );
        let k = self.vacant(dst)?;
        let (op, args) = match (a == b, e.dir) {
            (true, true) => (
                "rename_dir",
                json!({"dir_key":e.id,"pdir_key":e.parent_key,"src_dir_name":e.name,"new_dir_name":n}),
            ),
            (true, false) => (
                "rename_file",
                json!({"file_id":e.id,"pdir_key":e.parent_key,"new_filename":n}),
            ),
            (false, true) => (
                "move_dir",
                json!({"dir_key":e.id,"src_pdir_key":e.parent_key,"dst_pdir_key":k,"dir_name":n}),
            ),
            (false, false) => (
                "move_file",
                json!({"file_id":e.id,"src_pdir_key":e.parent_key,"dst_pdir_key":k,"filename":n}),
            ),
        };
        self.dirs.clear();
        self.call(op, args)?;
        Ok(())
    }
    pub fn put(
        &mut self,
        path: &str,
        file: &File,
        expected: Option<&Entry>,
    ) -> Result<Option<String>> {
        let (p, n) = split(path)?;
        let size = file.metadata()?.len();
        let hashes = transfer::hashes(file, size)?;
        self.dirs.clear();
        let l = self.list(p)?;
        ensure!(l.get(n).as_ref() == expected, "目标已存在或远端版本变化");
        self.dirs.clear();
        self.upload(file, n, &l.key, hashes)
    }
    pub fn source(&mut self, e: &Entry) -> Result<(String, String)> {
        self.links
            .retain(|_, (t, _, _)| t.elapsed().as_secs() < 900);
        if let Some((_, url, cookie)) = self.links.get(e) {
            return Ok((url.clone(), cookie.clone()));
        }
        let r = self.call("download", json!({"items":[e.item()]}))?;
        let items = r["items"].as_array().context("无效下载响应")?;
        ensure!(
            items.len() == 1 && items[0]["file_id"] == e.id,
            "下载标识不匹配"
        );
        let v = &items[0];
        let url = v["https_download_url"]
            .as_str()
            .context("缺少下载链接")?
            .to_owned();
        let cookie = v["cookie"].as_str().unwrap_or("").to_owned();
        self.links
            .insert(e.clone(), (Instant::now(), url.clone(), cookie.clone()));
        Ok((url, cookie))
    }
}
