//! `addrbench export`: this machine's runs, laid out as the results repository keeps them, for
//! the operator to send by pull request. It writes files only; it never pushes, publishes or
//! creates a repository.
//!
//! ```text
//! <out>/
//!   batches/<batch>/                 manifest.toml, and
//!                                      open corpora: batch.jsonl.gz (the rows), and the
//!                                                    corpus's LICENSE/NOTICE where it has them
//!                                      fetch-only:   rows.jsonl.gz (row id and sha256 of the
//!                                                    source's own id: no address)
//!   <system>/<YYYYMMDD>-<machine>/   report.txt, report.json, report.html (this system alone),
//!                                    disclosure.toml, machine.toml (when the operator wrote them)
//!     <batch>/                       run.toml, speed.json (when present), and
//!                                      open corpora: answers.jsonl.gz
//!                                      fetch-only:   overlay.jsonl.gz
//! ```
//!
//! The overlay is a fetch-only batch's answers with every coordinate, label, address and raw
//! field taken out: per row and form, the outcome, the level, the latency and the distance in
//! whole metres to each other exported system's answer for the same row and form. For a home,
//! the point is the address, so no point leaves this machine.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde::Serialize;

use crate::answer::{Answer, Level, Outcome, RunMeta};
use crate::batch::{self, Manifest};
use crate::cli::{ExportArgs, ReportArgs};
use crate::paths::{Data, files};
use crate::row::{Form, Row};
use crate::util;

/// The machine's name when neither `--machine` nor `name` in `<data>/machine.toml` gives one.
const DEFAULT_MACHINE: &str = "local";

/// One run directory of one batch.
struct Run {
    name: String,
    dir: PathBuf,
    meta: Option<RunMeta>,
}

impl Run {
    fn private(&self) -> bool {
        self.meta.as_ref().is_some_and(|m| m.adapter == "private")
    }
}

/// Matched points of one run, by row id and form.
type Points = HashMap<(String, Form), (f64, f64)>;

/// One line of `overlay.jsonl.gz`.
#[derive(Serialize)]
struct OverlayLine<'a> {
    id: &'a str,
    form: Form,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<Level>,
    ms: f64,
    /// Other system -> metres between the two answers, rounded. A system is absent when either
    /// side has no matched answer for this row and form.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    dist_m: BTreeMap<&'a str, u64>,
}

/// One line of a fetch-only batch's `rows.jsonl.gz`.
#[derive(Serialize)]
struct RowHash<'a> {
    id: &'a str,
    source_sha256: String,
}

