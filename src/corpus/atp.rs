//! The `atp` corpus: All The Places, worldwide, CC0, with the publisher's point as reference.
//!
//! A run is one zip of one GeoJSON file per spider, laid out one feature per line:
//!
//! ```text
//! {"type":"FeatureCollection","dataset_attributes":{...},"features":[
//! {"type": "Feature", "id": "...", "properties": {...}, "geometry": {...}},
//! {"type": "Feature", ...}
//! ]}
//! ```
//!
//! Every feature line but the last ends in a comma, so it is almost JSON lines and not quite:
//! a reader that does not strip the comma parses nothing and can report success having read
//! zero rows. Here each line is parsed on its own and every stage
//! is counted.

use std::fs::File;
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::de::{self, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ReadStats, Snapshot, Source};
use crate::paths::{Data, files};
use crate::row::Row;
use crate::util;

/// The committed manifest: where runs are found, and the sha256 of runs already seen.
pub(crate) const MANIFEST: &str = include_str!("../../sources/atp/manifest.toml");
/// The archive's name inside `downloads/atp/<run>/`.
const ZIP: &str = "output.zip";

pub struct Atp;

impl Source for Atp {
    fn name(&self) -> &'static str {
        "atp"
    }
    fn title(&self) -> &'static str {
        "All The Places"
    }
    fn class(&self) -> &'static str {
        "open"
    }
    fn reference(&self) -> &'static str {
        "publisher"
    }
    fn source_cap(&self) -> bool {
        true
    }
    fn worldwide(&self) -> bool {
        true
    }
    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
        fetch(data, snapshot, from)
    }
    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
        read_zip(&snap.path, each)
    }
}

// ---------------------------------------------------------------------------------------------
// The manifest and run resolution

#[derive(Deserialize)]
struct Manifest {
    latest: String,
    history: String,
    run_url: String,
    #[serde(default)]
    snapshot: Vec<Pinned>,
}

#[derive(Deserialize)]
struct Pinned {
    id: String,
    bytes: u64,
    sha256: String,
}

fn manifest() -> Manifest {
    toml::from_str(MANIFEST).expect("sources/atp/manifest.toml is valid")
}

/// One run as published in `latest.json` and `history.json`.
#[derive(Deserialize, Clone, Debug)]
struct Run {
    run_id: String,
    #[serde(default)]
    output_url: Option<String>,
    #[serde(default)]
    size_bytes: Option<u64>,
}

/// `downloads/atp/<run>/download.toml`.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Record {
    url: String,
    sha256: String,
    bytes: u64,
    fetched: String,
    /// The local file copied in with `--from`, when it was not downloaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
}

/// `2026-08-15-13-32-20`.
fn is_run_id(s: &str) -> bool {
    s.len() == 19
        && s.bytes()
            .enumerate()
            .all(|(i, b)| if [4, 7, 10, 13, 16].contains(&i) { b == b'-' } else { b.is_ascii_digit() })
}

/// `2026-08-15`.
fn is_date(s: &str) -> bool {
    s.len() == 10 && is_run_id(&format!("{s}-00-00-00"))
}

fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(format!("addrbench/{}", crate::TOOL_VERSION))
        .connect_timeout(Duration::from_secs(30))
        .timeout(None)
        .build()?)
}

fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T> {
    let resp = client()?
        .get(url)
        .timeout(Duration::from_secs(60))
        .send()
        .and_then(|r| r.error_for_status())
        .with_context(|| format!("asking {url}"))?;
    resp.json().with_context(|| format!("reading {url}"))
}

