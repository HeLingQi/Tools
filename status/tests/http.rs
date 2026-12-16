use serde_json::Value;
use std::{
    io::{Read, Write},
    net::TcpStream,
    process::{Child, Command},
    thread,
    time::Duration,
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn dashboard_and_api() {
    let addr = "127.0.0.1:18762";
    assert!(TcpStream::connect(addr).is_err(), "test port in use");
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_status"))
            .arg("18762")
            .spawn()
            .unwrap(),
    );
    let request = |method: &str, path: &str, code: u16| {
        let mut stream = (0..100)
            .find_map(|_| {
                thread::sleep(Duration::from_millis(10));
                TcpStream::connect(addr).ok()
            })
            .unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with(&format!("HTTP/1.1 {code} ")), "{path}");
        reply.split_once("\r\n\r\n").unwrap().1.to_owned()
    };
    assert_eq!(
        request("GET", "/status", 200),
        include_str!("../index.html")
    );
    assert!(request("HEAD", "/status", 200).is_empty());
    for path in [
        "/statu",
        "/statu?method=sysinfo",
        "/status/",
        "/u.php",
        "/status?method=phpinfo",
    ] {
        request("GET", path, 404);
    }
    request("POST", "/status", 405);
    let s: Value = serde_json::from_str(&request("GET", "/status?method=sysinfo", 200)).unwrap();
    assert!(s["stat"].as_array().unwrap().len() >= 8);
    assert!(s["diskinfo"]["diskTotal"].as_f64().unwrap() > 0.0);
    assert!(s["meminfo"]["memUsedPercent"].is_number());
    assert!(s["netdev"]["lo"]["rx"].is_u64());
    assert!(s["sockstat"]["sockets"]["used"].is_string());
    assert!(s.get("history").is_none());
    assert!(s["sample_ms"].is_u64());
    let history = || {
        let s: Value =
            serde_json::from_str(&request("GET", "/status?method=sysinfo&history=1", 200)).unwrap();
        s["history"].as_array().unwrap().clone()
    };
    let first = (0..50)
        .find_map(|_| {
            thread::sleep(Duration::from_millis(90));
            let samples = history();
            (samples.len() >= 2).then_some(samples)
        })
        .expect("no background samples");
    assert!(first.len() <= 60);
    let second = history();
    assert!(second.len() >= first.len());
    assert!(first[0]["age_ms"].as_u64().unwrap() > first[1]["age_ms"].as_u64().unwrap());
    for key in ["cpu", "mem", "rx", "tx"] {
        assert!(first[0][key].is_number());
        assert_eq!(first[0][key], second[0][key]);
    }
}
