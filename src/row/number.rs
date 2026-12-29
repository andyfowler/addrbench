//! The house number written after the street name ("Calle Mayor 5", "ул. Ленина, д. 5"), for
//! [`Row::number`](super::Row::number) and [`Row::made_up_number`](super::Row::made_up_number)
//! when the street does not start with one.
//!
//! The rule, in order:
//!
//! 1. Only in [`NUMBER_AFTER`], the countries whose addresses write the number after the
//!    street. Elsewhere a number after the street is more often part of its name ("Route 66",
//!    "Calle 13" in Colombia), and the number goes first anyway.
//! 2. Bracketed parts are ignored ("Broekenhoek(M) 10").
//! 3. A number after a marker word is the house number: `No. 5`, `No:18`, `Nr. 2`, `nº 16`,
//!    `n. 7`, `№ 34`, `д. 5`, `буд. 1`, `č.p. 173`, `br. 4`, `#19`; but not after a unit word,
//!    where the marker numbers the unit ("під'їзд №1" is an entrance, "відділення №4" a branch).
//! 4. Otherwise the street is split into parts at commas (not a decimal comma), semicolons and
//!    " - ". In the first part, the first token starting with a digit such that: a name comes
//!    before it (a word of two letters or more, and something that is not a road word like
//!    "Route", "Calle" or "Straße": "Calle 7 2543" has one, "Straße 70" has none); the word just
//!    before is not a road word ("Route 66", "Ruta 5", "km 12") nor a unit word ("lok. 5");
//!    no name word follows it in that part ("Strada 1 Mai", "Corso 4 Novembre" have none);
//!    and no floor word follows it ("2 этаж"). After a unit word, no later number counts
//!    ("Marszałkowska 10 lok. 5" is 10).
//! 5. When the first part has no number but has a name, a second part that starts with a
//!    number gives it under the same tests: "Rua Augusta, 123", "VIA ROMA, 126".
//!
//! The number is the token with trailing `.`, `:`, `)`, `-` and `/` taken off ("Fő utca 5." is
//! `5`), plus a lone letter or `bis`/`ter`/`quater` after it ("15 B", "12 bis"); `12/A`, `9a`,
//! `2-8` stay whole. An ordinal (`1er`, `3º`, `2-й`), zero, and a number of three or more
//! characters that is the row's postcode or a piece of it (`29250` of `FI-29250`), and a number of
//! more than five digits (an organisation number, a code; a made-up number, 1 and five digits,
//! excepted) are not house numbers. A word joined on by a dash or slash is left off
//! ("15-ALCABRE" is `15`).

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

/// ISO 3166-1 alpha-2 codes of countries whose addresses put the house number after the street:
/// continental Europe but France, Monaco and Cyprus; Turkey, Israel and the post-Soviet states
/// of Europe; South America but Colombia, Ecuador and Venezuela; Mexico; Indonesia (`Jl. ...
/// No. 5`). Not the CJK countries, whose streets are not split by spaces.
pub const NUMBER_AFTER: &[&str] = &[
    "AD", "AL", "AR", "AT", "BA", "BE", "BG", "BO", "BR", "BY", "CH", "CL", "CZ", "DE", "DK", "EE", "ES", "FI", "GR",
    "HR", "HU", "ID", "IL", "IS", "IT", "LI", "LT", "LU", "LV", "MD", "ME", "MK", "MX", "NL", "NO", "PE", "PL", "PT",
    "PY", "RO", "RS", "RU", "SE", "SI", "SK", "SM", "TR", "UA", "UY", "XK",
];

/// Words after which a number names a road rather than a house: "Route 66", "Calle 13", "km 5".
const ROAD: &[&str] = &[
    "route",
    "rte",
    "rt",
    "highway",
    "hwy",
    "ruta",
    "rodovia",
    "rod",
    "carretera",
    "ctra",
    "autopista",
    "autovía",
    "autovia",
    "km",
    "kilometro",
    "kilómetro",
    "calle",
    "c",
    "cl",
    "cll",
    "carrera",
    "cra",
    "cr",
    "kr",
    "kra",
    "transversal",
    "diagonal",
    "avenida",
    "av",
    "avda",
    "avd",
    "ave",
    "avenue",
    "ss",
    "sr",
    "sp",
    "br",
    "strada",
    "linea",
    "eje",
    "nacional",
    "provincial",
    "provinciale",
    "statale",
    "regionale",
    "comunale",
    "comarcal",
    "estatal",
    "federal",
];

/// Street-type words, which are no name on their own ("Straße 70", "Rua 5"). [`ROAD`] counts too.
const STREET_TYPE: &[&str] = &[
    "straße",
    "strasse",
    "str",
    "weg",
    "gasse",
    "ulica",
    "ul",
    "ulitsa",
    "улица",
    "ул",
    "вул",
    "вулиця",
    "via",
    "viale",
    "rua",
    "r",
    "rue",
    "platz",
    "plac",
    "piazza",
    "plaza",
    "praça",
    "pr",
    "пр",
    "проспект",
    "бульвар",
    "бул",
    "sokak",
    "sok",
    "sk",
    "cadde",
    "cad",
    "cd",
    "pl",
    "poniente",
    "oriente",
    "norte",
    "sur",
    "pte",
    "ote",
    "nte",
    "cerrada",
    "privada",
    "retorno",
    "andador",
];

