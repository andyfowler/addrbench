//! The `uls` corpus: FCC amateur radio licensees' mailing addresses. Fetch-only.
//!
//! One zip, replaced weekly at one URL (old weeks are gone), holding pipe-delimited `.dat` files
//! with no header and no quoting. Two matter: `EN.dat` (entities: the address) and `HD.dat`
//! (licence headers: the status). Only active licences are kept. The archive's `counts` file
//! gives each entry's record count, checked as a tripwire against a truncated or changed file,
//! and its creation date, which is the snapshot id.
//!
//! Privacy: `EN.dat` also carries names, phone numbers and email addresses. None of it is read.
//! Rows go to the caller and nowhere else; errors name a line number, never a line.
//!
//! The helpers shared with `ppp` (streaming to `.part` with progress, `download.toml`, unit
//! splitting, the PO box test, ZIP clean-up) live here too.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ReadStats, Snapshot, Source};
use crate::paths::{Data, files};
use crate::row::Row;
use crate::util;

pub const URL: &str = "https://data.fcc.gov/download/pub/uls/complete/l_amat.zip";
const ARCHIVE: &str = "l_amat.zip";

/// `EN.dat`: 30 fields, 0-indexed here (the FCC documents them 1-indexed).
const EN_FIELDS: usize = 30;
const EN_USI: usize = 1;
const EN_ENTITY_TYPE: usize = 5;
const EN_STREET: usize = 15;
const EN_CITY: usize = 16;
const EN_STATE: usize = 17;
const EN_ZIP: usize = 18;
const EN_PO_BOX: usize = 19;
/// `HD.dat`: 59 fields; the two used.
const HD_MIN_FIELDS: usize = 7;
const HD_USI: usize = 1;
const HD_STATUS: usize = 5;

pub struct Uls;

impl Source for Uls {
    fn name(&self) -> &'static str {
        "uls"
    }
    fn title(&self) -> &'static str {
        "FCC amateur radio licensees (ULS)"
    }
    fn class(&self) -> &'static str {
        "fetch-only"
    }
    fn reference(&self) -> &'static str {
        "none"
    }

    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
        if let Some(src) = from {
            return register_copy(data, snapshot, src);
        }
        if let Some(id) = snapshot {
            if let Some(snap) = reuse(data, id)? {
                return Ok(snap);
            }
            let remote = head(URL).ok();
            if let Some(lm) = remote.as_ref().and_then(|h| h.last_modified.as_deref())
                && let Some((have, _)) =
                    local_records(data, "uls")?.into_iter().find(|(_, r)| r.last_modified.as_deref() == Some(lm))
            {
                bail!(
                    "ULS snapshot {id} is not here and the FCC no longer serves it (it keeps one week). The current \
                     week, {have}, is here: use --snapshot {have} or leave --snapshot off"
                );
            }
            eprintln!("ULS {id} is not here, and the FCC serves only the current week: downloading that ...");
            let snap = download_latest(data, remote.and_then(|h| h.last_modified))?;
            if snap.id != id {
                bail!(
                    "ULS snapshot {id} is not here and the FCC no longer serves it. The current week, {}, is now \
                     here: use --snapshot {} or leave --snapshot off",
                    snap.id,
                    snap.id
                );
            }
            return Ok(snap);
        }
        // The latest: whatever the FCC serves now. Reuse a local copy if it is that one.
        match head(URL) {
            Ok(remote) => {
                for (id, rec) in local_records(data, "uls")? {
                    if remote.last_modified.is_some()
                        && rec.last_modified == remote.last_modified
                        && remote.bytes.is_none_or(|b| b == rec.snapshot.bytes)
                    {
                        return reuse(data, &id)?.context("ULS download vanished while reading it");
                    }
                }
                eprintln!(
                    "ULS: the FCC's current week is not here yet: downloading {} ...",
                    remote.bytes.map(mb).unwrap_or_default()
                );
                download_latest(data, remote.last_modified)
            }
            Err(e) => {
                let Some((id, _)) = local_records(data, "uls")?.into_iter().next_back() else {
                    return Err(e.context("ULS is not here and the FCC cannot be reached"));
                };
                eprintln!("ULS: the FCC cannot be reached ({e:#}); using the newest snapshot here, {id}");
                reuse(data, &id)?.context("ULS download vanished while reading it")
            }
        }
    }

    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
        read_archive(&snap.path, each)
    }
}

