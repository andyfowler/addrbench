//! Where addrbench's own time goes: one JSON line per command in `<data>/perf.jsonl`.
//!
//! Each line has the command's wall time and this process's CPU time (user and system, every
//! thread), its peak memory and the machine's load, then the same split by phase. A geocoder
//! is another process, so its work is never in the CPU figures. `run` adds a line
//! per batch that keeps the time its workers spent waiting on the system apart from the time
//! they spent on addrbench's own work (building requests, reading answers, logging failures).
//!
//! The log is local, like the rest of the data directory: `export` never copies it.
//! Writing it can't fail a command: a failure is reported on stderr and the command goes on.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

/// The kernel's clock tick for `/proc/<pid>/stat` times (`USER_HZ`), fixed at 100 on Linux.
const TICKS_PER_SEC: f64 = 100.0;

#[derive(Serialize, Clone, Debug)]
pub struct Phase {
    pub name: String,
    pub wall_s: f64,
    pub cpu_s: f64,
}

#[derive(Default)]
struct Log {
    phases: Vec<Phase>,
    /// Extra records by kind, e.g. `runs`: one value per batch.
    records: Vec<(String, Value)>,
}

thread_local! {
    /// The log of the command running on this thread: phases and records are made on the
    /// command's own thread (workers only add to a [`Tally`]), and tests run several at once.
    static LOG: RefCell<Option<Log>> = const { RefCell::new(None) };
}

/// This process's CPU seconds so far: (user, system), summed over every thread, live or ended.
/// Zero where `/proc` can't be read.
pub fn cpu() -> (f64, f64) {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // The command name (field 2) is in parentheses and may hold spaces: count from after it.
    let rest = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
    let f: Vec<&str> = rest.split_whitespace().collect();
    // After the name, field 3 (state) is f[0]: utime (14) is f[11], stime (15) is f[12].
    let ticks = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) as f64 / TICKS_PER_SEC;
    (ticks(11), ticks(12))
}

/// This process's CPU seconds so far, user and system together.
pub fn cpu_total() -> f64 {
    let (u, s) = cpu();
    u + s
}

/// Peak resident memory of this process in MB (`VmHWM`); zero where it can't be read.
pub fn peak_rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok())
        .map(|kb| (kb / 1024.0 * 10.0).round() / 10.0)
        .unwrap_or(0.0)
}

/// A phase being timed: recorded when it is dropped (or ended with [`Timer::end`]).
pub struct Timer {
    name: String,
    wall: Instant,
    cpu: f64,
}

impl Timer {
    pub fn end(self) {}
}

impl Drop for Timer {
    fn drop(&mut self) {
        let phase = Phase {
            name: std::mem::take(&mut self.name),
            wall_s: round3(self.wall.elapsed().as_secs_f64()),
            cpu_s: round3(cpu_total() - self.cpu),
        };
        LOG.with_borrow_mut(|log| {
            if let Some(log) = log {
                log.phases.push(phase);
            }
        });
    }
}

/// Time a phase of the current command, until the returned timer is dropped.
pub fn phase(name: impl Into<String>) -> Timer {
    Timer { name: name.into(), wall: Instant::now(), cpu: cpu_total() }
}

/// Add a record of kind `kind` (a key of the command's line, holding a list) to the log.
pub fn record(kind: &str, value: impl Serialize) {
    let Ok(v) = serde_json::to_value(value) else { return };
    LOG.with_borrow_mut(|log| {
        if let Some(log) = log {
            log.records.push((kind.to_string(), v));
        }
    });
}

/// Time a whole command: phases and records made while `f` runs go on its line in `log`.
/// With `log` `None` nothing is written (and phases and records are dropped).
pub fn command<T>(log: Option<&std::path::Path>, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    let Some(path) = log else { return f() };
    LOG.set(Some(Log::default()));
    let at = crate::util::now_utc();
    let load_1m = load_1m();
    let wall = Instant::now();
    let (u0, s0) = cpu();
    let result = f();
    let wall_s = wall.elapsed().as_secs_f64();
    let (u1, s1) = cpu();
    let log = LOG.take().unwrap_or_default();

    let mut line = serde_json::json!({
        "at": at,
        "tool": crate::TOOL_VERSION,
        "command": std::env::args().collect::<Vec<_>>().join(" "),
        "ok": result.is_ok(),
        "wall_s": round3(wall_s),
        "cpu_user_s": round3(u1 - u0),
        "cpu_sys_s": round3(s1 - s0),
        "peak_rss_mb": peak_rss_mb(),
        "load_1m": load_1m,
        "threads": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "phases": log.phases,
    });
    for (kind, v) in log.records {
        let list = line.as_object_mut().unwrap().entry(kind).or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(items) = list {
            items.push(v);
        }
    }
    if path.parent().is_some_and(|p| p.is_dir())
        && let Err(e) = append(path, &line)
    {
        eprintln!("note: could not write the performance log {}: {e:#}", path.display());
    }
    result
}

fn append(path: &std::path::Path, line: &Value) -> anyhow::Result<()> {
    use std::io::Write;
    let mut text = serde_json::to_string(line)?;
    text.push('\n');
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

fn load_1m() -> f64 {
    std::fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .split_whitespace()
        .next()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0)
}

pub fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Time summed across threads, in nanoseconds: what a run's workers spend, and on what.
#[derive(Default)]
pub struct Tally(AtomicU64);

impl Tally {
    pub fn add(&self, d: Duration) {
        self.0.fetch_add(d.as_nanos() as u64, Ordering::Relaxed);
    }
    pub fn add_ms(&self, ms: f64) {
        self.0.fetch_add((ms.max(0.0) * 1e6) as u64, Ordering::Relaxed);
    }
    pub fn secs(&self) -> f64 {
        self.0.load(Ordering::Relaxed) as f64 / 1e9
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_has_its_phases_and_records() {
        let dir = std::env::temp_dir().join(format!("addrbench-perf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("perf.jsonl");
        command(Some(&path), || {
            let t = phase("spin");
            let mut x = 0u64;
            for i in 0..2_000_000u64 {
                x = x.wrapping_add(i * i);
            }
            std::hint::black_box(x);
            t.end();
            record("runs", serde_json::json!({"batch": "b"}));
            Ok(())
        })
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let v: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(v["ok"], true);
        let spin = v["phases"].as_array().unwrap().iter().find(|p| p["name"] == "spin").unwrap();
        assert!(spin["wall_s"].as_f64().unwrap() >= 0.0);
        assert!(v["runs"].as_array().unwrap().iter().any(|r| r["batch"] == "b"));
        assert!(v["peak_rss_mb"].as_f64().unwrap() > 0.0);
        std::fs::remove_dir_all(&dir).ok();
    }
}
