//! What each number in an address stands for, to tell a house found by the wrong one: "3rd Floor,
//! 37 Example Esplanade" answered with 3 Example Esplanade.

use std::ops::Range;

use super::number::{FLOOR_AFTER, ORDINAL, ROAD_SET, UNIT_SET, bare, digit_runs, in_one_range, is_digit, norm_number};
use super::{Row, contains_words};

/// Unit words that a house number can follow just as well ("Building 28, Sample Road"), or that
/// mean something else in another language ("of", "as").
const EITHER: &[&str] = &[
    "torre", "nave", "bloco", "bloc", "bloque", "bl", "blok", "edf", "edif", "edificio", "galpao", "galpão", "ép",
    "épület", "casa", "lote", "lt", "of", "as", "th", "tr", "tv", "top", "plan", "hs", "huis", "ent", "ext", "esq",
    "frente", "cave", "et", "bis", "ter", "quater", "mf", "bv", "cs", "bg", "sc", "dg", "bus",
];

/// Words for a unit or floor that [`UNIT_SET`] leaves out.
const ALSO: &[&str] = &["room", "rm", "flat", "shop", "level", "lvl", "units", "suites", "rooms", "salas", "ofis"];

/// Floor words that need an ordinal or a full stop on the number before them ("2. Stock").
const FLOOR_ORDINAL: &[&str] = &["stock", "og", "em", "sal", "kat", "piso", "andar", "planta", "piano"];

/// Floors named without a number: "Third Floor 24 Example Street" has its floor.
const FLOOR_NAMES: &[&str] = &[
    "ground",
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "lower",
    "upper",
    "top",
    "mezzanine",
];

/// Between a unit word and its number: "Suite No. 5", "офис № 12".
const NUMBER_WORD: &[&str] = &["no", "nr", "n", "nº", "n°", "№", "num"];

const KM: &[&str] =
    &["km", "kms", "kilometer", "kilometre", "kilómetro", "kilometro", "quilômetro", "quilometro", "км"];

/// Words before the number of a building, a plot, a district, a road or a post office box that
/// [`UNIT_SET`] and [`ROAD_SET`] leave out.
const PLACE: &[&str] = &[
    "building",
    "bldg",
    "ed",
    "tower",
    "block",
    "blk",
    "kiosk",
    "tenancy",
    "stall",
    "stand",
    "gate",
    "terminal",
    "basement",
    "lot",
    "plot",
    "parcela",
    "survey",
    "phase",
    "part",
    "sector",
    "sec",
    "section",
    "seksyen",
    "quadra",
    "qd",
    "zone",
    "zona",
    "khu",
    "group",
    "tổ",
    "to",
    "road",
    "rd",
    "hiway",
    "nationale",
    "départementale",
    "territoriale",
    "prov",
    "rn",
    "lane",
    "jalan",
    "jl",
    "jln",
    "soi",
    "box",
    "bx",
    "gpo",
    "postale",
    "casilla",
];

/// Words after the number of a road ("1230. Sokak", "Example-ro 38-gil", "5 de Mayo") or of a plot.
const NAME_AFTER: &[&str] = &["sokak", "sok", "sk", "gil", "beon-gil", "de", "hrsz"];

/// "Sin número": the address says that it has none.
const UNNUMBERED: &str = "s/n";

/// The fewest digits of a postcode's number that count: "One Example St, SW1A 1AA" can be house 1.
const POSTCODE_DIGITS: usize = 3;

/// The most digits of a house number.
const HOUSE_DIGITS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// A house number, or anything not known to be something else.
    House,
    Unit,
    Km,
    Postcode,
    /// A postcode's number too short to tell from a house number: neither is assumed.
    PostcodePart,
}