/// Unit, floor and building-part words, and number suffixes: not part of a street's name.
const UNIT: &[&str] = &[
    "apt",
    "app",
    "apto",
    "apartamento",
    "apartment",
    "ap",
    "suite",
    "ste",
    "unit",
    "of",
    "ofic",
    "oficina",
    "office",
    "sala",
    "sl",
    "loja",
    "lj",
    "local",
    "loc",
    "dpto",
    "depto",
    "departamento",
    "dep",
    "piso",
    "pso",
    "andar",
    "planta",
    "pta",
    "puerta",
    "esc",
    "escalera",
    "bloco",
    "bloc",
    "bloque",
    "bl",
    "blok",
    "torre",
    "nave",
    "int",
    "interior",
    "interno",
    "ext",
    "fl",
    "floor",
    "et",
    "etaj",
    "etg",
    "etage",
    "étage",
    "stock",
    "og",
    "eg",
    "dg",
    "ug",
    "top",
    "stiege",
    "stg",
    "tür",
    "whg",
    "wohnung",
    "lok",
    "lokal",
    "kv",
    "scala",
    "sc",
    "bus",
    "bte",
    "boîte",
    "kat",
    "daire",
    "lgh",
    "vån",
    "våning",
    "tr",
    "th",
    "tv",
    "mf",
    "sal",
    "em",
    "emelet",
    "fszt",
    "ajtó",
    "lph",
    "as",
    "krs",
    "kerros",
    "rak",
    "leil",
    "hs",
    "huis",
    "bg",
    "dcha",
    "izq",
    "izda",
    "dch",
    "izquierda",
    "derecha",
    "bajo",
    "entlo",
    "pral",
    "ático",
    "piano",
    "pok",
    "piętro",
    "patro",
    "byt",
    "conj",
    "cj",
    "lote",
    "lt",
    "cs",
    "casa",
    "fundos",
    "box",
    "esq",
    "dto",
    "frente",
    "cave",
    "bis",
    "ter",
    "quater",
    "bj",
    "plan",
    "ent",
    "entº",
    "sout",
    "bv",
    "trappor",
    "trappa",
    "ép",
    "edf",
    "edif",
    "edificio",
    "galpao",
    "galpão",
    "кв",
    "оф",
    "офис",
    "эт",
    "этаж",
    "корп",
    "стр",
    "строение",
    "пом",
    "помещ",
    "помещение",
    "ком",
    "комн",
    "литер",
    "лит",
    "вх",
    "ет",
    "ап",
    "етаж",
    "спрат",
    "кім",
    "офіс",
    "корпус",
    "секція",
    "поверх",
    "під'їзд",
    "під’їзд",
    "підʼїзд",
    "подъезд",
    "відділення",
    "отделение",
    "приміщення",
    "прим",
    "квартира",
    "pb",
    "postbus",
    "bp",
    "cp",
    "apartado",
    "postfach",
    "rt",
    "rw",
    "mz",
    "manzana",
    "fsz",
    "földszint",
    "épület",
    "lépcsőház",
    "lantai",
];

/// Floor words written after their number ("2 этаж"): the number before one is a floor.
pub(super) const FLOOR_AFTER: &[&str] = &[
    "этаж",
    "эт",
    "етаж",
    "поверх",
    "floor",
    "fl",
    "kat",
    "emelet",
    "em",
    "krs",
    "kerros",
    "vån",
    "våning",
    "piętro",
    "patro",
    "sal",
    "stock",
    "og",
    "etage",
    "étage",
];

/// Suffix words kept with the number ("12 bis").
const SUFFIX: &[&str] = &["bis", "ter", "quater"];

/// Words before a house number, longest first where one starts another.
const MARKERS: &[&str] = &[
    "número",
    "numero",
    "núm",
    "num",
    "nro",
    "nr",
    "nº",
    "n°",
    "no",
    "n.",
    "№",
    "дом",
    "д",
    "будинок",
    "буд",
    "č.p",
    "čp",
    "br.",
    "#",
];

/// Endings of an ordinal (`1er`, `2nd`, `3º`, `2-й`), which is not a house number.
pub(super) const ORDINAL: &[&str] =
    &["st", "nd", "rd", "th", "er", "e", "ème", "eme", "º", "ª", "°", "-й", "-я", "-го", "-ий", "-е"];

/// Punctuation taken off both ends of a word before it is looked up.
const PUNCT: &[char] = &['.', ',', ':', ';', '(', ')', '"', '\'', '„', '“', '”', '«', '»'];

pub(super) static ROAD_SET: LazyLock<HashSet<&str>> = LazyLock::new(|| ROAD.iter().copied().collect());
static TYPE_SET: LazyLock<HashSet<&str>> = LazyLock::new(|| ROAD.iter().chain(STREET_TYPE).copied().collect());
pub(super) static UNIT_SET: LazyLock<HashSet<&str>> = LazyLock::new(|| UNIT.iter().copied().collect());