/// Runs already downloaded here, oldest first.
fn local_runs(data: &Data) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(data.corpus_downloads("atp"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    out.retain(|id| is_run_id(id) && data.downloads("atp", id).join(files::DOWNLOAD).is_file());
    out.sort();
    out
}

/// Which run to use: a run id, a date (that day's run), or the latest.
fn resolve(data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Run> {
    let m = manifest();
    let run =
        |id: &str| Run { run_id: id.to_string(), output_url: Some(m.run_url.replace("{run}", id)), size_bytes: None };
    let snapshot = match (snapshot, from) {
        (Some(s), _) => s.trim().to_string(),
        (None, Some(path)) => {
            // `--from .../2026-08-15-13-32-20/output.zip`: the run id is the directory's name.
            let parent = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            match parent {
                Some(id) if is_run_id(&id) => id,
                _ => bail!(
                    "which run is {}? Say with --snapshot <run id>, e.g. --snapshot 2026-12-05-13-32-33",
                    path.display()
                ),
            }
        }
        (None, None) => match get_json::<Run>(&m.latest) {
            Ok(latest) if is_run_id(&latest.run_id) => return Ok(latest),
            Ok(latest) => bail!("{} names run {:?}, which is not a run id", m.latest, latest.run_id),
            Err(e) => {
                let Some(newest) = local_runs(data).pop() else { return Err(e) };
                eprintln!("could not ask {} for the latest run ({e:#}); using {newest}, the newest here", m.latest);
                return Ok(run(&newest));
            }
        },
    };
    if is_run_id(&snapshot) {
        return Ok(run(&snapshot));
    }
    if !is_date(&snapshot) {
        bail!("--snapshot {snapshot:?}: give a run id (2026-12-05-13-32-33) or a date (2026-12-05)");
    }
    if let Some(id) = local_runs(data).into_iter().rev().find(|id| id.starts_with(&snapshot)) {
        return Ok(run(&id));
    }
    let history: Vec<Run> = get_json(&m.history)?;
    util::ensure_some(history.len() as u64, &format!("runs listed in {}", m.history))?;
    if let Some(r) = history.iter().rev().find(|r| r.run_id.starts_with(&snapshot)) {
        return Ok(r.clone());
    }
    let before = history.iter().rev().find(|r| r.run_id.as_str() < snapshot.as_str()).map(|r| r.run_id.as_str());
    let after = history.iter().find(|r| r.run_id.as_str() > snapshot.as_str()).map(|r| r.run_id.as_str());
    bail!(
        "All The Places has no run on {snapshot}. The nearest: {} before, {} after.",
        before.unwrap_or("none"),
        after.unwrap_or("none")
    )
}

// ---------------------------------------------------------------------------------------------
// Fetch

fn fetch(data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
    let run = resolve(data, snapshot, from)?;
    let id = run.run_id.clone();
    let dir = data.downloads("atp", &id);
    let zip = dir.join(ZIP);
    let record_path = dir.join(files::DOWNLOAD);
    let pinned = manifest().snapshot.into_iter().find(|p| p.id == id);
    let snap = |rec: Record| Snapshot {
        corpus: "atp".into(),
        id: id.clone(),
        path: zip.clone(),
        url: rec.url,
        sha256: rec.sha256,
        bytes: rec.bytes,
        fetched: rec.fetched,
    };

    if record_path.is_file() && zip.is_file() {
        let rec: Record = toml::from_str(&std::fs::read_to_string(&record_path)?)
            .with_context(|| format!("reading {}", record_path.display()))?;
        let sha = util::sha256_file(&zip)?;
        if sha != rec.sha256 {
            bail!(
                "{} has changed since it was fetched (sha256 {} recorded, {} now). \
                 Delete {} and fetch it again.",
                zip.display(),
                &rec.sha256[..12],
                &sha[..12],
                dir.display()
            );
        }
        if let Some(from) = from
            && util::sha256_file(from)? != rec.sha256
        {
            bail!("{} is not the All The Places {id} already here: their sha256 differ", from.display());
        }
        return Ok(snap(rec));
    }

    std::fs::create_dir_all(&dir)?;
    let part = dir.join(format!("{ZIP}.part"));
    let url = run.output_url.clone().unwrap_or_else(|| manifest().run_url.replace("{run}", &id));
    let expected = pinned.as_ref().map(|p| p.bytes).or(run.size_bytes);
    let (sha, bytes) = match from {
        Some(path) => copy_in(path, &part, &id)?,
        None => download(&url, &part, &id, expected)?,
    };
    if let Some(n) = expected
        && n != bytes
    {
        eprintln!();
        bail!("All The Places {id}: {bytes} bytes arrived, {n} expected. {} is kept to resume.", part.display());
    }
    let verdict = match &pinned {
        Some(p) if p.sha256 == sha => "sha256 ok".to_string(),
        Some(p) => {
            let _ = std::fs::remove_file(&part);
            eprintln!();
            bail!("All The Places {id}: sha256 {sha} does not match the pinned {}. Deleted.", p.sha256);
        }
        None => format!("size ok, sha256 {} recorded", &sha[..12]),
    };
    std::fs::rename(&part, &zip)?;
    let rec = Record { url, sha256: sha, bytes, fetched: util::now_utc(), from: from.map(|p| p.display().to_string()) };
    util::write_atomic(&record_path, toml::to_string(&rec)?.as_bytes())?;
    eprintln!("done, {verdict}");
    Ok(snap(rec))
}

/// `2599015908` -> `2.6 GB`.
fn gb(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else if bytes >= 1_000_000 {
        format!("{} MB", bytes.div_ceil(1_000_000))
    } else {
        format!("{} KB", bytes.div_ceil(1_000))
    }
}

/// Progress on stderr: in place on a terminal, a line every tenth otherwise.
struct Progress {
    prefix: String,
    total: Option<u64>,
    tty: bool,
    last_tenth: u64,
    last_draw: Instant,
    started: Instant,
}

impl Progress {
    fn new(prefix: String, total: Option<u64>) -> Progress {
        let tty = std::io::stderr().is_terminal();
        if tty {
            eprint!("{prefix}");
        } else {
            eprintln!("{prefix}");
        }
        Progress { prefix, total, tty, last_tenth: 0, last_draw: Instant::now(), started: Instant::now() }
    }

    fn update(&mut self, done: u64) {
        let Some(total) = self.total.filter(|t| *t > 0) else { return };
        if self.tty {
            if self.last_draw.elapsed() >= Duration::from_millis(250) {
                self.last_draw = Instant::now();
                let rate = done as f64 / self.started.elapsed().as_secs_f64().max(0.001) / 1e6;
                eprint!("\r{}{}%, {rate:.0} MB/s\x1b[K", self.prefix, done * 100 / total);
            }
        } else {
            let tenth = done * 10 / total;
            if tenth > self.last_tenth && tenth < 10 {
                self.last_tenth = tenth;
                eprintln!("  {tenth}0% of {}", gb(total));
            }
        }
    }

    /// Leave the line ending in "... " so "done, ..." follows on it.
    fn finish(&self) {
        if self.tty {
            eprint!("\r{}\x1b[K", self.prefix);
        }
        let _ = std::io::stderr().flush();
    }
}

/// Stream `url` to `part`, resuming a partial download, hashing as it goes.
fn download(url: &str, part: &Path, id: &str, expected: Option<u64>) -> Result<(String, u64)> {
    let mut hasher = Sha256::new();
    let mut have = 0u64;
    if part.is_file() {
        // Hash what is already there, then ask for the rest.
        let mut f = File::open(part)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            have += n as u64;
        }
    }
    let size = expected.map(gb).unwrap_or_else(|| "the archive".into());
    let mut progress = Progress::new(format!("All The Places {id} is not here yet: downloading {size} ... "), expected);
    let mut req = client()?.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let mut resp = req.send().and_then(|r| r.error_for_status()).with_context(|| format!("downloading {url}"))?;
    let mut out = if have > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        std::fs::OpenOptions::new().append(true).open(part)?
    } else {
        hasher = Sha256::new();
        have = 0;
        File::create(part)?
    };
    if progress.total.is_none() {
        progress.total = resp.content_length().map(|n| n + have);
    }
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = resp
            .read(&mut buf)
            .with_context(|| format!("downloading {url} ({} so far, kept in {})", gb(have), part.display()))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        have += n as u64;
        progress.update(have);
    }
    out.sync_all()?;
    progress.finish();
    Ok((util::hex(&hasher.finalize()), have))
}

