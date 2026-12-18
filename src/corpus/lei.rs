//! The `lei` corpus: GLEIF's LEI Golden Copy (level 1), the headquarters addresses of legal
//! entities worldwide. CC0, open: rows may be published. No reference point: systems are
//! compared by agreement, as for `uls` and `ppp`.
//!
//! A snapshot is one publish (`20261212-1600`: GLEIF publishes three a day), pinned in
//! `sources/lei/manifest.toml` by the zip's bytes and sha256 and the record count. The CSV is
//! read inside the zip, or as extracted (`--from` either). One row per entity that is ISSUED and
//! ACTIVE, is neither a fund nor a sole proprietor, and has a headquarters street once care-of
//! lines and post office boxes are taken out. Many entities share an address (registered
//! agents, fund administrators): `sample` keeps one row per address by default (every corpus
//! does).

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::clean::{self, value};
use super::pin::{self, Pin};
use super::uls::{self, DownloadRecord, FileRecord};
use super::{ReadStats, Snapshot, Source};
use crate::paths::Data;
use crate::row::Row;
use crate::util;

const MANIFEST: &str = include_str!("../../sources/lei/manifest.toml");
/// A street longer than this is several things run together.
const STREET_MAX_CHARS: usize = 200;

pub struct Lei;

impl Source for Lei {
    fn name(&self) -> &'static str {
        "lei"
    }
    fn title(&self) -> &'static str {
        "GLEIF LEI legal entities (headquarters)"
    }
    fn class(&self) -> &'static str {
        "open"
    }
    fn reference(&self) -> &'static str {
        "none"
    }
    fn worldwide(&self) -> bool {
        true
    }
    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
        fetch(data, &manifest(), snapshot, from)
    }
    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
        let pinned = manifest().snapshot.into_iter().find(|s| s.id == snap.id).map(|s| s.records);
        read_path(&snap.path, pinned, each)
    }
}

// ---------------------------------------------------------------------------------------------
// The manifest and fetch

#[derive(Deserialize)]
struct Manifest {
    latest: String,
    default: String,
    #[serde(default)]
    snapshot: Vec<Publish>,
}

#[derive(Deserialize, Clone)]
struct Publish {
    id: String,
    url: String,
    bytes: u64,
    sha256: String,
    records: u64,
    /// The CSV inside the zip, for `--from` an extracted copy.
    #[serde(default)]
    csv: Option<CsvPin>,
}

#[derive(Deserialize, Clone)]
struct CsvPin {
    name: String,
    bytes: u64,
    sha256: String,
}

fn manifest() -> Manifest {
    toml::from_str(MANIFEST).expect("sources/lei/manifest.toml is valid")
}

/// The publish to fetch: pinned, or (`--snapshot latest`, or a local copy of another publish)
/// recorded as found.
struct Target {
    id: String,
    url: String,
    zip: Pin,
    csv: Pin,
}

/// `20261212-1600-gleif-goldencopy-lei2-golden-copy.csv.zip`.
fn zip_name(id: &str) -> String {
    format!("{id}-gleif-goldencopy-lei2-golden-copy.csv.zip")
}

/// `2026-12-12 16:00:00` -> `20261212-1600`.
fn publish_id(date: &str) -> Option<String> {
    let d: String = date.chars().filter(char::is_ascii_digit).collect();
    (d.len() >= 12).then(|| format!("{}-{}", &d[..8], &d[8..12]))
}

/// `20261212-1600`.
fn is_publish_id(s: &str) -> bool {
    s.len() == 13 && s.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() })
}