/// A house number for comparing: lower case, letters and digits only, no leading zeros
/// ("85-42" and "8542", "0401" and "401" are the same number; "242A" and "242" are not).
pub(crate) fn norm_number(n: &str) -> String {
    let s: String = n.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    let t = s.trim_start_matches('0');
    if t.is_empty() && !s.is_empty() { "0".into() } else { t.to_string() }
}

/// Whether `got`, the number a geocoder answered with, is another house's than `sent`. `line` is
/// the address as sent, without its postcode. Only a clear difference counts. A number that stands
/// anywhere in the line is not another house's, since `sent` may have been read wrongly from it
/// ("1200 - 201 Example Avenue", "7th Floor, 48 Example Street"); nor is any when `sent` is not
/// in the line at all (a source's number field that its address leaves out), nor one that says more than
/// was sent ("1841/4" for "4"), or a range that takes in the other ("12-16" for "14"). An ordinal
/// is no house number to compare with ("48th Floor, One Example Avenue").
pub(crate) fn other_number(line: &str, sent: &str, got: &str) -> bool {
    let (l, s, g) = (digit_runs(line), digit_runs(sent), digit_runs(got));
    let within = |a: &[String], b: &[String]| a.iter().all(|p| b.contains(p));
    let ordinal = sent.trim_start_matches(|c: char| c.is_ascii_digit()).to_lowercase();
    !(s.is_empty()
        || g.is_empty()
        || ["st", "nd", "rd", "th"].contains(&ordinal.as_str())
        || norm_number(sent) == norm_number(got)
        || !within(&s, &l)
        || within(&g, &l)
        || within(&s, &g)
        || in_one_range(sent, got))
}

/// Whether two numbers, one or both a range, take in the same house: "12-16" and "14".
pub(super) fn in_one_range(a: &str, b: &str) -> bool {
    matches!((span(a), span(b)), (Some(a), Some(b)) if a.0 <= b.1 && b.0 <= a.1)
}

/// The widest range read as one: "554-700" is, "5-201" (unit 5 of 201) is not.
const RANGE_MAX: u64 = 150;

/// The numbers a house number takes in: "14" as (14, 14), "12-16" as (12, 16), "1234-36" as
/// (1234, 1236). `None` for any other: "85-42", "3-5-1", a block and house ("37-08"), or a unit and
/// house, which lie further apart than a range does ("101-19052").
fn span(n: &str) -> Option<(u64, u64)> {
    let runs = digit_runs(n);
    let (lo, hi) = match runs.as_slice() {
        [one] => (one, one.clone()),
        _ if n.contains("-0") => return None,
        [lo, hi] if n.contains(['-', '–']) && hi.len() < lo.len() => {
            (lo, format!("{}{hi}", &lo[..lo.len() - hi.len()]))
        }
        [lo, hi] if n.contains(['-', '–']) => (lo, hi.clone()),
        _ => return None,
    };
    let (lo, hi) = (lo.parse().ok()?, hi.parse().ok()?);
    (lo..=lo + RANGE_MAX).contains(&hi).then_some((lo, hi))
}

/// The digit runs of a number, full-width digits read as ASCII, leading zeros dropped:
/// "3-5-1", "3丁目5番1号" and "３－５－１" are all [3, 5, 1].
pub(crate) fn digit_runs(n: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in n.chars() {
        match ascii_digit(c) {
            Some(d) => cur.push(d),
            None if !cur.is_empty() => out.push(trim_zeros(std::mem::take(&mut cur))),
            None => {}
        }
    }
    if !cur.is_empty() {
        out.push(trim_zeros(cur));
    }
    out
}

pub(super) fn is_digit(c: char) -> bool {
    ascii_digit(c).is_some()
}

pub(crate) fn ascii_digit(c: char) -> Option<char> {
    match c {
        '0'..='9' => Some(c),
        '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32),
        _ => None,
    }
}

pub(crate) fn trim_zeros(s: String) -> String {
    let t = s.trim_start_matches('0');
    if t.is_empty() { "0".into() } else { t.into() }
}

/// The byte range in `s` of a house number written after the street, by the rule in the module
/// notes; `None` when there is none, `s` starts with a digit, or the country is not in
/// [`NUMBER_AFTER`]. `s` is the trimmed street line.
pub(crate) fn after_street(s: &str, country: Option<&str>, postcode: Option<&str>) -> Option<Range<usize>> {
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) || !NUMBER_AFTER.contains(&country?) {
        return None;
    }
    let postcode = postcode_parts(postcode);
    let postcode = postcode.as_slice();
    let s = &unbracket(s);
    if let Some(r) = marked(s, postcode) {
        return Some(r);
    }
    let parts = parts(s);
    let first = tokens(s, parts[0].clone());
    let mut seen_digit = false;
    for k in 0..first.len() {
        let t = &s[first[k].clone()];
        if seen_digit && !digit_led(t) && UNIT_SET.contains(bare(t).as_str()) {
            break;
        }
        if let Some(r) = candidate(s, &first, k, &first[..k], postcode, false) {
            return Some(r);
        }
        seen_digit |= digit_led(t);
    }
    if let Some(second) = parts.get(1)
        && first.iter().any(|t| is_name(&s[t.clone()]))
    {
        let second = tokens(s, second.clone());
        if second.first().is_some_and(|t| digit_led(&s[t.clone()])) {
            return candidate(s, &second, 0, &first, postcode, true);
        }
    }
    None
}

