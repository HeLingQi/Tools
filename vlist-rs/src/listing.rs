use crate::config::{Settings, under};
use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Local, Utc};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs, io,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::SystemTime,
};

// Match net/url.PathEscape for one path segment, not form encoding.
const ESC: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b':')
    .remove(b'=')
    .remove(b'@');
fn encode(s: &str) -> String {
    utf8_percent_encode(s, ESC).to_string()
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn render(template: &str, root: &str, path: &str, raw: &str) -> String {
    // The legacy page embeds paths in JS strings; the bundled page uses HTML attributes.
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i:</?script\b)|\{\{\.(?:RootPath|CurrentPath|RawData)\}\}").unwrap()
    });
    let mut page = String::with_capacity(template.len() + raw.len());
    let mut script = false;
    let mut start = 0;
    for token in TOKENS.find_iter(template) {
        page.push_str(&template[start..token.start()]);
        start = token.end();
        match token.as_str() {
            "{{.RawData}}" => page.push_str(raw),
            key @ ("{{.RootPath}}" | "{{.CurrentPath}}") => {
                let value = if key == "{{.RootPath}}" { root } else { path };
                if script {
                    for ch in value.chars() {
                        if ch.is_control() || "<>&\"'\\`$\u{2028}\u{2029}".contains(ch) {
                            write!(page, "\\u{:04x}", ch as u32).unwrap();
                        } else {
                            page.push(ch);
                        }
                    }
                } else {
                    page.push_str(&escape(value));
                }
            }
            tag => {
                script = !tag.starts_with("</");
                page.push_str(tag);
            }
        }
    }
    page.push_str(&template[start..]);
    page
}
fn size(n: u64) -> String {
    if n == 0 {
        return String::new();
    }
    let mut x = n as f64;
    for unit in ["B", "KB", "MB", "GB", "TB", "PB", "EB"] {
        if x < 1024. {
            return format!("{x:.2} {unit}");
        }
        x /= 1024.;
    }
    unreachable!()
}
fn total(path: &Path) -> io::Result<u64> {
    let mut stack = vec![path.to_owned()];
    let mut bytes = 0;
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let m = entry.metadata()?;
            if m.is_dir() {
                stack.push(entry.path())
            } else if m.is_file() {
                bytes += m.len()
            }
        }
    }
    Ok(bytes)
}
#[derive(Serialize)]
struct Item {
    name: String,
    date: String,
    size: String,
    folder: bool,
    url: String,
    #[serde(skip)]
    bytes: u64,
    #[serde(skip)]
    modified: SystemTime,
    #[serde(skip)]
    redirect: bool,
}
impl Item {
    fn new(cfg: &Settings, path: &str, folder: bool, modified: SystemTime, bytes: u64) -> Self {
        let name = if path == "/" {
            "/"
        } else {
            path.rsplit('/').next().unwrap()
        };
        let public = if path == "/" {
            cfg.endpoint.clone()
        } else {
            format!("{}{path}", cfg.endpoint.trim_end_matches('/'))
        };
        let href = public.split('/').map(encode).collect::<Vec<_>>().join("/");
        Self {
            name: name.into(),
            date: DateTime::<Local>::from(modified)
                .format("%Y/%m/%d %H:%M:%S")
                .to_string(),
            size: size(bytes),
            folder,
            url: href,
            bytes,
            modified,
            redirect: false,
        }
    }
    fn xml(&self, out: &mut String) {
        let mut href = escape(&self.url);
        if self.folder && !href.ends_with('/') {
            href.push('/')
        }
        // XML 1.0 cannot represent these characters. Keep the exact bytes in href.
        let invalid = |c| {
            (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
        };
        let name = escape(&self.name).replace(invalid, "\u{fffd}");
        let n = self.bytes;
        let created = DateTime::<Utc>::from(self.modified).format("%Y-%m-%dT%H:%M:%SZ");
        let modified = httpdate::fmt_http_date(self.modified.max(SystemTime::UNIX_EPOCH));
        let status = if self.redirect { "302 Found" } else { "200 OK" };
        write!(out,"<D:response><D:href>{href}</D:href><D:propstat><D:prop><D:displayname>{name}</D:displayname>").unwrap();
        if self.folder {
            write!(out,"<D:resourcetype><D:collection/></D:resourcetype><D:quota-used-bytes>{n}</D:quota-used-bytes>").unwrap()
        } else {
            write!(out,"<D:resourcetype/><D:getcontentlength>{n}</D:getcontentlength><D:getcontenttype>application/octet-stream</D:getcontenttype>").unwrap()
        }
        write!(out,"<D:creationdate>{created}</D:creationdate><D:getlastmodified>{modified}</D:getlastmodified></D:prop><D:status>HTTP/1.1 {status}</D:status></D:propstat></D:response>").unwrap();
    }
}

pub enum Resource {
    File(PathBuf, SystemTime, u64),
    Page(Response),
}

pub fn resolve(
    cfg: &Settings,
    path: &str,
    dav: bool,
    prop: bool,
    depth_zero: bool,
) -> Option<Resource> {
    let disk = cfg.root.join(path.trim_start_matches('/'));
    if !disk.starts_with(&cfg.root) {
        return None;
    }
    let mut current = cfg.root.clone();
    for part in path.split('/').filter(|s| !s.is_empty()) {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(m) if m.is_symlink() || cfg.ignored[m.is_dir() as usize].is_match(part) => {
                return None;
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return None,
            _ => (),
        }
    }
    let meta = fs::metadata(&disk).ok();
    let mut virtuals = BTreeMap::new();
    for key in cfg.redirects.keys() {
        if let Some(tail) = under(key, path) {
            let tail = tail.trim_start_matches('/');
            if let Some((dir, _)) = tail.split_once('/') {
                virtuals.entry(dir).or_insert(true);
            } else if !tail.is_empty() {
                virtuals.insert(tail, false);
            }
        }
    }
    let folder = match &meta {
        Some(m) if m.is_file() => false,
        Some(m) if m.is_dir() => true,
        None if !virtuals.is_empty() => true,
        _ => return None,
    };
    if !folder && !prop {
        let meta = meta?;
        return Some(Resource::File(disk, meta.modified().ok()?, meta.len()));
    }
    if !dav && cfg.index.is_none() {
        return None;
    }
    let mut list = vec![];
    if folder && !depth_zero {
        if meta.is_some() {
            for entry in fs::read_dir(&disk).ok()?.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let Ok(m) = entry.metadata() else { continue };
                let dir = m.is_dir();
                if !(dir || m.is_file())
                    || (cfg.hide_dot && name.starts_with('.'))
                    || cfg.hidden[dir as usize].is_match(&name)
                    || cfg.ignored[dir as usize].is_match(&name)
                {
                    continue;
                }
                virtuals.remove(name.as_str());
                let bytes = if !dir {
                    m.len()
                } else if cfg.size {
                    total(&entry.path()).unwrap_or(0)
                } else {
                    0
                };
                let child = format!("{}/{name}", path.trim_end_matches('/'));
                list.push(Item::new(
                    cfg,
                    &child,
                    dir,
                    m.modified().unwrap_or(cfg.started),
                    bytes,
                ));
            }
            list.sort_by(|a, b| b.folder.cmp(&a.folder).then(a.name.cmp(&b.name)));
        }
        let mut entries: Vec<_> = virtuals.into_iter().collect();
        entries.sort_by_key(|(_, folder)| *folder);
        for (name, folder) in entries {
            let child = format!("{}/{name}", path.trim_end_matches('/'));
            // Keep targets behind the child's auth check, even in a public parent.
            let mut item = Item::new(cfg, &child, folder, cfg.started, 0);
            item.redirect = !folder;
            list.push(item);
        }
    }
    if dav {
        let mut xml =
            String::from(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">"#);
        let modified = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .unwrap_or(cfg.started);
        let bytes = meta.filter(|m| m.is_file()).map_or(0, |m| m.len());
        Item::new(cfg, path, folder, modified, bytes).xml(&mut xml);
        for item in list {
            item.xml(&mut xml)
        }
        xml.push_str("</D:multistatus>");
        return Some(Resource::Page(
            (
                StatusCode::MULTI_STATUS,
                [("content-type", "application/xml; charset=utf-8")],
                xml,
            )
                .into_response(),
        ));
    }
    for item in &mut list {
        item.name = encode(&item.name)
    }
    let raw = STANDARD.encode(serde_json::to_vec(&list).ok()?);
    let page = render(cfg.index.as_ref()?, &cfg.endpoint, path, &raw);
    Some(Resource::Page(Html(page).into_response()))
}
