//! The `openalex` corpus: street addresses in the affiliation strings of scholarly
//! works, as their authors wrote them: "Department of Chemistry, University of Connecticut, 55
//! North Eagleville Road, Storrs, CT 06269, USA". CC0, open: rows may be published. No reference
//! point: systems are compared by agreement, as for `lei`. Nothing in it comes from a map: the
//! strings are what authors typed into papers, in every country and convention.
//!
//! A snapshot is the set of OpenAlex's unique affiliation strings (106 million, with their ROR
//! ids) as one Parquet file on Hugging Face, pinned in `sources/openalex/manifest.toml`. About
//! one string in fourteen holds a street address; [`extract`] finds it:
//!
//! 1. e-mail, telephone and ORCID tails are cut off, and the string is cut into parts at commas
//!    and semicolons;
//! 2. the country is the last part (or its last words) read as a country's name, or a US state
//!    and ZIP code;
//! 3. going back from the country, the street is the first part that reads as one: a house
//!    number and a street word (`55 Fruit Street`, `9 avenue Alain Savary`, `Hauptstraße 41`,
//!    `Via Golgi 19`, `ul. Koroleva 3`), a Japanese block number (`2-12-1 Ookayama`), a Korean
//!    road (`145 Anam-ro`), or a street name and a number in the next part (`Rua X, 123`);
//! 4. the address is the string from the street to the end, country included, sent as written
//!    (the one-line form); city, region and postcode are read from the parts after the street,
//!    best effort, for the per-address limit and the fielded form.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use anyhow::{Result, bail};
use regex::Regex;
use serde::Deserialize;

use super::pin::{self, Release};
use super::pq::{Kind, for_each_group};
use super::{ReadStats, Snapshot, Source};
use crate::paths::Data;
use crate::row::Row;
use crate::util;

const MANIFEST: &str = include_str!("../../sources/openalex/manifest.toml");
/// Country names by ISO code, as the report draws them.
const COUNTRY_NAMES: &str = include_str!("../report/html/countries.json");
/// Strings longer than this are several affiliations run together.
const STRING_MAX_CHARS: usize = 400;
/// The address (street to country) and the street, at most.
const ADDRESS_MAX_CHARS: usize = 200;
const STREET_MAX_CHARS: usize = 120;

const COLUMNS: [(&str, Kind); 2] = [("affiliation_name", Kind::Text), ("affiliation_ror", Kind::Text)];

pub struct OpenAlex;

/// One address, written many ways (`25 Shattuck St`, `25 Shattuck Street`): the country, the
/// postcode (else the city) and the house number.
fn address_key(row: &Row) -> u64 {
    use sha2::{Digest, Sha256};
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+(?:\s*[-/]\s*\d+)*").unwrap());
    let Some(number) = NUMBER.find(&row.street) else { return crate::sample::address_key(row) };
    let place = match row.postcode.as_deref() {
        Some(p) => p.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_uppercase(),
        None => crate::corpus::clean::norm(row.city.as_deref().unwrap_or("")),
    };
    let number: String = number.as_str().chars().filter(|c| !c.is_whitespace()).collect();
    let key = format!("{}\x1f{place}\x1f{number}", row.country.as_deref().unwrap_or(""));
    let h = Sha256::digest(key.as_bytes());
    u64::from_be_bytes(h[..8].try_into().unwrap())
}

impl Source for OpenAlex {
    fn name(&self) -> &'static str {
        "openalex"
    }
    fn title(&self) -> &'static str {
        "OpenAlex affiliation addresses"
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
    fn source_cap(&self) -> bool {
        true
    }
    fn address_key(&self, row: &Row) -> u64 {
        address_key(row)
    }
    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot> {
        let m = manifest();
        pin::fetch_release(data, "openalex", "OpenAlex affiliations", &m.snapshot, snapshot.unwrap_or(&m.default), from)
    }
    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
        let (files, pinned) = pin::release_files("openalex", &manifest().snapshot, snap)?;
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
    toml::from_str(MANIFEST).expect("sources/openalex/manifest.toml is valid")
}

// ---------------------------------------------------------------------------------------------
// Countries

