use super::*;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use cache::Cache;
use serde_json::json;
use std::{
    fs,
    io::{BufRead, BufReader},
    net::TcpListener,
    time::Duration,
};

#[test]
fn cache_identity_lock_and_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("mnt");
    fs::create_dir(&p).unwrap();
    let root = tmp.path().join("cache");
    let mut c = Cache::open(&root, &p, "/", "test").unwrap();
    assert!(Cache::open(&root, &p, "/", "test").is_err());
    c.prepare("/new", None).unwrap();
    let mut f = c.file("/new").unwrap();
    f.write_all(b"unsynced").unwrap();
    c.finish_write("/new", &f).unwrap();
    drop(c);
    assert!(Cache::open(&root, &p, "/", "other").is_err());
    let mut c = Cache::open(&root, &p, "/", "test").unwrap();
    assert!(c.files["/new"].dirty && !c.files["/new"].modified);
    let id = c.files["/new"].id.clone();
    c.discard("/new").unwrap();
    assert_eq!(
        fs::read(root.join(format!("recovery/{id}.data"))).unwrap(),
        b"unsynced"
    );
    assert!(Cache::open(&p.join("nested"), &p, "/", "test").is_err());
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    drop(c);
    assert!(Cache::open(&link, &p, "/", "test").is_err());
}
#[test]
fn unfinished_manifest_is_not_a_cache_record() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("mnt");
    fs::create_dir(&p).unwrap();
    let root = t.path().join("cache");
    let mut c = Cache::open(&root, &p, "/", "test").unwrap();
    c.prepare("/a", None).unwrap();
    drop(c);
    let mut partial = tempfile::NamedTempFile::new_in(root.join("manifests")).unwrap();
    partial.write_all(b"{").unwrap();
    let c = Cache::open(&root, &p, "/", "test").unwrap();
    assert!(c.files["/a"].dirty);
    drop(c);
    let mut malformed = tempfile::NamedTempFile::new_in(root.join("manifests")).unwrap();
    malformed.write_all(b"{").unwrap();
    malformed
        .persist(root.join("manifests/broken.json"))
        .unwrap();
    assert!(Cache::open(&root, &p, "/", "test").is_err());
}

#[test]
fn interrupted_recovery_keeps_original_dirty_file() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("mnt");
    fs::create_dir(&p).unwrap();
    let root = t.path().join("cache");
    let mut c = Cache::open(&root, &p, "/", "test").unwrap();
    c.prepare("/a", None).unwrap();
    c.file("/a").unwrap().write_all(b"pending").unwrap();
    let id = c.files["/a"].id.clone();
    let backup = root.join(format!("recovery/{id}.data"));
    fs::hard_link(root.join("data").join(&id), &backup).unwrap();
    drop(c);
    let mut c = Cache::open(&root, &p, "/", "test").unwrap();
    assert_eq!(c.files["/a"].size, 7);
    c.discard("/a").unwrap();
    assert_eq!(fs::read(backup).unwrap(), b"pending");
}