/// Whether `got`, the number a geocoder answered with, stands in `line` (the address as sent) only
/// as something other than a house number: a floor, a unit, a kilometre or the postcode. `texts`
/// are the answer's label and saved fields.
///
/// A unit's number may be the house after all when the line has no other number to be it ("Unit 46B
/// Sample Road"), and a unit or kilometre that the answer writes as one is the one asked for ("Jl.
/// Contoh km 32").
pub(crate) fn not_a_house_number<'a>(
    line: &str,
    postcode: Option<&str>,
    country: Option<&str>,
    got: &str,
    texts: impl IntoIterator<Item = &'a str>,
) -> bool {
    let all = numbers(line, postcode, country);
    let got_runs = digit_runs(got);
    let mut found = Vec::new();
    for g in &got_runs {
        let before = found.len();
        found.extend(all.iter().filter(|n| n.digits == *g).map(|n| n.role));
        if found.len() == before {
            return false; // not in the line: another check's concern
        }
    }
    if found.is_empty() || found.iter().any(|r| matches!(r, Role::House | Role::PostcodePart)) {
        return false;
    }
    if found.contains(&Role::Unit) && !all.iter().any(|n| n.role == Role::House) {
        return false;
    }
    let as_asked = |text: &str| {
        let mut written = numbers(text, None, country);
        written.retain(|n| got_runs.contains(&n.digits));
        !written.is_empty()
            && written.iter().all(|n| matches!(n.role, Role::Unit | Role::Km) && found.contains(&n.role))
    };
    !(as_asked(got) || texts.into_iter().any(as_asked))
}

/// Whether `got`, the number a geocoder answered with, is one of the numbers in the address. There
/// is no need to tell which one is the house's, so this also works where [`Row::number`] finds none
/// ("Example House, 37 Sample Road"). `None` when none of them is likely to be, or `got` is no number.
pub(crate) fn in_the_address(row: &Row, got: &str) -> Option<bool> {
    let line = row.line(true);
    let got_runs = digit_runs(got);
    let numbers = numbers(&line, row.postcode.as_deref(), row.country.as_deref());
    if got_runs.is_empty() {
        return None;
    }
    if numbers.iter().any(|n| got_runs.contains(&n.digits)) {
        return Some(true);
    }
    let low = line.to_lowercase();
    let apart = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
    if low
        .match_indices(UNNUMBERED)
        .any(|(i, s)| apart(low[..i].chars().next_back()) && apart(low[i + s.len()..].chars().next()))
    {
        return None;
    }
    let likely = |i: &usize| likely_the_house(row, &line, &numbers[*i], i + 1 == numbers.len());
    let mut likely = (0..numbers.len()).filter(likely).peekable();
    likely.peek()?;
    // "12-16" takes in 14, and "85-42" is 8542
    Some(likely.any(|i| {
        let n = &numbers[i];
        let whole = match numbers.get(i + 1) {
            Some(m) if matches!(line[n.at.end..m.at.start].trim(), "-" | "–" | "to") => {
                format!("{}-{}", n.digits, m.digits)
            }
            _ => n.digits.clone(),
        };
        norm_number(&whole) == norm_number(got) || in_one_range(&whole, got)
    }))
}