pub fn cmd(data: &Data, args: &ExportArgs) -> Result<()> {
    let machine = machine_name(data, args.machine.as_deref())?;
    let out = &args.out;

    // Every run directory of every batch, then the systems to export.
    let mut batches: Vec<(Manifest, Vec<Row>, Vec<Run>)> = Vec::new();
    for id in &args.batch {
        let (manifest, rows) = batch::load(data, id)?;
        let mut runs = Vec::new();
        for (name, dir) in crate::score::run_dirs(&data.runs_of(id), &[])? {
            let meta = crate::score::read_meta(&dir)?;
            runs.push(Run { name, dir, meta });
        }
        batches.push((manifest, rows, runs));
    }
    for s in &args.system {
        if !batches.iter().any(|(_, _, runs)| runs.iter().any(|r| &r.name == s)) {
            bail!("{s} has no run on {}: nothing to export", args.batch.join(", "));
        }
    }

    // A private adapter's results are not for publishing: refused unless asked for.
    // Commercial APIs whose terms forbid storing or redistributing their answers would be refused
    // here as well, by name, for systems with hosting = "remote". None is built in today, so there is no list to check yet.
    // A label is private when any of its runs, on any batch, went through an adapter file: a run
    // under the same label on another batch may be a built-in's.
    let wanted = |name: &String| args.system.is_empty() || args.system.contains(name);
    let mut systems: Vec<String> = Vec::new();
    let mut private: Vec<String> = Vec::new();
    for r in batches.iter().flat_map(|(_, _, runs)| runs) {
        if wanted(&r.name) && r.private() && !private.contains(&r.name) {
            private.push(r.name.clone());
        }
    }
    for r in batches.iter().flat_map(|(_, _, runs)| runs) {
        let public = args.include_private || !private.contains(&r.name);
        if wanted(&r.name) && public && !systems.contains(&r.name) {
            systems.push(r.name.clone());
        }
    }
    for p in &private {
        if args.include_private {
            println!(
                "WARNING: {p} runs through a private adapter file; its results are exported because \
                 --include-private was given. Check before sending them anywhere."
            );
        } else if args.system.contains(p) {
            bail!("{p} runs through a private adapter file: not exported. Pass --include-private to export it anyway.");
        } else {
            println!("{p}: private adapter file, left out (--include-private exports it)");
        }
    }
    if systems.is_empty() {
        bail!("no system to export on {}", args.batch.join(", "));
    }
    let shown = |name: &str| systems.iter().any(|s| s == name);

    let mut written = Written::default();

    // Batches.
    for (manifest, rows, runs) in &batches {
        if !runs.iter().any(|r| shown(&r.name)) {
            continue;
        }
        let dir = out.join("batches").join(&manifest.id);
        std::fs::create_dir_all(&dir)?;
        written.file(&dir.join(files::MANIFEST), toml::to_string(manifest)?.as_bytes())?;
        if manifest.is_open() {
            written.gzip_file(&data.batch(&manifest.id).join(files::BATCH), &dir.join("batch.jsonl.gz"))?;
            // What the corpus's licence asks to go with its rows (fsq: LICENSE and NOTICE).
            for (name, text) in crate::corpus::source_by_name(&manifest.corpus).map(|s| s.notices()).unwrap_or(&[]) {
                written.file(&dir.join(name), text.as_bytes())?;
            }
        } else {
            // Only the seed (in the manifest) and a hash of each row's source id, which joins to
            // the reader's own download.
            let hashes =
                rows.iter().map(|r| RowHash { id: &r.id, source_sha256: util::sha256_hex(r.source_id.as_bytes()) });
            written.gzip_jsonl(&dir.join("rows.jsonl.gz"), hashes)?;
        }
    }

    // Systems.
    for system in &systems {
        let on: Vec<&(Manifest, Vec<Row>, Vec<Run>)> =
            batches.iter().filter(|(_, _, runs)| runs.iter().any(|r| &r.name == system)).collect();
        let ids: Vec<String> = on.iter().map(|(m, _, _)| m.id.clone()).collect();
        let date = on
            .iter()
            .flat_map(|(_, _, runs)| runs.iter().filter(|r| &r.name == system))
            .filter_map(|r| r.meta.as_ref())
            .map(|m| m.finished.clone().unwrap_or_else(|| m.started.clone()))
            .filter(|d| d.len() >= 10)
            .max()
            .map(|d| d[..10].to_string())
            .unwrap_or_else(util::today)
            .replace('-', "");
        let dir = out.join(system).join(format!("{date}-{machine}"));
        std::fs::create_dir_all(&dir)?;

        // The report for this system alone, made exactly as `addrbench report` makes it.
        let report_args = ReportArgs { batch: ids.clone(), system: vec![system.clone()], out: None };
        let report = crate::score::build(data, &ids, &report_args.system, &report_args.canonical())?;
        written.file(&dir.join("report.txt"), crate::report::text::render(&report).as_bytes())?;
        written.file(&dir.join("report.json"), serde_json::to_string_pretty(&report)?.as_bytes())?;
        written.file(&dir.join("report.html"), crate::report::html::render(&report).as_bytes())?;

        // The operator's files.
        let run_dirs: Vec<&Run> =
            on.iter().flat_map(|(_, _, runs)| runs.iter().filter(|r| &r.name == system)).collect();
        let disclosures: Vec<Vec<u8>> =
            run_dirs.iter().filter_map(|r| std::fs::read(r.dir.join(files::DISCLOSURE)).ok()).collect();
        if let Some(first) = disclosures.first() {
            written.file(&dir.join(files::DISCLOSURE), first)?;
            if disclosures.iter().any(|d| d != first) {
                println!("note: {system} has differing disclosure files across batches; the first batch's is exported");
            }
        }
        let notes = report
            .machine
            .notes
            .clone()
            .or_else(|| std::fs::read_to_string(data.root.join(files::MACHINE)).ok().map(|s| s.trim().to_string()));
        if let Some(n) = notes.filter(|n| !n.is_empty()) {
            written.file(&dir.join(files::MACHINE), format!("{n}\n").as_bytes())?;
        }

        // Per batch: the run's own files, or the overlay for a fetch-only corpus.
        for (manifest, rows, runs) in &on {
            let Some(run) = runs.iter().find(|r| &r.name == system) else { continue };
            let bdir = dir.join(&manifest.id);
            std::fs::create_dir_all(&bdir)?;
            for f in [files::RUN, files::SPEED] {
                let src = run.dir.join(f);
                if src.is_file() {
                    written.file(&bdir.join(f), &std::fs::read(&src)?)?;
                }
            }
            if manifest.is_open() {
                let src = run.dir.join(files::ANSWERS);
                if src.is_file() {
                    written.gzip_file(&src, &bdir.join(format!("{}.gz", files::ANSWERS)))?;
                }
            } else if run.dir.join(files::ANSWERS).is_file() {
                let others: Vec<&Run> = runs.iter().filter(|r| &r.name != system && shown(&r.name)).collect();
                overlay(&mut written, &bdir.join("overlay.jsonl.gz"), rows, run, &others)?;
            }
        }
    }

    written.summary(out);
    Ok(())
}