/// Names authors write that are not the report's: `USA`, `P.R. China`, `Republic of Korea`.
const ALIASES: &[(&str, &[&str])] = &[
    ("US", &["usa", "u s a", "us", "u s", "united states of america", "the united states"]),
    ("GB", &["uk", "u k", "england", "scotland", "wales", "northern ireland", "great britain", "britain"]),
    ("CN", &["p r china", "pr china", "p r c", "prc", "people s republic of china", "the people s republic of china"]),
    ("KR", &["korea", "republic of korea", "korea republic of", "rep of korea", "korea south", "s korea", "korea rep"]),
    ("TW", &["taiwan r o c", "taiwan roc", "republic of china", "r o c", "roc", "chinese taipei"]),
    ("HK", &["hong kong sar", "hong kong sar china", "hong kong china", "hksar"]),
    ("MO", &["macao", "macau sar", "macao sar"]),
    ("RU", &["russian federation"]),
    ("IR", &["islamic republic of iran", "i r iran", "ir iran", "iran islamic republic of"]),
    ("TR", &["turkey"]),
    ("CZ", &["czech republic"]),
    ("NL", &["the netherlands", "holland", "nederland"]),
    ("DE", &["deutschland", "federal republic of germany"]),
    ("ES", &["espana"]),
    ("IT", &["italia"]),
    ("BR", &["brasil"]),
    ("VN", &["viet nam"]),
    ("SA", &["kingdom of saudi arabia", "ksa"]),
    ("AE", &["uae", "u a e"]),
    ("CH", &["schweiz", "suisse", "svizzera"]),
    ("AT", &["osterreich"]),
    ("BE", &["belgique", "belgie"]),
    ("SE", &["sverige"]),
    ("IE", &["republic of ireland", "eire"]),
    ("SG", &["republic of singapore"]),
    ("CI", &["cote d ivoire", "ivory coast"]),
    ("CD", &["democratic republic of the congo", "dr congo", "drc"]),
    ("TZ", &["united republic of tanzania"]),
    ("SY", &["syrian arab republic"]),
    ("LA", &["lao pdr"]),
    ("MK", &["macedonia", "republic of macedonia", "republic of north macedonia"]),
    ("MD", &["republic of moldova"]),
    ("PS", &["state of palestine"]),
    ("BA", &["bosnia herzegovina", "bosnia"]),
];

/// Countries that are gone, and the old addresses that go with them (`D-1000 Berlin 33, W.
/// Germany`): left out.
const FORMER: [&str; 14] = [
    "west germany",
    "w germany",
    "frg",
    "f r g",
    "east germany",
    "gdr",
    "g d r",
    "ddr",
    "ussr",
    "u s s r",
    "soviet union",
    "czechoslovakia",
    "yugoslavia",
    "zaire",
];

/// US states by name, as the last part (`Boston, Massachusetts`). Not Georgia, also a country:
/// see [`country_of`].
const US_STATE_NAMES: [&str; 49] = [
    "alabama",
    "alaska",
    "arizona",
    "arkansas",
    "california",
    "colorado",
    "connecticut",
    "delaware",
    "florida",
    "hawaii",
    "idaho",
    "illinois",
    "indiana",
    "iowa",
    "kansas",
    "kentucky",
    "louisiana",
    "maine",
    "maryland",
    "massachusetts",
    "michigan",
    "minnesota",
    "mississippi",
    "missouri",
    "montana",
    "nebraska",
    "nevada",
    "new hampshire",
    "new jersey",
    "new mexico",
    "new york",
    "north carolina",
    "north dakota",
    "ohio",
    "oklahoma",
    "oregon",
    "pennsylvania",
    "rhode island",
    "south carolina",
    "south dakota",
    "tennessee",
    "texas",
    "utah",
    "vermont",
    "virginia",
    "washington",
    "west virginia",
    "wisconsin",
    "wyoming",
];

const US_STATES: [&str; 52] = [
    "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA", "KS", "KY", "LA", "ME",
    "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ", "NM", "NY", "NC", "ND", "OH", "OK", "OR", "PA",
    "RI", "SC", "SD", "TN", "TX", "UT", "VT", "VA", "WA", "WV", "WI", "WY", "DC", "PR",
];

/// Folded name (lower case, Latin accents off, words split at anything else) to ISO code.
static NAMES: LazyLock<(HashMap<String, &'static str>, usize)> = LazyLock::new(|| {
    let report: HashMap<String, String> = serde_json::from_str(COUNTRY_NAMES).expect("countries.json is valid");
    let mut m = HashMap::new();
    for (code, name) in &report {
        if let Some(c) = crate::country::code(code) {
            m.insert(fold(name), c);
        }
    }
    for (code, names) in ALIASES {
        for n in *names {
            m.insert(fold(n), *code);
        }
    }
    for n in US_STATE_NAMES {
        m.insert(n.to_string(), "US");
    }
    let longest = m.keys().map(|k| k.split(' ').count()).max().unwrap_or(1);
    (m, longest)
});

/// Lower case, the common Latin accents taken off, every run of other characters one space.
fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ı' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ş' | 'ś' | 'š' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ğ' => 'g',
            'ł' => 'l',
            'ř' => 'r',
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// `raw` without its last `n` words (runs of letters and digits), and what separated them.
fn drop_last_words(raw: &str, n: usize) -> &str {
    let (mut words, mut in_word) = (0, false);
    for (i, c) in raw.char_indices().rev() {
        if c.is_alphanumeric() {
            in_word = true;
        } else if in_word {
            in_word = false;
            words += 1;
            if words == n {
                return raw[..i + c.len_utf8()].trim_end_matches(|c: char| !c.is_alphanumeric() && c != ')');
            }
        }
    }
    ""
}

