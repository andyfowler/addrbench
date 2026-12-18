//! Small shared helpers: JSON lines, hashing, distance, dates and number formatting.

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 15)] as char);
    }
    out
}

/// sha256 of a file, streamed.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// Read every line of a JSON-lines file.
pub fn read_jsonl<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    let f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut out = Vec::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        out.push(serde_json::from_str(&line).with_context(|| format!("{} line {}", path.display(), i + 1))?);
    }
    Ok(out)
}

/// Every non-blank line of a JSON-lines file, streamed: `f(byte offset of the line, the line)`.
/// Nothing is kept between lines, so a file of any size reads in constant memory; the caller
/// parses each line (borrowing from it, if it likes). An error from `f` names the file and line.
pub fn for_each_line(path: &Path, mut f: impl FnMut(u64, &str) -> Result<()>) -> Result<()> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut r = BufReader::with_capacity(1 << 20, file);
    let mut buf = Vec::with_capacity(4096);
    let (mut offset, mut number) = (0u64, 0u64);
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf).with_context(|| format!("reading {}", path.display()))?;
        if n == 0 {
            return Ok(());
        }
        number += 1;
        let line = std::str::from_utf8(&buf)
            .with_context(|| format!("{} line {number}: not UTF-8", path.display()))?
            .trim_end_matches(['\n', '\r']);
        if !line.trim().is_empty() {
            f(offset, line).with_context(|| format!("{} line {number}", path.display()))?;
        }
        offset += n as u64;
    }
}

/// [`for_each_line`] over the lines that start in `range` (byte offsets, as [`line_ranges`]
/// gives them). An error from `f` names the file and the line's byte offset.
pub fn for_each_line_in(path: &Path, range: (u64, u64), mut f: impl FnMut(u64, &str) -> Result<()>) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    file.seek(SeekFrom::Start(range.0))?;
    let mut r = BufReader::with_capacity(1 << 20, file);
    let mut buf = Vec::with_capacity(4096);
    let mut offset = range.0;
    while offset < range.1 {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf).with_context(|| format!("reading {}", path.display()))?;
        if n == 0 {
            break;
        }
        let line = std::str::from_utf8(&buf)
            .with_context(|| format!("{} at byte {offset}: not UTF-8", path.display()))?
            .trim_end_matches(['\n', '\r']);
        if !line.trim().is_empty() {
            f(offset, line).with_context(|| format!("{} at byte {offset}", path.display()))?;
        }
        offset += n as u64;
    }
    Ok(())
}

/// A file cut into about `parts` byte ranges, each starting where a line starts, in order.
pub fn line_ranges(path: &Path, parts: usize) -> Result<Vec<(u64, u64)>> {
    use std::io::{Seek, SeekFrom};
    let len = std::fs::metadata(path).with_context(|| format!("opening {}", path.display()))?.len();
    let mut r = BufReader::new(File::open(path).with_context(|| format!("opening {}", path.display()))?);
    let mut starts = vec![0u64];
    let mut buf = Vec::new();
    for i in 1..parts.max(1) as u64 {
        let at = len * i / parts as u64;
        if at <= *starts.last().unwrap() {
            continue;
        }
        // The first line starting at or after `at`.
        r.seek(SeekFrom::Start(at - 1))?;
        buf.clear();
        let start = at - 1 + r.read_until(b'\n', &mut buf)? as u64;
        if start > *starts.last().unwrap() && start < len {
            starts.push(start);
        }
    }
    let ends = starts.iter().skip(1).copied().chain([len]);
    Ok(starts.iter().copied().zip(ends).collect())
}

/// The line of a JSON-lines file that starts at `offset` (as [`for_each_line`] gave it).
pub fn read_line_at<T: DeserializeOwned>(path: &Path, offset: u64) -> Result<T> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    file.seek(SeekFrom::Start(offset))?;
    let mut line = Vec::new();
    BufReader::new(file).read_until(b'\n', &mut line)?;
    serde_json::from_slice(&line).with_context(|| format!("{} at byte {offset}", path.display()))
}

/// A JSON-lines file written one item at a time, to a temporary name renamed into place by
/// [`JsonlWriter::finish`] (dropped unfinished, it leaves the file it replaces as it was).
pub struct JsonlWriter {
    tmp: std::path::PathBuf,
    path: std::path::PathBuf,
    w: BufWriter<File>,
    n: u64,
}

