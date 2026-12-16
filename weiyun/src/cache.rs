use crate::remote::{Entry, Remote, normalize};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, DirBuilder, File},
    io::Read,
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const BLOCK: u64 = 1024 * 1024;
pub fn fingerprint(s: &str) -> String {
    hex::encode(&Sha256::digest(s)[..16])
}
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Identity {
    remote_root: String,
    token_fingerprint: String,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub id: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<Entry>,
    pub size: u64,
    pub mtime: i64,
    pub dirty: bool,
    pub local_only: bool,
    #[serde(default)]
    pub sparse: bool,
    #[serde(default, with = "bitmap")]
    pub chunks: Vec<u8>,
    #[serde(default)]
    last_error: String,
    #[serde(skip)]
    pub modified: bool,
    #[serde(skip)]
    write_pending: bool,
}
mod bitmap {
    use super::*;
    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&B64.encode(v))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        B64.decode(String::deserialize(d)?)
            .map_err(serde::de::Error::custom)
    }
}
fn bytes(size: u64) -> Result<usize> {
    ensure!(size <= i64::MAX as u64, "文件过大");
    Ok(size.div_ceil(BLOCK * 8) as usize)
}
fn owned(path: &Path, dir: bool) -> Result<()> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o077 == 0
            && if dir {
                m.is_dir()
            } else {
                m.is_file() && m.nlink() == 1
            },
        "缓存权限或文件类型不安全"
    );
    Ok(())
}
fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path.parent().unwrap();
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut temp, value)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}
fn private_dir(p: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(p)?;
    owned(p, true)
}
fn regular(path: &Path, create: bool) -> Result<File> {
    let f = File::options()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .create_new(create)
        .open(path)?;
    owned(path, false)?;
    Ok(f)
}