impl Target {
    fn pinned(p: &Publish) -> Target {
        let zip = zip_name(&p.id);
        let csv = p.csv.clone();
        Target {
            id: p.id.clone(),
            url: p.url.clone(),
            zip: Pin { name: zip.clone(), url: p.url.clone(), bytes: Some(p.bytes), sha256: Some(p.sha256.clone()) },
            csv: Pin {
                name: csv.as_ref().map(|c| c.name.clone()).unwrap_or_else(|| zip.trim_end_matches(".zip").to_string()),
                url: p.url.clone(),
                bytes: csv.as_ref().map(|c| c.bytes),
                sha256: csv.map(|c| c.sha256),
            },
        }
    }
    fn unpinned(id: &str, url: &str, bytes: Option<u64>) -> Target {
        let zip = zip_name(id);
        Target {
            id: id.into(),
            url: url.into(),
            zip: Pin { name: zip.clone(), url: url.into(), bytes, sha256: None },
            csv: Pin { name: zip.trim_end_matches(".zip").into(), url: url.into(), bytes: None, sha256: None },
        }
    }
}

#[derive(Deserialize)]
struct Latest {
    data: LatestData,
}
#[derive(Deserialize)]
struct LatestData {
    publish_date: String,
    full_file: FullFile,
}
#[derive(Deserialize)]
struct FullFile {
    csv: FileInfo,
}
#[derive(Deserialize)]
struct FileInfo {
    url: String,
    #[serde(default)]
    size: Option<u64>,
}

/// Which publish: `latest` (GLEIF's API), a pinned id, or the default pin. With `--from` and
/// no `--snapshot`, the publish its file names say.
fn resolve(m: &Manifest, snapshot: Option<&str>, from: Option<&Path>) -> Result<Target> {
    let pinned = |id: &str| m.snapshot.iter().find(|p| p.id == id).map(Target::pinned);
    match snapshot.map(str::trim) {
        Some("latest") => {
            let resp = uls::client()?
                .get(&m.latest)
                .timeout(Duration::from_secs(60))
                .send()
                .and_then(|r| r.error_for_status())
                .with_context(|| format!("asking {}", m.latest))?;
            let latest: Latest = resp.json().with_context(|| format!("reading {}", m.latest))?;
            let id = publish_id(&latest.data.publish_date)
                .with_context(|| format!("{}: publish date {:?}", m.latest, latest.data.publish_date))?;
            Ok(pinned(&id).unwrap_or_else(|| {
                eprintln!("GLEIF's latest publish, {id}, is not pinned: its sha256 is recorded as downloaded");
                Target::unpinned(&id, &latest.data.full_file.csv.url, latest.data.full_file.csv.size)
            }))
        }
        Some(id) => pinned(id).with_context(|| {
            format!(
                "GLEIF publish {id} is not pinned in sources/lei/manifest.toml (pinned: {}). \
                 --snapshot latest takes GLEIF's newest.",
                m.snapshot.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", ")
            )
        }),
        None => {
            if let Some(id) = from.and_then(id_in) {
                return Ok(pinned(&id).unwrap_or_else(|| {
                    eprintln!("GLEIF publish {id} is not pinned: its sha256 is recorded as found");
                    Target::unpinned(&id, "", None)
                }));
            }
            pinned(&m.default).context("sources/lei/manifest.toml: the default publish is not pinned")
        }
    }
}

/// The publish id in a golden-copy file's name, or in the one such file a directory holds.
fn id_in(from: &Path) -> Option<String> {
    let of = |name: &str| {
        let id = name.get(..13)?;
        (is_publish_id(id) && name[13..].starts_with("-gleif-goldencopy-lei2-golden-copy.csv")).then(|| id.to_string())
    };
    if from.is_file() {
        return of(&from.file_name()?.to_string_lossy());
    }
    let mut ids: Vec<String> =
        std::fs::read_dir(from).ok()?.flatten().filter_map(|e| of(&e.file_name().to_string_lossy())).collect();
    ids.sort();
    ids.dedup();
    (ids.len() == 1).then(|| ids.remove(0))
}

