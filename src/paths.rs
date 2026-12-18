//! The data directory: everything addrbench downloads or writes, outside git.
//!
//! ```text
//! <data>/
//!   downloads/<corpus>/<snapshot>/      the corpus as published, plus download.toml (url, sha256)
//!   batches/<batch>/                    batch.jsonl, manifest.toml
//!   runs/<batch>/<system>/              run.toml, answers.jsonl, failures.jsonl (local only),
//!                                       misses.jsonl, speed.json, disclosure.toml (the
//!                                       operator's, from --disclosure)
//!   reports/<batch>[+<batch>...]/       report.txt, report.json, report.html, and misses/ (the
//!                                       full miss lists of open batches, which the page links to)
//!   machine.toml                        the operator's notes on this machine (optional)
//! ```

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Data {
    pub root: PathBuf,
}

impl Data {
    pub fn new(explicit: Option<&Path>) -> Data {
        let root = match explicit {
            Some(p) => p.to_path_buf(),
            None => {
                let base = std::env::var_os("XDG_DATA_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
                    .unwrap_or_else(|| PathBuf::from("."));
                base.join("addrbench")
            }
        };
        Data { root }
    }

    pub fn downloads(&self, corpus: &str, snapshot: &str) -> PathBuf {
        self.root.join("downloads").join(corpus).join(snapshot)
    }
    pub fn corpus_downloads(&self, corpus: &str) -> PathBuf {
        self.root.join("downloads").join(corpus)
    }
    pub fn batches(&self) -> PathBuf {
        self.root.join("batches")
    }
    pub fn batch(&self, id: &str) -> PathBuf {
        self.batches().join(id)
    }
    pub fn run(&self, batch: &str, system: &str) -> PathBuf {
        self.root.join("runs").join(batch).join(system)
    }
    pub fn runs_of(&self, batch: &str) -> PathBuf {
        self.root.join("runs").join(batch)
    }
    pub fn report(&self, batches: &[String]) -> PathBuf {
        self.root.join("reports").join(batches.join("+"))
    }
}

/// File names inside a run directory.
pub mod files {
    pub const RUN: &str = "run.toml";
    pub const ANSWERS: &str = "answers.jsonl";
    pub const MISSES: &str = "misses.jsonl";
    /// Every query of a run that got no answer, as sent. Local only: `export` never copies it.
    pub const FAILURES: &str = "failures.jsonl";
    pub const SPEED: &str = "speed.json";
    pub const BATCH: &str = "batch.jsonl";
    pub const MANIFEST: &str = "manifest.toml";
    pub const DOWNLOAD: &str = "download.toml";
    pub const DISCLOSURE: &str = "disclosure.toml";
    /// The operator's notes on the machine (storage, instance type), at `<data>/machine.toml`.
    pub const MACHINE: &str = "machine.toml";
    /// addrbench's own time, one line per command, at `<data>/perf.jsonl` (see `perf`). Local only.
    pub const PERF: &str = "perf.jsonl";
}