/// Where a source's number field `n` sits in the street: at the start when the street starts
/// with it, else its last appearance as a whole word (ASCII case aside). `None` when it is not
/// there or does not start with a digit.
pub(crate) fn find_in(street: &str, n: &str) -> Option<usize> {
    if !n.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    // At the start, not as the beginning of a longer number ("242" in "2425 Main St").
    if street.starts_with(n) && !street[n.len()..].starts_with(|c: char| c.is_ascii_digit()) {
        return Some(0);
    }
    let (hay, needle) = (street.to_ascii_lowercase(), n.to_ascii_lowercase());
    let word = |at: usize| {
        let before = hay[..at].chars().next_back();
        let after = hay[at + needle.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    };
    hay.rmatch_indices(&needle).map(|(at, _)| at).find(|&at| word(at))
}

/// Whether a street's leading token `first` is a floor or unit rather than its house number:
/// a floor ("8F", "8階") where floors are written that way, or digits with letters glued on
/// ("6A") when a plain number comes later ("6A Shibuya INCS, 1-18-1 Dougenzaka",
/// "8F oak meguro, 2-13-30"). "12B Main St" keeps its number.
pub(crate) fn leading_floor_or_unit(street: &str, first: &str, country: Option<&str>) -> bool {
    let digits = first.bytes().take_while(u8::is_ascii_digit).count();
    let suffix = &first[digits..];
    if digits == 0 || !suffix.chars().any(char::is_alphabetic) {
        return false;
    }
    let floors_as_f = matches!(country, Some("JP" | "KR" | "CN" | "TW" | "HK" | "MO"));
    if suffix == "階" || (floors_as_f && suffix.eq_ignore_ascii_case("F")) {
        return true;
    }
    // A later plain number ("2-13-30", "148") that starts the rest of an address: not the last
    // word ("Engineering Drive 1", "Route 61") and not after a road or unit word or "#".
    let words: Vec<&str> = street[first.len()..]
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|t| !t.is_empty())
        .collect();
    words.iter().enumerate().any(|(k, t)| {
        let plain = t.starts_with(|c: char| c.is_ascii_digit())
            && t.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '/');
        let before = if k == 0 { first } else { words[k - 1] };
        let prev = bare(before);
        plain
            && k + 1 < words.len()
            && !before.ends_with('#')
            && !ROAD_SET.contains(prev.as_str())
            && !UNIT_SET.contains(prev.as_str())
    })
}

/// Words after a number that make it part of a street's name ("8 Street SW", "7 Mile Rd").
const NUMBERED_STREET: &[&str] = &[
    "street",
    "st",
    "avenue",
    "ave",
    "av",
    "road",
    "rd",
    "drive",
    "dr",
    "boulevard",
    "blvd",
    "lane",
    "ln",
    "way",
    "place",
    "pl",
    "court",
    "ct",
    "terrace",
    "crescent",
    "cres",
    "trail",
    "parkway",
    "pkwy",
    "mile",
    "line",
    "concession",
    "sideroad",
    "range",
];

/// Whether a street's leading number is a unit's, the house number coming straight after it:
/// "200, 15511 - 123 Avenue NW", "6 4444 Eastgate Pkwy", "3 26 Larkins St". A second number that
/// names a street leaves the first as the house number: "609 8 Street SW".
pub(crate) fn unit_before_number(street: &str, first: &str) -> bool {
    let mut words = street[first.len()..].split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty());
    let Some(next) = words.next() else { return false };
    let digits = next.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || next[digits..].chars().count() > 1 || !next[digits..].chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let Some(after) = words.next() else { return false };
    let after = bare(after);
    !TYPE_SET.contains(after.as_str()) && !NUMBERED_STREET.contains(&after.as_str())
}

/// Whether `n` appears again as a whole word in `street` from byte `from` on, other than as a
/// unit's number ("Hauptstraße 5, Wohnung 5" is fine; "44, Solnechniy pereulok, 44" is not).
pub(crate) fn repeated_after(street: &str, from: usize, n: &str) -> bool {
    let (hay, needle) = (street.to_ascii_lowercase(), n.to_ascii_lowercase());
    hay[from..].match_indices(&needle).map(|(i, _)| from + i).any(|at| {
        let before = hay[..at].chars().next_back();
        let after = hay[at + needle.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric)
            && !after.is_some_and(char::is_alphanumeric)
            && !after_unit(street, at)
    })
}