fn fetch(data: &Data, m: &Manifest, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
    let t = resolve(m, snapshot, from)?;
    let dir = data.downloads("lei", &t.id);
    let label = format!("GLEIF LEI {}", t.id);
    if let Some(rec) = uls::load_record(&dir)? {
        uls::verify_files(&dir, &rec)?;
        let f = &rec.files[0];
        let want = if f.name == t.zip.name { &t.zip } else { &t.csv };
        if want.sha256.as_ref().is_some_and(|s| *s != f.sha256) {
            bail!("{label}: the download record does not match the pin; remove {} and fetch again", dir.display());
        }
        if from.is_some() {
            eprintln!("{label} is already here; --from left unused");
        }
        eprintln!("{label} is here, sha256 ok");
        return Ok(rec.into_snapshot(&dir));
    }
    // A local copy: the zip if it is there (pinned by GLEIF's own file), else the extracted CSV.
    let pin = match from {
        Some(f) if pin::locate(f, &t.zip.name).is_some() => t.zip.clone(),
        Some(f) if pin::locate(f, &t.csv.name).is_some() => t.csv.clone(),
        Some(f) => bail!("--from {}: holds neither {} nor {}", f.display(), t.zip.name, t.csv.name),
        None if t.url.is_empty() => bail!("{label} is not pinned and has no download address"),
        None => t.zip.clone(),
    };
    std::fs::create_dir_all(&dir)?;
    let files: Vec<FileRecord> = pin::assemble(&label, &dir, std::slice::from_ref(&pin), from)?;
    let f = &files[0];
    let rec = DownloadRecord {
        snapshot: Snapshot {
            corpus: "lei".into(),
            id: t.id.clone(),
            path: PathBuf::from(&f.name),
            url: t.url.clone(),
            sha256: f.sha256.clone(),
            bytes: f.bytes,
            fetched: util::now_utc(),
        },
        last_modified: None,
        copied_from: from.map(|p| p.display().to_string()),
        files: files.clone(),
    };
    uls::save_record(&dir, &rec)?;
    let verdict = if pin.sha256.is_some() { "sha256 matches the pin" } else { "sha256 recorded" };
    eprintln!("{label}: {} ({}), {verdict}", f.name, uls::mb(f.bytes));
    Ok(rec.into_snapshot(&dir))
}

// ---------------------------------------------------------------------------------------------
// Read

/// The columns read; MailRouting (mostly the care-of) and everything else are not.
const COLUMNS: [&str; 14] = [
    "LEI",
    "Entity.LegalName",
    "Entity.HeadquartersAddress.FirstAddressLine",
    "Entity.HeadquartersAddress.AddressNumber",
    "Entity.HeadquartersAddress.AddressNumberWithinBuilding",
    "Entity.HeadquartersAddress.AdditionalAddressLine.1",
    "Entity.HeadquartersAddress.AdditionalAddressLine.2",
    "Entity.HeadquartersAddress.AdditionalAddressLine.3",
    "Entity.HeadquartersAddress.City",
    "Entity.HeadquartersAddress.Region",
    "Entity.HeadquartersAddress.Country",
    "Entity.HeadquartersAddress.PostalCode",
    "Entity.EntityCategory",
    "Entity.EntityStatus",
];
const REGISTRATION_STATUS: &str = "Registration.RegistrationStatus";

/// Why a record is not a row.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Skip {
    NoLei,
    NotIssuedActive,
    Fund,
    SoleProprietor,
    CareOfOnly,
    PoBoxOnly,
    NoStreet,
    Phone,
    WebAddress,
    NoLetters,
    TooLong,
    NoCountry,
    NoCityOrPostcode,
}

impl Skip {
    fn reason(self) -> &'static str {
        match self {
            Skip::NoLei => "no LEI",
            Skip::NotIssuedActive => "not an issued LEI of an active entity",
            Skip::Fund => "fund",
            Skip::SoleProprietor => "sole proprietor",
            Skip::CareOfOnly => "only a care-of address",
            Skip::PoBoxOnly => "only a po box",
            Skip::NoStreet => "no street",
            Skip::Phone => "phone number in address",
            Skip::WebAddress => "web or e-mail address in address",
            Skip::NoLetters => "street has no letters",
            Skip::TooLong => "street over 200 characters",
            Skip::NoCountry => "no country",
            Skip::NoCityOrPostcode => "no city or postcode",
        }
    }
}

