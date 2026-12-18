//! The `fsq` corpus: Foursquare Open Source Places, worldwide, Apache-2.0, with Foursquare's
//! own point as reference. Open: rows may be published, with Foursquare's LICENSE and NOTICE.
//!
//! A release is a set of GeoParquet files pinned one by one in `sources/fsq/manifest.toml`
//! (see `super::pin`). Only the columns used are read, one row group at a time, so memory
//! stays bounded whatever the release's size.
//!
//! Two passes. The first reads only ids and points: a place whose id appears twice (the
//! mirror's partition edges) is kept once, and a point shared by [`SHARED_PIN`] or more places
//! is a placeholder pin (a country's or city's centroid), not a reference. The second reads
//! the address columns and makes the rows; every row left out is counted by reason. Row
//! groups are spread over every core, read by position so one file serves several threads.
//! The sampler reads twice: its second read reuses the first pass and makes rows only of the
//! ids it chose ([`Source::read_wanted`]).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::clean::{self, value};
use super::pin::{self, Release};
use super::pq::{Group, Kind, for_each_group};
use super::{ReadStats, Snapshot, Source};
use crate::paths::Data;
use crate::row::Row;
use crate::util;

pub(crate) const MANIFEST: &str = include_str!("../../sources/fsq/manifest.toml");
pub const LICENSE: &str = include_str!("../../sources/fsq/LICENSE.txt");
pub const NOTICE: &str = include_str!("../../sources/fsq/NOTICE.txt");
/// Said beside Foursquare's NOTICE wherever rows are written out (Apache-2.0, section 4b).
pub const CHANGES: &str = "addrbench changed the Data: these rows were selected from Foursquare OS Places by \
     addrbench's filters and seeded sampling (see manifest.toml), and only some columns are kept. \
     In the values kept, runs of whitespace became one space, placeholders such as N/A were left \
     empty and country codes were upper-cased; nothing else was edited.\n";

/// A point shared by this many places or more is a placeholder, not a place's own point. Below
/// it, places that share a point are mostly the tenants of one building, which is a sound
/// reference for each of them. Measured on release 2025-02-06: distinct addresses per place are
/// about 0.5 up to 99 places a point, and 0.94 from 100 (a city's or country's centre). 50 is
/// where centre points start to show: India, known for them, has 1.2% of all places but 20% of
/// those on points shared by 50 to 99.
pub const SHARED_PIN: u32 = 50;
/// A street longer than this is several things run together.
const STREET_MAX_CHARS: usize = 200;

/// The columns this reader uses (Foursquare's names; Fused kept them). The first pass reads the
/// first three.
const COLUMNS: [(&str, Kind); 11] = [
    ("fsq_place_id", Kind::Text),
    ("latitude", Kind::Double),
    ("longitude", Kind::Double),
    ("name", Kind::Text),
    ("address", Kind::Text),
    ("locality", Kind::Text),
    ("region", Kind::Text),
    ("postcode", Kind::Text),
    ("po_box", Kind::Text),
    ("country", Kind::Text),
    ("date_closed", Kind::Text),
];
const ID: usize = 0;
const LAT: usize = 1;
const LON: usize = 2;
const NAME: usize = 3;
const ADDRESS: usize = 4;
const LOCALITY: usize = 5;
const REGION: usize = 6;
const POSTCODE: usize = 7;
const PO_BOX: usize = 8;
const COUNTRY: usize = 9;
const CLOSED: usize = 10;

pub struct Fsq;

impl Source for Fsq {
    fn name(&self) -> &'static str {
        "fsq"
    }
    fn title(&self) -> &'static str {
        "Foursquare Open Source Places"
    }
    fn class(&self) -> &'static str {
        "open"
    }
    fn reference(&self) -> &'static str {
        "publisher"
    }
    fn worldwide(&self) -> bool {
        true
    }
    fn source_cap(&self) -> bool {
        true
    }
    fn notices(&self) -> &'static [(&'static str, &'static str)] {
        &[("LICENSE.txt", LICENSE), ("NOTICE.txt", NOTICE), ("CHANGES.txt", CHANGES)]
    }
    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
        fetch(data, &manifest(), snapshot, from)
    }
    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
        let (files, pinned) = pin::release_files("fsq", &manifest().snapshot, snap)?;
        read_files(&files, pinned, each)
    }
    fn read_wanted(
        &self,
        snap: &Snapshot,
        want: &(dyn Fn(&str) -> bool + Sync),
        each: &(dyn Fn(Row) + Sync),
    ) -> Result<ReadStats> {
        let (files, pinned) = pin::release_files("fsq", &manifest().snapshot, snap)?;
        read_files_wanted(&files, pinned, Some(want), each)
    }
}

