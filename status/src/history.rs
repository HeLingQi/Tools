use serde::Serialize;
use serde_json::Value;
use std::time::{Duration, Instant};

const CAPACITY: usize = 60;
const WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Default, Serialize)]
struct Point {
    age_ms: u32,
    cpu: f32,
    mem: f32,
    rx: u64,
    tx: u64,
}

pub struct History {
    slots: [Option<(Instant, Point)>; CAPACITY],
    next: usize,
}

impl History {
    pub const fn new() -> Self {
        Self {
            slots: [None; CAPACITY],
            next: 0,
        }
    }
    pub fn record(&mut self, at: Instant, current: &Value, previous: &(Instant, Value)) {
        if let Some(point) = delta(
            current,
            &previous.1,
            at.saturating_duration_since(previous.0),
        ) {
            self.push(at, point);
        }
    }
    fn push(&mut self, at: Instant, point: Point) {
        self.slots[self.next] = Some((at, point));
        self.next = (self.next + 1) % CAPACITY;
    }
    fn recent(&self, now: Instant) -> impl Iterator<Item = Point> + '_ {
        self.slots[self.next..]
            .iter()
            .chain(&self.slots[..self.next])
            .flatten()
            .filter_map(move |&(at, p)| {
                let age = now.saturating_duration_since(at);
                (age < WINDOW).then_some(Point {
                    age_ms: age.as_millis() as u32,
                    ..p
                })
            })
    }
}
// Stream the ring without allocating 60 JSON objects per client.
impl Serialize for History {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.recent(Instant::now()))
    }
}

fn delta(now: &Value, old: &Value, elapsed: Duration) -> Option<Point> {
    if elapsed.is_zero() || elapsed >= WINDOW {
        return None;
    }
    let mut total = 0u64;
    let mut busy = 0u64;
    for i in 0..8 {
        let ticks = now["stat"][i]
            .as_u64()?
            .saturating_sub(old["stat"][i].as_u64()?);
        total = total.checked_add(ticks)?;
        if i != 3 && i != 4 {
            busy += ticks;
        }
    }
    if total == 0 {
        return None;
    }
    // Interface counters can reset independently or disappear between samples.
    let mut rx = 0u64;
    let mut tx = 0u64;
    for (name, dev) in now["netdev"].as_object()? {
        if name == "lo" {
            continue;
        }
        let Some(before) = old["netdev"].get(name) else {
            continue;
        };
        rx = rx.checked_add(dev["rx"].as_u64()?.saturating_sub(before["rx"].as_u64()?))?;
        tx = tx.checked_add(dev["tx"].as_u64()?.saturating_sub(before["tx"].as_u64()?))?;
    }
    let rate = |n: u64| (n as f64 / elapsed.as_secs_f64()).round() as u64;
    Some(Point {
        age_ms: 0,
        cpu: super::percent(busy, total) as f32,
        mem: now["meminfo"]["memUsedPercent"].as_f64()? as f32,
        rx: rate(rx),
        tx: rate(tx),
    })
}

#[test]
fn interface_changes_do_not_hide_traffic() {
    let old = serde_json::json!({"stat":[100,0,0,200,0,0,0,0],"netdev":{
        "eth0":{"rx":100,"tx":100},"gone":{"rx":5000,"tx":5000},"lo":{"rx":0,"tx":0}
    }});
    let now = serde_json::json!({"stat":[125,0,0,275,0,0,0,0],"meminfo":{"memUsedPercent":32.5},"netdev":{
        "eth0":{"rx":300,"tx":50},"new":{"rx":1000,"tx":1000},"lo":{"rx":2000,"tx":2000}
    }});
    let p = delta(&now, &old, Duration::from_secs(2)).unwrap();
    assert_eq!((p.rx, p.tx, p.cpu, p.mem), (100, 0, 25.0, 32.5));
    assert!(delta(&now, &old, Duration::ZERO).is_none());
    assert!(delta(&now, &old, WINDOW).is_none());
}

#[test]
fn bounded_and_ordered() {
    let mut h = History::new();
    let start = Instant::now();
    for i in 0..10000 {
        h.push(
            start + Duration::from_secs(i),
            Point {
                rx: i,
                ..Point::default()
            },
        );
    }
    let now = start + Duration::from_secs(9999);
    assert_eq!(
        h.recent(now).map(|p| p.rx).collect::<Vec<_>>(),
        (9940..10000).collect::<Vec<_>>()
    );
    assert_eq!(h.recent(now + WINDOW - Duration::from_millis(1)).count(), 1);
    assert_eq!(h.recent(now + WINDOW).count(), 0);
    assert_eq!(h.recent(now + WINDOW + Duration::from_millis(1)).count(), 0);
    assert!(size_of::<History>() <= 3072);
    println!("ring: {} bytes", size_of::<History>());
}