/// Copy a local archive in (`--from`), hashing as it goes.
fn copy_in(from: &Path, part: &Path, id: &str) -> Result<(String, u64)> {
    let mut input = File::open(from).with_context(|| format!("opening {}", from.display()))?;
    let total = input.metadata()?.len();
    let mut progress = Progress::new(
        format!("All The Places {id} is not here yet: copying {} from {} ... ", gb(total), from.display()),
        Some(total),
    );
    let mut out = File::create(part)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 4 << 20];
    let mut have = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        have += n as u64;
        progress.update(have);
    }
    out.sync_all()?;
    progress.finish();
    Ok((util::hex(&hasher.finalize()), have))
}

// ---------------------------------------------------------------------------------------------
// Read

/// A string property, trimmed, empty as `None`. Some spiders write numbers; those are kept as
/// text. Anything else (lists, objects, booleans) counts as absent.
fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Option<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a string, number or null")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            let t = v.trim();
            Ok((!t.is_empty()).then(|| t.to_string()))
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(None)
        }
    }
    d.deserialize_any(V)
}

#[derive(Deserialize, Default)]
struct Props {
    #[serde(rename = "@spider", default, deserialize_with = "lenient")]
    spider: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    name: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    brand: Option<String>,
    #[serde(rename = "ref", default, deserialize_with = "lenient")]
    reference: Option<String>,
    #[serde(rename = "addr:full", default, deserialize_with = "lenient")]
    full: Option<String>,
    #[serde(rename = "addr:street_address", default, deserialize_with = "lenient")]
    street_address: Option<String>,
    #[serde(rename = "addr:housenumber", default, deserialize_with = "lenient")]
    housenumber: Option<String>,
    #[serde(rename = "addr:street", default, deserialize_with = "lenient")]
    street: Option<String>,
    #[serde(rename = "addr:unit", default, deserialize_with = "lenient")]
    unit: Option<String>,
    #[serde(rename = "addr:city", default, deserialize_with = "lenient")]
    city: Option<String>,
    #[serde(rename = "addr:state", default, deserialize_with = "lenient")]
    state: Option<String>,
    #[serde(rename = "addr:postcode", default, deserialize_with = "lenient")]
    postcode: Option<String>,
    #[serde(rename = "addr:country", default, deserialize_with = "lenient")]
    country: Option<String>,
}

