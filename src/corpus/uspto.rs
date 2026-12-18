//! The `uspto` corpus: the addresses of trademark owners at the US Patent and
//! Trademark Office, worldwide: applicants, registrants and later owners, companies and people
//! alike (an owner's address is public record). A US government work, public domain: open, rows
//! may be published. No reference point: systems are compared by agreement, as for `lei`.
//!
//! A snapshot is a copy of USPTO's trademark case files as Parquet (Hugging Face
//! `illeatmyhat/uspto-trademarks`, at one commit), pinned file by file in
//! `sources/uspto/manifest.toml`. Two tables are read: `owner` (one record per owner of a
//! filing, 36 million) for the addresses, and `case_file` for each filing's date. Only owners of
//! filings made since [`FILED_SINCE`] are kept: older addresses are likelier gone or renamed.
//!
//! The data's own faults, handled here: the country code is sometimes the owner's nationality
//! where the address is American (`145 Grau Dr, Fremont, CA 94536` filed under India), so an
//! address with a US state and a ZIP code is American whatever its country code says; the
//! street can be on either line, or across both, with a suite or a mail stop on the other; and a
//! European address can put `20354 Hamburg` on its second line with no city.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Result, bail};
use regex::Regex;
use serde::Deserialize;

use super::clean::{self, value};
use super::pin::{self, Release};
use super::pq::{Group, Kind, for_each_group};
use super::{ReadStats, Snapshot, Source};
use crate::paths::Data;
use crate::row::Row;
use crate::util;

const MANIFEST: &str = include_str!("../../sources/uspto/manifest.toml");
/// Owners of filings made on or after this day are kept, in days since 1970-01-01: 2000-01-01.
pub const FILED_SINCE: i32 = 10_957;
/// A street longer than this is several things run together.
const STREET_MAX_CHARS: usize = 200;

/// The owner table's columns read, the serial number first.
const OWNER: [(&str, Kind); 10] = [
    ("serial_no", Kind::Text),
    ("own_seq", Kind::Int),
    ("own_type_cd", Kind::Text),
    ("own_name", Kind::Text),
    ("own_addr_1", Kind::Text),
    ("own_addr_2", Kind::Text),
    ("own_addr_city", Kind::Text),
    ("own_addr_state_cd", Kind::Text),
    ("own_addr_postal", Kind::Text),
    ("own_addr_country_cd", Kind::Text),
];
const SERIAL: usize = 0;
const SEQ: usize = 1;
const TYPE: usize = 2;
const NAME: usize = 3;
const ADDR_1: usize = 4;
const ADDR_2: usize = 5;
const CITY: usize = 6;
const STATE: usize = 7;
const POSTAL: usize = 8;
const COUNTRY: usize = 9;
/// The case-file table's columns read.
const CASE: [(&str, Kind); 2] = [("serial_no", Kind::Text), ("filing_dt", Kind::Int)];

/// The 50 states and DC: with a ZIP code, the address is in the United States.
const US_STATES: [&str; 51] = [
    "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA", "KS", "KY", "LA", "ME",
    "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ", "NM", "NY", "NC", "ND", "OH", "OK", "OR", "PA",
    "RI", "SC", "SD", "TN", "TX", "UT", "VT", "VA", "WA", "WV", "WI", "WY", "DC",
];
/// Countries whose written addresses carry the state or province code USPTO records.
const REGION_COUNTRIES: [&str; 3] = ["US", "CA", "AU"];

pub struct Uspto;

impl Source for Uspto {
    fn name(&self) -> &'static str {
        "uspto"
    }
    fn title(&self) -> &'static str {
        "USPTO trademark owners"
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
    /// The code is often the owner's nationality, not where the address is (a Melbourne address
    /// coded NZ, Monaco ones coded GB and FR): answers' countries are not scored against it.
    fn country_scored(&self) -> bool {
        false
    }
    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
        let m = manifest();
        pin::fetch_release(data, "uspto", "USPTO trademarks", &m.snapshot, snapshot.unwrap_or(&m.default), from)
    }
    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
        let (files, pinned) = pin::release_files("uspto", &manifest().snapshot, snap)?;
        read_files(&files, pinned, each)
    }
}

#[derive(Deserialize)]
struct Manifest {
    default: String,
    #[serde(default)]
    snapshot: Vec<Release>,
}