/// Whether the number `n` of `line` is likely the house's, `last` when no other follows it.
fn likely_the_house(row: &Row, line: &str, n: &Number, last: bool) -> bool {
    let (before, after) = (&line[..n.at.start], &line[n.at.end..]);
    let length = line[n.at.clone()].chars().count();
    let next = After::read(after);
    let ending = next.glued.as_str();
    if n.role != Role::House || length > HOUSE_DIGITS || ending == "f" || ORDINAL.contains(&ending) {
        return false;
    }
    // "Av. Ejemplo 0" has no number
    if n.digits == "0" || NAME_AFTER.contains(&ending) || ending.is_empty() && NAME_AFTER.contains(&next.word.as_str())
    {
        return false;
    }
    // Part of a code or of a longer number: "USJ21", "N-323", "Shop 1075-1076", "2.58". Chinese and
    // Japanese have no spaces.
    let marker = |w: &str| NUMBER_WORD.contains(&w);
    let (_, glued) = last_word(before);
    let code = glued.ends_with(|c| c < '\u{2e80}') && !(marker(&glued) && glued != "n");
    // A unit in Singapore, a house in Mexico
    let hash = before.trim_end().ends_with('#');
    let joined = |by: char, to: fn(char) -> bool| before.strip_suffix(by).is_some_and(|b| b.ends_with(to));
    let decimal = joined('.', is_digit) || after.strip_prefix('.').is_some_and(|a| a.starts_with(is_digit));
    if code || hash || decimal || joined('-', char::is_alphanumeric) {
        return false;
    }
    let (mut head, mut marked) = (before, false);
    let word = loop {
        let (rest, word) = last_word(head.trim_end_matches([' ', '.', ':', '#', '№', '-', 'º', '°', '\u{a0}']));
        if !marker(&word) {
            break word;
        }
        (head, marked) = (rest, true);
    };
    let w = word.as_str();
    let names = ROAD_SET.contains(w) || UNIT_SET.contains(w) || ALSO.contains(&w) || PLACE.contains(&w);
    let letter = w.chars().count() == 1 && w.chars().all(char::is_alphabetic);
    // "Dublin 2"
    let town = || row.city.as_deref().is_some_and(|c| contains_words(c, w));
    // Thailand numbers the side streets of a road: "Example Road 62", "Example 62"
    let side_street = row.country.as_deref() == Some("TH") && !marked && !w.is_empty();
    if names || letter || side_street || town() {
        return false;
    }
    match row.postcode.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        // given twice
        Some(p) => length < POSTCODE_DIGITS || norm_number(p) != n.digits,
        // not told apart by the source: "4350, Sampletown", but not "148 Sample Road"
        None => {
            let alone = after.trim_start().starts_with(',') || after.trim().is_empty();
            marked || !last || length < POSTCODE_DIGITS || length == POSTCODE_DIGITS && !alone
        }
    }
}

/// A number in a text: its digits, leading zeros dropped, where it stands and what for.
struct Number {
    digits: String,
    at: Range<usize>,
    role: Role,
}

/// Every number in `s`.
fn numbers(s: &str, postcode: Option<&str>, country: Option<&str>) -> Vec<Number> {
    let postcode = postcode.map(str::trim).filter(|p| !p.is_empty()).and_then(|p| {
        // The last whole one, but not where a house number would start the line.
        let whole = |at: usize| {
            !s[..at].ends_with(char::is_alphanumeric) && !s[at + p.len()..].starts_with(char::is_alphanumeric)
        };
        s.rmatch_indices(p).map(|(at, _)| at).find(|at| whole(*at)).filter(|at| *at > 0).map(|at| at..at + p.len())
    });
    let mut out: Vec<Number> = Vec::new();
    let mut at = 0;
    while let Some(i) = s[at..].find(is_digit).map(|i| at + i) {
        let end = s[i..].find(|c| !is_digit(c)).map_or(s.len(), |n| i + n);
        let digits = digit_runs(&s[i..end]).pop().unwrap_or_default();
        let role = if postcode.as_ref().is_some_and(|p| p.start <= i && end <= p.end) {
            if digits.len() >= POSTCODE_DIGITS { Role::Postcode } else { Role::PostcodePart }
        } else if out.last().is_some_and(|n| n.role == Role::Km) && matches!(&s[at..i], "." | "," | "+") {
            Role::Km // "km 12.5"
        } else {
            role(&s[..i], &s[end..], country)
        };
        out.push(Number { digits, at: i..end, role });
        at = end;
    }
    out
}