#[test]
fn strict_config() {
    use std::os::unix::fs::PermissionsExt;
    let f = tempfile::NamedTempFile::new().unwrap();
    let p = f.path();
    fs::write(p, "token = 'test'\nunknown = 1").unwrap();
    assert!(config(p).is_err());
    fs::write(p, "token = 'test'").unwrap();
    assert!(config(p).is_ok());
    fs::set_permissions(p, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(config(p).is_err());
}

fn mock() -> Remote {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut remote = Remote::new(Config {
        token: "dummy".into(),
        cookie: String::new(),
    })
    .unwrap();
    remote.endpoint = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut files = Vec::<Value>::new();
        let mut dirs = Vec::<Value>::new();
        for stream in listener.incoming() {
            let mut s = stream.unwrap();
            let mut reader = BufReader::new(&s);
            let mut len = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = v.trim().parse().unwrap()
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let rpc: Value = serde_json::from_slice(&body).unwrap();
            let a = &rpc["params"]["arguments"];
            let result = match rpc["params"]["name"].as_str().unwrap() {
                "weiyun.list" if a["dir_key"] == "sub" => {
                    json!({"pdir_key":"sub","finish_flag":true})
                }
                "weiyun.list" => {
                    json!({"pdir_key":"root","finish_flag":true,"file_list":files,"dir_list":dirs})
                }
                "weiyun.download" => {
                    json!({"items":[{"file_id":"id","https_download_url":format!("https://example.org/{}",rpc["id"])}]})
                }
                "weiyun.upload" if a["file_data"].is_null() => {
                    json!({"upload_key":"k","channel_list":[{"id":1,"offset":0,"len":a["file_size"]}]})
                }
                "weiyun.upload" => {
                    let n = &a["filename"];
                    let bytes = B64.decode(a["file_data"].as_str().unwrap()).unwrap();
                    assert_eq!(bytes.len() as u64, a["file_size"]);
                    files.retain(|f| f["filename"] != *n);
                    files.push(json!({"filename":n,"file_id":"id","file_size":bytes.len(),"file_mtime":1000}));
                    json!({"upload_state":2,"filename":n,"file_id":if n=="conflict" {"other"} else {"id"}})
                }
                "weiyun.rename_file" => {
                    files[0]["filename"] = a["new_filename"].clone();
                    json!({})
                }
                "weiyun.delete" => {
                    assert_ne!(a["delete_completely"], true);
                    if a["dir_list"].is_array() {
                        assert!(a["dir_list"][0]["dir_name"].as_str().is_some_and(|s| !s.is_empty()));
                        dirs.clear()
                    } else {
                        files.clear()
                    }
                    json!({})
                }
                "weiyun.create_dir" => {
                    dirs.push(json!({"dir_name":a["dir_name"],"dir_key":"sub"}));
                    dirs[0].clone()
                }
                _ => panic!("unexpected mock request"),
            };
            let reply = json!({"result":{"structuredContent":result}}).to_string();
            write!(
                s,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                reply.len(),
                reply
            )
            .unwrap();
        }
    });
    remote
}
#[test]
fn changed_version_refreshes_link() {
    let mut r = mock();
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"abc").unwrap();
    r.put("/a", &file, None).unwrap();
    let mut entry = r.get("/a").unwrap();
    let link = r.source(&entry).unwrap();
    assert_eq!(r.source(&entry).unwrap(), link);
    entry.mtime += 1;
    assert_ne!(r.source(&entry).unwrap(), link);
}

#[test]
fn unfinished_local_write_is_never_uploaded() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("mnt");
    fs::create_dir(&p).unwrap();
    let mut cache = Cache::open(&t.path().join("cache"), &p, "/", "test").unwrap();
    cache.prepare("/a", None).unwrap();
    let mut f = cache.file("/a").unwrap();
    f.write_all(b"original").unwrap();
    cache.finish_write("/a", &f).unwrap();
    cache.dirty("/a", &f).unwrap();
    // Simulate a short local write followed by ENOSPC, before finish_write.
    std::os::unix::fs::FileExt::write_all_at(&f, b"partial", 0).unwrap();
    let mut r = mock();
    assert!(cache.commit(&mut r, "/a", "/a", &f).is_err());
    assert!(r.lookup("/a").unwrap().is_none());
    assert!(cache.files["/a"].dirty);
}

#[test]
fn mismatched_upload_id_preserves_dirty_data() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("mnt");
    fs::create_dir(&p).unwrap();
    let root = t.path().join("cache");
    let mut cache = Cache::open(&root, &p, "/", "test").unwrap();
    let name = "/conflict";
    cache.prepare(name, None).unwrap();
    let mut f = cache.file(name).unwrap();
    f.write_all(b"abc").unwrap();
    cache.finish_write(name, &f).unwrap();
    assert!(cache.commit(&mut mock(), name, name, &f).is_err());
    drop(cache);
    let cache = Cache::open(&root, &p, "/", "test").unwrap();
    assert!(cache.files[name].dirty);
    assert!(!cache.files[name].modified);
    let mut data = Vec::new();
    cache.file(name).unwrap().read_to_end(&mut data).unwrap();
    assert_eq!(data, b"abc");
}