static US_STATE_ZIP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[\s,])([A-Z]{2})\.?\s*(\d{5})(?:-\d{4})?\s*$").unwrap());
static US_STATE_ALONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|\s)([A-Z]{2})\.?$").unwrap());
static ZIP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{5}(?:-\d{4})?$").unwrap());
static FIVE_DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{5}\b").unwrap());

/// The country of the parts, from the last one, and the last part without its country words
/// (empty when it was only the country). `None` when the last part names no country;
/// [`Skip::FormerCountry`] when it names one that is gone.
fn country_of<'a>(parts: &[&'a str], whole: &str) -> Result<Option<(&'static str, Cow<'a, str>)>, Skip> {
    let Some(&last) = parts.last() else { return Ok(None) };
    let folded = fold(last);
    let mut words: Vec<&str> = folded.split(' ').filter(|w| !w.is_empty()).collect();
    // A postcode after the name (`Massachusetts 02115`, `China 100084`) stays with the part.
    let digits = words.iter().rev().take_while(|w| w.bytes().all(|b| b.is_ascii_digit())).count().min(2);
    words.truncate(words.len() - digits);
    let (names, longest) = &*NAMES;
    for n in (1..=words.len().min(*longest)).rev() {
        let tail = words[words.len() - n..].join(" ");
        if FORMER.contains(&tail.as_str()) {
            return Err(Skip::FormerCountry);
        }
        if let Some(&code) = names.get(&tail) {
            let rest: Cow<str> = if digits == 0 {
                (if n == words.len() { "" } else { drop_last_words(last, n) }).into()
            } else {
                let postcode = &last[drop_last_words(last, digits).len()..];
                let before = if n == words.len() { "" } else { drop_last_words(last, n + digits) };
                format!("{before} {}", postcode.trim_start_matches(|c: char| !c.is_alphanumeric()))
                    .trim()
                    .to_string()
                    .into()
            };
            // `Atlanta, Georgia 30322`: the state, not the country (its postcodes have 4 digits).
            let code = if code == "GE" && FIVE_DIGITS.is_match(whole) { "US" } else { code };
            // `Kowloon, Hong Kong, China`: the territory.
            let code = if code == "CN" && parts.len() >= 2 {
                match fold(parts[parts.len() - 2]).as_str() {
                    "hong kong" | "hong kong sar" | "kowloon" => "HK",
                    "macau" | "macao" | "macau sar" => "MO",
                    "taiwan" => "TW",
                    _ => code,
                }
            } else {
                code
            };
            return Ok(Some((code, rest)));
        }
    }
    Ok(US_STATE_ZIP.captures(last).filter(|c| US_STATES.contains(&&c[1])).map(|_| ("US", last.into())))
}

// ---------------------------------------------------------------------------------------------
// Streets

/// English, Chinese pinyin and Indian street words, after a house number.
const STREET_WORDS: &str = "street|st|road|rd|avenue|ave|av|boulevard|blvd|drive|dr|lane|ln|way|place|pl|court|ct|\
     parkway|pkwy|highway|hwy|square|sq|circle|cir|terrace|ter|crescent|cres|close|row|walk|trail|pike|plaza|\
     lu|xilu|donglu|beilu|nanlu|zhonglu|jie|dajie|dadao|hutong|li|marg|nagar|salai|path";