// ---------------------------------------------------------------------------------------------
// The manifest and fetch

#[derive(Deserialize)]
struct Manifest {
    default: String,
    #[serde(default)]
    snapshot: Vec<Release>,
}

fn manifest() -> Manifest {
    toml::from_str(MANIFEST).expect("sources/fsq/manifest.toml is valid")
}

fn fetch(data: &Data, m: &Manifest, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
    pin::fetch_release(data, "fsq", "Foursquare OS Places", &m.snapshot, snapshot.unwrap_or(&m.default), from)
}

// ---------------------------------------------------------------------------------------------
// Pass 1: repeated ids and shared points

fn id_hash(id: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// A point to the centimetre, as one number.
fn point_key(lat: f64, lon: f64) -> u64 {
    let la = ((lat + 90.0) * 1e7).round() as u64;
    let lo = ((lon + 180.0) * 1e7).round() as u64;
    (la << 32) | lo
}

fn valid_point(lat: Option<f64>, lon: Option<f64>) -> Option<(f64, f64)> {
    let (lat, lon) = (lat?, lon?);
    (lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
        && (lat, lon) != (0.0, 0.0))
        .then_some((lat, lon))
}

/// What the first pass finds.
struct Prepass {
    /// Records in every file.
    records: u64,
    /// For an id seen more than once: the one position (file << 40 | row) whose row is kept.
    keep: HashMap<u64, u64>,
    /// Points shared by [`SHARED_PIN`] or more places.
    shared: HashSet<u64>,
}

fn prepass(files: &[PathBuf]) -> Result<Prepass> {
    let ids: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
    let points: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    for_each_group(files, &COLUMNS[..3], None, &|fi, first, g| {
        let mut my_ids = Vec::with_capacity(g.rows);
        let mut my_points = Vec::with_capacity(g.rows);
        for i in 0..g.rows {
            let pos = ((fi as u64) << 40) | (first + i as u64);
            if let Some(id) = g.s(ID, i) {
                my_ids.push((id_hash(id), pos));
            }
            if let Some((lat, lon)) = valid_point(g.d(LAT, i), g.d(LON, i)) {
                my_points.push(point_key(lat, lon));
            }
        }
        ids.lock().unwrap().extend(my_ids);
        points.lock().unwrap().extend(my_points);
        Ok(())
    })?;
    let mut ids = ids.into_inner().unwrap();
    let mut points = points.into_inner().unwrap();
    let records = ids.len() as u64;
    ids.sort_unstable();
    let mut keep = HashMap::new();
    for run in ids.chunk_by(|a, b| a.0 == b.0).filter(|r| r.len() > 1) {
        keep.insert(run[0].0, run[0].1);
    }
    drop(ids);
    points.sort_unstable();
    let shared = points.chunk_by(|a, b| a == b).filter(|r| r.len() >= SHARED_PIN as usize).map(|r| r[0]).collect();
    Ok(Prepass { records, keep, shared })
}

// ---------------------------------------------------------------------------------------------
// Pass 2: rows

/// Why a record is not a row.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Skip {
    NoId,
    RepeatedId,
    Closed,
    NoPoint,
    NoStreet,
    PlaceholderStreet,
    PoBox,
    NoCountry,
    NoCityOrPostcode,
    NoLetters,
    StreetIsCity,
    StreetIsPostcode,
    Phone,
    WebAddress,
    CareOf,
    TooLong,
    NoNumber,
    SharedPin,
}