/// The street from the headquarters address lines: care-of parts and post office boxes taken
/// out, a bare house number joined to the line after it, the separate house number put after
/// the street (`Calle Mayor 5`), the lines joined with `, `.
fn street(lines: &[&str], number: Option<&str>) -> std::result::Result<String, Skip> {
    let (mut care_of, mut po_box) = (false, false);
    let mut kept: Vec<String> = Vec::new();
    for line in lines.iter().filter_map(|l| value(l)) {
        let mut segs: Vec<String> = line.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        let before = segs.len();
        if clean::starts_care_of(&line) {
            // `c/o Agent Ltd, 2595 Interstate Drive, Suite 103`: the address starts at the
            // first part after the care-of with a number in it; none, and the line goes.
            care_of = true;
            segs = match segs.iter().skip(1).position(|s| clean::has_digit(s)) {
                Some(i) => segs.split_off(i + 1),
                None => Vec::new(),
            };
        }
        let mut changed = segs.len() != before;
        for s in segs.iter_mut() {
            if let Some(at) = clean::care_of_at(s) {
                care_of = true;
                changed = true;
                *s = s[..at].trim().trim_end_matches([',', '-', '/', '(']).trim().to_string();
            }
        }
        segs.retain(|s| {
            let is_box = clean::has_po_box(s);
            let keep = !s.is_empty() && !clean::is_na(s) && !is_box;
            po_box |= is_box;
            changed |= !keep;
            keep
        });
        if segs.is_empty() {
            continue;
        }
        // Untouched lines stay as written; a line something was taken out of is re-joined.
        kept.push(if changed { segs.join(", ") } else { line.trim_end_matches([',', ' ']).to_string() });
    }
    if kept.is_empty() {
        return Err(if po_box {
            Skip::PoBoxOnly
        } else if care_of {
            Skip::CareOfOnly
        } else {
            Skip::NoStreet
        });
    }
    if kept.len() > 1 && !clean::has_letter(&kept[0]) {
        let n = kept.remove(0);
        kept[0] = format!("{n} {}", kept[0]);
    }
    if let Some(n) = number.and_then(value)
        && !crate::row::contains_words(&kept[0], &n)
    {
        kept[0] = format!("{} {n}", kept[0]);
    }
    Ok(kept.join(", "))
}

/// Countries whose written addresses carry the subdivision's code: US, Canadian and Australian
/// states, Italian provinces (`20121 Milano MI`), Brazilian states.
const REGION_CODE_COUNTRIES: [&str; 5] = ["US", "CA", "AU", "IT", "BR"];

/// An ISO 3166-2 code becomes its subdivision part (`US-DE` -> `DE`) where addresses are written
/// with it, and is dropped elsewhere: nobody writes `JP-13` as `13` or Sweden's `SE-AB` as `AB`.
/// A region given as a name is kept as written.
fn region(r: &str) -> Option<String> {
    match r.split_once('-') {
        Some((cc, sub)) if cc.len() == 2 && cc.bytes().all(|b| b.is_ascii_alphabetic()) && !sub.is_empty() => {
            REGION_CODE_COUNTRIES.contains(&cc.to_ascii_uppercase().as_str()).then(|| sub.to_string())
        }
        _ => Some(r.to_string()),
    }
}