/// A house number, then within six words a street word (`55 Fruit Street`, `No. 100
/// Pingleyuan Road`), or a French street type (`9 avenue Alain Savary`). At the part's start.
static NUMBER_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:no\.?\s*|#\s*)?\d{{1,5}}[a-z]?(?:\s*[-/]\s*\d{{1,5}}[a-z]?){{0,2}}\s*,?\s+(?:(?:bis|ter)\s+)?(?:[^\s,]+\s+){{0,5}}?(?:{STREET_WORDS})\.?(?:\s|$)|^\d{{1,5}}[a-z]?\s*,?\s+(?:rue|avenue|av\.?|boulevard|bd|chemin|place|allée|allee|quai|impasse|route|cours|square)\b"
    ))
    .unwrap()
});
/// A street name, then its number: a word ending in a street suffix (`Hauptstraße 41`,
/// `Minderbroedersstraat 10`, `Fakultetsgatan 1`), with up to three words before it when it
/// starts the part (`Wiedner Hauptstrasse 8`); or a street type, a name and a number (`Via
/// Golgi 19`, `Calle Alcalá 48`, `ul. Koroleva 3`).
static NAME_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^(?:[^\s,(]+[ -]){0,3}?|(?:^|[\s(]))[^\s,(]*(?:straße|strasse|str\.|weg|platz|allee|gasse|damm|ufer|chaussee|steig|pfad|straat|laan|plein|gracht|singel|kade|dreef|gatan|vägen|gata|gade|vej|veien|katu|kuja|polku|utca|út|tér|ulica|ul\.|aleja|al\.|cesta|ulice|náměstí|třída|trg)\s*\d{1,5}[a-z]?\b|(?:^|[\s(])(?:calle|c/|avda\.?|avenida|av\.|avenue|paseo|plaza|pza\.?|carrera|cra\.?|camino|carretera|ctra\.?|rua|r\.|travessa|praça|praca|rodovia|estrada|alameda|largo|via|viale|piazza|piazzale|corso|vicolo|rue|boulevard|bd|chemin|place|quai|ulitsa|ul\.|prospekt|pr\.|strada|bulevardul|bd\.|str\.|sokak|sok\.|cadde|caddesi|cad\.|bulvarı|mahallesi|mah\.)\s+[^,]{2,60}?\s*(?:n[º°o]\.?\s*|no\.?\s*|nr\.?\s*|#\s*)?\d{1,5}[a-z]?\b",
    )
    .unwrap()
});
/// A Japanese block number, then the district: `1-7-1 Kagamiyama`.
static JP_NUMBER_FIRST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|\s)(\d{1,4}-\d{1,3}(?:-\d{1,4})?),?\s+[A-Za-z]").unwrap());
/// A district, then its block number (`Sugao 2-16-1`), or a `chome`.
static JP_NAME_FIRST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[A-Za-z][\w-]*,?\s+\d{1,4}-\d{1,3}(?:-\d{1,4})?\b|\d+-chome|chome\b").unwrap());
/// A Korean road address: `145 Anam-ro`, `Cheongam-ro 77`, `Daehak-ro 1-gil 12`.
static KO_ROAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|\s)\d{1,5}(?:-\d{1,4})?,?\s+[\w-]*-(?:ro|gil|daero)\b|\b[\w-]+-(?:ro|gil|daero)(?:\s+\d+(?:beon-gil|-gil)?)?\s+\d{1,5}(?:-\d{1,4})?\b").unwrap()
});
/// A Chinese address in characters: road and number (`中山路123号`).
static ZH_ROAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\x{4e00}-\x{9fff}]{1,12}(?:路|街|道|巷|弄|大道|胡同)[\d０-９一二三四五六七八九十〇百零]+号").unwrap()
});
/// A part that is only a house number: `351`, `nº 9-75`, `No. 1`.
static NUMBER_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:n[º°o]\.?\s*|no\.?\s*|nr\.?\s*|#\s*)?\d{1,4}[a-z]?(?:\s*[-/]\s*\d{1,4})?$").unwrap()
});
/// A part that starts with a street type and holds no number (`Rua X`, then `123`).
static STREET_TYPE_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:calle|c/|avda\.?|avenida|av\.|paseo|plaza|carrera|camino|carretera|rua|r\.|travessa|praça|praca|rodovia|estrada|alameda|largo|via|viale|piazza|corso|rue|boulevard|chemin|ul\.|ulica|ulitsa|prospekt|strada|str\.)\s+\S").unwrap()
});
/// A part that ends with an English or pinyin street word and holds no digit (`Xueyuan Road`,
/// then or after it its number).
static BARE_STREET_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\D{2,60}\s(?:road|rd|street|st|avenue|ave|boulevard|blvd|drive|dr|lane|ln|way|lu|dajie|jie)\.?$")
        .unwrap()
});

/// A street with no number in it, whose number is the part next to it.
fn bare_street(part: &str) -> bool {
    !part.bytes().any(|b| b.is_ascii_digit()) && (STREET_TYPE_START.is_match(part) || BARE_STREET_END.is_match(part))
}

/// Post office boxes and French `CS`/`BP` delivery codes: not a street address.
static PO_BOX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:p\.?\s?o\.?\s?box|post office box|postfach|apartado|caixa postal|bo[iî]te postale|b\.?p\.?\s?\d|private bag|p\.?\s?bag|pobox|box\s+\d|cs\s?\d{3,5}\b)").unwrap()
});
/// `and` between two affiliations run together (`Campusvej 55, DK 5230 Odense, Denmark and
/// Univ Oxford, ...`).
static AND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\band\b").unwrap());
/// E-mail, telephone, ORCID and web tails: cut off.
static TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[,;.]?\s*(?:\b(?:electronic address|e-?mail|email address|tel\.?|telephone|phone|fax|url|orcid)\b|https?:|www\.|\S+@\S+).*$").unwrap()
});