/// Read an `l_amat.zip`: active licences with a street address become rows.
pub fn read_archive(path: &Path, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut zip =
        zip::ZipArchive::new(BufReader::new(file)).with_context(|| format!("{} is not a zip", path.display()))?;
    let counts = archive_counts(&mut zip);

    // Licence status by unique system identifier.
    let mut status: HashMap<u64, u8> = HashMap::new();
    let hd_read = {
        let entry = zip.by_name("HD.dat").with_context(|| format!("{} has no HD.dat", path.display()))?;
        for_each_line(entry, |n, line| {
            let f: Vec<&[u8]> = line.split(|&b| b == b'|').collect();
            if f.len() < HD_MIN_FIELDS || f[0] != b"HD" {
                bail!("HD.dat line {n}: not a licence header record (layout changed?)");
            }
            if let Some(usi) = parse_u64(f[HD_USI]) {
                status.insert(usi, f[HD_STATUS].trim_ascii().first().copied().unwrap_or(b' '));
            }
            Ok(())
        })?
    };
    check_count(&counts, "HD.dat", hd_read)?;
    util::ensure_some(status.len() as u64, "ULS licence headers")?;

    let mut skipped: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut rows = 0u64;
    let en_read = {
        let entry = zip.by_name("EN.dat").with_context(|| format!("{} has no EN.dat", path.display()))?;
        for_each_line(entry, |n, line| {
            let f: Vec<&[u8]> = line.split(|&b| b == b'|').collect();
            if f.len() != EN_FIELDS || f[0] != b"EN" {
                bail!("EN.dat line {n}: {} fields where {EN_FIELDS} were expected (layout changed?)", f.len());
            }
            match en_row(&f, &status) {
                Ok(row) => {
                    rows += 1;
                    each(row);
                }
                Err(reason) => *skipped.entry(reason).or_default() += 1,
            }
            Ok(())
        })?
    };
    check_count(&counts, "EN.dat", en_read)?;
    util::ensure_some(en_read, "ULS entity records")?;
    util::ensure_some(rows, "ULS rows with an address")?;
    Ok(ReadStats {
        read: en_read,
        rows,
        skipped: skipped.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        files: 1,
    })
}

/// One `EN.dat` record to a row, or the reason it is left out.
fn en_row(f: &[&[u8]], status: &HashMap<u64, u8>) -> std::result::Result<Row, &'static str> {
    if f[EN_ENTITY_TYPE].trim_ascii() != b"L" {
        return Err("not the licensee");
    }
    let usi = parse_u64(f[EN_USI]).ok_or("no system identifier")?;
    match status.get(&usi) {
        None => return Err("no licence header"),
        Some(b'A') => {}
        Some(_) => return Err("inactive licence"),
    }
    let Some(street) = text(f[EN_STREET]) else {
        return Err(if text(f[EN_PO_BOX]).is_some() { "po box" } else { "no street" });
    };
    if is_po_box(&street) {
        return Err("po box");
    }
    let city = text(f[EN_CITY]);
    let postcode = text(f[EN_ZIP]).map(|z| clean_zip(&z));
    if city.is_none() && postcode.is_none() {
        return Err("no city or postcode");
    }
    let (street, unit) = split_unit(&street);
    let source_id = usi.to_string();
    Ok(Row {
        id: Row::make_id("uls", &source_id),
        corpus: "uls".into(),
        source: "uls".into(),
        source_id,
        name: None,
        street,
        number: None,
        unit,
        city,
        region: text(f[EN_STATE]).map(|s| s.to_ascii_uppercase()),
        postcode,
        country: Some("US".into()),
        full: None,
        lat: None,
        lon: None,
    })
}

fn parse_u64(b: &[u8]) -> Option<u64> {
    std::str::from_utf8(b.trim_ascii()).ok()?.parse().ok()
}