/// One record's fields, in [`COLUMNS`] order, then the registration status.
fn to_row(f: &[&str]) -> std::result::Result<Row, Skip> {
    let [
        lei,
        name,
        first,
        number,
        unit,
        add1,
        add2,
        add3,
        city,
        reg,
        country,
        postcode,
        category,
        status,
        registration,
    ] = *f
    else {
        unreachable!("15 fields")
    };
    let lei = value(lei).ok_or(Skip::NoLei)?;
    if registration != "ISSUED" || status != "ACTIVE" {
        return Err(Skip::NotIssuedActive);
    }
    match category {
        "FUND" => return Err(Skip::Fund),
        "SOLE_PROPRIETOR" => return Err(Skip::SoleProprietor),
        _ => {}
    }
    let street = street(&[first, add1, add2, add3], Some(number))?;
    // The number as its own field, kept beside the street that holds it, when it starts with a
    // digit (some spiders put a unit there: `#500`, `Kav. 28-30`).
    let number = value(number).filter(|n| n.starts_with(|c: char| c.is_ascii_digit()));
    if clean::has_phone(&street) {
        return Err(Skip::Phone);
    }
    if clean::has_url(&street) {
        return Err(Skip::WebAddress);
    }
    if !clean::has_letter(&street) {
        return Err(Skip::NoLetters);
    }
    if street.chars().count() > STREET_MAX_CHARS {
        return Err(Skip::TooLong);
    }
    let country = value(country).map(|c| c.to_uppercase()).ok_or(Skip::NoCountry)?;
    let (city, postcode) = (value(city), value(postcode));
    if city.is_none() && postcode.is_none() {
        return Err(Skip::NoCityOrPostcode);
    }
    Ok(Row {
        id: Row::make_id("lei", &lei),
        corpus: "lei".into(),
        source: "lei".into(),
        source_id: lei,
        name: value(name),
        street,
        number,
        unit: value(unit),
        city,
        region: value(reg).and_then(|r| region(&r)),
        postcode,
        country: Some(country),
        full: None,
        lat: None,
        lon: None,
    })
}

/// Read a golden-copy CSV: from inside its zip, or as extracted.
pub fn read_path(path: &Path, pinned_records: Option<u64>, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        let mut zip = zip::ZipArchive::new(BufReader::new(file))
            .with_context(|| format!("{} is not a zip archive", path.display()))?;
        let i = (0..zip.len())
            .find(|&i| zip.by_index_raw(i).is_ok_and(|e| e.name().is_ok_and(|n| n.ends_with(".csv"))))
            .with_context(|| format!("{} holds no .csv", path.display()))?;
        let entry = zip.by_index(i)?;
        read_csv(entry, path, pinned_records, each)
    } else {
        read_csv(file, path, pinned_records, each)
    }
}

