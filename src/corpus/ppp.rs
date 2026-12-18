//! The `ppp` corpus: SBA Paycheck Protection Program borrowers' addresses. Fetch-only.
//!
//! A fixed FOIA release (snapshot `240930`) of 13 CSV files: loans over $150k in one file and
//! smaller loans in twelve. The files are Latin-1, not UTF-8. `BorrowerState` and `BorrowerZip`
//! are blank on a few rows; the project's state and ZIP stand in for them.
//!
//! Privacy: the files also carry the borrower's name (a person's, for sole proprietors) and
//! demographic columns. None of it is read: only the loan number and the address.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};

use super::uls::{self, DownloadRecord, FileRecord};
use super::{ReadStats, Snapshot, Source};
use crate::paths::Data;
use crate::row::Row;
use crate::util;

pub const BASE_URL: &str = "https://data.sba.gov/sites/default/files/distribution/SBA-OCA-2022-07-001";
/// The FOIA release, fixed since October 2024.
pub const SNAPSHOT: &str = "240930";

/// The 13 files of a release.
pub fn file_names(snapshot: &str) -> Vec<String> {
    let mut names = vec![format!("public_150k_plus_{snapshot}.csv")];
    names.extend((1..=12).map(|n| format!("public_up_to_150k_{n}_{snapshot}.csv")));
    names
}

pub struct Ppp;

impl Source for Ppp {
    fn name(&self) -> &'static str {
        "ppp"
    }
    fn title(&self) -> &'static str {
        "SBA Paycheck Protection Program"
    }
    fn class(&self) -> &'static str {
        "fetch-only"
    }
    fn reference(&self) -> &'static str {
        "none"
    }

    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
        let id = snapshot.unwrap_or(SNAPSHOT);
        let dir = data.downloads("ppp", id);
        if let Some(rec) = uls::load_record(&dir)? {
            uls::verify_files(&dir, &rec)?;
            if from.is_some() {
                eprintln!("PPP {id} is already here; --from left unused");
            }
            eprintln!("PPP {id} is here, {} files, sha256 ok", rec.files.len());
            return Ok(rec.into_snapshot(&dir));
        }
        std::fs::create_dir_all(&dir)?;
        let local = match from {
            Some(src) => local_copies(src, id)?,
            None => BTreeMap::new(),
        };
        let names = file_names(id);
        let missing = names.iter().filter(|n| !dir.join(n).is_file() && !local.contains_key(*n)).count();
        if missing > 0 {
            eprintln!("SBA PPP {id} is not here yet: downloading {missing} of {} files ...", names.len());
        }
        let client = uls::client()?;
        let mut files = Vec::new();
        for name in &names {
            let dest = dir.join(name);
            let url = format!("{BASE_URL}/{name}");
            let got = if dest.is_file() {
                // Only a finished download or copy is renamed into place, so this one is whole.
                uls::Got { sha256: util::sha256_file(&dest)?, bytes: std::fs::metadata(&dest)?.len() }
            } else if let Some(src) = local.get(name) {
                uls::copy_in(src, &dest)?
            } else {
                uls::download(&client, &url, &dest, name)?
            };
            files.push(FileRecord { name: name.clone(), url, sha256: got.sha256, bytes: got.bytes });
        }
        let rec = DownloadRecord {
            snapshot: Snapshot {
                corpus: "ppp".into(),
                id: id.into(),
                path: PathBuf::from("."),
                url: BASE_URL.into(),
                sha256: uls::combined_sha256(&files),
                bytes: files.iter().map(|f| f.bytes).sum(),
                fetched: util::now_utc(),
            },
            last_modified: None,
            copied_from: from.map(|p| p.display().to_string()),
            files,
        };
        uls::save_record(&dir, &rec)?;
        eprintln!("PPP {id}: {} files, {}, sha256 recorded", rec.files.len(), uls::mb(rec.snapshot.bytes));
        Ok(rec.into_snapshot(&dir))
    }

    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
        read_dir(&snap.path, each)
    }
}

/// `--from`: a directory holding some or all of the release's files (or one of them). Files it
/// lacks are downloaded.
fn local_copies(src: &Path, id: &str) -> Result<BTreeMap<String, PathBuf>> {
    let names = file_names(id);
    let mut out = BTreeMap::new();
    if src.is_file() {
        let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !names.contains(&name) {
            bail!("--from {}: not one of the {id} release's files", src.display());
        }
        out.insert(name, src.to_path_buf());
    } else if src.is_dir() {
        for name in names {
            if src.join(&name).is_file() {
                out.insert(name.clone(), src.join(&name));
            }
        }
        if out.is_empty() {
            bail!("--from {}: holds none of the {id} release's files ({})", src.display(), file_names(id)[0]);
        }
    } else {
        bail!("--from {}: no such file or directory", src.display());
    }
    eprintln!("PPP {id}: copying {} of 13 files in from {}", out.len(), src.display());
    Ok(out)
}

