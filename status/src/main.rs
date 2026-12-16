#![forbid(unsafe_code)]

mod history;

use axum::{
    Json, Router,
    extract::Query,
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::read_to_string,
    io,
    net::Ipv4Addr,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::time::{MissedTickBehavior, interval};

const PAGE: &str = include_str!("../index.html");
static MACHINE: LazyLock<(String, String, usize)> = LazyLock::new(|| {
    let os = read_to_string("/etc/os-release").unwrap_or_default();
    let cpu = read_to_string("/proc/cpuinfo").unwrap_or_default();
    let system = os
        .lines()
        .find_map(|s| s.strip_prefix("PRETTY_NAME="))
        .unwrap_or("Linux")
        .trim_matches('"');
    let model = cpu
        .lines()
        .filter_map(|s| s.split_once(':'))
        .find(|(k, _)| k.trim() == "model name")
        .map_or("—", |(_, v)| v.trim());
    (
        system.to_owned(),
        model.to_owned(),
        std::thread::available_parallelism().map_or(1, usize::from),
    )
});

fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if value < 1024. {
            return format!("{value:.2} {unit}");
        }
        value /= 1024.;
    }
    unreachable!()
}
fn percent(n: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.;
    }
    (n as f64 * 10000. / total as f64).round() / 100.
}
fn memory(data: &str) -> Option<Value> {
    let mut fields = HashMap::new();
    for line in data.lines() {
        let (key, rest) = line.split_once(':')?;
        if matches!(
            key,
            "MemTotal"
                | "MemAvailable"
                | "MemFree"
                | "Buffers"
                | "Cached"
                | "SwapTotal"
                | "SwapFree"
        ) {
            fields.insert(
                key,
                rest.split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()?
                    .checked_mul(1024)?,
            );
        }
    }
    let get = |name: &str| fields.get(name).copied();
    let total = get("MemTotal")?;
    if total == 0 {
        return None;
    }
    let avail = get("MemAvailable")?;
    let used = total.checked_sub(avail)?;
    let buffers = get("Buffers")?;
    let cached = get("Cached")?;
    let swap = get("SwapTotal")?;
    let free = get("SwapFree")?;
    let swused = swap.checked_sub(free)?;
    Some(
        json!({"memTotal":size(total),"memUsed":size(used),"memFree":size(get("MemFree")?),"memAvailable":size(avail),"memBuffers":size(buffers),"memCached":size(cached),"memUsedPercent":percent(used,total),"memBuffersPercent":percent(buffers,total),"memCachedPercent":percent(cached,total),"swapTotal":size(swap),"swapUsed":size(swused),"swapFree":size(free),"swapPercent":percent(swused,swap)}),
    )
}
fn snapshot() -> Option<Value> {
    let stat = read_to_string("/proc/stat").ok()?;
    let ticks: Vec<u64> = stat
        .lines()
        .next()?
        .strip_prefix("cpu ")?
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if ticks.len() < 8 {
        return None;
    }
    let up = read_to_string("/proc/uptime")
        .ok()?
        .split_once('.')?
        .0
        .parse::<u64>()
        .ok()?;
    let load = read_to_string("/proc/loadavg")
        .ok()?
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    let mem = memory(&read_to_string("/proc/meminfo").ok()?)?;
    let mut net = json!({});
    for line in read_to_string("/proc/net/dev").ok()?.lines().skip(2) {
        let (name, row) = line.rsplit_once(':')?;
        let mut values = row.split_whitespace();
        let rx = values.next()?.parse::<u64>().ok()?;
        let tx = values.nth(7)?.parse::<u64>().ok()?;
        net[name.trim()] = json!({"rx":rx,"tx":tx,"human_rx":size(rx),"human_tx":size(tx)});
    }
    let mut socks = json!({});
    for line in read_to_string("/proc/net/sockstat").ok()?.lines() {
        let (name, row) = line.split_once(':')?;
        let mut fields = row.split_whitespace();
        let mut pairs = json!({});
        while let Some(key) = fields.next() {
            pairs[key] = json!(fields.next()?);
        }
        socks[name] = pairs;
    }
    let d = rustix::fs::statvfs("/").ok()?;
    let gib = |blocks: u64| (blocks as f64 * d.f_frsize as f64 * 100. / 1073741824.).round() / 100.;
    let used = d.f_blocks.checked_sub(d.f_bfree)?;
    let disk = json!({"diskTotal":gib(d.f_blocks),"diskFree":gib(d.f_bavail),"diskUsed":gib(used),"diskPercent":percent(used,used+d.f_bavail)});
    let (system, cpu, cores) = &*MACHINE;
    Some(
        json!({"stat":ticks,"stime":chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z").to_string(),"uptime":format!("{} 天 {:02}:{:02}:{:02}",up/86400,up/3600%24,up/60%60,up%60),"loadavg":load,"sockstat":socks,"diskinfo":disk,"meminfo":mem,"netdev":net,"system":system,"cpu":cpu,"cores":cores}),
    )
}
#[derive(serde::Serialize)]
struct WithHistory<'a> {
    #[serde(flatten)]
    snapshot: &'a Value,
    history: &'a history::History,
}
struct Samples {
    latest: Option<(Instant, Value)>,
    history: history::History,
}
static SAMPLES: Mutex<Samples> = Mutex::new(Samples {
    latest: None,
    history: history::History::new(),
});

fn sample(start: Instant) {
    let current = snapshot();
    let at = Instant::now();
    let mut samples = SAMPLES.lock().unwrap();
    let previous = samples.latest.take();
    if let Some(mut data) = current {
        data["sample_ms"] = json!(at.duration_since(start).as_millis() as u64);
        if let Some(old) = previous {
            samples.history.record(at, &data, &old);
        }
        samples.latest = Some((at, data));
    }
}
async fn serve(Query(params): Query<HashMap<String, String>>) -> Response {
    let mut response = match params.get("method").map(String::as_str) {
        None | Some("") => Html(PAGE).into_response(),
        Some("sysinfo") => {
            let samples = SAMPLES.lock().unwrap();
            match &samples.latest {
                Some((_, data)) if params.get("history").is_some_and(|v| v == "1") => {
                    Json(WithHistory {
                        snapshot: data,
                        history: &samples.history,
                    })
                    .into_response()
                }
                Some((_, data)) => Json(data).into_response(),
                None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let port = std::env::args()
        .nth(1)
        .as_deref()
        .unwrap_or("18761")
        .parse::<u16>()
        .map_err(|_| io::Error::other("invalid port"))?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let start = Instant::now();
    let mut timer = interval(Duration::from_secs(1));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    timer.tick().await;
    sample(start);
    tokio::spawn(async move {
        loop {
            timer.tick().await;
            sample(start);
        }
    });
    axum::serve(listener, Router::new().route("/status", get(serve))).await
}
#[test]
fn invalid_meminfo() {
    assert!(memory("MemTotal: 1 kB\nMemAvailable: 2 kB").is_none());
    assert!(memory("MemTotal: invalid").is_none());
    assert_eq!(percent(0, 0), 0.0);
}