impl JsonlWriter {
    pub fn create(path: &Path) -> Result<JsonlWriter> {
        let tmp = path.with_extension("jsonl.tmp");
        let w = BufWriter::new(File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?);
        Ok(JsonlWriter { tmp, path: path.to_path_buf(), w, n: 0 })
    }
    pub fn write<T: Serialize>(&mut self, item: &T) -> Result<()> {
        serde_json::to_writer(&mut self.w, item)?;
        self.w.write_all(b"\n")?;
        self.n += 1;
        Ok(())
    }
    /// Flush and rename into place; the number of lines written.
    pub fn finish(mut self) -> Result<u64> {
        self.w.flush()?;
        std::fs::rename(&self.tmp, &self.path)?;
        Ok(self.n)
    }
}

/// [`read_jsonl`] in pieces on up to [`threads`] threads, for big files: the same items, in
/// order.
pub fn read_jsonl_par<T: DeserializeOwned + Send>(path: &Path) -> Result<Vec<T>> {
    const PIECE: u64 = 32 << 20;
    let len = std::fs::metadata(path).with_context(|| format!("opening {}", path.display()))?.len();
    let ranges = line_ranges(path, len.div_ceil(PIECE).max(1) as usize)?;
    let pieces = par_map(ranges, threads(), |range| {
        let mut out = Vec::new();
        for_each_line_in(path, range, |_, line| {
            out.push(serde_json::from_str(line)?);
            Ok(())
        })?;
        Ok::<_, anyhow::Error>(out)
    });
    let mut out = Vec::new();
    for piece in pieces {
        out.extend(piece?);
    }
    Ok(out)
}

/// Write a JSON-lines file whole (to a temporary name, then renamed into place).
pub fn write_jsonl<'a, T: Serialize + 'a>(path: &Path, items: impl IntoIterator<Item = &'a T>) -> Result<u64> {
    let mut w = JsonlWriter::create(path)?;
    for item in items {
        w.write(item)?;
    }
    w.finish()
}

/// Threads for scoring: the machine's, at most [`MAX_THREADS`].
pub fn threads() -> usize {
    std::thread::available_parallelism().map(usize::from).unwrap_or(1).min(MAX_THREADS)
}

/// The most threads `report` scores on at once (each holds one run's answers while it works).
pub const MAX_THREADS: usize = 8;

/// `f` over every item on up to `threads` threads; the results in the items' order.
pub fn par_map<T: Send, R: Send>(items: Vec<T>, threads: usize, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let n = items.len();
    let threads = threads.clamp(1, n.max(1));
    if threads == 1 {
        return items.into_iter().map(f).collect();
    }
    let queue = std::sync::Mutex::new(items.into_iter().enumerate());
    let results: std::sync::Mutex<Vec<Option<R>>> = std::sync::Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().next();
                    let Some((i, item)) = next else { break };
                    let r = f(item);
                    results.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    results.into_inner().unwrap().into_iter().map(|r| r.expect("every item mapped")).collect()
}

/// Fail loudly on an empty stage, so that no loader reports success having loaded nothing.
pub fn ensure_some(count: u64, what: &str) -> Result<()> {
    if count == 0 {
        bail!("{what}: none. Nothing to go on with, so stopping here.");
    }
    Ok(())
}

/// Great-circle distance in metres.
pub fn haversine_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    const R: f64 = 6_371_008.8;
    let (la1, lo1) = (a.0.to_radians(), a.1.to_radians());
    let (la2, lo2) = (b.0.to_radians(), b.1.to_radians());
    let h = ((la2 - la1) / 2.0).sin().powi(2) + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    2.0 * R * h.sqrt().min(1.0).asin()
}

/// Nearest-rank percentile of sorted values; `None` when empty.
pub fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    Some(sorted[rank.clamp(1, sorted.len()) - 1])
}

/// 1234567 -> "1,234,567".
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// 0.9312 -> "93.1%".
pub fn pct(share: f64) -> String {
    let v = share * 100.0;
    format!("{:.1}%", if v.abs() < 0.05 { 0.0 } else { v })
}

/// 500000 -> "500k", 1000000 -> "1m", 2500 -> "2500".
pub fn short_size(n: usize) -> String {
    if n >= 1_000_000 && n.is_multiple_of(1_000_000) {
        format!("{}m", n / 1_000_000)
    } else if n >= 1_000 && n.is_multiple_of(1_000) {
        format!("{}k", n / 1_000)
    } else {
        n.to_string()
    }
}

/// Today's UTC date, `YYYY-MM-DD`.
pub fn today() -> String {
    now_utc()[..10].to_string()
}

/// The current UTC time, `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_utc() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Write a file through a temporary name so a crash never leaves half of one.
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// A list for one line: in full up to 12 entries, else the first 12 and how many more.
pub fn short_list(items: &[String]) -> String {
    match items.len() {
        0..=12 => items.join(", "),
        n => format!("{}, … {} in all", items[..12].join(", "), n),
    }
}