/// Where the street starts in a part, or `None` when the part is not a street.
fn street_at(part: &str, cc: &str) -> Option<usize> {
    if NUMBER_FIRST.is_match(part) {
        return Some(0);
    }
    if let Some(m) = NAME_FIRST.find(part).or_else(|| ZH_ROAD.find(part)) {
        return Some(m.start() + (m.as_str().len() - m.as_str().trim_start().len()));
    }
    if cc == "KR"
        && let Some(m) = KO_ROAD.find(part)
    {
        return Some(m.start() + (m.as_str().len() - m.as_str().trim_start().len()));
    }
    if cc == "JP" {
        if let Some(c) = JP_NUMBER_FIRST.captures(part) {
            return Some(c.get(1).unwrap().start());
        }
        if JP_NAME_FIRST.is_match(part) {
            return Some(0);
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------
// Postcodes and cities

static POSTCODES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        ("GB", r"\b([A-Z]{1,2}\d[A-Z\d]?\s*\d[A-Z]{2})\b"),
        ("CA", r"\b([A-Z]\d[A-Z]\s?\d[A-Z]\d)\b"),
        ("NL", r"\b(\d{4}\s?[A-Z]{2})\b"),
        ("JP", r"\b(\d{3}-\d{4})\b"),
        ("BR", r"\b(\d{5}-?\d{3})\b"),
        ("PL", r"\b(\d{2}-\d{3})\b"),
        ("PT", r"\b(\d{4}-\d{3})\b"),
        ("*", r"(?:^|\s|[A-Z]{1,3}-|\.)(\d{3}\s?\d{2}|\d{4,6})(?:\s|$|-|\.)"),
    ]
    .into_iter()
    .map(|(cc, p)| (cc, Regex::new(p).unwrap()))
    .collect()
});
/// What precedes a postcode and is not the city: `D-`, `CEP`, `CP:`, `PC:`.
static POSTCODE_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\b[A-Z]{1,3}-|\b(?:c\.?\s?p|cep|p\.?\s?c|pin|zip|postal code|post code)\.?:?\s*)$").unwrap()
});

/// Postcode and city, and the region in the United States, from the parts after the street.
fn place(tail: &[&str], cc: &str) -> (Option<String>, Option<String>, Option<String>) {
    let owned = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    if cc == "US" {
        // A state code: `MA 02115`, `TX, 77030`, `92037, CA`.
        for k in (0..tail.len()).rev() {
            if let Some(c) = US_STATE_ZIP.captures(tail[k]).filter(|c| US_STATES.contains(&&c[1])) {
                let before = &tail[k][..c.get(1).unwrap().start()];
                let city = owned(before).or_else(|| k.checked_sub(1).and_then(|j| owned(tail[j])));
                return (Some(c[2].to_string()), city, Some(c[1].to_string()));
            }
            if let Some(c) = US_STATE_ALONE.captures(tail[k]).filter(|c| US_STATES.contains(&&c[1])) {
                // `TX, 77030` or `92037, CA`: the ZIP code in the next part, or the one before.
                let zip = [k + 1, k.wrapping_sub(1)].into_iter().find(|&j| j < tail.len() && ZIP.is_match(tail[j]));
                let before = &tail[k][..c.get(1).unwrap().start()];
                let city = owned(before).or_else(|| {
                    tail[..k]
                        .iter()
                        .rev()
                        .find(|t| !ZIP.is_match(t) && t.chars().any(char::is_alphabetic))
                        .and_then(|t| owned(t))
                });
                return (zip.map(|j| tail[j][..5].to_string()), city, Some(c[1].to_string()));
            }
        }
    }
    // A postcode (in the US a ZIP code with no state code: `Boston, Massachusetts 02115`), and the
    // city beside it.
    {
        for k in (0..tail.len()).rev() {
            let found =
                POSTCODES.iter().filter(|(p, _)| *p == cc || *p == "*").find_map(|(_, re)| re.captures(tail[k]));
            if let Some(c) = found {
                let m = c.get(1).unwrap();
                let before = POSTCODE_LABEL.replace(tail[k][..m.start()].trim_end(), "");
                let after = &tail[k][m.end()..];
                let city = format!("{} {}", before.trim(), after.trim());
                let city = city.trim_matches([' ', '-', '.', ',']);
                // A postcode alone: the city is the next part (`38000, Grenoble`), else the one
                // before (`Beijing, 100124`).
                let near = |j: usize| tail.get(j).filter(|t| t.chars().any(char::is_alphabetic)).and_then(|t| owned(t));
                let city = owned(city).or_else(|| near(k + 1)).or_else(|| k.checked_sub(1).and_then(near));
                return (Some(m.as_str().to_string()), city, None);
            }
        }
    }
    let city = tail.iter().rev().find(|t| t.chars().any(char::is_alphabetic)).and_then(|t| owned(t));
    (None, city, None)
}

// ---------------------------------------------------------------------------------------------
// Extraction

/// Why a string gives no row.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Skip {
    Empty,
    TooLong,
    NoDigit,
    OnePart,
    NoCountry,
    NoStreet,
    FormerCountry,
    PoBox,
    Several,
    StreetTooLong,
    AddressTooLong,
    NoCityOrPostcode,
    FormerPostcode,
}