/// The archive's `counts` entry: records per `.dat` file.
fn archive_counts<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let Ok(mut entry) = zip.by_name("counts") else { return out };
    let mut s = String::new();
    if entry.read_to_string(&mut s).is_err() {
        return out;
    }
    for line in s.lines() {
        let mut it = line.split_whitespace();
        if let (Some(n), Some(p)) = (it.next(), it.next())
            && let Ok(n) = n.parse::<u64>()
        {
            out.insert(p.rsplit('/').next().unwrap_or(p).to_string(), n);
        }
    }
    out
}

fn check_count(counts: &HashMap<String, u64>, entry: &str, read: u64) -> Result<()> {
    if let Some(&want) = counts.get(entry)
        && want != read
    {
        bail!("{entry}: read {read} records where the archive's counts file says {want} (truncated or changed?)");
    }
    Ok(())
}

/// The archive's own date, from the `File Creation Date: Sun Aug 23 09:07:45 EDT 2026` line of
/// its `counts` entry, as `YYYY-MM-DD`. Fails when the zip is not a ULS licence archive.
fn archive_date(path: &Path) -> Result<Option<String>> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut zip =
        zip::ZipArchive::new(BufReader::new(file)).with_context(|| format!("{} is not a zip", path.display()))?;
    for entry in ["EN.dat", "HD.dat"] {
        if zip.by_name(entry).is_err() {
            bail!("{} has no {entry}: not an FCC ULS licence archive", path.display());
        }
    }
    let Ok(mut entry) = zip.by_name("counts") else { return Ok(None) };
    let mut s = String::new();
    entry.read_to_string(&mut s)?;
    Ok(s.lines().find_map(|l| l.trim().strip_prefix("File Creation Date:")).and_then(parse_creation_date))
}

fn parse_creation_date(s: &str) -> Option<String> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let t: Vec<&str> = s.split_whitespace().collect();
    let month = MONTHS.iter().position(|m| t.get(1).is_some_and(|x| x.eq_ignore_ascii_case(m)))? + 1;
    let day: u32 = t.get(2)?.parse().ok()?;
    let year: u32 = t.last()?.parse().ok()?;
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

/// Download the current archive, name it by its own date and file it.
fn download_latest(data: &Data, last_modified: Option<String>) -> Result<Snapshot> {
    let root = data.corpus_downloads("uls");
    std::fs::create_dir_all(&root)?;
    let staged = root.join(format!("incoming-{}.zip", std::process::id()));
    let got = download(&client()?, URL, &staged, ARCHIVE)?;
    let id = match archive_date(&staged) {
        Ok(Some(d)) => d,
        Ok(None) => util::today(),
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Err(e);
        }
    };
    let dir = data.downloads("uls", &id);
    if let Some(rec) = load_record(&dir)? {
        let _ = std::fs::remove_file(&staged);
        if rec.snapshot.sha256 != got.sha256 {
            bail!(
                "ULS {id} is already here with another sha256: the FCC re-published it. Remove {} to replace it",
                dir.display()
            );
        }
        return reuse(data, &id)?.context("ULS download vanished while reading it");
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::rename(&staged, dir.join(ARCHIVE))?;
    let rec = DownloadRecord::one_file("uls", &id, ARCHIVE, URL, got, last_modified, None);
    save_record(&dir, &rec)?;
    eprintln!("ULS {id}: {} downloaded, sha256 recorded", mb(rec.snapshot.bytes));
    Ok(rec.into_snapshot(&dir))
}