impl Skip {
    fn reason(self) -> String {
        let s = match self {
            Skip::NoId => "no id",
            Skip::RepeatedId => "id seen before",
            Skip::Closed => "closed",
            Skip::NoPoint => "no point",
            Skip::NoStreet => "no street",
            Skip::PlaceholderStreet => "street is a placeholder",
            Skip::PoBox => "po box",
            Skip::NoCountry => "no country",
            Skip::NoCityOrPostcode => "no city or postcode",
            Skip::NoLetters => "street has no letters",
            Skip::StreetIsCity => "street is the city",
            Skip::StreetIsPostcode => "street is the postcode",
            Skip::Phone => "phone number in street",
            Skip::WebAddress => "web or e-mail address in street",
            Skip::CareOf => "care-of in street",
            Skip::TooLong => "street over 200 characters",
            Skip::NoNumber => "street has no number",
            Skip::SharedPin => return format!("point shared by {SHARED_PIN} or more places"),
        };
        s.to_string()
    }
}

/// One record to a row, or the reason it is left out.
fn to_row(g: &Group, i: usize, pos: u64, pre: &Prepass) -> std::result::Result<Row, Skip> {
    let id = g.s(ID, i).map(str::trim).filter(|s| !s.is_empty()).ok_or(Skip::NoId)?;
    if pre.keep.get(&id_hash(id)).is_some_and(|&k| k != pos) {
        return Err(Skip::RepeatedId);
    }
    if g.s(CLOSED, i).is_some_and(|d| !d.trim().is_empty()) {
        return Err(Skip::Closed);
    }
    let (lat, lon) = valid_point(g.d(LAT, i), g.d(LON, i)).ok_or(Skip::NoPoint)?;
    let raw = g.s(ADDRESS, i).map(str::trim).filter(|s| !s.is_empty()).ok_or(Skip::NoStreet)?;
    let street = value(raw).ok_or(Skip::PlaceholderStreet)?;
    if g.s(PO_BOX, i).and_then(value).is_some() || clean::has_po_box(&street) {
        return Err(Skip::PoBox);
    }
    let country = g.s(COUNTRY, i).and_then(value).map(|c| c.to_uppercase()).ok_or(Skip::NoCountry)?;
    let city = g.s(LOCALITY, i).and_then(value);
    let postcode = g.s(POSTCODE, i).and_then(value);
    if city.is_none() && postcode.is_none() {
        return Err(Skip::NoCityOrPostcode);
    }
    if !clean::has_letter(&street) {
        return Err(Skip::NoLetters);
    }
    let n = clean::norm(&street);
    if city.as_deref().is_some_and(|c| clean::norm(c) == n) {
        return Err(Skip::StreetIsCity);
    }
    if postcode.as_deref().is_some_and(|p| clean::norm(p) == n) {
        return Err(Skip::StreetIsPostcode);
    }
    if clean::has_phone(&street) {
        return Err(Skip::Phone);
    }
    if clean::has_url(&street) {
        return Err(Skip::WebAddress);
    }
    if clean::has_care_of(&street) {
        return Err(Skip::CareOf);
    }
    if street.chars().count() > STREET_MAX_CHARS {
        return Err(Skip::TooLong);
    }
    if !clean::has_digit(&street) {
        return Err(Skip::NoNumber);
    }
    if pre.shared.contains(&point_key(lat, lon)) {
        return Err(Skip::SharedPin);
    }
    let place = city.as_deref().map(clean::norm).filter(|c| !c.is_empty()).unwrap_or_else(|| "-".into());
    Ok(Row {
        id: Row::make_id("fsq", id),
        corpus: "fsq".into(),
        source: format!("{country}/{place}"),
        source_id: id.to_string(),
        name: g.s(NAME, i).and_then(value),
        street,
        number: None,
        unit: None,
        city,
        region: g.s(REGION, i).and_then(value),
        postcode,
        country: Some(country),
        full: None,
        lat: Some(lat),
        lon: Some(lon),
    })
}

/// Read a release's files: rows with a usable address and point go to `each`.
pub fn read_files(files: &[PathBuf], pinned_records: Option<u64>, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
    read_files_wanted(files, pinned_records, None, each)
}

/// The first pass's findings for the files last read (by path, size and modification time),
/// so that a second read in the same process (the sampler reads twice) does not repeat it.
/// Nothing is kept between runs.
type FilesKey = Vec<(PathBuf, u64, Option<std::time::SystemTime>)>;
static LAST_PREPASS: Mutex<Option<(FilesKey, std::sync::Arc<Prepass>)>> = Mutex::new(None);