impl Skip {
    fn reason(self) -> &'static str {
        match self {
            Skip::Empty => "empty",
            Skip::TooLong => "string over 400 characters",
            Skip::NoDigit => "no digit",
            Skip::OnePart => "one part (no commas)",
            Skip::NoCountry => "no country at the end",
            Skip::NoStreet => "no street",
            Skip::FormerCountry => "a country that is gone (West Germany, USSR, ...)",
            Skip::PoBox => "po box",
            Skip::Several => "two affiliations run together (`and` in the address)",
            Skip::FormerPostcode => "German postcode of four digits (before 1993)",
            Skip::StreetTooLong => "street over 120 characters",
            Skip::AddressTooLong => "address over 200 characters",
            Skip::NoCityOrPostcode => "no city or postcode",
        }
    }
}

/// The address found in one affiliation string.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// From the street to the end, country included, as written (whitespace collapsed).
    pub full: String,
    pub street: String,
    /// What comes before the street (department, institution).
    pub before: Option<String>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub postcode: Option<String>,
    pub country: &'static str,
}

/// The street address in an affiliation string, or why there is none.
fn extract(raw: &str) -> Result<Found, Skip> {
    if !raw.bytes().any(|b| b.is_ascii_digit()) {
        return Err(Skip::NoDigit);
    }
    let s = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        return Err(Skip::Empty);
    }
    if s.chars().count() > STRING_MAX_CHARS {
        return Err(Skip::TooLong);
    }
    let s = TAIL.replace(&s, "");
    let s = s.trim_end_matches(['.', ';', ',', ' ']);
    // The parts, each with its offset in `s`.
    let mut parts: Vec<(usize, &str)> = Vec::new();
    let mut at = 0;
    for piece in s.split([',', ';']) {
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            parts.push((at + (piece.len() - piece.trim_start().len()), trimmed));
        }
        at += piece.len() + 1;
    }
    if parts.len() < 2 {
        return Err(Skip::OnePart);
    }
    let texts: Vec<&str> = parts.iter().map(|p| p.1).collect();
    let (cc, last) = country_of(&texts, s)?.ok_or(Skip::NoCountry)?;
    let mut rest = texts.clone();
    rest.pop();
    if !last.is_empty() {
        rest.push(&last);
    }
    // Back from the country: the first part that reads as a street (and the parts just before
    // it that belong to it), stopping at the first part that does not, once one is found.
    let (mut start, mut end, mut cut) = (None::<usize>, 0, 0);
    for i in (0..rest.len()).rev() {
        let part = rest[i];
        if let Some(c) = street_at(part, cc) {
            (start, end, cut) = (Some(i), i + 1, c);
        } else if NUMBER_ONLY.is_match(part) && start.is_none() && i > 0 && bare_street(rest[i - 1]) {
            // `Rua X, 123`
            (start, end, cut) = (Some(i - 1), i + 1, 0);
        } else if NUMBER_ONLY.is_match(part) && start.is_none() && i + 1 < rest.len() && bare_street(rest[i + 1]) {
            // `21, rue Lesdiguières`, `No. 1, Xueyuan Road`
            (start, end, cut) = (Some(i), i + 2, 0);
        } else if start.is_some() && start != Some(i) {
            break;
        }
    }
    let first = start.ok_or(Skip::NoStreet)?;
    let from = parts[first].0 + cut;
    let street = if end - first == 1 {
        rest[first][cut..].trim().to_string()
    } else {
        rest[first..end].join(", ")[cut..].trim().to_string()
    };
    let full = unbracket(&s[from..]);
    let street = street.trim_start_matches(['(', '[']).trim().to_string();
    if PO_BOX.is_match(&full) {
        return Err(Skip::PoBox);
    }
    if AND.is_match(&full) {
        return Err(Skip::Several);
    }
    if street.chars().count() > STREET_MAX_CHARS {
        return Err(Skip::StreetTooLong);
    }
    if full.chars().count() > ADDRESS_MAX_CHARS {
        return Err(Skip::AddressTooLong);
    }
    let (postcode, city, region) = place(&rest[end..], cc);
    if city.is_none() && postcode.is_none() {
        return Err(Skip::NoCityOrPostcode);
    }
    if cc == "DE" && postcode.as_deref().is_some_and(|p| p.len() == 4) {
        return Err(Skip::FormerPostcode);
    }
    let before = s[..parts[first].0 + cut].trim().trim_end_matches([',', ';', ' ']).to_string();
    Ok(Found {
        full,
        street,
        before: Some(before).filter(|b| !b.is_empty() && b.chars().count() <= ADDRESS_MAX_CHARS),
        city,
        region,
        postcode,
        country: cc,
    })
}