/// `--from <l_amat.zip>`: copy a local archive in and record it.
fn register_copy(data: &Data, snapshot: Option<&str>, src: &Path) -> Result<Snapshot> {
    if !src.is_file() {
        bail!("--from {}: not a file (uls takes the l_amat.zip archive)", src.display());
    }
    let date = archive_date(src)?;
    let id = match (snapshot, date) {
        (Some(s), Some(d)) if s != d => bail!("--from {}: the archive is dated {d}, not {s}", src.display()),
        (Some(s), _) => s.to_string(),
        (None, Some(d)) => d,
        (None, None) => bail!("--from {}: the archive carries no date; give --snapshot YYYY-MM-DD", src.display()),
    };
    let dir = data.downloads("uls", &id);
    if load_record(&dir)?.is_some() {
        eprintln!("ULS {id} is already here; --from left unused");
        return reuse(data, &id)?.context("ULS download vanished while reading it");
    }
    std::fs::create_dir_all(&dir)?;
    let got = copy_in(src, &dir.join(ARCHIVE))?;
    let rec = DownloadRecord::one_file("uls", &id, ARCHIVE, URL, got, None, Some(src));
    save_record(&dir, &rec)?;
    eprintln!("ULS {id}: copied in from {}, sha256 recorded", src.display());
    Ok(rec.into_snapshot(&dir))
}

/// A recorded snapshot, verified; `None` when it is not here.
fn reuse(data: &Data, id: &str) -> Result<Option<Snapshot>> {
    let dir = data.downloads("uls", id);
    let Some(rec) = load_record(&dir)? else { return Ok(None) };
    verify_files(&dir, &rec)?;
    eprintln!("ULS {id} is here, sha256 ok");
    Ok(Some(rec.into_snapshot(&dir)))
}

// ---------------------------------------------------------------------------------------------
// Shared with `ppp`: downloads, `download.toml`, and address clean-up.

/// `downloads/<corpus>/<snapshot>/download.toml`: the [`Snapshot`] plus each file's sha256.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(super) struct DownloadRecord {
    #[serde(flatten)]
    pub snapshot: Snapshot,
    /// The server's `Last-Modified` when downloaded (ULS: how a later fetch knows it has this week).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// Set when registered with `--from` (for a directory, missing files may still have been downloaded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied_from: Option<String>,
    pub files: Vec<FileRecord>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(super) struct FileRecord {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
}

impl DownloadRecord {
    fn one_file(
        corpus: &str,
        id: &str,
        name: &str,
        url: &str,
        got: Got,
        last_modified: Option<String>,
        from: Option<&Path>,
    ) -> DownloadRecord {
        DownloadRecord {
            snapshot: Snapshot {
                corpus: corpus.into(),
                id: id.into(),
                path: PathBuf::from(name),
                url: url.into(),
                sha256: got.sha256.clone(),
                bytes: got.bytes,
                fetched: util::now_utc(),
            },
            last_modified,
            copied_from: from.map(|p| p.display().to_string()),
            files: vec![FileRecord { name: name.into(), url: url.into(), sha256: got.sha256, bytes: got.bytes }],
        }
    }

    /// The snapshot with its path made absolute (the record stores it relative to its directory).
    pub fn into_snapshot(self, dir: &Path) -> Snapshot {
        let mut s = self.snapshot;
        s.path = if s.path.as_os_str().is_empty() || s.path == Path::new(".") {
            dir.to_path_buf()
        } else {
            dir.join(&s.path)
        };
        s
    }
}

pub(super) fn load_record(dir: &Path) -> Result<Option<DownloadRecord>> {
    let path = dir.join(files::DOWNLOAD);
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)?;
    Ok(Some(toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?))
}

pub(super) fn save_record(dir: &Path, rec: &DownloadRecord) -> Result<()> {
    util::write_atomic(&dir.join(files::DOWNLOAD), toml::to_string(rec)?.as_bytes())
}

/// Every recorded snapshot of a corpus, by id.
fn local_records(data: &Data, corpus: &str) -> Result<BTreeMap<String, DownloadRecord>> {
    let mut out = BTreeMap::new();
    let Ok(dir) = std::fs::read_dir(data.corpus_downloads(corpus)) else { return Ok(out) };
    for entry in dir.flatten() {
        if entry.path().is_dir()
            && let Some(rec) = load_record(&entry.path())?
        {
            out.insert(entry.file_name().to_string_lossy().into_owned(), rec);
        }
    }
    Ok(out)
}