/// Read every `.csv` file in `dir`, several at once.
pub fn read_dir(dir: &Path, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "csv") && p.is_file())
        .collect();
    paths.sort();
    util::ensure_some(paths.len() as u64, &format!("PPP CSV files in {}", dir.display()))?;
    let read = AtomicU64::new(0);
    let rows = AtomicU64::new(0);
    let skipped: Mutex<BTreeMap<&'static str, u64>> = Mutex::new(BTreeMap::new());
    let results = uls::parallel_map(&paths, |p| read_file(p, each, &read, &rows, &skipped));
    for r in results {
        r?;
    }
    let (read, rows) = (read.into_inner(), rows.into_inner());
    util::ensure_some(read, "PPP loan records")?;
    util::ensure_some(rows, "PPP rows with an address")?;
    Ok(ReadStats {
        read,
        rows,
        skipped: skipped.into_inner().unwrap().into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        files: paths.len() as u64,
    })
}

const COLUMNS: [&str; 7] =
    ["LoanNumber", "BorrowerAddress", "BorrowerCity", "BorrowerState", "BorrowerZip", "ProjectState", "ProjectZip"];

fn read_file(
    path: &Path,
    each: &(dyn Fn(Row) + Sync),
    read: &AtomicU64,
    rows: &AtomicU64,
    skipped: &Mutex<BTreeMap<&'static str, u64>>,
) -> Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut csv = csv::ReaderBuilder::new().flexible(true).from_reader(BufReader::with_capacity(1 << 20, file));
    let header = csv.byte_headers().with_context(|| format!("{name}: reading the header"))?.clone();
    let col = |want: &str| header.iter().position(|h| uls::text(h).as_deref() == Some(want));
    let mut idx = [0usize; COLUMNS.len()];
    for (i, want) in COLUMNS.iter().enumerate() {
        idx[i] = col(want).with_context(|| format!("{name}: no {want} column (layout changed?)"))?;
    }
    let [loan, street, city, state, zip, pstate, pzip] = idx;
    let need = idx.iter().max().copied().unwrap_or(0);
    let mut local: BTreeMap<&'static str, u64> = BTreeMap::new();
    let (mut n_read, mut n_rows) = (0u64, 0u64);
    let mut rec = csv::ByteRecord::new();
    loop {
        match csv.read_byte_record(&mut rec) {
            Ok(false) => break,
            Ok(true) => {}
            Err(e) => {
                let line = e.position().map(|p| p.line()).unwrap_or(0);
                bail!("{name} line {line}: unreadable CSV record");
            }
        }
        n_read += 1;
        if rec.len() <= need {
            *local.entry("malformed record").or_default() += 1;
            continue;
        }
        let field = |i: usize| uls::text(&rec[i]);
        let Some(source_id) = field(loan) else {
            *local.entry("no loan number").or_default() += 1;
            continue;
        };
        let Some(line) = field(street) else {
            *local.entry("no street").or_default() += 1;
            continue;
        };
        if uls::is_po_box(&line) {
            *local.entry("po box").or_default() += 1;
            continue;
        }
        let city = field(city);
        let postcode = field(zip).or_else(|| field(pzip)).map(|z| uls::clean_zip(&z));
        if city.is_none() && postcode.is_none() {
            *local.entry("no city or postcode").or_default() += 1;
            continue;
        }
        let (street, unit) = uls::split_unit(&line);
        n_rows += 1;
        each(Row {
            id: Row::make_id("ppp", &source_id),
            corpus: "ppp".into(),
            source: "ppp".into(),
            source_id,
            name: None,
            street,
            number: None,
            unit,
            city,
            region: field(state).or_else(|| field(pstate)).map(|s| s.to_ascii_uppercase()),
            postcode,
            country: Some("US".into()),
            full: None,
            lat: None,
            lon: None,
        });
    }
    util::ensure_some(n_read, &format!("records in {name}"))?;
    read.fetch_add(n_read, Ordering::Relaxed);
    rows.fetch_add(n_rows, Ordering::Relaxed);
    let mut all = skipped.lock().unwrap();
    for (k, v) in local {
        *all.entry(k).or_default() += v;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_synthetic_fixture() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sources/ppp/fixture");
        let rows = Mutex::new(Vec::new());
        let stats = read_dir(&dir, &|r| rows.lock().unwrap().push(r)).unwrap();
        let rows = rows.into_inner().unwrap();
        assert_eq!((stats.read, stats.rows, rows.len() as u64, stats.files), (30, 24, 24, 1));
        assert_eq!(stats.rows + stats.skipped.iter().map(|(_, n)| n).sum::<u64>(), stats.read);
        let r = rows.iter().find(|r| r.source_id == "9100000004").unwrap();
        assert_eq!(r.id, Row::make_id("ppp", "9100000004"));
        assert_eq!((r.corpus.as_str(), r.source.as_str(), r.name.as_deref()), ("ppp", "ppp", None));
        assert_eq!(r.street, "45 Sample Rd");
        assert_eq!(r.unit.as_deref(), Some("Suite 300"));
        assert_eq!(r.city.as_deref(), Some("Testville"));
        assert_eq!(r.region.as_deref(), Some("TX"));
        assert_eq!(r.postcode.as_deref(), Some("75000-1234"));
        assert_eq!(r.country.as_deref(), Some("US"));
        assert_eq!((r.lat, r.lon), (None, None));
    }
}