/// The address without a bracket that opens before it (`(Dorotheenstraße 24, 10099 Berlin -
/// Germany)`) and the one that closes it.
fn unbracket(s: &str) -> String {
    let s = s.trim();
    match s.strip_prefix(['(', '[']) {
        Some(inner) => inner.trim_end_matches([')', ']']).trim().to_string(),
        None if s.matches(')').count() > s.matches('(').count() => s.trim_end_matches(')').trim().to_string(),
        None => s.to_string(),
    }
}

/// The ROR id without its prefix: `https://ror.org/03vek6s52` -> `03vek6s52`.
fn ror(s: &str) -> Option<String> {
    let s = s.trim();
    let id = s.rsplit('/').next().unwrap_or(s);
    (!id.is_empty()).then(|| id.to_string())
}

fn to_row(name: Option<&str>, ror_id: Option<&str>) -> Result<Row, Skip> {
    let raw = name.ok_or(Skip::Empty)?;
    let f = extract(raw)?;
    let source_id = util::sha256_hex(raw.as_bytes())[..20].to_string();
    let source = ror_id.and_then(ror).map(|r| format!("ror/{r}")).unwrap_or_else(|| {
        let city = f.city.as_deref().map(crate::corpus::clean::norm).filter(|c| !c.is_empty());
        format!("{}/{}", f.country, city.unwrap_or_else(|| "-".into()))
    });
    Ok(Row {
        id: Row::make_id("openalex", &source_id),
        corpus: "openalex".into(),
        source,
        source_id,
        name: f.before,
        street: f.street,
        number: None,
        unit: None,
        city: f.city,
        region: f.region,
        postcode: f.postcode,
        country: Some(f.country.to_string()),
        full: Some(f.full),
        lat: None,
        lon: None,
    })
}