/// Re-hash every recorded file (in parallel) and compare with the record.
pub(super) fn verify_files(dir: &Path, rec: &DownloadRecord) -> Result<()> {
    let results = parallel_map(&rec.files, |f| -> Result<()> {
        let path = dir.join(&f.name);
        let bytes = std::fs::metadata(&path).with_context(|| format!("{} is missing", path.display()))?.len();
        if bytes != f.bytes {
            bail!(
                "{}: {bytes} bytes, the record says {}. Remove {} and fetch again",
                path.display(),
                f.bytes,
                dir.display()
            );
        }
        if util::sha256_file(&path)? != f.sha256 {
            bail!("{}: sha256 does not match the record. Remove {} and fetch again", path.display(), dir.display());
        }
        Ok(())
    });
    results.into_iter().collect()
}

/// sha256 of several files' sha256s (lower-case hex, concatenated) in name order.
pub(super) fn combined_sha256(files: &[FileRecord]) -> String {
    let mut sorted: Vec<&FileRecord> = files.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut h = Sha256::new();
    for f in sorted {
        h.update(f.sha256.as_bytes());
    }
    util::hex(&h.finalize())
}

/// Run `f` over `items` on up to six threads, keeping order.
pub(super) fn parallel_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 6);
    let next = AtomicUsize::new(0);
    let out: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..threads.min(items.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    let r = f(&items[i]);
                    *out[i].lock().unwrap() = Some(r);
                }
            });
        }
    });
    out.into_iter().map(|m| m.into_inner().unwrap().expect("every item ran")).collect()
}

pub(super) struct Got {
    pub sha256: String,
    pub bytes: u64,
}

struct Head {
    last_modified: Option<String>,
    bytes: Option<u64>,
}

pub(super) fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(concat!("addrbench/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .timeout(None)
        .build()?)
}

fn head(url: &str) -> Result<Head> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("addrbench/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?;
    let resp = client.head(url).send().with_context(|| format!("HEAD {url}"))?;
    if !resp.status().is_success() {
        bail!("HEAD {url}: HTTP {}", resp.status());
    }
    let h = resp.headers();
    Ok(Head {
        last_modified: h.get(reqwest::header::LAST_MODIFIED).and_then(|v| v.to_str().ok()).map(str::to_string),
        bytes: h.get(reqwest::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()),
    })
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// Stream `url` to `<dest>.part` with a progress line on stderr, hash it, and rename it into place.
pub(super) fn download(client: &reqwest::blocking::Client, url: &str, dest: &Path, label: &str) -> Result<Got> {
    let mut resp = client.get(url).send().with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        bail!("GET {url}: HTTP {}", resp.status());
    }
    let total = resp.content_length();
    let part = part_path(dest);
    let got = stream_to(&mut resp, &part, label, total).with_context(|| format!("downloading {url}"))?;
    if let Some(t) = total
        && t != got.bytes
    {
        bail!("{url}: got {} of {t} bytes; the partial file is {}", got.bytes, part.display());
    }
    std::fs::rename(&part, dest)?;
    Ok(got)
}

/// Copy a local file in through `<dest>.part`, hashing it on the way.
pub(super) fn copy_in(src: &Path, dest: &Path) -> Result<Got> {
    let mut f = File::open(src).with_context(|| format!("opening {}", src.display()))?;
    let total = f.metadata()?.len();
    let part = part_path(dest);
    let label = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let got = stream_to(&mut f, &part, &label, Some(total))?;
    std::fs::rename(&part, dest)?;
    Ok(got)
}

fn stream_to(r: &mut dyn Read, part: &Path, label: &str, total: Option<u64>) -> Result<Got> {
    let mut w = BufWriter::new(File::create(part).with_context(|| format!("creating {}", part.display()))?);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut bytes = 0u64;
    let start = Instant::now();
    let mut shown = start;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])?;
        h.update(&buf[..n]);
        bytes += n as u64;
        if shown.elapsed() >= Duration::from_millis(500) {
            shown = Instant::now();
            progress(label, bytes, total, start);
        }
    }
    w.flush()?;
    progress(label, bytes, total, start);
    eprintln!();
    Ok(Got { sha256: util::hex(&h.finalize()), bytes })
}