/// The machine's name for run directory names: `--machine`, else `name = "..."` in
/// `<data>/machine.toml`, else [`DEFAULT_MACHINE`].
fn machine_name(data: &Data, given: Option<&str>) -> Result<String> {
    let from_file = || -> Option<String> {
        let text = std::fs::read_to_string(data.root.join(files::MACHINE)).ok()?;
        let table: toml::Table = toml::from_str(&text).ok()?;
        table.get("name")?.as_str().map(str::to_string)
    };
    let name = given.map(str::to_string).or_else(from_file).unwrap_or_else(|| DEFAULT_MACHINE.to_string());
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        bail!("machine name {name:?}: use letters, digits, '-', '_' or '.' (it names a directory)");
    }
    Ok(name)
}

/// Matched points of a run's answers, by row id and form (the last answer wins, as in scoring).
fn points(dir: &Path) -> Result<Points> {
    let mut out = HashMap::new();
    let path = dir.join(files::ANSWERS);
    if !path.is_file() {
        return Ok(out);
    }
    for a in util::read_jsonl::<Answer>(&path)? {
        let key = (a.id, a.form);
        match (a.outcome, a.lat, a.lon) {
            (Outcome::Match, Some(lat), Some(lon)) if lat.is_finite() && lon.is_finite() => {
                out.insert(key, (lat, lon));
            }
            _ => {
                out.remove(&key);
            }
        }
    }
    Ok(out)
}