/// Read the file(s): every string with a street address goes to `each`, as a row.
pub fn read_files(
    files: &[std::path::PathBuf],
    pinned_records: Option<u64>,
    each: &(dyn Fn(Row) + Sync),
) -> Result<ReadStats> {
    util::ensure_some(files.len() as u64, "OpenAlex affiliation files")?;
    let counts: Mutex<(u64, u64, HashMap<Skip, u64>)> = Mutex::new(Default::default());
    for_each_group(files, &COLUMNS, None, &|_, _, g| {
        let (mut read, mut rows, mut skipped) = (0u64, 0u64, HashMap::<Skip, u64>::new());
        for i in 0..g.rows {
            read += 1;
            match to_row(g.s(0, i), g.s(1, i)) {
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
    util::ensure_some(read, "OpenAlex affiliation strings")?;
    if let Some(want) = pinned_records
        && want != read
    {
        bail!("OpenAlex affiliations: {read} strings read where the pin says {want} (truncated or changed?)");
    }
    util::ensure_some(rows, "OpenAlex affiliations with a street address")?;
    let mut skipped: Vec<(Skip, u64)> = skipped.into_iter().collect();
    skipped.sort();
    Ok(ReadStats {
        read,
        rows,
        skipped: skipped.into_iter().map(|(k, v)| (k.reason().to_string(), v)).collect(),
        files: files.len() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(s: &str) -> (String, String, Option<String>, Option<String>, Option<String>, &'static str) {
        let f = extract(s).unwrap_or_else(|e| panic!("{s}: {e:?}"));
        (f.full, f.street, f.city, f.region, f.postcode, f.country)
    }

    #[test]
    fn addresses_in_many_conventions() {
        let us = found(
            "Department of Chemistry, University of Connecticut, 55 North Eagleville Road, Unit-3060, Storrs, CT 06269, USA. Tel: +1 860 486 2000",
        );
        assert_eq!(us.0, "55 North Eagleville Road, Unit-3060, Storrs, CT 06269, USA");
        assert_eq!(
            (us.1.as_str(), us.2.as_deref(), us.3.as_deref(), us.4.as_deref(), us.5),
            ("55 North Eagleville Road", Some("Storrs"), Some("CT"), Some("06269"), "US")
        );
        let de = found("Institut für Organische Chemie, Universität zu Kiel, Olshausenstr. 40, D-24098 Kiel, Germany");
        assert_eq!(
            (de.1.as_str(), de.2.as_deref(), de.4.as_deref(), de.5),
            ("Olshausenstr. 40", Some("Kiel"), Some("24098"), "DE")
        );
        let it = found(
            "Department of Earth Sciences, University of Florence, Piazzale delle Cascine 15, 50144 Firenze, Italy",
        );
        assert_eq!((it.1.as_str(), it.4.as_deref(), it.5), ("Piazzale delle Cascine 15", Some("50144"), "IT"));
        let jp = found(
            "Graduate School of Biosphere Science, Hiroshima University, 1-7-1 Kagamiyama, Higashi-Hiroshima, 739-8521 Japan",
        );
        assert_eq!((jp.1.as_str(), jp.4.as_deref(), jp.5), ("1-7-1 Kagamiyama", Some("739-8521"), "JP"));
        let cn = found(
            "Beijing University of Technology, No. 100 Pingleyuan Road, Chaoyang District, Beijing 100124, P.R. China",
        );
        assert_eq!((cn.1.as_str(), cn.2.as_deref(), cn.5), ("No. 100 Pingleyuan Road", Some("Beijing"), "CN"));
        let kr = found("Korea University, 145 Anam-ro, Seonbuk-gu, Seoul 02841, Republic of Korea");
        assert_eq!((kr.1.as_str(), kr.5), ("145 Anam-ro", "KR"));
        let br = found("Universidade de São Paulo, Av. Dr. Arnaldo, 351, 01246-902 São Paulo, Brazil");
        assert_eq!((br.1.as_str(), br.4.as_deref(), br.5), ("Av. Dr. Arnaldo, 351", Some("01246-902"), "BR"));
        let fr = found("Agence d’Urbanisme, 21, rue Lesdiguières, 38000, Grenoble, France");
        assert_eq!(
            (fr.1.as_str(), fr.2.as_deref(), fr.4.as_deref(), fr.5),
            ("21, rue Lesdiguières", Some("Grenoble"), Some("38000"), "FR")
        );
        // The last address of several, and the country written in the same part as the city.
        let two = found(
            "CNRS, 9 Avenue Savary, 21078 Dijon, France; Universität Leipzig, Linnéstrasse 5, D-04103 Leipzig Germany",
        );
        assert_eq!((two.0.as_str(), two.5), ("Linnéstrasse 5, D-04103 Leipzig Germany", "DE"));
        // `TX, 77030`: the ZIP code in a part of its own.
        let tx = found("Texas Heart Institute, 6519 Fannin Street, Houston, TX, 77030, USA");
        assert_eq!((tx.2.as_deref(), tx.3.as_deref(), tx.4.as_deref()), (Some("Houston"), Some("TX"), Some("77030")));
    }

    #[test]
    fn strings_without_a_street_address() {
        let skip = |s: &str| extract(s).unwrap_err();
        assert_eq!(skip("Department of Physics, Harvard University, Cambridge, MA, USA"), Skip::NoDigit);
        assert_eq!(skip("Institute 5, Moscow State University, Moscow, Russia"), Skip::NoStreet);
        assert_eq!(skip("1 Main Street Springfield"), Skip::OnePart);
        assert_eq!(skip("Lab 3, 12 Long Road, Somewhere"), Skip::NoCountry);
        assert_eq!(skip("Statoil, P.O. Box 300, 4001 Stavanger, Norway"), Skip::NoStreet);
        assert_eq!(skip("LAUREPS, Place du recteur Henri Le Moal - CS 24307, 35043 Rennes cedex, France"), Skip::PoBox);
        // Georgia the state, by its five-digit ZIP code; Hong Kong under China.
        assert_eq!(found("Emory University, 1365 Clifton Road, Atlanta 30322, Georgia").5, "US");
        assert_eq!(found("HKUST, 1 University Road, Kowloon, Hong Kong, China").5, "HK");
        assert_eq!(skip("FU Berlin, Koserstrasse 21, Berlin 33, D-1000, W. Germany"), Skip::FormerCountry);
        assert_eq!(skip("Uni Bonn, Nussallee 12, 5300 Bonn 1, Germany"), Skip::FormerPostcode);
        assert_eq!(
            skip("SDU, Campusvej 55, DK 5230 Odense, Denmark and Univ Oxford, Oxford OX1 3LB, England"),
            Skip::Several
        );
        // A bracket around the address; a Japanese block number after the department.
        let de = found("HU Berlin (Dorotheenstraße 24, 10099 Berlin - Germany)");
        assert_eq!(
            (de.0.as_str(), de.1.as_str()),
            ("Dorotheenstraße 24, 10099 Berlin - Germany", "Dorotheenstraße 24")
        );
        let jp = found("ISAS/JAXA, Dept. of Astrophysics 3-1-1 Yoshinodai, Sagamihara, Kanagawa 229-8510, Japan");
        assert_eq!(jp.1, "3-1-1 Yoshinodai");
    }

    #[test]
    fn one_address_written_two_ways_is_one_address() {
        let row = |s: &str| to_row(Some(s), None).unwrap();
        let a = row("Harvard Medical School, 25 Shattuck Street, Boston, MA 02115, USA");
        let b = row("Dept. of Genetics, HMS, 25 Shattuck St., Boston, Massachusetts 02115");
        let c = row("Harvard Medical School, 27 Shattuck Street, Boston, MA 02115, USA");
        assert_eq!(address_key(&a), address_key(&b));
        assert_ne!(address_key(&a), address_key(&c));
    }
}