#[test]
fn no_clobber_and_upload() {
    let mut r = mock();
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"abc").unwrap();
    r.put("/a", &file, None).unwrap();
    assert!(r.put("/a", &file, None).is_err());
    assert_eq!(r.get("/a").unwrap().size, 3);
    assert!(r.mv("/a", "/else/b").is_err());
}

#[test]
#[ignore = "requires /dev/fuse and fusermount3"]
fn fuse_roundtrip() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("mnt");
    fs::create_dir(&p).unwrap();
    let c = Cache::open(&t.path().join("cache"), &p, "/", "test").unwrap();
    let m = p.clone();
    let server = std::thread::spawn(move || mount::serve(mock(), c, "/".into(), &m));
    struct Unmount(PathBuf);
    impl Drop for Unmount {
        fn drop(&mut self) {
            let _ = std::process::Command::new("fusermount3")
                .arg("-u")
                .arg(&self.0)
                .status();
        }
    }
    let guard = Unmount(p.clone());
    for _ in 0..100 {
        if p.metadata().unwrap().dev() != t.path().metadata().unwrap().dev() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25))
    }
    assert_ne!(
        p.metadata().unwrap().dev(),
        t.path().metadata().unwrap().dev()
    );
    let a = p.join("a");
    let b = p.join("b");
    let mut f = File::create(&a).unwrap();
    f.write_all(b"abc").unwrap();
    f.sync_all().unwrap();
    f.sync_all().unwrap();
    drop(f);
    assert_eq!(fs::read(&a).unwrap(), b"abc");
    let mut f = File::options().write(true).open(&a).unwrap();
    assert!(File::open(&a).is_err());
    f.write_all(b"Z").unwrap();
    f.set_len(2).unwrap();
    f.sync_all().unwrap();
    drop(f);
    assert_eq!(fs::read(&a).unwrap(), b"Zb");
    fs::write(&a, b"overwrite").unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"overwrite");
    assert_eq!(fs::read_dir(&p).unwrap().count(), 1);
    fs::rename(&a, &b).unwrap();
    assert!(!a.exists());
    assert!(b.exists());
    fs::remove_file(&b).unwrap();
    fs::create_dir(&a).unwrap();
    assert!(a.is_dir());
    fs::remove_dir(&a).unwrap();
    drop(guard);
    server.join().unwrap().unwrap();
}
use serde_json::Value;
use std::io::Write;
#[test]
fn reference_hashes() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/vectors.json")).unwrap();
    for case in cases {
        let mut f = tempfile::tempfile().unwrap();
        let size = case["size"].as_u64().unwrap();
        let data = if case["name"] == "abc" {
            b"abc".to_vec()
        } else {
            (0..size).map(|n| (n % 251) as u8).collect()
        };
        f.write_all(&data).unwrap();
        let got = transfer::hashes(&f, size).unwrap();
        for k in [
            "file_sha",
            "file_md5",
            "check_sha",
            "check_data",
            "block_sha_list",
        ] {
            assert_eq!(got[k], case[k], "{size} {k}");
        }
    }
    assert!(transfer::hashes(&tempfile::tempfile().unwrap(), 0).is_err());
}
#[test]
fn paths_and_responses() {
    assert_eq!(normalize("wy://a/../资料/./").unwrap(), "/资料");
    for s in ["/", "wy:../x", "wy:/a/../../b", "wy:/\0"] {
        assert!(normalize(s).is_err());
    }
    let data = "event: message\ndata: {\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"{\\\"n\\\":7}\"}]}}\n\n";
    assert_eq!(remote::decode(data).unwrap()["n"], 7);
    assert!(
        remote::decode(r#"{"result":{"isError":true,"content":[{"text":"do not echo"}]}}"#)
            .is_err()
    );
    for ip in [
        "127.0.0.1",
        "192.168.1.1",
        "169.254.1.1",
        "::1",
        "::ffff:10.0.0.1",
        "fc00::1",
    ] {
        assert!(!transfer::public(ip.parse().unwrap()));
    }
}

fn mock_upload(
    handler: impl Fn(usize, &Value) -> (&'static str, String) + Send + 'static,
) -> (Remote, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut remote = Remote::new(Config {
        token: "dummy".into(),
        cookie: String::new(),
    })
    .unwrap();
    remote.endpoint = format!("http://{}", listener.local_addr().unwrap());
    let upload_calls = Arc::new(AtomicUsize::new(0));
    let count = upload_calls.clone();
    std::thread::spawn(move || {
        let mut uploaded = None;
        for stream in listener.incoming() {
            let mut s = stream.unwrap();
            let mut reader = BufReader::new(&s);
            let mut len = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = v.trim().parse().unwrap()
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let rpc: Value = serde_json::from_slice(&body).unwrap();
            let a = &rpc["params"]["arguments"];
            let (status, reply) = match rpc["params"]["name"].as_str().unwrap() {
                "weiyun.list" => {
                    let files = uploaded
                        .iter()
                        .map(|n| json!({"filename":"a","file_id":"id","file_size":n,"file_mtime":1}))
                        .collect::<Vec<_>>();
                    (
                        "200 OK",
                        json!({"result":{"structuredContent":{"pdir_key":"root","finish_flag":true,"file_list":files}}})
                            .to_string(),
                    )
                }
                "weiyun.upload" => {
                    let seq = count.fetch_add(1, Ordering::SeqCst) + 1;
                    let res = handler(seq, a);
                    if res.0 == "200 OK"
                        && !a["file_data"].is_null()
                        && res.1.contains("\"upload_state\":2")
                    {
                        uploaded = a["file_size"].as_u64();
                    }
                    res
                }
                _ => panic!("unexpected mock request"),
            };
            write!(
                s,
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    (remote, upload_calls)
}

#[test]
fn upload_retries_transient_preflight_and_chunk() {
    let (mut r, calls) = mock_upload(|seq, a| match seq {
        1 => ("502 Bad Gateway", String::new()),
        2 => (
            "200 OK",
            json!({"result":{"isError":true,"content":[{"type":"text","text":"117406"}]}})
                .to_string(),
        ),
        3 => (
            "200 OK",
            json!({"result":{"structuredContent":{"upload_key":"k","channel_list":[{"id":1,"offset":0,"len":a["file_size"]}]}}})
                .to_string(),
        ),
        4 => ("429 Too Many Requests", String::new()),
        5 => ("503 Service Unavailable", String::new()),
        6 => (
            "200 OK",
            json!({"result":{"structuredContent":{"upload_key":"k","channel_list":[{"id":1,"offset":0,"len":a["file_size"]}]}}})
                .to_string(),
        ),
        7 => (
            "200 OK",
            json!({"result":{"structuredContent":{"upload_state":2,"filename":a["filename"],"file_id":"id"}}})
                .to_string(),
        ),
        _ => panic!("unexpected upload call {seq}"),
    });
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"retry-me").unwrap();
    r.put("/a", &file, None).unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 7);
    assert_eq!(r.get("/a").unwrap().size, 8);
}

#[test]
fn upload_fails_fast_on_non_transient_preflight() {
    let (mut r, calls) = mock_upload(|_, _| ("403 Forbidden", String::new()));
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"abc").unwrap();
    assert!(r.put("/a", &file, None).is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn upload_stops_after_max_transient_errors() {
    let (mut r, calls) = mock_upload(|_, _| ("503 Service Unavailable", String::new()));
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"abc").unwrap();
    assert!(r.put("/a", &file, None).is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 9);
}

#[test]
fn decode_payload_error_exposes_sanitized_detail() {
    let obj_err = json!({"result":{"structuredContent":{"error":{"code":22001,"msg":"空间不足"}}}}).to_string();
    let msg = remote::decode(&obj_err).unwrap_err().to_string();
    assert_eq!(msg, "微云操作失败 (22001: 空间不足)");

    let str_err = json!({"result":{"structuredContent":{"error":"quota exceeded"}}}).to_string();
    assert_eq!(
        remote::decode(&str_err).unwrap_err().to_string(),
        "微云操作失败 (quota exceeded)"
    );

    let secret_err = json!({
        "result": {
            "structuredContent": {
                "error": "bad https://secret.example/x mcp_token=abcdef123456789012345 ABCDEFGHIJKLMNOPQRSTUVWX"
            }
        }
    })
    .to_string();
    let redacted = remote::decode(&secret_err).unwrap_err().to_string();
    assert!(redacted.contains("[redacted]"), "{redacted}");
    for leak in ["secret.example", "mcp_token", "abcdef123456789012345", "ABCDEFGHIJKLMNOPQRSTUVWX"] {
        assert!(!redacted.contains(leak), "leaked {leak}: {redacted}");
    }

    let retry_err = json!({"result":{"structuredContent":{"error":{"code":117406,"msg":"busy"}}}}).to_string();
    assert_eq!(
        remote::decode(&retry_err).unwrap_err().to_string(),
        "微云请求失败 (117406)"
    );

    let no_echo = remote::decode(r#"{"result":{"isError":true,"content":[{"type":"text","text":"do not echo"}]}}"#)
        .unwrap_err()
        .to_string();
    assert_eq!(no_echo, "微云请求失败 (0)");
    assert!(!no_echo.contains("do not echo"));

    let with_code = remote::decode(r#"{"result":{"isError":true,"content":[{"type":"text","text":"retcode 22001"}]}}"#)
        .unwrap_err()
        .to_string();
    assert_eq!(with_code, "微云请求失败 (22001)");

    let rpc_err = json!({"error":{"code":-32603,"message":"delete dir failed https://x.test/a"}}).to_string();
    assert_eq!(
        remote::decode(&rpc_err).unwrap_err().to_string(),
        "微云请求失败 (-32603: delete dir failed [redacted])"
    );

    let long_rpc_err = json!({"error":{"code":-32603,"message":"tool execution failed (tool: weiyun.delete): type:business, code:12345, msg:dir not empty"}}).to_string();
    let long_msg = remote::decode(&long_rpc_err).unwrap_err().to_string();
    assert!(long_msg.contains("code:12345"), "{long_msg}");
    assert!(long_msg.contains("msg:dir not empty"), "{long_msg}");
}

#[test]
fn delete_dir_sends_dir_name() {
    let mut r = mock();
    r.mkdir("/sub").unwrap();
    let e = r.get("/sub").unwrap();
    assert!(e.dir);
    r.delete(&e, false).unwrap();
    assert!(r.lookup("/sub").unwrap().is_none());
}

#[test]
fn upload_reuses_next_channels_without_repreflight() {
    let (mut r, calls) = mock_upload(|seq, a| match seq {
        1 => {
            assert!(a["file_data"].is_null());
            (
                "200 OK",
                json!({"result":{"structuredContent":{"upload_key":"k1","ex":"e1","channel_list":[{"id":1,"offset":0,"len":4}]}}})
                    .to_string(),
            )
        }
        2 => {
            assert_eq!(B64.decode(a["file_data"].as_str().unwrap()).unwrap(), b"abcd");
            assert_eq!(a["upload_key"], "k1");
            (
                "200 OK",
                json!({"result":{"structuredContent":{"upload_state":1,"channel_list":[{"id":2,"offset":4,"len":4}]}}})
                    .to_string(),
            )
        }
        3 => {
            assert_eq!(B64.decode(a["file_data"].as_str().unwrap()).unwrap(), b"efgh");
            assert_eq!(a["upload_key"], "k1");
            assert_eq!(a["ex"], "e1");
            (
                "200 OK",
                json!({"result":{"structuredContent":{"upload_state":2,"filename":a["filename"],"file_id":"id"}}})
                    .to_string(),
            )
        }
        _ => panic!("unexpected upload call {seq}"),
    });
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"abcdefgh").unwrap();
    r.put("/a", &file, None).unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert_eq!(r.get("/a").unwrap().size, 8);
}

#[test]
fn upload_consumes_multi_channel_batch_concurrently() {
    let (mut r, calls) = mock_upload(|seq, a| match seq {
        1 => {
            assert!(a["file_data"].is_null());
            (
                "200 OK",
                json!({"result":{"structuredContent":{"upload_key":"k","channel_list":[
                    {"id":1,"offset":0,"len":4},
                    {"id":2,"offset":4,"len":4},
                    {"id":3,"offset":8,"len":4}
                ]}}})
                .to_string(),
            )
        }
        2..=4 => {
            let bytes = B64.decode(a["file_data"].as_str().unwrap()).unwrap();
            let expected: &[u8] = match a["channel_id"].as_u64().unwrap() {
                1 => b"0123",
                2 => b"4567",
                3 => b"89ab",
                id => panic!("unexpected channel_id {id}"),
            };
            assert_eq!(bytes.as_slice(), expected);
            let state = if seq == 4 { 2 } else { 1 };
            (
                "200 OK",
                json!({"result":{"structuredContent":{"upload_state":state,"filename":a["filename"],"file_id":"id"}}})
                    .to_string(),
            )
        }
        _ => panic!("unexpected upload call {seq}"),
    });
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"0123456789ab").unwrap();
    r.put("/a", &file, None).unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4);
    assert_eq!(r.get("/a").unwrap().size, 12);
}

#[test]
fn upload_retries_50000_and_fails_fast_on_permanent_codes() {
    let (mut r, calls) = mock_upload(|seq, a| match seq {
        1 => (
            "200 OK",
            json!({"result":{"structuredContent":{"error":{"code":50000,"msg":"service busy"}}}})
                .to_string(),
        ),
        2 => (
            "200 OK",
            json!({"result":{"structuredContent":{"upload_key":"k","channel_list":[{"id":1,"offset":0,"len":a["file_size"]}]}}})
                .to_string(),
        ),
        3 => (
            "200 OK",
            json!({"result":{"structuredContent":{"upload_state":2,"filename":a["filename"],"file_id":"id"}}})
                .to_string(),
        ),
        _ => panic!("unexpected upload call {seq}"),
    });
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"busy").unwrap();
    r.put("/a", &file, None).unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);

    for code in [-6014, 117401] {
        let (mut r_perm, calls_perm) = mock_upload(move |_, _| {
            (
                "200 OK",
                json!({"result":{"structuredContent":{"error":{"code":code,"msg":"permanent"}}}})
                    .to_string(),
            )
        });
        assert!(r_perm.put("/a", &file, None).is_err());
        assert_eq!(calls_perm.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}

#[test]
fn format_rate_and_eta_sanity() {
    assert_eq!(transfer::fmt_rate(512 * 1024, 1.0), "512.0 KiB/s");
    assert_eq!(transfer::fmt_rate(2 * 1024 * 1024, 1.0), "2.00 MiB/s");
    assert_eq!(transfer::fmt_rate(100, 0.0), "0.0 KiB/s");
    assert_eq!(transfer::fmt_eta(100, 0.0), "--");
    assert_eq!(transfer::fmt_eta(45, 1.0), "45s");
    assert_eq!(transfer::fmt_eta(125, 1.0), "2m5s");
    assert_eq!(transfer::fmt_eta(3725, 1.0), "1h2m5s");
}