/// What a number between `before` and `after` stands for.
fn role(before: &str, after: &str, country: Option<&str>) -> Role {
    let next = After::read(after);
    if next.km(after) {
        return Role::Km;
    }
    if next.floor(before, after) {
        return Role::Unit;
    }
    // In Turkey "Apt" is a building, and the house number can follow it.
    let unit = |w: &str| {
        (UNIT_SET.contains(w) && !EITHER.contains(&w) || ALSO.contains(&w))
            && !(country == Some("TR") && ["apt", "ap"].contains(&w))
    };
    // The letters the number is glued to: "B" in "Unit B12", but nothing in "5/37" or "5-37".
    let (mut head, glued) = last_word(before);
    if KM.contains(&glued.as_str()) {
        return Role::Km;
    }
    if unit(&glued) {
        return Role::Unit; // "кв5"
    }
    if glued.chars().count() > 1 && !NUMBER_WORD.contains(&glued.as_str()) {
        return Role::House;
    }
    // A comma or a slash ends what the word before can number.
    loop {
        let (rest, word) = last_word(head.trim_end_matches([' ', '.', ':', '#', '№', '-', '\u{a0}']));
        if NUMBER_WORD.contains(&word.as_str()) {
            head = rest;
            continue;
        }
        if KM.contains(&word.as_str()) {
            return Role::Km;
        }
        // "3rd Floor 37 Example St": the floor has its number already.
        let numbered = || {
            let before = rest.trim_end().rsplit([' ', ',']).next().unwrap_or("").to_lowercase();
            before.starts_with(is_digit) || FLOOR_NAMES.contains(&before.as_str())
        };
        let floor = FLOOR_AFTER.contains(&word.as_str());
        return if unit(&word) && !(floor && numbered()) { Role::Unit } else { Role::House };
    }
}

/// `s` split before its last run of letters and digits, that run in lower case.
fn last_word(s: &str) -> (&str, String) {
    let len: usize = s.chars().rev().take_while(|c| c.is_alphanumeric()).map(char::len_utf8).sum();
    let (head, word) = s.split_at(s.len() - len);
    (head, word.to_lowercase())
}

/// What follows a number: the letters glued to it ("rd"), then the next word, in lower case.
struct After {
    glued: String,
    word: String,
    /// The word has a number of its own after it: in "17 эт. 4" the floor is 4.
    numbers_another: bool,
}