fn manifest() -> Manifest {
    toml::from_str(MANIFEST).expect("sources/uspto/manifest.toml is valid")
}

// ---------------------------------------------------------------------------------------------
// Filing dates

/// Serial numbers of the filings made since [`FILED_SINCE`], sorted. Kept for the files last
/// read (by path, size and modification time): the sampler reads twice.
type FilesKey = Vec<(PathBuf, u64, Option<std::time::SystemTime>)>;
static LAST_RECENT: Mutex<Option<(FilesKey, std::sync::Arc<Vec<u64>>)>> = Mutex::new(None);

fn recent_serials(case_files: &[PathBuf]) -> Result<std::sync::Arc<Vec<u64>>> {
    let key: FilesKey = case_files
        .iter()
        .map(|f| {
            let m = std::fs::metadata(f).ok();
            (f.clone(), m.as_ref().map_or(0, |m| m.len()), m.and_then(|m| m.modified().ok()))
        })
        .collect();
    let mut last = LAST_RECENT.lock().unwrap();
    if let Some((k, v)) = last.as_ref()
        && *k == key
    {
        return Ok(v.clone());
    }
    let out: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    for_each_group(case_files, &CASE, None, &|_, _, g| {
        let mine: Vec<u64> = (0..g.rows)
            .filter(|&i| g.i(1, i).is_some_and(|d| d >= FILED_SINCE))
            .filter_map(|i| serial(g.s(0, i)?))
            .collect();
        out.lock().unwrap().extend(mine);
        Ok(())
    })?;
    let mut v = out.into_inner().unwrap();
    v.sort_unstable();
    v.dedup();
    util::ensure_some(v.len() as u64, "USPTO filings since 2000")?;
    let v = std::sync::Arc::new(v);
    *last = Some((key, v.clone()));
    Ok(v)
}

/// A serial number as a number (they are eight digits).
fn serial(s: &str) -> Option<u64> {
    s.trim().parse().ok()
}

// ---------------------------------------------------------------------------------------------
// Rows

/// Why a record is not a row.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Skip {
    NoSerial,
    FiledBefore,
    NoCountry,
    MilitaryPost,
    CareOfOnly,
    PoBoxOnly,
    NoStreet,
    Phone,
    WebAddress,
    NoLetters,
    NoNumber,
    TooLong,
    NoCityOrPostcode,
}

impl Skip {
    fn reason(self) -> &'static str {
        match self {
            Skip::NoSerial => "no serial number",
            Skip::FiledBefore => "filed before 2000 (or no filing date)",
            Skip::NoCountry => "no country, or no current one",
            Skip::MilitaryPost => "military post office",
            Skip::CareOfOnly => "only a care-of address",
            Skip::PoBoxOnly => "only a po box",
            Skip::NoStreet => "no street",
            Skip::Phone => "phone number in street",
            Skip::WebAddress => "web or e-mail address in street",
            Skip::NoLetters => "street has no letters",
            Skip::NoNumber => "street has no number",
            Skip::TooLong => "street over 200 characters",
            Skip::NoCityOrPostcode => "no city or postcode",
        }
    }
}