pub struct Cache {
    root: PathBuf,
    _lock: File,
    pub files: HashMap<String, State>,
}
impl Cache {
    pub fn open(root: &Path, point: &Path, remote: &str, token: &str) -> Result<Self> {
        let point = point.canonicalize()?;
        let root = std::path::absolute(root)?;
        ensure!(
            !root.starts_with(&point) && !point.starts_with(&root),
            "挂载点与缓存目录不能嵌套"
        );
        for p in root.ancestors() {
            ensure!(
                !p.is_symlink()
                    && !matches!(p.components().next_back(), Some(Component::ParentDir)),
                "缓存路径不能包含符号链接或 .."
            )
        }
        private_dir(&root)?;
        let lock_path = root.join(".mount.lock");
        let lock = File::options()
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .read(true)
            .write(true)
            .open(&lock_path)?;
        owned(&lock_path, false)?;
        lock.try_lock().context("缓存正在使用")?;
        for dir in ["data", "manifests", "recovery"] {
            private_dir(&root.join(dir))?
        }
        let id = Identity {
            remote_root: remote.into(),
            token_fingerprint: fingerprint(token),
        };
        let id_path = root.join("identity.json");
        if id_path.try_exists()? || id_path.is_symlink() {
            owned(&id_path, false)?;
            let old: Identity = serde_json::from_reader(File::open(id_path)?)?;
            ensure!(old == id, "缓存授权或挂载根不同");
        } else {
            for sub in ["manifests", "data", "recovery"] {
                ensure!(
                    root.join(sub).read_dir()?.next().is_none(),
                    "已有缓存缺少身份文件"
                )
            }
            save(&id_path, &id)?;
        }
        let mut cache = Self {
            root,
            _lock: lock,
            files: HashMap::new(),
        };
        for item in cache.root.join("manifests").read_dir()? {
            let path = item?.path();
            owned(&path, false)?;
            // A killed atomic save may leave an unpublished tempfile next to the manifest.
            if path
                .file_name()
                .is_some_and(|n| n.as_encoded_bytes().starts_with(b".tmp"))
                && path.extension().is_none()
            {
                continue;
            }
            let mut state: State = serde_json::from_reader(File::open(&path)?)?;
            ensure!(
                state.id.len() == 32
                    && state.id.bytes().all(|c| c.is_ascii_hexdigit())
                    && cache.record(&state) == path
                    && state.path != "/"
                    && normalize(&format!("wy:{}", state.path))? == state.path,
                "无效缓存记录"
            );
            let data = cache.data(&state);
            let meta = data.symlink_metadata()?;
            // Before the manifest moves, the original name still owns the dirty data.
            if state.dirty && meta.is_file() && meta.nlink() == 2 {
                let recovery = cache.root.join("recovery");
                let link = recovery.join(format!("{}.data", state.id));
                if !recovery.join(format!("{}.json", state.id)).try_exists()?
                    && let Ok(other) = link.symlink_metadata()
                    && (other.dev(), other.ino()) == (meta.dev(), meta.ino())
                {
                    fs::remove_file(link)?;
                }
            }
            owned(&data, false)?;
            let actual = meta.len();
            if state.dirty {
                ensure!(!state.sparse, "脏文件不能包含未填充块");
                state.size = actual;
            } else {
                ensure!(
                    !state.local_only
                        && state.version.as_ref().is_some_and(|v| v.size == state.size)
                        && actual == state.size,
                    "缓存长度不匹配"
                );
            }
            ensure!(
                !state.sparse || state.chunks.len() == bytes(state.size)?,
                "无效缓存位图"
            );
            ensure!(
                cache.files.insert(state.path.clone(), state).is_none(),
                "重复缓存路径"
            );
        }
        Ok(cache)
    }
    fn data(&self, s: &State) -> PathBuf {
        self.root.join("data").join(&s.id)
    }
    fn record(&self, s: &State) -> PathBuf {
        self.root.join("manifests").join(format!("{}.json", s.id))
    }
    pub fn file(&self, path: &str) -> Result<File> {
        regular(&self.data(self.files.get(path).context("未打开")?), false)
    }
    pub fn discard(&mut self, path: &str) -> Result<()> {
        if let Some(s) = self.files.get(path) {
            let data = self.data(s);
            let record = self.record(s);
            if s.dirty || s.local_only {
                let dest = self.root.join("recovery");
                let link = dest.join(format!("{}.data", s.id));
                let manifest = dest.join(format!("{}.json", s.id));
                ensure!(!manifest.try_exists()?, "恢复记录已存在");
                fs::hard_link(&data, &link)?;
                if let Err(e) = fs::rename(record, manifest) {
                    fs::remove_file(link)?;
                    return Err(e.into());
                }
                File::open(dest)?.sync_all()?;
            } else {
                fs::remove_file(record)?;
            }
            self.files.remove(path);
            fs::remove_file(data)?;
        }
        Ok(())
    }
    pub fn prepare(&mut self, path: &str, version: Option<Entry>) -> Result<()> {
        if let Some(s) = self.files.get(path) {
            if s.dirty || s.version == version {
                return Ok(());
            }
            self.discard(path)?;
        }
        let mut id = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut id)?;
        let size = version.as_ref().map_or(0, |e| e.size);
        let local = version.is_none();
        let mtime = version.as_ref().map_or_else(now, |e| e.mtime);
        let s = State {
            id: hex::encode(id),
            path: path.into(),
            version,
            size,
            mtime,
            dirty: local,
            local_only: local,
            sparse: size > 0,
            chunks: vec![0; bytes(size)?],
            last_error: String::new(),
            modified: local,
            write_pending: false,
        };
        let file = regular(&self.data(&s), true)?;
        file.set_len(size)?;
        file.sync_all()?;
        File::open(self.root.join("data"))?.sync_all()?;
        save(&self.record(&s), &s)?;
        self.files.insert(path.into(), s);
        Ok(())
    }
    pub fn persist(&self, path: &str) -> Result<()> {
        let s = &self.files[path];
        save(&self.record(s), s)
    }
    pub fn fill(
        &mut self,
        r: &mut Remote,
        path: &str,
        file: &File,
        offset: u64,
        end: u64,
        prefetch: bool,
    ) -> Result<()> {
        let s = self.files.get_mut(path).context("缓存不存在")?;
        if !s.sparse || end <= offset {
            return Ok(());
        }
        let mut idx = offset / BLOCK;
        let last = end.div_ceil(BLOCK);
        let present = |bits: &[u8], i: u64| bits[(i / 8) as usize] & (1 << (i % 8)) != 0;
        while idx < last {
            if present(&s.chunks, idx) {
                idx += 1;
                continue;
            }
            let start = idx;
            let limit = s
                .size
                .div_ceil(BLOCK)
                .min(if prefetch { last + 1 } else { last });
            while idx < limit && idx - start < 4 && !present(&s.chunks, idx) {
                idx += 1
            }
            let off = start * BLOCK;
            let mut buf = vec![0; (s.size.min(idx * BLOCK) - off) as usize];
            r.read_range(s.version.as_ref().context("缺少远端版本")?, off, &mut buf)?;
            file.write_all_at(&buf, off)?;
            for i in start..idx {
                s.chunks[(i / 8) as usize] |= 1 << (i % 8)
            }
        }
        Ok(())
    }
    pub fn dirty(&mut self, path: &str, file: &File) -> Result<()> {
        let s = self.files.get_mut(path).context("缓存不存在")?;
        ensure!(!s.write_pending, "上次本地写入失败，请先恢复缓存");
        if !s.dirty {
            file.sync_data()?;
            let mut next = s.clone();
            next.dirty = true;
            next.sparse = false;
            next.chunks.clear();
            save(
                &self.root.join(format!("manifests/{}.json", next.id)),
                &next,
            )?;
            *s = next;
        }
        // A failed write_all_at can leave part of the data changed. Never flush that prefix.
        s.modified = true;
        s.write_pending = true;
        Ok(())
    }
    pub fn finish_write(&mut self, path: &str, file: &File) -> Result<()> {
        let s = self.files.get_mut(path).unwrap();
        s.size = file.metadata()?.len();
        s.mtime = now();
        self.persist(path)?;
        self.files.get_mut(path).unwrap().write_pending = false;
        Ok(())
    }
    pub fn commit(&mut self, r: &mut Remote, path: &str, full: &str, file: &File) -> Result<()> {
        let s = &self.files[path];
        if !s.modified {
            return Ok(());
        }
        ensure!(!s.write_pending, "本地写入未完成，拒绝上传");
        file.sync_all()?;
        self.persist(path)?;
        ensure!(s.size > 0, "不能上传空文件，已保留缓存");
        let uploaded_id = r.put(full, file, s.version.as_ref())?;
        let v = r.get(full)?;
        ensure!(
            !v.dir && v.size == s.size && uploaded_id.is_none_or(|id| id == v.id),
            "远程提交验证失败"
        );
        let mut clean = s.clone();
        clean.dirty = false;
        clean.local_only = false;
        clean.modified = false;
        clean.mtime = v.mtime;
        clean.version = Some(v);
        clean.last_error.clear();
        save(&self.record(&clean), &clean)?;
        self.files.insert(path.into(), clean);
        Ok(())
    }
}
