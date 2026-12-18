//! The machine block every report carries: written by the tool, read from /proc.
//! Storage and instance type are the operator's, in an optional `<data>/machine.toml`.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Machine {
    pub cpu: String,
    pub cores: u32,
    pub threads: u32,
    pub memory_gb: u32,
    pub os: String,
    pub kernel: String,
    /// 1-minute load average when the command started: the machine is shared.
    pub load_1m: f64,
    /// Typed by the operator in `<data>/machine.toml`: storage, instance type, CPU pinning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl Machine {
    /// The machine this runs on; `data_root` is where the operator's `machine.toml` is read from.
    pub fn detect(data_root: &std::path::Path) -> Machine {
        let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
        let cpuinfo = read("/proc/cpuinfo");
        let field = |line: &str| line.split_once(':').map(|(_, v)| v.trim().to_string()).unwrap_or_default();
        let cpu = cpuinfo.lines().find(|l| l.starts_with("model name")).map(field).unwrap_or_default();
        let mut cores = std::collections::BTreeSet::new();
        let (mut phys, mut threads) = (String::new(), 0u32);
        for line in cpuinfo.lines() {
            if line.starts_with("processor") {
                threads += 1;
            } else if line.starts_with("physical id") {
                phys = field(line);
            } else if line.starts_with("core id") {
                cores.insert((phys.clone(), field(line)));
            }
        }
        let threads = threads.max(std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1));
        let mem_kb: u64 = read("/proc/meminfo")
            .lines()
            .find(|l| l.starts_with("MemTotal:"))
            .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
            .unwrap_or(0);
        let os = read("/etc/os-release")
            .lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
            .unwrap_or_else(|| std::env::consts::OS.to_string());
        let load_1m = read("/proc/loadavg").split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let notes = std::fs::read_to_string(data_root.join(crate::paths::files::MACHINE))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Machine {
            cpu,
            cores: if cores.is_empty() { threads } else { cores.len() as u32 },
            threads,
            memory_gb: (mem_kb as f64 / 1024.0 / 1024.0).round() as u32,
            os,
            kernel: read("/proc/sys/kernel/osrelease").trim().to_string(),
            load_1m,
            notes,
        }
    }
}