/// A line that is only a unit or a mail stop: `Suite 273`, `Mail Stop 0485, OGC`, `#4`.
static UNIT_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:suite|ste\.?|apt\.?|apartment|unit|floor|fl\.?|room|rm\.?|mail\s*stop|m/?s|mail\s*code|#)\s*[\w-]+(?:\s*,\s*\w+)?$",
    )
    .unwrap()
});
/// A line that is a postcode and city, with no street: `20354 Hamburg`, `F-75005 Paris`.
static POSTCODE_CITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[A-Z]{1,2}-)?(\d{4,5})\s+([^\W\d_](?:[^\W\d_]|[ .'-])*)$").unwrap());
static ZIP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{5}(?:-?\d{4})?$").unwrap());
/// A label before a postcode's digits: `CEP22471`, `C.P.14060`, `CH 9100`, `D-70176`.
static POSTCODE_LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:cep|c\.?\s?p|[a-z]{1,3})[\s.:-]*(\d[\d\s-]*)$").unwrap());
/// Dutch postcode letters left at the start of the city (`7521` and `PR Enschede`).
static NL_LETTERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([A-Z]{2})\s+(\S.*)$").unwrap());
/// Countries whose postcodes start with letters of their own: never take those off.
const LETTER_POSTCODES: [&str; 11] = ["GB", "CA", "IE", "MT", "BN", "AR", "GG", "JE", "IM", "KY", "SZ"];

/// Text as UTF-8 that was read as Latin-1 and written again (`MalmÃ¶`) put back (`Malmö`):
/// when every character fits a byte and those bytes are UTF-8.
fn unmangle(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains(['Ã', 'Â']) || s.chars().any(|c| c as u32 > 0xFF) {
        return s.into();
    }
    let bytes: Vec<u8> = s.chars().map(|c| c as u8).collect();
    String::from_utf8(bytes).map_or(s.into(), Into::into)
}

/// Column `col` of row `i`, mended, trimmed and whitespace collapsed; a placeholder as `None`.
fn text(g: &Group, col: usize, i: usize) -> Option<String> {
    g.s(col, i).and_then(|s| value(&unmangle(s)))
}

/// A street, its unit, and a `(postcode, city)` read from a line.
type Lines = (String, Option<String>, Option<(String, String)>);

/// The street from the two address lines (and a unit, and a `postcode city` line when the
/// city field is empty). Care-of lines and post office boxes are taken out; a line that is only
/// a unit becomes the unit; a line without letters is dropped unless a number that starts the
/// street (`1600`, `Pennsylvania Ave`).
fn street(lines: [Option<&str>; 2], no_city: bool) -> Result<Lines, Skip> {
    let (mut care_of, mut po_box) = (false, false);
    let mut kept: Vec<String> = Vec::new();
    let mut unit = None;
    let mut postcode_city = None;
    let lines: Vec<String> =
        lines.iter().flatten().filter_map(|l| value(l.trim().trim_end_matches([',', ' ']))).collect();
    for (k, line) in lines.iter().enumerate() {
        if clean::starts_care_of(line) || line.to_ascii_lowercase().starts_with("c/-") {
            // `c/- Trademark Works, Level 50, 101 Collins Street`: the address starts at the
            // first part after the care-of with a number in it; none, and the line goes.
            care_of = true;
            let parts: Vec<&str> = line.split(',').map(str::trim).collect();
            if let Some(at) = parts.iter().skip(1).position(|p| clean::has_digit(p)) {
                kept.push(parts[at + 1..].join(", "));
            }
            continue;
        }
        let line = match clean::care_of_at(line) {
            Some(at) => {
                care_of = true;
                line[..at].trim().trim_end_matches([',', '-', '/', '(']).trim().to_string()
            }
            None => line.clone(),
        };
        if clean::has_po_box(&line) {
            po_box = true;
            continue;
        }
        if UNIT_LINE.is_match(&line) {
            unit.get_or_insert(line);
            continue;
        }
        if no_city
            && k == lines.len() - 1
            && let Some(c) = POSTCODE_CITY.captures(&line)
        {
            postcode_city = Some((c[1].to_string(), c[2].trim().to_string()));
            continue;
        }
        if !clean::has_letter(&line) && k == lines.len() - 1 && !kept.is_empty() {
            continue;
        }
        kept.push(line);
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
    Ok((kept.join(", "), unit, postcode_city))
}

/// The address's country: a US state with a ZIP code is the United States, whatever the
/// country code (sometimes the owner's nationality); else the code, if a current ISO 3166-1
/// one (not `XP`, `DD`, `SU`, `YU`, `EM` or `WO`, which no geocoder knows today).
fn country(code: Option<&str>, state: Option<&str>, postal: Option<&str>) -> Option<String> {
    let us = state.is_some_and(|s| US_STATES.contains(&s)) && postal.is_some_and(|p| ZIP.is_match(p));
    if us {
        return Some("US".into());
    }
    let code = code?.trim();
    (code.len() == 2).then(|| crate::country::code(code)).flatten().map(String::from)
}

/// Postcode and city mended: a postcode in the city field (`D-70176 Stuttgart`) taken out of it,
/// a label before the digits taken off (`CEP22471`, `C.P.14060`), and a Dutch postcode's letters
/// put back from the city (`7521`, `PR Enschede`).
fn place(postcode: Option<String>, city: Option<String>, country: &str) -> (Option<String>, Option<String>) {
    let (mut postcode, mut city) = (postcode, city);
    if postcode.is_none()
        && let Some(c) = city.as_deref().and_then(|c| POSTCODE_CITY.captures(c))
    {
        (postcode, city) = (Some(c[1].to_string()), Some(c[2].trim().to_string()));
    }
    if !LETTER_POSTCODES.contains(&country)
        && let Some(c) = postcode.as_deref().and_then(|p| POSTCODE_LABEL.captures(p))
    {
        postcode = Some(c[1].trim().to_string());
    }
    if country == "NL"
        && postcode.as_deref().is_some_and(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit()))
        && let Some(c) = city.as_deref().and_then(|c| NL_LETTERS.captures(c))
    {
        (postcode, city) = (Some(format!("{} {}", postcode.unwrap(), &c[1])), Some(c[2].to_string()));
    }
    (postcode, city)
}

fn to_row(g: &Group, i: usize, recent: &[u64]) -> Result<Row, Skip> {
    let serial_text = g.s(SERIAL, i).map(str::trim).filter(|s| !s.is_empty()).ok_or(Skip::NoSerial)?;
    let n = serial(serial_text).ok_or(Skip::NoSerial)?;
    if recent.binary_search(&n).is_err() {
        return Err(Skip::FiledBefore);
    }
    let state = g.s(STATE, i).and_then(value).map(|s| s.to_ascii_uppercase());
    if matches!(state.as_deref(), Some("AA" | "AE" | "AP")) {
        return Err(Skip::MilitaryPost);
    }
    let mut postcode = text(g, POSTAL, i).filter(|p| p.chars().any(char::is_alphanumeric));
    let country = country(g.s(COUNTRY, i), state.as_deref(), postcode.as_deref()).ok_or(Skip::NoCountry)?;
    let mut city = text(g, CITY, i).filter(|c| clean::has_letter(c));
    let (a1, a2) = (text(g, ADDR_1, i), text(g, ADDR_2, i));
    let (street, unit, postcode_city) = street([a1.as_deref(), a2.as_deref()], city.is_none())?;
    if let Some((p, c)) = postcode_city {
        city = Some(c);
        postcode.get_or_insert(p);
    }
    (postcode, city) = place(postcode, city, &country);
    if clean::has_phone(&street) {
        return Err(Skip::Phone);
    }
    if clean::has_url(&street) {
        return Err(Skip::WebAddress);
    }
    if !clean::has_letter(&street) {
        return Err(Skip::NoLetters);
    }
    if !clean::has_digit(&street) {
        return Err(Skip::NoNumber);
    }
    if street.chars().count() > STREET_MAX_CHARS {
        return Err(Skip::TooLong);
    }
    if city.is_none() && postcode.is_none() {
        return Err(Skip::NoCityOrPostcode);
    }
    let region = state.filter(|_| REGION_COUNTRIES.contains(&country.as_str()));
    let source_id = format!(
        "{serial_text}-{}-{}",
        g.s(TYPE, i).map(str::trim).unwrap_or(""),
        g.i(SEQ, i).map_or(String::new(), |s| s.to_string())
    );
    Ok(Row {
        id: Row::make_id("uspto", &source_id),
        corpus: "uspto".into(),
        source: "uspto".into(),
        source_id,
        name: text(g, NAME, i),
        street,
        number: None,
        unit,
        city,
        region,
        postcode,
        country: Some(country),
        full: None,
        lat: None,
        lon: None,
    })
}

/// Read a release: the case files' dates, then the owners.
pub fn read_files(files: &[PathBuf], pinned_records: Option<u64>, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
    let is = |dir: &str| -> Vec<PathBuf> {
        files.iter().filter(|f| f.parent().and_then(|p| p.file_name()).is_some_and(|n| n == dir)).cloned().collect()
    };
    let (owners, cases) = (is("owner"), is("case_file"));
    util::ensure_some(owners.len() as u64, "USPTO owner files")?;
    util::ensure_some(cases.len() as u64, "USPTO case files")?;
    let recent = recent_serials(&cases)?;
    let counts: Mutex<(u64, u64, std::collections::HashMap<Skip, u64>)> = Mutex::new(Default::default());
    for_each_group(&owners, &OWNER, None, &|_, _, g| {
        let (mut read, mut rows, mut skipped) = (0u64, 0u64, std::collections::HashMap::<Skip, u64>::new());
        for i in 0..g.rows {
            read += 1;
            match to_row(g, i, &recent) {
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
    util::ensure_some(read, "USPTO owner records")?;
    if let Some(want) = pinned_records
        && want != read
    {
        bail!("USPTO trademarks: {read} owner records read where the pin says {want} (truncated or changed?)");
    }
    util::ensure_some(rows, "USPTO owners with an address")?;
    let mut skipped: Vec<(Skip, u64)> = skipped.into_iter().collect();
    skipped.sort();
    Ok(ReadStats {
        read,
        rows,
        skipped: skipped.into_iter().map(|(k, v)| (k.reason().to_string(), v)).collect(),
        files: (owners.len() + cases.len()) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn street_from_either_line() {
        let s = |a: Option<&str>, b: Option<&str>, no_city: bool| street([a, b], no_city);
        // The street on the second line, the suite on the first.
        let (st, unit, _) = s(Some("Suite 273"), Some("7804 Fairview Rd"), false).unwrap();
        assert_eq!((st.as_str(), unit.as_deref()), ("7804 Fairview Rd", Some("Suite 273")));
        // A mail stop is a unit; a care-of line and a post office box go.
        let (st, unit, _) = s(Some("Mail Stop 0485, OGC"), Some("2707 Martin Luther King Jr. Ave SE"), false).unwrap();
        assert_eq!((st.as_str(), unit.as_deref()), ("2707 Martin Luther King Jr. Ave SE", Some("Mail Stop 0485, OGC")));
        assert_eq!(s(Some("331 Changebridge Road"), Some("P. O. Box 2002"), false).unwrap().0, "331 Changebridge Road");
        assert_eq!(s(Some("c/o Agent Ltd"), Some("P.O. Box 696"), false).unwrap_err(), Skip::PoBoxOnly);
        // `20354 Hamburg` on the second line, with no city: the postcode and city.
        let (st, _, pc) = s(Some("Neuer Jungfernstieg 7"), Some("20354 Hamburg"), true).unwrap();
        assert_eq!((st.as_str(), pc), ("Neuer Jungfernstieg 7", Some(("20354".into(), "Hamburg".into()))));
        // Lines that are both street go together.
        let (st, _, _) = s(Some("Room 303, Unit 1, No. 70, 1st Street,"), Some("Beiyuan St,"), false).unwrap();
        assert_eq!(st, "Room 303, Unit 1, No. 70, 1st Street, Beiyuan St");
    }

    #[test]
    fn mended_text_and_postcodes() {
        assert_eq!(unmangle("MalmÃ¶"), "Malmö");
        assert_eq!(unmangle("Eichelbergstraße 16"), "Eichelbergstraße 16");
        let p = |pc: Option<&str>, city: &str, cc: &str| place(pc.map(String::from), Some(city.into()), cc);
        assert_eq!(p(None, "D-70176 Stuttgart", "DE"), (Some("70176".into()), Some("Stuttgart".into())));
        assert_eq!(p(Some("C.P.14060"), "Mexico City", "MX").0.as_deref(), Some("14060"));
        assert_eq!(p(Some("CH 9100"), "Herisau", "CH").0.as_deref(), Some("9100"));
        assert_eq!(p(Some("SW1A 1AA"), "London", "GB").0.as_deref(), Some("SW1A 1AA"));
        assert_eq!(p(Some("7521"), "PR Enschede", "NL"), (Some("7521 PR".into()), Some("Enschede".into())));
        let (st, _, _) = street([Some("c/- Trademark Works, Level 50, 101 Collins Street"), None], false).unwrap();
        assert_eq!(st, "Level 50, 101 Collins Street");
    }

    #[test]
    fn a_us_state_and_zip_make_the_address_american() {
        assert_eq!(country(Some("IN"), Some("TX"), Some("77380")).as_deref(), Some("US"));
        assert_eq!(country(None, Some("CA"), Some("95014-1234")).as_deref(), Some("US"));
        assert_eq!(country(Some("CA"), Some("ON"), Some("M5V 2T6")).as_deref(), Some("CA"));
        assert_eq!(country(Some("de"), None, Some("20354")).as_deref(), Some("DE"));
        assert_eq!(country(Some("XP"), None, None), None, "no current country");
        assert_eq!(country(Some("DD"), None, None), None);
    }
}