/// A Point's numbers. Nested arrays (lines, polygons) are skipped without being kept.
#[derive(Default)]
struct Coords(Vec<f64>);

/// One element of `coordinates`: a number, or a nested array (skipped).
struct Elem(Option<f64>);

impl<'de> Deserialize<'de> for Elem {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Elem;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a coordinate")
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Elem, E> {
                Ok(Elem(Some(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Elem, E> {
                Ok(Elem(Some(v as f64)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Elem, E> {
                Ok(Elem(Some(v as f64)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Elem, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Elem(None))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Elem, E> {
                Ok(Elem(None))
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for Coords {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Coords;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("coordinates")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Coords, A::Error> {
                let mut out = Vec::with_capacity(2);
                let mut nested = false;
                while let Some(Elem(e)) = seq.next_element::<Elem>()? {
                    match e {
                        Some(v) => out.push(v),
                        None => nested = true,
                    }
                }
                Ok(Coords(if nested { Vec::new() } else { out }))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Coords, E> {
                Ok(Coords::default())
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Deserialize)]
struct Geometry {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    coordinates: Coords,
}

#[derive(Deserialize)]
struct Feature {
    #[serde(default, deserialize_with = "lenient")]
    id: Option<String>,
    #[serde(default)]
    properties: Option<Props>,
    #[serde(default)]
    geometry: Option<Geometry>,
}

/// One feature to a row; `None` when it has no street address. `file` names the spider when
/// the feature does not, and `line` stands in for a missing id.
fn to_row(f: Feature, file: &str, line: u64) -> Option<Row> {
    let p = f.properties.unwrap_or_default();
    let full = p.full.filter(|f| crate::row::usable_full(f, p.postcode.as_deref()));
    // The number as its own field, kept beside the street that holds it, when it starts with a
    // digit (some spiders put a unit there: `#500`, `Kav. 28-30`).
    let number = p.housenumber.clone().filter(|n| n.starts_with(|c: char| c.is_ascii_digit()));
    let street = match (p.street_address, p.housenumber, p.street) {
        (Some(s), _, _) => s,
        (None, Some(n), Some(s)) => format!("{n} {s}"),
        // Only the source's own one-line string: kept, sent in the one-line forms only.
        _ if full.is_some() => String::new(),
        _ => return None,
    };
    let source = p.spider.unwrap_or_else(|| file.to_string());
    let source_id =
        f.id.or_else(|| p.reference.as_ref().map(|r| format!("{source}/{r}")))
            .unwrap_or_else(|| format!("{source}#{line}"));
    let point = f.geometry.filter(|g| g.kind == "Point").and_then(|g| match g.coordinates.0[..] {
        [lon, lat, ..]
            if lat.is_finite()
                && lon.is_finite()
                && (-90.0..=90.0).contains(&lat)
                && (-180.0..=180.0).contains(&lon)
                && (lat, lon) != (0.0, 0.0) =>
        {
            Some((lat, lon))
        }
        _ => None,
    });
    Some(Row {
        id: Row::make_id("atp", &source_id),
        corpus: "atp".into(),
        source,
        source_id,
        name: p.name.or(p.brand),
        street,
        number,
        unit: p.unit,
        full,
        city: p.city,
        region: p.state,
        postcode: p.postcode,
        country: p.country.map(|c| c.to_uppercase()),
        lat: point.map(|p| p.0),
        lon: point.map(|p| p.1),
    })
}

/// `{"type":"FeatureCollection", ...`: the wrapper's first line.
fn is_wrapper(line: &[u8]) -> bool {
    let rest = line.strip_prefix(b"{").unwrap_or(line).trim_ascii_start();
    let Some(rest) = rest.strip_prefix(b"\"type\"") else { return false };
    let Some(rest) = rest.trim_ascii_start().strip_prefix(b":") else { return false };
    rest.trim_ascii_start().starts_with(b"\"FeatureCollection\"")
}

#[derive(Default)]
struct Counts {
    features: u64,
    rows: u64,
    no_address: u64,
    unreadable: u64,
    files: u64,
    files_without_features: u64,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        self.features += o.features;
        self.rows += o.rows;
        self.no_address += o.no_address;
        self.unreadable += o.unreadable;
        self.files += o.files;
        self.files_without_features += o.files_without_features;
    }
}

/// Read one spider's file.
fn read_entry(input: impl Read, file: &str, each: &(dyn Fn(Row) + Sync), c: &mut Counts) -> Result<()> {
    let mut r = BufReader::with_capacity(1 << 20, input);
    let mut buf = Vec::with_capacity(1 << 16);
    let mut line_no = 0u64;
    let mut content_lines = 0u64;
    let mut features = 0u64;
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        line_no += 1;
        let mut line = buf.trim_ascii();
        if let Some(l) = line.strip_suffix(b",") {
            line = l.trim_ascii_end();
        }
        if line.first() != Some(&b'{') || is_wrapper(line) {
            continue;
        }
        content_lines += 1;
        match serde_json::from_slice::<Feature>(line) {
            Ok(f) => {
                features += 1;
                match to_row(f, file, line_no) {
                    Some(row) => {
                        c.rows += 1;
                        each(row);
                    }
                    None => c.no_address += 1,
                }
            }
            Err(_) => c.unreadable += 1,
        }
    }
    c.features += features;
    c.files += 1;
    if features == 0 && content_lines > 0 {
        c.files_without_features += 1;
    }
    Ok(())
}

/// Read every `.geojson` entry of a run's zip on several threads, each with its own handle on
/// the archive, largest entries first.
pub fn read_zip(path: &Path, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
    let open = || -> Result<zip::ZipArchive<File>> {
        let f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        zip::ZipArchive::new(f).with_context(|| format!("{} is not a zip archive", path.display()))
    };
    let mut archive = open()?;
    let mut entries: Vec<(usize, u64, String)> = Vec::new();
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i)?;
        let name = f.name()?.to_string();
        if !f.is_dir() && name.ends_with(".geojson") {
            entries.push((i, f.size(), name));
        }
    }
    drop(archive);
    util::ensure_some(entries.len() as u64, &format!(".geojson files in {}", path.display()))?;
    entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16).min(entries.len());
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let first_error: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let total = Mutex::new(Counts::default());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut c = Counts::default();
                let result = (|| -> Result<()> {
                    let mut archive = open()?;
                    while !stop.load(Ordering::Relaxed) {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        let Some((index, _, name)) = entries.get(k) else { break };
                        let entry =
                            archive.by_index(*index).with_context(|| format!("{name} in {}", path.display()))?;
                        let spider = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned());
                        read_entry(entry, spider.as_deref().unwrap_or(name), each, &mut c)
                            .with_context(|| format!("reading {name} in {}", path.display()))?;
                    }
                    Ok(())
                })();
                if let Err(e) = result {
                    stop.store(true, Ordering::Relaxed);
                    first_error.lock().unwrap().get_or_insert(e);
                }
                total.lock().unwrap().add(&c);
            });
        }
    });
    if let Some(e) = first_error.into_inner().unwrap() {
        return Err(e);
    }
    let c = total.into_inner().unwrap();
    if c.features == 0 {
        bail!(
            "{}: {} files read and not one feature parsed. The layout (one feature per line) may have changed.",
            path.display(),
            c.files
        );
    }
    if c.unreadable * 100 > c.features {
        bail!(
            "{}: {} of {} feature lines could not be parsed. The format may have changed.",
            path.display(),
            c.unreadable,
            c.features + c.unreadable
        );
    }
    let mut skipped = vec![("no street address".to_string(), c.no_address)];
    if c.unreadable > 0 {
        skipped.push(("unreadable line".into(), c.unreadable));
    }
    if c.files_without_features > 0 {
        skipped.push(("file with lines but no feature".into(), c.files_without_features));
    }
    Ok(ReadStats { read: c.features + c.unreadable, rows: c.rows, skipped, files: c.files })
}