/// Write the overlay of `run` on a fetch-only batch: no coordinate, label, address or raw field.
fn overlay(written: &mut Written, path: &Path, rows: &[Row], run: &Run, others: &[&Run]) -> Result<()> {
    let mut mine: HashMap<(String, Form), Answer> = HashMap::new();
    for a in util::read_jsonl::<Answer>(&run.dir.join(files::ANSWERS))? {
        mine.insert((a.id.clone(), a.form), a);
    }
    let others: Vec<(&str, Points)> =
        others.iter().map(|r| Ok((r.name.as_str(), points(&r.dir)?))).collect::<Result<_>>()?;
    let mut lines = Vec::new();
    for row in rows {
        for form in Form::ALL {
            let key = (row.id.clone(), form);
            let Some(a) = mine.get(&key) else { continue };
            let point = match (a.outcome, a.lat, a.lon) {
                (Outcome::Match, Some(lat), Some(lon)) if lat.is_finite() && lon.is_finite() => Some((lat, lon)),
                _ => None,
            };
            let mut dist_m = BTreeMap::new();
            if let Some(p) = point {
                for (name, theirs) in &others {
                    if let Some(q) = theirs.get(&key) {
                        dist_m.insert(*name, util::haversine_m(p, *q).round() as u64);
                    }
                }
            }
            lines.push(OverlayLine {
                id: &row.id,
                form,
                outcome: a.outcome,
                level: if a.outcome == Outcome::Match { Some(a.level.unwrap_or(Level::Unknown)) } else { None },
                ms: (a.ms * 100.0).round() / 100.0,
                dist_m,
            });
        }
    }
    written.gzip_jsonl(path, lines)
}

/// Files written, for the closing summary.
#[derive(Default)]
struct Written {
    files: Vec<(PathBuf, u64)>,
}

impl Written {
    fn file(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        util::write_atomic(path, bytes)?;
        self.files.push((path.to_path_buf(), bytes.len() as u64));
        Ok(())
    }

    fn gzip_file(&mut self, src: &Path, dst: &Path) -> Result<()> {
        let mut input = File::open(src).with_context(|| format!("opening {}", src.display()))?;
        self.gzip(dst, |w| {
            std::io::copy(&mut input, w)?;
            Ok(())
        })
    }

    fn gzip_jsonl<T: Serialize>(&mut self, dst: &Path, items: impl IntoIterator<Item = T>) -> Result<()> {
        self.gzip(dst, |w| {
            for item in items {
                serde_json::to_writer(&mut *w, &item)?;
                w.write_all(b"\n")?;
            }
            Ok(())
        })
    }

    /// Write a gzip file through a temporary name.
    fn gzip(&mut self, dst: &Path, fill: impl FnOnce(&mut GzEncoder<BufWriter<File>>) -> Result<()>) -> Result<()> {
        let tmp = dst.with_extension("gz.tmp");
        let file = File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        let mut enc = GzEncoder::new(BufWriter::new(file), Compression::default());
        fill(&mut enc)?;
        enc.finish()?.flush()?;
        std::fs::rename(&tmp, dst)?;
        self.files.push((dst.to_path_buf(), std::fs::metadata(dst)?.len()));
        Ok(())
    }

    /// Files and bytes per directory written, then the reminder that publishing is the operator's.
    fn summary(&self, out: &Path) {
        let mut groups: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        for (path, bytes) in &self.files {
            let rel = path.strip_prefix(out).unwrap_or(path);
            let parts: Vec<String> = rel.iter().take(2).map(|p| p.to_string_lossy().into_owned()).collect();
            let g = groups.entry(parts.join("/")).or_default();
            g.0 += 1;
            g.1 += bytes;
        }
        println!();
        println!("wrote {}", out.display());
        let w = groups.keys().map(String::len).max().unwrap_or(0) + 2;
        for (name, (n, bytes)) in &groups {
            println!("  {name:<w$}{n:>4} file{}  {:>10}", if *n == 1 { " " } else { "s" }, size(*bytes));
        }
        let total: u64 = self.files.iter().map(|(_, b)| b).sum();
        println!("  {:<w$}{:>4} files  {:>10}", "total", self.files.len(), size(total));
        println!();
        println!(
            "Publishing is done by pull request to the results repository (addrbench-results). \
             addrbench never pushes, publishes or creates a repository: that step is yours."
        );
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} kB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}