/// The postcode and its pieces between punctuation and spaces, normalised: "1000-073" gives
/// `1000073`, `1000` and `73`.
fn postcode_parts(postcode: Option<&str>) -> Vec<String> {
    let Some(p) = postcode else { return Vec::new() };
    std::iter::once(p)
        .chain(p.split(|c: char| !c.is_alphanumeric()))
        .map(norm_number)
        .filter(|p| !p.is_empty())
        .collect()
}

/// `s` with each bracketed part, brackets included, blanked out byte for byte, so offsets hold.
fn unbracket(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        if c == '(' {
            depth += 1;
        }
        if depth > 0 {
            out.extend(std::iter::repeat_n(' ', c.len_utf8()));
        } else {
            out.push(c);
        }
        if c == ')' && depth > 0 {
            depth -= 1;
        }
    }
    out
}

/// A number after a marker word (`No. 5`, `д. 5`), the first one found.
fn marked(s: &str, postcode: &[String]) -> Option<Range<usize>> {
    let mut prev: Option<char> = None;
    for (i, c) in s.char_indices() {
        let at_word_start = !prev.is_some_and(char::is_alphanumeric);
        prev = Some(c);
        if !at_word_start || after_unit(s, i) {
            continue;
        }
        for m in MARKERS {
            let Some(len) = starts_with_folded(&s[i..], m) else { continue };
            let b = s.as_bytes();
            let mut j = i + len;
            if j < b.len() && (b[j] == b'.' || b[j] == b':') {
                j += 1;
            }
            while j < b.len() && b[j] == b' ' {
                j += 1;
            }
            let attached = j == i + len;
            let touches = m.chars().last().is_some_and(char::is_alphabetic) && *m != "nº";
            if j < b.len()
                && b[j].is_ascii_digit()
                && !(attached && touches)
                && let Some(r) = number_at(s, j, postcode)
            {
                return Some(r);
            }
            break;
        }
    }
    None
}

/// Whether the word before byte `i` is a unit word: a marker there numbers an entrance, a flat
/// or a branch ("вул. Бориса Гмирі, 13, під'їзд №1"), not the house.
pub(super) fn after_unit(s: &str, i: usize) -> bool {
    let word = s[..i].trim_end().rsplit(|c: char| c.is_whitespace() || c == ',' || c == ';').next().unwrap_or("");
    UNIT_SET.contains(bare(word).as_str())
}

/// The byte length of `marker` at the start of `s`, compared a lower-cased character at a time.
fn starts_with_folded(s: &str, marker: &str) -> Option<usize> {
    let mut chars = s.char_indices();
    for m in marker.chars() {
        let (_, c) = chars.next()?;
        let mut lower = c.to_lowercase();
        if lower.next() != Some(m) || lower.next().is_some() {
            return None;
        }
    }
    Some(chars.next().map_or(s.len(), |(i, _)| i))
}

/// The street's parts: split at commas (not one between two digits), semicolons and " - ".
fn parts(s: &str) -> Vec<Range<usize>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let (mut lo, mut i) = (0, 0);
    while i < b.len() {
        let decimal = i > 0 && b[i - 1].is_ascii_digit() && b.get(i + 1).is_some_and(u8::is_ascii_digit);
        if (b[i] == b',' && !decimal) || b[i] == b';' {
            out.push(lo..i);
            lo = i + 1;
        } else if b[i..].starts_with(b" - ") {
            out.push(lo..i);
            lo = i + 3;
            i += 3;
            continue;
        }
        i += 1;
    }
    out.push(lo..b.len());
    out
}

