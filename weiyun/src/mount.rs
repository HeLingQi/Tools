use crate::{
    Config,
    cache::{Cache, fingerprint},
    home,
    remote::{Remote, child, split, valid},
};
use anyhow::{Result, ensure};
use fuser::*;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsStr,
    fs::File,
    io,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const TTL: Duration = Duration::from_secs(5);
fn err(n: i32) -> anyhow::Error {
    io::Error::from_raw_os_error(n).into()
}
fn errno(e: anyhow::Error) -> i32 {
    e.downcast_ref::<io::Error>()
        .and_then(io::Error::raw_os_error)
        .unwrap_or(libc::EIO)
}
fn done(reply: ReplyEmpty, result: Result<()>) {
    match result {
        Ok(()) => reply.ok(),
        Err(e) => reply.error(errno(e)),
    }
}
struct Handle {
    path: String,
    file: File,
    writer: bool,
    next: Option<u64>,
    attempted: bool,
}
struct Fs {
    root: String,
    remote: Remote,
    cache: Cache,
    paths: HashMap<u64, String>,
    numbers: HashMap<String, u64>,
    refs: HashMap<u64, u64>,
    handles: HashMap<u64, Handle>,
    next: u64,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}
impl Fs {
    fn writable(&self) -> Result<()> {
        ensure!(!self.stop.load(Ordering::Acquire), err(libc::EBUSY));
        Ok(())
    }
    fn full(&self, p: &str) -> String {
        if p == "/" {
            self.root.clone()
        } else {
            format!("{}{p}", self.root.trim_end_matches('/'))
        }
    }
    fn path(&self, ino: u64) -> Result<String> {
        self.paths
            .get(&ino)
            .cloned()
            .ok_or_else(|| err(libc::ENOENT))
    }
    fn sub(&self, ino: u64, name: &OsStr) -> Result<String> {
        let n = name
            .to_str()
            .filter(|n| valid(n))
            .ok_or_else(|| err(libc::EINVAL))?;
        Ok(child(&self.path(ino)?, n))
    }
    fn inode(&mut self, path: &str) -> u64 {
        if let Some(&i) = self.numbers.get(path) {
            return i;
        }
        self.next += 1;
        self.paths.insert(self.next, path.into());
        self.numbers.insert(path.into(), self.next);
        self.next
    }
    fn attr(&mut self, path: &str) -> Result<FileAttr> {
        let local = self
            .cache
            .files
            .get(path)
            .filter(|s| s.dirty || self.handles.values().any(|h| h.path == path));
        let (dir, size, mtime) = if path == "/" {
            (true, 0, 0)
        } else if let Some(s) = local {
            (false, s.size, s.mtime)
        } else {
            let e = self.remote.get(&self.full(path))?;
            (e.dir, e.size, e.mtime)
        };
        let time = UNIX_EPOCH + Duration::from_millis(mtime.max(0) as u64);
        Ok(FileAttr {
            ino: self.inode(path),
            size,
            blocks: size.div_ceil(512),
            atime: time,
            mtime: time,
            ctime: time,
            crtime: time,
            kind: if dir {
                FileType::Directory
            } else {
                FileType::RegularFile
            },
            perm: if dir { 0o755 } else { 0o644 },
            nlink: if dir { 2 } else { 1 },
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
            rdev: 0,
            blksize: 4096,
            flags: 0,
        })
    }
    fn entry(&mut self, path: &str) -> Result<FileAttr> {
        let attr = self.attr(path)?;
        *self.refs.entry(attr.ino).or_default() += 1;
        Ok(attr)
    }
    fn children(&mut self, p: &str) -> Result<BTreeMap<String, bool>> {
        let mut entries = BTreeMap::new();
        for e in &self.remote.list(&self.full(p))?.entries {
            entries.insert(e.name.clone(), e.dir);
        }
        for s in self.cache.files.values().filter(|s| s.dirty) {
            let (parent, name) = split(&s.path)?;
            if parent == p {
                entries.insert(name.into(), false);
            }
        }
        Ok(entries)
    }
    fn busy(&self, p: &str) -> bool {
        self.handles.values().any(|h| h.path == p)
    }
    fn open_file(&mut self, p: &str, flags: i32, create: bool) -> Result<u64> {
        let writer = create || flags & libc::O_ACCMODE != libc::O_RDONLY;
        if writer {
            self.writable()?
        }
        ensure!(
            !self
                .handles
                .values()
                .any(|h| h.path == p && (writer || h.writer)),
            err(libc::EBUSY)
        );
        let dirty = self.cache.files.get(p).is_some_and(|s| s.dirty);
        if create {
            ensure!(
                !dirty && self.remote.lookup(&self.full(p))?.is_none(),
                err(libc::EEXIST)
            );
            self.cache.prepare(p, None)?;
        } else if !dirty && !self.busy(p) {
            let e = self.remote.get(&self.full(p))?;
            ensure!(!e.dir, err(libc::EISDIR));
            self.cache.prepare(p, Some(e))?;
        }
        let file = self.cache.file(p)?;
        if writer && flags & libc::O_TRUNC != 0 {
            self.resize(p, &file, 0)?
        }
        self.next += 1;
        self.handles.insert(
            self.next,
            Handle {
                path: p.into(),
                file,
                writer,
                next: None,
                attempted: false,
            },
        );
        Ok(self.next)
    }
    fn resize(&mut self, p: &str, f: &File, size: u64) -> Result<()> {
        self.writable()?;
        if size > 0 {
            let old = self.cache.files[p].size;
            self.cache.fill(&mut self.remote, p, f, 0, old, false)?;
        }
        self.cache.dirty(p, f)?;
        f.set_len(size)?;
        self.cache.finish_write(p, f)
    }
    fn sync(&mut self, fh: u64) -> Result<()> {
        let h = self.handles.get_mut(&fh).ok_or_else(|| err(libc::EBADF))?;
        if !h.writer {
            return Ok(());
        }
        h.attempted = true;
        let p = h.path.clone();
        let f = h.file.try_clone()?;
        let full = self.full(&p);
        self.cache.commit(&mut self.remote, &p, &full, &f)
    }
    fn close(&mut self, fh: u64) -> Result<()> {
        let h = self.handles.get(&fh).ok_or_else(|| err(libc::EBADF))?;
        let result = if h.writer && !h.attempted {
            self.sync(fh)
        } else {
            Ok(())
        };
        let h = self.handles.remove(&fh).unwrap();
        if !h.writer && self.cache.files[&h.path].sparse && !self.busy(&h.path) {
            h.file.sync_data()?;
            self.cache.persist(&h.path)?;
        }
        result
    }
    fn unlink_file(&mut self, p: &str, dir: bool) -> Result<()> {
        self.writable()?;
        ensure!(!self.busy(p), err(libc::EBUSY));
        let full = self.full(p);
        self.remote.invalidate();
        if dir {
            ensure!(self.children(p)?.is_empty(), err(libc::ENOTEMPTY));
        } else if let Some(s) = self.cache.files.get(p)
            && s.dirty
        {
            let previous = s.version.clone();
            if let Some(v) = previous {
                ensure!(self.remote.get(&full)? == v, err(libc::ESTALE));
                self.remote.delete(&v, false)?;
            }
            return self.cache.discard(p);
        }
        let e = self.remote.get(&full)?;
        ensure!(
            e.dir == dir,
            err(if dir { libc::ENOTDIR } else { libc::EISDIR })
        );
        self.remote.delete(&e, false)?;
        self.cache.discard(p)
    }
    fn move_to(&mut self, p: &str, dst: &str) -> Result<()> {
        self.writable()?;
        if p == dst {
            return Ok(());
        }
        let prefix = format!("{p}/");
        ensure!(
            !self.busy(p)
                && !self.busy(dst)
                && !self
                    .cache
                    .files
                    .iter()
                    .any(|(name, s)| name.starts_with(&prefix) || name == p && s.dirty),
            err(libc::EBUSY)
        );
        ensure!(
            !self.cache.files.get(dst).is_some_and(|s| s.dirty),
            err(libc::EEXIST)
        );
        self.remote.mv(&self.full(p), &self.full(dst))?;
        self.cache.discard(p)?;
        self.cache.discard(dst)?;
        for (i, name) in &mut self.paths {
            if name == p || name.starts_with(&prefix) {
                self.numbers.remove(name);
                *name = format!("{dst}{}", &name[p.len()..]);
                self.numbers.insert(name.clone(), *i);
            }
        }
        Ok(())
    }
}
impl Filesystem for Fs {
    fn init(&mut self, _: &Request, config: &mut KernelConfig) -> Result<(), i32> {
        // Otherwise Linux opens a writer and sends a separate, handle-less truncate.
        config
            .add_capabilities(consts::FUSE_ATOMIC_O_TRUNC)
            .map_err(|_| libc::EOPNOTSUPP)
    }
    fn lookup(&mut self, _: &Request, parent: u64, name: &OsStr, reply: ReplyEntry) {
        match self.sub(parent, name).and_then(|p| self.entry(&p)) {
            Ok(a) => reply.entry(&TTL, &a, 0),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn forget(&mut self, _: &Request, ino: u64, n: u64) {
        if ino == 1 {
            return;
        }
        if let Some(count) = self.refs.get_mut(&ino) {
            *count = count.saturating_sub(n);
            if *count == 0 {
                self.refs.remove(&ino);
                if let Some(p) = self.paths.remove(&ino) {
                    self.numbers.remove(&p);
                }
            }
        }
    }
    fn getattr(&mut self, _: &Request, ino: u64, _: Option<u64>, reply: ReplyAttr) {
        match self.path(ino).and_then(|p| self.attr(&p)) {
            Ok(a) => reply.attr(&TTL, &a),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn readdir(&mut self, _: &Request, ino: u64, _: u64, offset: i64, mut reply: ReplyDirectory) {
        let result = (|| -> Result<()> {
            let p = self.path(ino)?;
            let entries = self.children(&p)?;
            for (i, (name, dir)) in entries.into_iter().enumerate().skip(offset as usize) {
                let kind = if dir {
                    FileType::Directory
                } else {
                    FileType::RegularFile
                };
                // Plain READDIR has no matching FORGET; allocate inode state only on lookup.
                let id = self
                    .numbers
                    .get(&child(&p, &name))
                    .copied()
                    .unwrap_or(0xffff_ffff);
                if reply.add(id, i as i64 + 1, kind, name) {
                    break;
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => reply.ok(),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn open(&mut self, _: &Request, ino: u64, flags: i32, reply: ReplyOpen) {
        match self
            .path(ino)
            .and_then(|p| self.open_file(&p, flags, false))
        {
            Ok(fh) => reply.opened(fh, consts::FOPEN_DIRECT_IO),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn create(
        &mut self,
        _: &Request,
        ino: u64,
        name: &OsStr,
        _: u32,
        _: u32,
        flags: i32,
        reply: ReplyCreate,
    ) {
        let res = self.sub(ino, name).and_then(|p| {
            let fh = self.open_file(&p, flags, true)?;
            Ok((self.entry(&p)?, fh))
        });
        match res {
            Ok((a, fh)) => reply.created(&TTL, &a, 0, fh, consts::FOPEN_DIRECT_IO),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn read(
        &mut self,
        _: &Request,
        _: u64,
        fh: u64,
        offset: i64,
        size: u32,
        _: i32,
        _: Option<u64>,
        reply: ReplyData,
    ) {
        let res = (|| -> Result<Vec<u8>> {
            let h = self.handles.get_mut(&fh).ok_or_else(|| err(libc::EBADF))?;
            let off = u64::try_from(offset)?;
            let n = (size as u64).min(self.cache.files[&h.path].size.saturating_sub(off));
            let end = off + n;
            self.cache.fill(
                &mut self.remote,
                &h.path,
                &h.file,
                off,
                end,
                h.next == Some(off),
            )?;
            h.next = Some(end);
            let mut buf = vec![0; n as usize];
            h.file.read_exact_at(&mut buf, off)?;
            Ok(buf)
        })();
        match res {
            Ok(data) => reply.data(&data),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn write(
        &mut self,
        _: &Request,
        _: u64,
        fh: u64,
        offset: i64,
        data: &[u8],
        _: u32,
        _: i32,
        _: Option<u64>,
        reply: ReplyWrite,
    ) {
        let res = (|| -> Result<()> {
            self.writable()?;
            let h = self
                .handles
                .get_mut(&fh)
                .filter(|h| h.writer)
                .ok_or_else(|| err(libc::EBADF))?;
            let off = u64::try_from(offset)?;
            let size = self.cache.files[&h.path].size;
            self.cache
                .fill(&mut self.remote, &h.path, &h.file, 0, size, false)?;
            self.cache.dirty(&h.path, &h.file)?;
            h.attempted = false;
            h.file.write_all_at(data, off)?;
            self.cache.finish_write(&h.path, &h.file)
        })();
        match res {
            Ok(()) => reply.written(data.len() as u32),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn setattr(
        &mut self,
        _: &Request,
        ino: u64,
        mode: Option<u32>,
        uid: Option<u32>,
        gid: Option<u32>,
        size: Option<u64>,
        _: Option<TimeOrNow>,
        _: Option<TimeOrNow>,
        _: Option<SystemTime>,
        fh: Option<u64>,
        _: Option<SystemTime>,
        _: Option<SystemTime>,
        _: Option<SystemTime>,
        _: Option<u32>,
        reply: ReplyAttr,
    ) {
        let res = (|| -> Result<FileAttr> {
            ensure!(
                mode.is_none() && uid.is_none() && gid.is_none(),
                err(libc::EOPNOTSUPP)
            );
            let size = size.ok_or_else(|| err(libc::EOPNOTSUPP))?;
            let p = self.path(ino)?;
            if let Some(id) = fh {
                let h = self
                    .handles
                    .get_mut(&id)
                    .filter(|h| h.writer && h.path == p)
                    .ok_or_else(|| err(libc::EBADF))?;
                h.attempted = false;
                let f = h.file.try_clone()?;
                self.resize(&p, &f, size)?;
            } else {
                let id = self.open_file(&p, libc::O_WRONLY, false)?;
                let f = self.handles[&id].file.try_clone()?;
                let res = self.resize(&p, &f, size);
                let close = self.close(id);
                res?;
                close?;
            }
            self.attr(&p)
        })();
        match res {
            Ok(a) => reply.attr(&TTL, &a),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn flush(&mut self, _: &Request, _: u64, fh: u64, _: u64, reply: ReplyEmpty) {
        done(reply, self.sync(fh))
    }
    fn fsync(&mut self, _: &Request, _: u64, fh: u64, _: bool, reply: ReplyEmpty) {
        done(reply, self.sync(fh))
    }
    fn release(
        &mut self,
        _: &Request,
        _: u64,
        fh: u64,
        _: i32,
        _: Option<u64>,
        _: bool,
        reply: ReplyEmpty,
    ) {
        done(reply, self.close(fh))
    }
    fn mkdir(&mut self, _: &Request, ino: u64, name: &OsStr, _: u32, _: u32, reply: ReplyEntry) {
        let res = self.sub(ino, name).and_then(|p| {
            self.writable()?;
            ensure!(
                !self.cache.files.get(&p).is_some_and(|s| s.dirty),
                err(libc::EEXIST)
            );
            self.remote.mkdir(&self.full(&p))?;
            self.entry(&p)
        });
        match res {
            Ok(a) => reply.entry(&TTL, &a, 0),
            Err(e) => reply.error(errno(e)),
        }
    }
    fn rmdir(&mut self, _: &Request, ino: u64, name: &OsStr, reply: ReplyEmpty) {
        done(
            reply,
            self.sub(ino, name).and_then(|p| self.unlink_file(&p, true)),
        )
    }
    fn unlink(&mut self, _: &Request, ino: u64, name: &OsStr, reply: ReplyEmpty) {
        done(
            reply,
            self.sub(ino, name)
                .and_then(|p| self.unlink_file(&p, false)),
        )
    }
    fn rename(
        &mut self,
        _: &Request,
        ino: u64,
        name: &OsStr,
        dest: u64,
        newname: &OsStr,
        flags: u32,
        reply: ReplyEmpty,
    ) {
        let res = (|| -> Result<()> {
            ensure!(flags & !libc::RENAME_NOREPLACE == 0, err(libc::EOPNOTSUPP));
            let from = self.sub(ino, name)?;
            let to = self.sub(dest, newname)?;
            self.move_to(&from, &to)
        })();
        done(reply, res)
    }
    fn destroy(&mut self) {
        let pending: Vec<_> = self
            .cache
            .files
            .values()
            .filter(|s| s.modified)
            .map(|s| s.path.clone())
            .collect();
        for p in pending {
            let full = self.full(&p);
            if self
                .cache
                .file(&p)
                .and_then(|f| self.cache.commit(&mut self.remote, &p, &full, &f))
                .is_err()
            {
                self.failed.store(true, Ordering::Release);
            }
        }
    }
}

pub fn run(cfg: Config, root: String, point: &Path, cache: Option<PathBuf>) -> Result<()> {
    ensure!(
        !point.is_symlink() && point.is_dir() && point.read_dir()?.next().is_none(),
        "挂载点必须是已存在的非符号链接空目录"
    );
    let point = point.canonicalize()?;
    let dir = match cache {
        Some(d) => d,
        None => home("cache")?
            .join("weiyun/mounts")
            .join(fingerprint(&cfg.token))
            .join(fingerprint(&root)),
    };
    let cache = Cache::open(&dir, &point, &root, &cfg.token)?;
    let remote = Remote::new(cfg)?;
    serve(remote, cache, root, &point)
}
pub(crate) fn serve(mut remote: Remote, cache: Cache, root: String, point: &Path) -> Result<()> {
    remote.list(&root)?;
    let stop = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let fs = Fs {
        root,
        remote,
        cache,
        paths: HashMap::from([(1, "/".into())]),
        numbers: HashMap::from([("/".into(), 1)]),
        refs: HashMap::new(),
        handles: HashMap::new(),
        next: 1,
        stop: stop.clone(),
        failed: failed.clone(),
    };
    let mut signals = signal_hook::iterator::Signals::new([libc::SIGINT, libc::SIGTERM])?;
    let mut session = Session::new(
        fs,
        point,
        &[
            MountOption::FSName("weiyun".into()),
            MountOption::Subtype("weiyun".into()),
            MountOption::NoSuid,
            MountOption::NoDev,
            MountOption::DefaultPermissions,
        ],
    )?;
    let handle = signals.handle();
    let mount = point.to_owned();
    let finished = Arc::new(AtomicBool::new(false));
    let end = finished.clone();
    let watcher = std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            stop.store(true, Ordering::Release);
            while !end.load(Ordering::Acquire) {
                if std::process::Command::new("fusermount3")
                    .args(["-u", "--"])
                    .arg(&mount)
                    .status()
                    .is_ok_and(|s| s.success())
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    });
    let result = session.run();
    finished.store(true, Ordering::Release);
    handle.close();
    let _ = watcher.join();
    drop(session);
    result?;
    ensure!(!failed.load(Ordering::Acquire), "同步失败，已保留本地缓存");
    Ok(())
}