impl After {
    fn read(after: &str) -> After {
        let len = after.find(|c: char| !c.is_alphabetic() && !matches!(c, 'º' | 'ª' | '°')).unwrap_or(after.len());
        let mut glued = after[..len].to_lowercase();
        let rest = after[len..].trim_start_matches(['.', ' ', '-', '\u{a0}']);
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '.' | '/')).unwrap_or(rest.len());
        let (mut word, mut then) = (bare(&rest[..end]), &rest[end..]);
        if KM.contains(&glued.as_str()) || FLOOR_AFTER.contains(&glued.as_str()) {
            (word, then) = (std::mem::take(&mut glued), &after[len..]); // "38km"
        }
        let numbers_another = then.trim_start_matches(['.', ' ', ':']).starts_with(is_digit);
        After { glued, word, numbers_another }
    }

    fn km(&self, after: &str) -> bool {
        // "12.5 km", from the ".5 km" on
        let decimals = || {
            let Some(rest) = after.strip_prefix(['.', ',']) else { return false };
            let unit = rest.trim_start_matches(is_digit);
            unit.len() < rest.len() && After::read(unit).km("")
        };
        self.glued.is_empty() && KM.contains(&self.word.as_str()) && !self.numbers_another || decimals()
    }

    /// "3rd Floor", "5/F", "5F, 28 Sample Road", "2º piso", "3階".
    fn floor(&self, before: &str, after: &str) -> bool {
        if after.starts_with(['階', '楼', '樓', '層', '层', '층']) {
            return true;
        }
        if let Some(rest) = after.trim_start().strip_prefix('/').and_then(|r| r.trim_start().strip_prefix(['F', 'f'])) {
            return !rest.starts_with(char::is_alphanumeric);
        }
        // Elsewhere in the line it can be a house's letter ("Voorbeeldlaan 120F, Prøveby").
        if self.glued == "f" && after[1..].trim_start().starts_with(',') {
            return before.trim().is_empty();
        }
        let ordinal = after.starts_with('.') || ORDINAL.contains(&self.glued.as_str());
        if ordinal {
            return FLOOR_AFTER.contains(&self.word.as_str()) || FLOOR_ORDINAL.contains(&self.word.as_str());
        }
        let plain = FLOOR_AFTER.contains(&self.word.as_str()) && !FLOOR_ORDINAL.contains(&self.word.as_str());
        self.glued.is_empty() && plain && !self.numbers_another
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_found_as_something_else() {
        let not = |line: &str, got: &str| not_a_house_number(line, None, None, got, []);
        for (line, got) in [
            ("3rd Floor, 37 Example Esplanade", "3"),
            ("3rd Floor 37 Example Esplanade", "3"),
            ("5/F, 28 Sample Road", "5"),
            ("5F, 28 Sample Road", "5"),
            ("Suite 601, 28 Sample Road", "601"),
            ("28 Sample Road, Suite No. 601", "601"),
            ("28 Sample Road, Unit B12", "12"),
            ("Calle Ejemplo 28, 2º piso", "2"),
            ("ул. Примерная, 28, офис № 12", "12"),
            ("Musterstraße 28, 2. Stock", "2"),
            ("示例路28号3楼", "3"),
            ("Carretera Modelo km 38, Villa Ejemplo", "38"),
            ("Carretera Modelo km. 12.5, Villa Ejemplo", "12.5"),
            ("Carretera Modelo, 38 km", "38"),
        ] {
            assert!(not(line, got), "{line} {got}");
        }
        for (line, got) in [
            ("3rd Floor, 37 Example Esplanade", "37"),
            ("3rd Floor 37 Example Esplanade", "37"),
            ("3rd Floor, 3 Example Esplanade", "3"),
            ("3rd Floor, 37 Example Esplanade", "39"), // not in the line at all
            ("Unit 46B Sample Road", "46B"),           // no other number to be the house
            ("Unit 5/37 Sample Road", "37"),
            ("5/F Example Building 28, Sample Road", "28"),
            ("12F Sample Road", "12F"),
            ("Voorbeeldlaan 120F, Prøveby", "120F"),
            ("ул. Примерная, д. 17 эт. 4, Город", "17"),
            ("Carr 987 Km 4.7, Villa Ejemplo", "987"),
            ("Third Floor 24 Sample Street, 7th Avenue", "24"),
            ("3 et 5 avenue Exemple", "5"),
            ("Stock 28, 5 Sample Road", "5"),
            ("37 Example Esplanade", ""),
        ] {
            assert!(!not(line, got), "{line} {got}");
        }
    }

    #[test]
    fn a_number_that_is_not_in_the_address() {
        let row = |line: &str| -> Row {
            let row = serde_json::json!({
                "id": "lei:1", "corpus": "lei", "source": "s", "source_id": "1", "street": "", "full": line
            });
            serde_json::from_value(row).unwrap()
        };
        let found = |line: &str, city: &str, postcode: &str, got: &str| {
            in_the_address(&Row { city: Some(city.into()), postcode: Some(postcode.into()), ..row(line) }, got)
        };
        for (line, got) in [
            ("Example House, 37 Sample Road", "50"),
            ("Example House, 12-16 Sample Road", "18"),
            ("Example House, 85-42 Sample Road", "8510"),
            ("5th Floor, Example House 28, Sample Road", "37"),
            ("No. 1234, Sample Road", "50"),
            ("Örnek Mah. Deneme Cad. No37", "50"),
            ("示例大厦, 示例路37号", "50"),
        ] {
            assert_eq!(found(line, "", "", got), Some(false), "{line} {got}");
        }
        for (line, got) in [
            ("Example House, 37 Sample Road", "37A"),
            ("Example House, 37 Sample Road", ""),
            ("Example House, 12-16 Sample Road", "14"),
            ("Example House, 12 - 16 Sample Road", "14"),
            ("Example House, 12 to 16 Sample Road", "14"),
            ("Example House, 85-42 Sample Road", "8542"),
            // no number, or none that is likely the house's
            ("Example House, Sample Road", "50"),
            ("One Example Plaza, Suite 300", "1"),
            ("3rd Floor, Example House, Sample Road", "50"),
            ("13F Example House, Sample Road", "50"),
            ("Shop 1075-1076 Example Centre, Sample Road", "50"),
            ("Example Centre 2.58, Sample Road", "50"),
            ("11/F Example House, Sample Road", "50"),
            ("#05-12 Example Centre, Sample Road", "50"),
            ("Building 4, Example Park, Sample Road", "50"),
            ("Example Services, A 28, Sampletown", "50"),
            ("Example Services, XY21, Sampletown", "50"),
            ("Example Services, PO Box 28, Sampletown", "50"),
            ("Plaza Ejemplo 64 s/n, Villa Ejemplo", "50"),
            ("Plaza Ejemplo 0, Villa Ejemplo", "50"),
            ("Plaza 5 de Mayo, Villa Ejemplo", "50"),
            ("Örnek Mah. 1230. Sokak, Deneme", "50"),
            ("Example-ro 38-gil, Sample-gu", "50"),
        ] {
            assert_ne!(found(line, "", "", got), Some(false), "{line} {got}");
        }
        // a side street, where they are numbered after the road
        assert_eq!(
            in_the_address(&Row { country: Some("TH".into()), ..row("Example 62, Sample District") }, "50"),
            None
        );
        // the town's own number
        assert_eq!(found("Example House, Sample Road, Sampletown 2", "Sampletown", "", "50"), None);
        // a postcode that the source gives twice, or not at all
        assert_eq!(found("Example House, Sample Road, 0000, Sampletown 0000", "", "0000", "50"), None);
        assert_eq!(found("Example House, Sample Road, 1234, Sampletown", "", "", "50"), None);
        assert_eq!(found("Example House, Sample Road, 123, Sampletown", "", "", "50"), None);
        assert_eq!(found("Example House, 123 Sample Road, Sampletown", "", "", "50"), Some(false));
    }

    #[test]
    fn a_kilometre_the_answer_writes_too() {
        let line = "Jl. Contoh Raya km.32, Kota Contoh";
        assert!(not_a_house_number(line, None, None, "32", ["Jl. Contoh 32"]));
        assert!(!not_a_house_number(line, None, None, "32", ["Jl. Contoh Raya KM 32"]));
        assert!(!not_a_house_number(line, None, None, "km 32", []));
    }

    #[test]
    fn a_unit_the_answer_writes_too() {
        let line = "ul. Przykładowa 14 lok. 63B, Przykładów";
        assert!(not_a_house_number(line, None, None, "63B", ["Przykładowa 63B"]));
        assert!(!not_a_house_number(line, None, None, "63B", ["Przykładowa 14/lok 63B", "63B"]));
        let line = "Unit 9, Example Park, 2 Sample Road";
        assert!(!not_a_house_number(line, None, None, "Unit 9", []));
        assert!(not_a_house_number(line, None, None, "9", ["Unit 9, 9 Sample Road"]));
    }

    #[test]
    fn a_turkish_apt_is_a_building() {
        let line = "Örnek Cad. Deneme Apt. No:41/2, 2. Sokak";
        assert!(!not_a_house_number(line, None, Some("TR"), "41", []));
        assert!(not_a_house_number(line, None, Some("DE"), "41", []));
    }

    #[test]
    fn a_postcode_is_no_house_number() {
        let line = "Example Square, 1010 Sampletown";
        assert!(not_a_house_number(line, Some("1010"), None, "1010", []));
        assert!(!not_a_house_number("1010 Example St, 1010 Sampletown", Some("1010"), None, "1010", []));
        assert!(!not_a_house_number("1010 Example St, Sampletown", Some("1010"), None, "1010", []));
        assert!(!not_a_house_number("示例路225號, 示例市", Some("225"), None, "225", []));
        // a short part of one is no other number to be the house, either
        assert!(!not_a_house_number("Unit 46B Sample Road, ZZ28 7ZZ", Some("ZZ28 7ZZ"), None, "46B", []));
        assert!(!not_a_house_number("One Example St, London SW1A 1AA", Some("SW1A 1AA"), None, "1", []));
    }
}