fn prepass_once(files: &[PathBuf]) -> Result<std::sync::Arc<Prepass>> {
    let key: FilesKey = files
        .iter()
        .map(|f| {
            let m = std::fs::metadata(f).ok();
            (f.clone(), m.as_ref().map_or(0, |m| m.len()), m.and_then(|m| m.modified().ok()))
        })
        .collect();
    let mut last = LAST_PREPASS.lock().unwrap();
    if let Some((k, pre)) = last.as_ref()
        && *k == key
    {
        return Ok(pre.clone());
    }
    let pre = std::sync::Arc::new(prepass(files)?);
    *last = Some((key, pre.clone()));
    Ok(pre)
}

/// [`read_files`], making rows only of the records whose id `want` accepts (every record is
/// still counted). Skip counts then cover only those records.
pub fn read_files_wanted(
    files: &[PathBuf],
    pinned_records: Option<u64>,
    want: Option<&(dyn Fn(&str) -> bool + Sync)>,
    each: &(dyn Fn(Row) + Sync),
) -> Result<ReadStats> {
    util::ensure_some(files.len() as u64, "Foursquare OS Places files")?;
    let pre = prepass_once(files)?;
    let pre = &*pre;
    util::ensure_some(pre.records, "Foursquare OS Places records")?;
    if let Some(want) = pinned_records
        && want != pre.records
    {
        bail!("Foursquare OS Places: {} records read where the pin says {want} (truncated or changed?)", pre.records);
    }
    let wanted_id = |g: &Group, i: usize| want.is_none_or(|w| g.s(ID, i).is_some_and(|id| w(id.trim())));
    let any_wanted = |g: &Group| (0..g.rows).any(|i| wanted_id(g, i));
    let counts: Mutex<(u64, u64, HashMap<Skip, u64>)> = Mutex::new((0, 0, HashMap::new()));
    let group_wanted: Option<&(dyn Fn(&Group) -> bool + Sync)> = if want.is_some() { Some(&any_wanted) } else { None };
    for_each_group(files, &COLUMNS, group_wanted, &|fi, first, g| {
        let (mut read, mut rows, mut skipped) = (0u64, 0u64, HashMap::<Skip, u64>::new());
        for i in 0..g.rows {
            read += 1;
            if !wanted_id(g, i) {
                continue;
            }
            match to_row(g, i, ((fi as u64) << 40) | (first + i as u64), pre) {
                Ok(row) => {
                    rows += 1;
                    each(row);
                }
                Err(s) => *skipped.entry(s).or_default() += 1,
            }
        }
        let mut c = counts.lock().unwrap();
        c.0 += read;
        c.1 += rows;
        for (k, v) in skipped {
            *c.2.entry(k).or_default() += v;
        }
        Ok(())
    })?;
    let (read, rows, skipped) = counts.into_inner().unwrap();
    if read != pre.records {
        bail!("Foursquare OS Places: {read} records on the second pass, {} on the first", pre.records);
    }
    util::ensure_some(rows, "Foursquare OS Places rows with an address")?;
    let mut skipped: Vec<(Skip, u64)> = skipped.into_iter().collect();
    skipped.sort();
    Ok(ReadStats {
        read,
        rows,
        skipped: skipped.into_iter().map(|(k, v)| (k.reason(), v)).collect(),
        files: files.len() as u64,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use parquet::data_type::{ByteArray, ByteArrayType, DoubleType};
    use parquet::file::properties::WriterProperties;
    use parquet::file::writer::SerializedFileWriter;
    use parquet::schema::parser::parse_message_type;
    use std::fs::File;
    use std::sync::Arc;

    /// One synthetic place: id, name, lat, lon, address, locality, region, postcode, po_box,
    /// country, date_closed.
    pub(crate) type Place<'a> = (
        &'a str,
        Option<&'a str>,
        f64,
        f64,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
    );

    /// Write `groups` (one row group each) to a GeoParquet-shaped file with Foursquare's
    /// columns, plus one it does not read.
    pub(crate) fn write_parquet(path: &Path, groups: &[Vec<Place>]) {
        let schema = Arc::new(
            parse_message_type(
                "message schema {
                    REQUIRED BYTE_ARRAY fsq_place_id (UTF8);
                    OPTIONAL BYTE_ARRAY name (UTF8);
                    OPTIONAL DOUBLE latitude;
                    OPTIONAL DOUBLE longitude;
                    OPTIONAL BYTE_ARRAY address (UTF8);
                    OPTIONAL BYTE_ARRAY locality (UTF8);
                    OPTIONAL BYTE_ARRAY region (UTF8);
                    OPTIONAL BYTE_ARRAY postcode (UTF8);
                    OPTIONAL BYTE_ARRAY po_box (UTF8);
                    OPTIONAL BYTE_ARRAY country (UTF8);
                    OPTIONAL BYTE_ARRAY date_closed (UTF8);
                    OPTIONAL BYTE_ARRAY tel (UTF8);
                }",
            )
            .unwrap(),
        );
        let props = Arc::new(WriterProperties::builder().build());
        let mut w = SerializedFileWriter::new(File::create(path).unwrap(), schema, props).unwrap();
        for places in groups {
            let mut rg = w.next_row_group().unwrap();
            let mut col = 0;
            while let Some(mut c) = rg.next_column().unwrap() {
                let strings = |f: &dyn Fn(&Place) -> Option<String>| -> (Vec<ByteArray>, Vec<i16>) {
                    let vals: Vec<Option<String>> = places.iter().map(f).collect();
                    let defs = vals.iter().map(|v| i16::from(v.is_some())).collect();
                    (vals.into_iter().flatten().map(|s| ByteArray::from(s.as_str())).collect(), defs)
                };
                let s = |o: Option<&str>| o.map(String::from);
                match col {
                    0 => {
                        let v: Vec<ByteArray> = places.iter().map(|p| ByteArray::from(p.0)).collect();
                        c.typed::<ByteArrayType>().write_batch(&v, None, None).unwrap();
                    }
                    2 | 3 => {
                        let v: Vec<f64> = places.iter().map(|p| if col == 2 { p.2 } else { p.3 }).collect();
                        c.typed::<DoubleType>().write_batch(&v, Some(&vec![1; v.len()]), None).unwrap();
                    }
                    _ => {
                        let (v, d) = match col {
                            1 => strings(&|p| s(p.1)),
                            4 => strings(&|p| s(p.4)),
                            5 => strings(&|p| s(p.5)),
                            6 => strings(&|p| s(p.6)),
                            7 => strings(&|p| s(p.7)),
                            8 => strings(&|p| s(p.8)),
                            9 => strings(&|p| s(p.9)),
                            10 => strings(&|p| s(p.10)),
                            _ => strings(&|_| Some("+1 555 0100".into())),
                        };
                        c.typed::<ByteArrayType>().write_batch(&v, Some(&d), None).unwrap();
                    }
                }
                c.close().unwrap();
                col += 1;
            }
            rg.close().unwrap();
        }
        w.close().unwrap();
    }

    /// A good place in country `cc` at a point of its own.
    pub(crate) fn good<'a>(id: &'a str, n: f64, cc: &'a str) -> Place<'a> {
        (
            id,
            Some("Example Bakery"),
            10.0 + n / 1000.0,
            20.0 + n / 1000.0,
            Some("12 Sample Street"),
            Some("Testville"),
            Some("Region"),
            Some("12345"),
            None,
            Some(cc),
            None,
        )
    }

    fn read(files: &[PathBuf]) -> (ReadStats, Vec<Row>) {
        let rows = Mutex::new(Vec::new());
        let stats = read_files(files, None, &|r| rows.lock().unwrap().push(r)).unwrap();
        let mut rows = rows.into_inner().unwrap();
        rows.sort_by(|a, b| a.source_id.cmp(&b.source_id));
        (stats, rows)
    }

    #[test]
    fn maps_a_place_and_filters_the_junk() {
        let dir = std::env::temp_dir().join(format!("addrbench-fsq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ids: Vec<String> = (0..SHARED_PIN * 2).map(|i| format!("p{i:03}")).collect();
        let mut a = vec![
            (
                "jp1",
                Some("オレンジランチ"),
                35.1679,
                136.91579,
                Some(" 新栄１丁目９−２７ "),
                Some("名古屋市中区"),
                Some("愛知県"),
                Some("460-0007"),
                None,
                Some("jp"),
                None,
            ),
            ("closed", None, 1.0, 1.0, Some("1 A St"), Some("Exton"), None, None, None, Some("US"), Some("2020-01-01")),
            ("nostreet", None, 1.1, 1.1, None, Some("Exton"), None, None, None, Some("US"), None),
            ("na", None, 1.2, 1.2, Some("N/A"), Some("Exton"), None, None, None, Some("US"), None),
            ("pobox", None, 1.3, 1.3, Some("PO Box 12"), Some("Exton"), None, None, None, Some("US"), None),
            ("pobox2", None, 1.4, 1.4, Some("3 Main St"), Some("X"), None, None, Some("44"), Some("US"), None),
            ("nocity", None, 1.5, 1.5, Some("3 Main St"), None, None, None, None, Some("US"), None),
            ("digits", None, 1.6, 1.6, Some("2413"), Some("Exton"), None, None, None, Some("US"), None),
            ("iscity", None, 1.7, 1.7, Some("Kuala Lumpur"), Some("kuala lumpur"), None, None, None, Some("MY"), None),
            (
                "phone",
                None,
                1.8,
                1.8,
                Some("359 Highway 335(307) 672-0601"),
                Some("Exton"),
                None,
                None,
                None,
                Some("US"),
                None,
            ),
            ("url", None, 1.9, 1.9, Some("www.example.com 5"), Some("Exton"), None, None, None, Some("US"), None),
            ("nonum", None, 2.0, 2.0, Some("Am Sportplatz"), Some("Lalendorf"), None, None, None, Some("DE"), None),
            ("zero", None, 0.0, 0.0, Some("3 Main St"), Some("Exton"), None, None, None, Some("US"), None),
            ("dup", None, 2.1, 2.1, Some("3 Main St"), Some("Exton"), None, None, None, Some("US"), None),
        ];
        // A placeholder pin: SHARED_PIN places on one point; one fewer elsewhere is a building.
        for (i, id) in ids.iter().enumerate().take(2 * SHARED_PIN as usize - 1) {
            let at = if (i as u32) < SHARED_PIN { 39.034595 } else { 50.5 };
            a.push((id, None, at, 35.24427, Some("5 Hill Rd"), Some("Y"), None, None, None, Some("TR"), None));
        }
        let b = vec![("dup", None, 2.1, 2.1, Some("3 Main St"), Some("Exton"), None, None, None, Some("US"), None)];
        let (f1, f2) = (dir.join("0.parquet"), dir.join("1.parquet"));
        write_parquet(&f1, &[a[..5].to_vec(), a[5..].to_vec()]);
        write_parquet(&f2, &[b]);
        let (stats, rows) = read(&[f1.clone(), f2.clone()]);
        let total = 14 + 2 * SHARED_PIN as u64 - 1 + 1;
        assert_eq!(stats.read, total);
        assert_eq!(stats.rows + stats.skipped.iter().map(|(_, n)| n).sum::<u64>(), stats.read);
        let skipped: HashMap<&str, u64> = stats.skipped.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        for (reason, n) in [
            ("closed", 1),
            ("no street", 1),
            ("street is a placeholder", 1),
            ("po box", 2),
            ("no city or postcode", 1),
            ("street has no letters", 1),
            ("street is the city", 1),
            ("phone number in street", 1),
            ("web or e-mail address in street", 1),
            ("street has no number", 1),
            ("no point", 1),
            ("id seen before", 1),
        ] {
            assert_eq!(skipped.get(reason).copied(), Some(n), "{reason}");
        }
        assert_eq!(skipped[format!("point shared by {SHARED_PIN} or more places").as_str()], SHARED_PIN as u64);
        // The rows: jp1, dup (once), and the building's 24 tenants.
        assert_eq!(rows.len(), 2 + SHARED_PIN as usize - 1);
        let jp = rows.iter().find(|r| r.source_id == "jp1").unwrap();
        assert_eq!(jp.id, Row::make_id("fsq", "jp1"));
        assert_eq!((jp.corpus.as_str(), jp.source.as_str()), ("fsq", "JP/名古屋市中区"));
        assert_eq!(jp.street, "新栄１丁目９−２７");
        assert_eq!((jp.unit.as_deref(), jp.full.as_deref()), (None, None));
        assert_eq!(jp.city.as_deref(), Some("名古屋市中区"));
        assert_eq!(jp.region.as_deref(), Some("愛知県"));
        assert_eq!(jp.postcode.as_deref(), Some("460-0007"));
        assert_eq!(jp.country.as_deref(), Some("JP"));
        assert_eq!(jp.name.as_deref(), Some("オレンジランチ"));
        assert_eq!(jp.reference(), Some((35.1679, 136.91579)));
        assert_eq!(rows.iter().filter(|r| r.source_id == "dup").count(), 1);
        // Reading only some ids: the same rows for those, every record still counted.
        let some = Mutex::new(Vec::new());
        let want = |id: &str| id == "jp1" || id == "dup" || id == "nope";
        let s2 =
            read_files_wanted(&[f1.clone(), f2.clone()], None, Some(&want), &|r| some.lock().unwrap().push(r)).unwrap();
        let mut some = some.into_inner().unwrap();
        some.sort_by(|a, b| a.source_id.cmp(&b.source_id));
        let expect: Vec<&Row> = rows.iter().filter(|r| want(&r.source_id)).collect();
        assert_eq!(s2.read, total);
        assert_eq!(serde_json::to_string(&some).unwrap(), serde_json::to_string(&expect).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fetch_from_checks_pins_records_in_place_and_samples_by_country() {
        use crate::sample::{Caps, Filter, draw_capped};
        let root = std::env::temp_dir().join(format!("addrbench-fsq-fetch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let copy = root.join("copy/places");
        std::fs::create_dir_all(&copy).unwrap();
        // 60 places in the US, 20 in Japan, 20 in Germany, each in one of 10 cities.
        let ids: Vec<String> = (0..100).map(|i| format!("id{i:03}")).collect();
        let places: Vec<Place> =
            ids.iter().enumerate().map(|(i, id)| good(id, i as f64, ["US", "US", "US", "JP", "DE"][i % 5])).collect();
        write_parquet(&copy.join("0.parquet"), &[places[..50].to_vec()]);
        write_parquet(&copy.join("1.parquet"), &[places[50..80].to_vec(), places[80..].to_vec()]);
        let pinned = |name: &str| {
            let body = std::fs::read(copy.join(name)).unwrap();
            pin::PinnedFile {
                name: format!("places/{name}"),
                bytes: body.len() as u64,
                sha256: util::sha256_hex(&body),
            }
        };
        let m = Manifest {
            default: "t".into(),
            snapshot: vec![Release {
                id: "t".into(),
                url: "http://127.0.0.1:0/{file}".into(),
                records: Some(100),
                files: vec![pinned("0.parquet"), pinned("1.parquet")],
            }],
        };
        let data = Data::new(Some(&root.join("data")));
        let snap = fetch(&data, &m, None, Some(&root.join("copy"))).unwrap();
        let linked = data.downloads("fsq", "t").join("places/1.parquet");
        assert!(linked.symlink_metadata().unwrap().file_type().is_symlink(), "recorded in place, not copied");
        assert_eq!(snap.bytes, m.snapshot[0].files.iter().map(|f| f.bytes).sum::<u64>());
        // Fetched again: the record is reused after re-hashing.
        assert_eq!(fetch(&data, &m, None, None).unwrap().sha256, snap.sha256);
        assert!(fetch(&data, &m, Some("2099-01-01"), None).is_err(), "an unpinned release");

        // Sampled with a 30% country limit: the US gives 30 of 100 rows, Japan and Germany 20 each.
        let filter = Filter { need_reference: true, ..Default::default() };
        let caps = Caps { source_share: 1.0, country_share: 0.3, per_address: 0 };
        let d = draw_capped(&Fsq, &snap, &filter, 100, 1, &caps).unwrap();
        assert_eq!(d.stats.read, 100);
        assert_eq!(d.rows.len(), 70);
        assert_eq!(d.rows.iter().filter(|r| r.country.as_deref() == Some("US")).count(), 30);
        assert_eq!(d.funnel.within_cap, 70);
        assert!(d.rows.iter().all(|r| r.source.ends_with("/testville")));

        // A copy that differs from the pins is refused; a recorded file that changed is caught.
        let mut wrong = Manifest { default: "t".into(), snapshot: vec![m.snapshot[0].clone()] };
        wrong.snapshot[0].files[0].sha256 = "0".repeat(64);
        let other = Data::new(Some(&root.join("other")));
        assert!(fetch(&other, &wrong, None, Some(&root.join("copy"))).is_err());
        std::fs::write(copy.join("0.parquet"), b"changed").unwrap();
        assert!(fetch(&data, &m, None, None).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