fn progress(label: &str, bytes: u64, total: Option<u64>, start: Instant) {
    let rate = bytes as f64 / start.elapsed().as_secs_f64().max(0.001) / 1e6;
    match total {
        Some(t) => eprint!("\r  {label}  {} of {}  {rate:.1} MB/s   ", mb(bytes), mb(t)),
        None => eprint!("\r  {label}  {}  {rate:.1} MB/s   ", mb(bytes)),
    }
}

pub(super) fn mb(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1e9)
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

/// Call `f(line_number, line)` for each non-empty line, `\r\n` or `\n` stripped. Returns the
/// number of non-empty lines.
fn for_each_line(r: impl Read, mut f: impl FnMut(u64, &[u8]) -> Result<()>) -> Result<u64> {
    let mut r = BufReader::with_capacity(1 << 20, r);
    let mut buf = Vec::new();
    let (mut line, mut records) = (0u64, 0u64);
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf).with_context(|| format!("reading after line {line}"))? == 0 {
            break;
        }
        line += 1;
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        if !buf.is_empty() {
            records += 1;
            f(line, &buf)?;
        }
    }
    Ok(records)
}

/// A field as text: UTF-8 if it is, else Latin-1; whitespace collapsed; `None` when empty.
pub(super) fn text(b: &[u8]) -> Option<String> {
    let s = match std::str::from_utf8(b) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => std::borrow::Cow::Owned(b.iter().map(|&c| c as char).collect::<String>()),
    };
    let out = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!out.is_empty()).then_some(out)
}

/// `123456789` -> `12345-6789`; anything else as written.
pub(super) fn clean_zip(z: &str) -> String {
    let z = z.trim();
    if z.len() == 9 && z.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}", &z[..5], &z[5..])
    } else {
        z.to_string()
    }
}

/// A street line that is a mailbox, with no house to geocode: a post office box (`PO BOX 12`,
/// `P.O. Box 12`, `Post Office Box 12`, `PO Box Q`, `POB 12`, `BOX 12`), a highway-contract or
/// rural-route box (`HC 1 BOX 12`, `RR 2 Box 34`, `Rt 3 Box 56`) or military mail (`PSC 1 Box 2`,
/// `CMR 3 BOX 4`, `Unit 5 Box 6`).
pub(super) fn is_po_box(street: &str) -> bool {
    static BOX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^\s*(?:(?:p\.?\s*o\.?|post\s+office)\s*box\b|p\.?\s*o\.?\s*b\.?\s*#?\s*\d|box\s*#?\s*\d|(?:hcr?|rr|r\.\s*r\.|rfd|rd|rte?|route)\s*-?\s*\d+\s*,?\s*box\b|(?:psc|cmr)\s*\d|unit\s*\d+\s*,?\s*box\b)",
        )
        .unwrap()
    });
    BOX.is_match(street)
}

const UNIT_WORDS: [&str; 20] = [
    "#",
    "APT",
    "APARTMENT",
    "BLDG",
    "BUILDING",
    "DEPT",
    "FL",
    "FLOOR",
    "LOT",
    "OFC",
    "OFFICE",
    "PMB",
    "RM",
    "ROOM",
    "SPC",
    "SPACE",
    "STE",
    "SUITE",
    "TRLR",
    "UNIT",
];