fn read_csv(
    input: impl Read,
    path: &Path,
    pinned_records: Option<u64>,
    each: &(dyn Fn(Row) + Sync),
) -> Result<ReadStats> {
    let mut csv = csv::ReaderBuilder::new().from_reader(BufReader::with_capacity(1 << 20, input));
    let header = csv.byte_headers().with_context(|| format!("{}: reading the header", path.display()))?.clone();
    let col = |want: &str| {
        header
            .iter()
            .position(|h| h == want.as_bytes())
            .with_context(|| format!("{}: no {want} column (layout changed?)", path.display()))
    };
    let mut idx: Vec<usize> = COLUMNS.iter().map(|c| col(c)).collect::<Result<_>>()?;
    idx.push(col(REGISTRATION_STATUS)?);
    let need = idx.iter().copied().max().unwrap_or(0);
    let mut skipped = std::collections::BTreeMap::<Skip, u64>::new();
    let (mut read, mut rows) = (0u64, 0u64);
    let mut rec = csv::ByteRecord::new();
    loop {
        match csv.read_byte_record(&mut rec) {
            Ok(false) => break,
            Ok(true) => {}
            Err(e) => {
                let line = e.position().map(|p| p.line()).unwrap_or(0);
                bail!("{} line {line}: unreadable CSV record", path.display());
            }
        }
        read += 1;
        if rec.len() <= need {
            bail!("{} record {read}: {} fields, the header has {}", path.display(), rec.len(), header.len());
        }
        let fields: Vec<std::borrow::Cow<str>> = idx.iter().map(|&i| String::from_utf8_lossy(&rec[i])).collect();
        let fields: Vec<&str> = fields.iter().map(|s| s.as_ref()).collect();
        match to_row(&fields) {
            Ok(row) => {
                rows += 1;
                each(row);
            }
            Err(s) => *skipped.entry(s).or_default() += 1,
        }
    }
    util::ensure_some(read, "GLEIF LEI records")?;
    if let Some(want) = pinned_records
        && want != read
    {
        bail!("{}: {read} records where the pin says {want} (truncated or changed?)", path.display());
    }
    util::ensure_some(rows, "GLEIF LEI rows with an address")?;
    Ok(ReadStats {
        read,
        rows,
        skipped: skipped.into_iter().map(|(k, v)| (k.reason().to_string(), v)).collect(),
        files: 1,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A synthetic golden-copy CSV: the columns read, in another order, among others.
    pub(crate) fn csv_text(records: &[[&str; 15]]) -> String {
        let mut head: Vec<&str> = vec!["Entity.LegalAddress.FirstAddressLine", REGISTRATION_STATUS];
        head.extend(COLUMNS.iter().rev());
        head.push("Entity.HeadquartersAddress.MailRouting");
        let mut out = head.iter().map(|h| format!("\"{h}\"")).collect::<Vec<_>>().join(",") + "\n";
        for r in records {
            let mut f: Vec<&str> = vec!["1 Legal Way", r[14]];
            f.extend(r[..14].iter().rev());
            f.push("c/o Somebody");
            out += &(f.iter().map(|v| format!("\"{}\"", v.replace('"', "\"\""))).collect::<Vec<_>>().join(",") + "\n");
        }
        out
    }

    /// LEI, name, first line, number, unit, add1, add2, add3, city, region, country, postcode,
    /// category, entity status, registration status.
    pub(crate) fn entity<'a>(lei: &'a str, first: &'a str, city: &'a str, cc: &'a str) -> [&'a str; 15] {
        [lei, "Example GmbH", first, "", "", "", "", "", city, "", cc, "10115", "GENERAL", "ACTIVE", "ISSUED"]
    }

    #[test]
    fn street_lines() {
        let s = |lines: &[&str], n: Option<&str>| street(lines, n);
        assert_eq!(
            s(&["C/O CORPORATION SERVICE COMPANY", "251 LITTLE FALLS DRIVE", "", ""], None).unwrap(),
            "251 LITTLE FALLS DRIVE"
        );
        assert_eq!(
            s(&["c/o Corporation Service Company, 2595 Interstate Drive, Suite 103", "", "", ""], None).unwrap(),
            "2595 Interstate Drive, Suite 103"
        );
        assert_eq!(
            s(&["850 NEW BURTON ROAD SUITE 201", "c/o COGENCY GLOBAL INC.", "", ""], None).unwrap(),
            "850 NEW BURTON ROAD SUITE 201"
        );
        assert_eq!(s(&["251 Little Falls Drive c/o CSC", "", "", ""], None).unwrap(), "251 Little Falls Drive");
        assert_eq!(s(&["219", "MG Road", "", ""], None).unwrap(), "219 MG Road");
        assert_eq!(s(&["Calle Mayor", "", "", ""], Some("5")).unwrap(), "Calle Mayor 5");
        assert_eq!(s(&["Calle 25 de Mayo", "", "", ""], Some("25")).unwrap(), "Calle 25 de Mayo");
        assert_eq!(
            s(&["16 Great Queen Street, Covent Garden,", "", "", ""], None).unwrap(),
            "16 Great Queen Street, Covent Garden"
        );
        assert_eq!(s(&["PO Box 309, Ugland House", "", "", ""], None).unwrap(), "Ugland House");
        assert_eq!(s(&["PO Box 309", "", "", ""], None), Err(Skip::PoBoxOnly));
        assert_eq!(s(&["C/O Agent Ltd", "", "", ""], None), Err(Skip::CareOfOnly));
        assert_eq!(s(&["N/A", "", "", ""], None), Err(Skip::NoStreet));
        assert_eq!(region("US-DE").as_deref(), Some("DE"));
        assert_eq!(region("IT-MI").as_deref(), Some("MI"));
        assert_eq!(region("JP-13"), None);
        assert_eq!(region("GB-LND"), None);
        assert_eq!(region("Bavaria").as_deref(), Some("Bavaria"));
        assert_eq!(publish_id("2026-12-12 16:00:00").as_deref(), Some("20261212-1600"));
        assert!(is_publish_id("20261212-1600") && !is_publish_id("2026-12-12"));
    }

    #[test]
    fn maps_an_entity_and_filters() {
        let mut hq = entity("5299000000000000000A", "Breitenweg", "Bergisch Gladbach", "DE");
        hq[3] = "9";
        hq[4] = "3. OG";
        hq[9] = "DE-NW";
        hq[11] = "51429";
        let mut lapsed = entity("5299000000000000000B", "1 A St", "X", "DE");
        lapsed[14] = "LAPSED";
        let mut fund = entity("5299000000000000000C", "1 A St", "X", "DE");
        fund[12] = "FUND";
        let mut sole = entity("5299000000000000000D", "1 A St", "X", "DE");
        sole[12] = "SOLE_PROPRIETOR";
        let mut inactive = entity("5299000000000000000E", "1 A St", "X", "DE");
        inactive[13] = "INACTIVE";
        let mut nowhere = entity("5299000000000000000H", "1 A St", "", "DE");
        nowhere[11] = "";
        let records = [
            hq,
            lapsed,
            fund,
            sole,
            inactive,
            entity("5299000000000000000F", "PO Box 12", "X", "KY"),
            entity("5299000000000000000G", "C/O Agent Ltd", "X", "US"),
            nowhere,
            entity("5299000000000000000I", "Tel. +44 20 7946 0000", "X", "GB"),
            entity("5299000000000000000J", "1 \"Quoted\" Way, www.example.com", "X", "GB"),
            entity("5299000000000000000K", "12 Same Street", "Town", "IN"),
            entity("5299000000000000000L", "12 same street.", "TOWN", "IN"),
        ];
        let dir = std::env::temp_dir().join(format!("addrbench-lei-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("20000101-0000-gleif-goldencopy-lei2-golden-copy.csv");
        std::fs::write(&path, csv_text(&records)).unwrap();
        let rows = Mutex::new(Vec::new());
        let stats = read_path(&path, Some(records.len() as u64), &|r| rows.lock().unwrap().push(r)).unwrap();
        let rows = rows.into_inner().unwrap();
        assert_eq!((stats.read, stats.rows), (12, 3));
        let skipped: std::collections::HashMap<&str, u64> =
            stats.skipped.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        for (reason, n) in [
            ("not an issued LEI of an active entity", 2),
            ("fund", 1),
            ("sole proprietor", 1),
            ("only a po box", 1),
            ("only a care-of address", 1),
            ("no city or postcode", 1),
            ("phone number in address", 1),
            ("web or e-mail address in address", 1),
        ] {
            assert_eq!(skipped.get(reason).copied(), Some(n), "{reason}");
        }
        let r = &rows[0];
        assert_eq!(r.id, Row::make_id("lei", "5299000000000000000A"));
        assert_eq!((r.corpus.as_str(), r.source.as_str(), r.name.as_deref()), ("lei", "lei", Some("Example GmbH")));
        assert_eq!((r.street.as_str(), r.number.as_deref()), ("Breitenweg 9", Some("9")));
        assert_eq!(r.unit.as_deref(), Some("3. OG"));
        assert_eq!(r.city.as_deref(), Some("Bergisch Gladbach"));
        assert_eq!(r.region, None); // DE-NW: Germans write no Land in an address
        assert_eq!(r.postcode.as_deref(), Some("51429"));
        assert_eq!(r.country.as_deref(), Some("DE"));
        assert_eq!((r.lat, r.lon, r.full.as_deref()), (None, None, None));
        // The two at one address are both rows here; `sample` keeps one (see the sampler's test).
        assert_eq!(rows.iter().filter(|r| r.country.as_deref() == Some("IN")).count(), 2);

        // The same inside a zip, and a wrong record count is caught.
        let zip_path = dir.join("20000101-0000-gleif-goldencopy-lei2-golden-copy.csv.zip");
        let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        zip.start_file("20000101-0000-gleif-goldencopy-lei2-golden-copy.csv", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, csv_text(&records).as_bytes()).unwrap();
        zip.finish().unwrap();
        let n = std::sync::atomic::AtomicU64::new(0);
        let stats = read_path(&zip_path, None, &|_| {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        })
        .unwrap();
        assert_eq!((stats.rows, n.into_inner()), (3, 3));
        assert!(read_path(&zip_path, Some(13), &|_| {}).is_err());
        // `--from` the directory: both files name one publish.
        assert_eq!(id_in(&dir).as_deref(), Some("20000101-0000"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fetch_from_zip_or_csv_against_the_pin_then_one_row_per_address() {
        use crate::sample::{Caps, Filter, draw_capped};
        let root = std::env::temp_dir().join(format!("addrbench-lei-fetch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let copy = root.join("copy");
        std::fs::create_dir_all(&copy).unwrap();
        let id = "20000101-0000";
        let records = [
            entity("5299000000000000000K", "12 Same Street", "Town", "IN"),
            entity("5299000000000000000L", "12 same street.", "TOWN", "IN"),
            entity("5299000000000000000M", "C/O Agent, 7 Other Road", "Town", "IN"),
        ];
        let text = csv_text(&records);
        let csv_name = format!("{id}-gleif-goldencopy-lei2-golden-copy.csv");
        std::fs::write(copy.join(&csv_name), &text).unwrap();
        let zip_path = copy.join(zip_name(id));
        let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        zip.start_file(csv_name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        zip.finish().unwrap();
        let zip_body = std::fs::read(&zip_path).unwrap();
        let m = Manifest {
            latest: "http://127.0.0.1:0/latest".into(),
            default: id.into(),
            snapshot: vec![Publish {
                id: id.into(),
                url: "http://127.0.0.1:0/x.zip".into(),
                bytes: zip_body.len() as u64,
                sha256: util::sha256_hex(&zip_body),
                records: 3,
                csv: Some(CsvPin {
                    name: csv_name.clone(),
                    bytes: text.len() as u64,
                    sha256: util::sha256_hex(text.as_bytes()),
                }),
            }],
        };
        // The folder: the zip is taken (GLEIF's own file), checked and linked.
        let data = Data::new(Some(&root.join("data")));
        let snap = fetch(&data, &m, None, Some(&copy)).unwrap();
        assert!(snap.path.ends_with(zip_name(id)));
        assert_eq!(snap.sha256, m.snapshot[0].sha256);
        assert!(snap.path.symlink_metadata().unwrap().file_type().is_symlink());
        // One row per address by default: two of the three entities share one.
        let caps = Caps { source_share: 1.0, country_share: 1.0, per_address: crate::thresholds::MAX_PER_ADDRESS };
        let d = draw_capped(&Lei, &snap, &Filter::default(), 10, 1, &caps).unwrap();
        assert_eq!((d.funnel.eligible.rows, d.rows.len()), (3, 2));
        assert!(d.rows.iter().any(|r| r.street == "7 Other Road"));
        // The extracted CSV alone also does, checked against its own pin.
        let other = Data::new(Some(&root.join("other")));
        let snap = fetch(&other, &m, None, Some(&copy.join(&csv_name))).unwrap();
        assert!(snap.path.ends_with(&csv_name));
        // A copy that is not the pinned one is refused.
        let mut wrong =
            Manifest { latest: m.latest.clone(), default: id.into(), snapshot: vec![m.snapshot[0].clone()] };
        wrong.snapshot[0].sha256 = "0".repeat(64);
        assert!(fetch(&Data::new(Some(&root.join("third"))), &wrong, None, Some(&copy)).is_err());
        assert!(fetch(&data, &m, Some("19990101-0000"), None).is_err(), "an unpinned publish");
        let _ = std::fs::remove_dir_all(&root);
    }
}
