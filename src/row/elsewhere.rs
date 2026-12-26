//! What each number in an address stands for, to tell a house found by the wrong one: "3rd Floor,
//! 37 Example Esplanade" answered with 3 Example Esplanade.

use super::number::{FLOOR_AFTER, ORDINAL, UNIT_SET, bare, digit_runs, is_digit};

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

/// The fewest digits of a postcode's number that count: "One Example St, SW1A 1AA" can be house 1.
const POSTCODE_DIGITS: usize = 3;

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
    let numbers = roles(line, postcode, country);
    let got_runs = digit_runs(got);
    let mut found = Vec::new();
    for g in &got_runs {
        let before = found.len();
        found.extend(numbers.iter().filter(|(n, _)| n == g).map(|(_, r)| *r));
        if found.len() == before {
            return false; // not in the line: another check's concern
        }
    }
    if found.is_empty() || found.iter().any(|r| matches!(r, Role::House | Role::PostcodePart)) {
        return false;
    }
    if found.contains(&Role::Unit) && !numbers.iter().any(|(_, r)| *r == Role::House) {
        return false;
    }
    let as_asked = |text: &str| {
        let mut written = roles(text, None, country);
        written.retain(|(n, _)| got_runs.contains(n));
        !written.is_empty() && written.iter().all(|(_, r)| matches!(r, Role::Unit | Role::Km) && found.contains(r))
    };
    !(as_asked(got) || texts.into_iter().any(as_asked))
}

/// Every number in `s`, leading zeros dropped, and what it stands for.
fn roles(s: &str, postcode: Option<&str>, country: Option<&str>) -> Vec<(String, Role)> {
    let postcode = postcode.map(str::trim).filter(|p| !p.is_empty()).and_then(|p| {
        // The last whole one, but not where a house number would start the line.
        let whole = |at: usize| {
            !s[..at].ends_with(char::is_alphanumeric) && !s[at + p.len()..].starts_with(char::is_alphanumeric)
        };
        s.rmatch_indices(p).map(|(at, _)| at).find(|at| whole(*at)).filter(|at| *at > 0).map(|at| at..at + p.len())
    });
    let mut out: Vec<(String, Role)> = Vec::new();
    let mut at = 0;
    while let Some(i) = s[at..].find(is_digit).map(|i| at + i) {
        let end = s[i..].find(|c| !is_digit(c)).map_or(s.len(), |n| i + n);
        let digits = digit_runs(&s[i..end]).pop().unwrap_or_default();
        let role = if postcode.as_ref().is_some_and(|p| p.start <= i && end <= p.end) {
            if digits.len() >= POSTCODE_DIGITS { Role::Postcode } else { Role::PostcodePart }
        } else if out.last().is_some_and(|(_, r)| *r == Role::Km) && matches!(&s[at..i], "." | "," | "+") {
            Role::Km // "km 12.5"
        } else {
            role(&s[..i], &s[end..], country)
        };
        out.push((digits, role));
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