/// Split a trailing unit off a street line where it is clearly one: `100 MAIN ST STE 170`,
/// `5 OAK AVE, APT 4B`, `7 ELM ST # 12`, `7 ELM ST #12`, `9 BAY RD BLDG 2 STE 5`. The street
/// keeps at least two words; a unit's value has a digit or is a single letter.
pub fn split_unit(street: &str) -> (String, Option<String>) {
    let toks: Vec<&str> = street.split_whitespace().collect();
    let bare = |t: &str| t.trim_end_matches([',', '.']).to_ascii_uppercase();
    let value = |t: &str| {
        let v = bare(t);
        let v = v.strip_prefix('#').unwrap_or(&v);
        !v.is_empty()
            && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && (v.chars().any(|c| c.is_ascii_digit()) || (v.len() == 1 && v.chars().all(|c| c.is_ascii_alphabetic())))
    };
    let mut i = toks.len();
    loop {
        if i >= 1 && toks[i - 1].starts_with('#') && toks[i - 1].len() > 1 && value(toks[i - 1]) {
            i -= 1;
        } else if i >= 2 && UNIT_WORDS.contains(&bare(toks[i - 2]).as_str()) && value(toks[i - 1]) {
            i -= 2;
        } else {
            break;
        }
    }
    if i < 2 || i == toks.len() {
        return (toks.join(" "), None);
    }
    let street = toks[..i].join(" ").trim_end_matches(',').trim_end().to_string();
    let unit = toks[i..].iter().map(|t| t.trim_end_matches(',')).collect::<Vec<_>>().join(" ");
    (street, Some(unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailboxes_are_not_streets() {
        for s in [
            "PO BOX 12",
            "P.O. Box 12",
            "Post Office Box 12",
            "PO Box Q",
            "P O BOX",
            "POB 123",
            "BOX 12",
            "Box #4",
            "HC 01 BOX 12",
            "HC9 Box 34",
            "HC-02 BOX 56",
            "HCR 1 Box 5",
            "RR 3 Box 1-2",
            "RR-1 BOX 78 EXAMPLE",
            "R.R. 2 Box 7",
            "Rt 1 Box 90",
            "Route 1 Box 11",
            "RD 2 Box 9",
            "PSC 1 Box 2",
            "PSC 97",
            "CMR 4 BOX 5",
            "Cmr 6",
            "Unit 7 Box 8",
        ] {
            assert!(is_po_box(s), "{s}");
        }
        for s in [
            "100 Box Elder Rd",
            "Boxwood Ln 4",
            "12 Pobox St",
            "HC Ranch Rd 5",
            "RR 97",
            "RR 12 Example Rd",
            "Route 66 Diner, 12 Main St",
            "7 Post Office Example Ln",
            "Unit 5, 12 Main St",
        ] {
            assert!(!is_po_box(s), "{s}");
        }
    }
    use std::sync::Mutex;

    /// The synthetic fixture (invented call signs, names and addresses), zipped as the FCC ships it.
    fn fixture_zip() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sources/uls/fixture");
        let out = std::env::temp_dir().join(format!("addrbench-uls-fixture-{}.zip", std::process::id()));
        let mut zip = zip::ZipWriter::new(File::create(&out).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for name in ["counts", "EN.dat", "HD.dat"] {
            zip.start_file(name, opts).unwrap();
            zip.write_all(&std::fs::read(dir.join(name)).unwrap()).unwrap();
        }
        zip.finish().unwrap();
        out
    }

    #[test]
    fn reads_the_synthetic_fixture() {
        let path = fixture_zip();
        let rows = Mutex::new(Vec::new());
        let stats = read_archive(&path, &|r| rows.lock().unwrap().push(r));
        std::fs::remove_file(&path).unwrap();
        let (stats, rows) = (stats.unwrap(), rows.into_inner().unwrap());
        assert_eq!((stats.read, stats.rows, rows.len() as u64), (FIXTURE_RECORDS, FIXTURE_ROWS, FIXTURE_ROWS));
        assert_eq!(stats.rows + stats.skipped.iter().map(|(_, n)| n).sum::<u64>(), stats.read);
        let r = rows.iter().find(|r| r.source_id == "9000004").unwrap();
        assert_eq!(r.id, Row::make_id("uls", "9000004"));
        assert_eq!((r.corpus.as_str(), r.source.as_str(), r.name.as_deref()), ("uls", "uls", None));
        assert_eq!(r.street, "412 EXAMPLE CREEK RD");
        assert_eq!(r.unit.as_deref(), Some("APT 4B"));
        assert_eq!(r.city.as_deref(), Some("SAMPLETON"));
        assert_eq!(r.region.as_deref(), Some("OH"));
        assert_eq!(r.postcode.as_deref(), Some("43000-1234"));
        assert_eq!(r.country.as_deref(), Some("US"));
        assert_eq!((r.lat, r.lon), (None, None));
    }

    const FIXTURE_RECORDS: u64 = 32;
    const FIXTURE_ROWS: u64 = 19;
}