/// The whitespace-separated tokens of `s` within `r`.
fn tokens(s: &str, r: Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s[r.clone()].char_indices() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(r.start + i),
            (true, Some(st)) => {
                out.push(st..r.start + i);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(st) = start {
        out.push(st..r.end);
    }
    out
}

/// Token `k` of a part as the house number, under the tests of rule 4. `before` is every token
/// before it in the street; `second_part` when the token opens the second part.
fn candidate(
    s: &str,
    toks: &[Range<usize>],
    k: usize,
    before: &[Range<usize>],
    postcode: &[String],
    second_part: bool,
) -> Option<Range<usize>> {
    let t = &s[toks[k].clone()];
    if !digit_led(t) || !named_before(s, before) {
        return None;
    }
    if !second_part && k > 0 {
        let prev = bare(&s[toks[k - 1].clone()]);
        if ROAD_SET.contains(prev.as_str()) || UNIT_SET.contains(prev.as_str()) {
            return None;
        }
    }
    let after = &toks[k + 1..];
    if after.iter().any(|a| is_name(&s[a.clone()])) {
        return None;
    }
    if after.first().is_some_and(|a| FLOOR_AFTER.contains(&bare(&s[a.clone()]).as_str())) {
        return None;
    }
    number_at(s, toks[k].start, postcode)
}

/// A name comes before: a word of two letters or more, and a token that is not a road or
/// street-type word.
fn named_before(s: &str, before: &[Range<usize>]) -> bool {
    let words = || before.iter().map(|r| &s[r.clone()]);
    words().any(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 2)
        && words().any(|w| w.chars().any(char::is_alphanumeric) && !TYPE_SET.contains(bare(w).as_str()))
}

fn stop(c: char) -> bool {
    c.is_whitespace() || c == ',' || c == ';'
}

/// The house number whose first digit is at `i`: its token with trailing punctuation off, and
/// a suffix after it. `None` for an ordinal, zero, or a number in the postcode.
fn number_at(s: &str, i: usize, postcode: &[String]) -> Option<Range<usize>> {
    let raw = s[i..].find(stop).map_or(s.len(), |n| i + n);
    let mut end = i + s[i..raw].trim_end_matches(['.', ':', ')', '-', '/']).len();
    // A word joined on by a dash or slash is not part of the number ("15-ALCABRE").
    if let Some(p) = s[i..end].char_indices().find_map(|(p, c)| {
        let mut rest = s[i + p + c.len_utf8()..end].chars();
        let word = rest.next().is_some_and(char::is_alphabetic) && rest.next().is_some_and(char::is_alphabetic);
        ((c == '-' || c == '/') && word).then_some(p)
    }) {
        end = i + p;
    }
    let tok = &s[i..end];
    let digits = tok.bytes().take_while(u8::is_ascii_digit).count();
    if digits < tok.len() && ORDINAL.contains(&tok[digits..].to_lowercase().as_str()) {
        return None;
    }
    // Over five digits is a code, not a house number ("Kivra: 559335-8293"), but for a made-up
    // number: 1 and five digits.
    if digits > 6 || (digits == 6 && !tok.starts_with('1')) {
        return None;
    }
    let n = norm_number(tok);
    if n == "0" || (n.chars().count() >= 3 && postcode.contains(&n)) {
        return None;
    }
    if end == raw {
        let next = raw + (s.len() - raw - s[raw..].trim_start().len());
        if next > raw {
            let next_end = s[next..].find(stop).map_or(s.len(), |n| next + n);
            if is_suffix(&s[next..next_end]) {
                return Some(i..next + s[next..next_end].trim_end_matches(['.', ':', ')']).len());
            }
        }
    }
    Some(i..end)
}

fn digit_led(t: &str) -> bool {
    t.starts_with(|c: char| c.is_ascii_digit())
}

/// A word lower-cased with punctuation off its ends.
pub(super) fn bare(t: &str) -> String {
    t.trim_matches(PUNCT).to_lowercase()
}

/// A word of a street's name: two letters or more, not a unit word, not a Roman numeral.
fn is_name(t: &str) -> bool {
    if digit_led(t) {
        return false;
    }
    let b = bare(t);
    b.chars().filter(|c| c.is_alphabetic()).count() >= 2
        && !UNIT_SET.contains(b.as_str())
        && !b.chars().all(|c| matches!(c, 'i' | 'v' | 'x' | 'l'))
}

/// A lone letter or `bis`/`ter`/`quater`.
fn is_suffix(t: &str) -> bool {
    let b = bare(t);
    let mut chars = b.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.is_alphabetic()) || SUFFIX.contains(&b.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num<'a>(s: &'a str, country: &str) -> Option<&'a str> {
        number_in(s, country, None)
    }

    fn number_in<'a>(s: &'a str, country: &str, postcode: Option<&str>) -> Option<&'a str> {
        after_street(s, Some(country), postcode).map(|r| &s[r])
    }

    #[test]
    fn another_number_is_another_house() {
        let other = |line: &str, sent: &str, got: &str| other_number(line, sent, got);
        assert!(other("12 Main St, Dover", "12", "14"));
        assert!(other("85-42 Example St, Queens", "85-42", "85-10"));
        assert!(other("Musterstraße 5/43, Wien", "5/43", "5/40"));
        assert!(other("3-5-1 Johoku", "3-5-1", "6"));
        // the same house, or one that may be
        for (sent, got) in [
            ("53A", "53"),
            ("53", "53 b"),
            ("4", "1841/4"),
            ("72/43", "43"),
            ("0401", "401"),
            ("8542", "85-42"),
            ("14", "12-16"),
            ("12-16", "14"),
            ("1236", "1234-38"),
            ("1234-36", "1235"),
            ("141-159", "141-149"),
            ("554-700", "550-554"),
            ("３－５", "3-5"),
            ("A", "7"),
            ("7", "A"),
        ] {
            assert!(!other(&format!("{sent} Main St"), sent, got), "{sent} {got}");
        }
        // the number sent was read wrongly from the line, and the answer's stands in it
        assert!(!other("1200 - 201 Example Avenue, Winnipeg", "1200", "201"));
        assert!(!other("7th Floor, 48 Example Street, New York", "7th", "48"));
        // no house number was read, and the real one is spelled out
        assert!(!other("48th Floor, One Example Avenue, New York", "48th", "1"));
        // a range is its two ends in order: "85-42" is one number
        assert_eq!((span("12-16"), span("1234-36"), span("14")), (Some((12, 16)), Some((1234, 1236)), Some((14, 14))));
        for n in ["85-42", "37-08", "3-5-1", "12/16", "101-19052", "1011-901", "5-201", ""] {
            assert_eq!(span(n), None, "{n}");
        }
        assert!(other("37-08 Example St, Queens", "37-08", "37-52"));
        assert!(other("101-19052 Example Avenue, Surrey", "101-19052", "16140"));
        // the source's number is not in the address that was sent
        assert!(!other("Zeestraat, Noordwijkerhout", "14", "20"));
    }

    #[test]
    fn last_in_the_street() {
        assert_eq!(num("Calle Mayor 5", "ES"), Some("5"));
        assert_eq!(num("Breitenweg 9", "DE"), Some("9"));
        assert_eq!(num("Berliner Straße 5", "DE"), Some("5"));
        assert_eq!(num("Hauptstr. 21", "DE"), Some("21"));
        assert_eq!(num("Dr. Kocha 38", "PL"), Some("38"));
        assert_eq!(num("Avenida 9 de Julio 1000", "AR"), Some("1000"));
        assert_eq!(num("calle 7 2543", "CL"), Some("2543"));
    }

    #[test]
    fn suffixes() {
        assert_eq!(num("Via Roma 12/A", "IT"), Some("12/A"));
        assert_eq!(num("Kivimäentie 15 B", "FI"), Some("15 B"));
        assert_eq!(num("Kivimäentie 15 B 1, 01620 VANTAA", "FI"), Some("15 B"));
        assert_eq!(num("Hauptstraße 9a", "DE"), Some("9a"));
        assert_eq!(num("Laan 2-8", "NL"), Some("2-8"));
        assert_eq!(num("Via Roma 12 bis", "IT"), Some("12 bis"));
        assert_eq!(num("Пр-т. Свободный 66 б", "RU"), Some("66 б"));
        assert_eq!(num("Fő utca 5.", "HU"), Some("5"));
        assert_eq!(num("ALDEKOENA AUZOA, 125- 5ºG", "ES"), Some("125"));
        // A letter after a number with a full stop is a building, not a suffix.
        assert_eq!(num("Wesselényi út 38. C. ép. 1. em. 3. ajtó", "HU"), Some("38"));
    }

    #[test]
    fn comma_forms() {
        assert_eq!(num("ул. Ленина, 5", "RU"), Some("5"));
        assert_eq!(num("Rua Augusta, 123", "BR"), Some("123"));
        assert_eq!(num("Пряшевская,3", "UA"), Some("3"));
        assert_eq!(num("VIA ROMA, 126", "IT"), Some("126"));
        assert_eq!(num("CORSO 4 NOVEMBRE, 106", "IT"), Some("106"));
        assert_eq!(num("Calle Mayor 5, 3º B", "ES"), Some("5"));
        assert_eq!(num("Rua Do Retiro, 1498 - Parque do Colégio", "BR"), Some("1498"));
        assert_eq!(num("Strandgyden 25, Baaring Mark", "DK"), Some("25"));
        // The third part is not looked at, nor a second that does not start with a number.
        assert_eq!(num("AVDA MARÍTIMA, EDIFICIO JARDÍN DEL MAR, 25", "ES"), None);
        assert_eq!(num("Rue de Houffalize, Nadrin 28", "BE"), None);
        // A decimal comma does not split the street.
        assert_eq!(num("STRADA PROVINCIALE KM 7,55 35", "IT"), Some("35"));
    }

    #[test]
    fn markers() {
        assert_eq!(num("ул. Плеханова, д. 4", "RU"), Some("4"));
        assert_eq!(num("Преображенский вал Ул., д. 25 корп. 2, оф. 101", "RU"), Some("25"));
        assert_eq!(num("вул. Троїцька, будинок 17", "UA"), Some("17"));
        assert_eq!(num("Mebusevleri Süslü Sokak No:18 Tandoğan Çankaya/ANKARA", "TR"), Some("18"));
        assert_eq!(num("TERSANE CAD.ARAP KAYYUM SOK.NO:23 KARAKÖY", "TR"), Some("23"));
        assert_eq!(num("Str. DR. CONSTANTIN ANGELESCU, Nr. 2, Bloc S60", "RO"), Some("2"));
        assert_eq!(num("Jl. M.H. Thamrin No. 12, RT.2/RW.1", "ID"), Some("12"));
        assert_eq!(num("Rua Bela São Tiago nº16 Fração CN", "PT"), Some("16"));
        assert_eq!(num("str. бул. Витоша № 66, fl. 4", "BG"), Some("66"));
        assert_eq!(num("AV. 3 # 19 Col. Educacion", "MX"), Some("19"));
        assert_eq!(num("č.p. 173", "CZ"), Some("173"));
        // After a unit word a marker numbers the unit: an entrance, a branch, a flat.
        assert_eq!(num("вул. Бориса Гмирі, 13, під'їзд №1 (ТІЛЬКИ ДЛЯ МЕШКАНЦІВ)", "UA"), Some("13"));
        assert_eq!(num("просп. Незалежності, 59а, прим.92, біля відділення №4", "UA"), Some("59а"));
        assert_eq!(num("ул. Ленина, 5, кв. № 12", "RU"), Some("5"));
        // A marker must stand apart: "Nordstraße", "No5", the Brazilian highway "BR 369".
        assert_eq!(num("Nordstraße 7", "DE"), Some("7"));
        assert_eq!(num("ROD MELLO PEIXOTO, BR 369, KM 88", "BR"), None);
    }

    #[test]
    fn numbers_that_name_the_road() {
        assert_eq!(num("Route 66", "DE"), None);
        assert_eq!(num("Highway 101", "MX"), None);
        assert_eq!(num("Calle 13", "ES"), None);
        assert_eq!(num("Carrera 7", "MX"), None);
        assert_eq!(num("Ruta 5 km 1020", "CL"), None);
        assert_eq!(num("Straße 70", "DE"), None);
        assert_eq!(num("Rua 5, 123", "BR"), Some("123"));
        assert_eq!(num("Strada 1 Mai", "RO"), None);
        assert_eq!(num("ul. 3 Maja", "PL"), None);
        assert_eq!(num("Piazza 4 Novembre", "IT"), None);
        assert_eq!(num("Q 3 1-3", "DE"), None);
        assert_eq!(num("Carretera Pollença-Port de Pollença, km. 54,1 S/N", "ES"), None);
        assert_eq!(num("CARRETERA NACIONAL 340", "ES"), None);
        assert_eq!(num("EJE 130 145", "MX"), Some("145"));
        assert_eq!(num("PONIENTE 150 660 C", "MX"), Some("660 C"));
        assert_eq!(num("RONDA DEL SUR 10", "ES"), Some("10"));
    }

    #[test]
    fn units_floors_and_postcodes() {
        assert_eq!(num("Marszałkowska 10 lok. 5", "PL"), Some("10"));
        assert_eq!(num("General Holley 2381 Depto 1404", "CL"), Some("2381"));
        assert_eq!(num("VIA LANZA, 106 SCALA A", "IT"), Some("106"));
        assert_eq!(num("KM 282 LT 023 2", "MX"), None);
        assert_eq!(num("CTRA FEDERAL CHETUMAL KM 282 LT 023 2", "MX"), None);
        assert_eq!(num("Гражданский Пр., 2 этаж", "RU"), None);
        assert_eq!(num("Avenida Del Libertador 15460 1er Piso", "AR"), Some("15460"));
        assert_eq!(number_in("Calle Mayor, 28013", "ES", Some("28013")), None);
        assert_eq!(number_in("Calle Mayor 28013", "ES", Some("28013")), None);
        assert_eq!(number_in("Kauratie 5, 29250 NAKKILA", "FI", Some("FI-29250")), Some("5"));
        assert_eq!(number_in("Kauratie 29250", "FI", Some("FI-29250")), None);
        assert_eq!(num("ATHENS AVENUE 0", "GR"), None);
        assert_eq!(num("Rippl-Rónai utca 13. fsz 2 a.", "HU"), Some("13"));
        assert_eq!(num("JL. RAYA BOGOR KM 35 RT 001 RW 020", "ID"), None);
        assert_eq!(num("AV RUIZ CORTINES MZ 1 LT 20 PISO 4", "MX"), None);
        // Post-office boxes, codes and words joined on.
        assert_eq!(num("Nikkelstr. 17 PB 50508", "NL"), Some("17"));
        assert_eq!(num("PL 5, 01601 VANTAA", "FI"), None);
        assert_eq!(num("Box 123", "SE"), None);
        assert_eq!(num("Kivra: 559335-8293", "SE"), None);
        assert_eq!(num("SPBU 5460257", "ID"), None);
        assert_eq!(num("Avenida Brasil, 34401", "BR"), Some("34401"));
        assert_eq!(num("CMNO VIÑA GRANDE 15-ALCABRE", "ES"), Some("15"));
        // Only the whole postcode or a whole piece of it: 7 raised by 100,000 is not "1000-073".
        assert_eq!(number_in("Rua Bernardo Passos Nr. 100007 r/c", "PT", Some("1000-073")), Some("100007"));
        assert_eq!(num("Broekenhoek(M) 10", "BE"), Some("10"));
        assert_eq!(num("VIA IVREA, 76/A (CASCINE VICA)", "IT"), Some("76/A"));
        assert_eq!(num("Jl Diponogoro (Selatan SMP N. 1 TABANAN)", "ID"), None);
    }

    #[test]
    fn only_where_the_number_goes_after() {
        assert_eq!(num("Calle Mayor 5", "US"), None);
        assert_eq!(num("Calle 13 # 45-67", "CO"), None);
        assert_eq!(num("Rue de Rivoli 5", "FR"), None);
        assert_eq!(num("Main Street 5", "GB"), None);
        assert_eq!(after_street("Calle Mayor 5", None, None), None);
        // A leading number is not this module's: Row::number reads it as before.
        assert_eq!(num("5 Calle Mayor", "ES"), None);
        assert_eq!(num("", "ES"), None);
    }
}
