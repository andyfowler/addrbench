//! Whether a house-level answer is clearly not the house asked for, from the source's row and the
//! answer alone. One rule for every geocoder; what is unclear stays a match.

use serde_json::Value;

use super::blocks;
use crate::country;
use crate::row::{Row, contains_words, digit_runs, in_the_address, norm_number, not_a_house_number, other_number};
use crate::thresholds::FAR_HOUSE_M;

/// Why an answer is another house's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OtherHouse {
    /// Its number is not the one sent, or none of the numbers in the address.
    Number,
    /// Its number stands in the address only as a floor, a unit, a kilometre or the postcode.
    NotANumber,
    /// It is in another country than the source gives.
    Country,
    /// It is over [`FAR_HOUSE_M`] from the source's own point, and not on the street and in the
    /// postcode sent.
    Far,
}

/// A house-level answer as far as this rule reads it.
pub(crate) struct Answered<'a> {
    pub number: Option<&'a str>,
    /// Alpha-2.
    pub country: Option<&'static str>,
    pub label: Option<&'a str>,
    pub raw: Option<&'a str>,
    /// The number is the one sent, or a Japanese one's leading parts.
    pub same_number: bool,
    /// Metres to the source's own point, where it has one that is trusted.
    pub distance: Option<f64>,
}

pub(crate) fn other_house(row: &Row, a: &Answered) -> Option<OtherHouse> {
    if let Some(got) = a.number {
        let other = || row.number().is_some_and(|sent| other_number(&row.sent_without_postcode(), sent, got));
        if !a.same_number && (other() || in_the_address(row, got) == Some(false)) {
            return Some(OtherHouse::Number);
        }
        // The source's own number field settles it. A number read from the street does not.
        let given = row.number.as_deref().is_some_and(|n| norm_number(n) == norm_number(got));
        let block = a.same_number && row.country.as_deref() == Some("JP");
        if !given && !block {
            let line = row.line(true);
            let elsewhere = |texts: &[String]| {
                let texts = texts.iter().map(String::as_str);
                not_a_house_number(&line, row.postcode.as_deref(), row.country.as_deref(), got, texts)
            };
            // The saved fields are read only when they can matter.
            if elsewhere(&[]) && elsewhere(&a.texts()) {
                return Some(OtherHouse::NotANumber);
            }
        }
    }
    if a.other_country(row) {
        return Some(OtherHouse::Country);
    }
    (a.distance.is_some_and(|d| d > FAR_HOUSE_M) && !a.same_street(row)).then_some(OtherHouse::Far)
}

impl Answered<'_> {
    fn raw(&self) -> Option<Value> {
        serde_json::from_str(self.raw?).ok()
    }

    fn texts(&self) -> Vec<String> {
        let mut out: Vec<String> = self.label.map(str::to_owned).into_iter().collect();
        if let Some(raw) = self.raw() {
            blocks::texts(&raw, &mut out);
        }
        out
    }

    /// In another country than the source gives, a territory counted with its parent. The source
    /// may have the country wrong: not when the address names the answer's country, nor when it
    /// holds the answer's postcode and town.
    fn other_country(&self, row: &Row) -> bool {
        let (Some(got), Some(asked)) = (self.country, row.country.as_deref().and_then(country::code)) else {
            return false;
        };
        crate::corpus::country_scored(&row.corpus) && !country::same_country(got, asked) && {
            let line = row.line(true);
            !country::named_in(&line, got) && !self.same_place(row, &line)
        }
    }

    /// On the street and in the postcode sent: the source's point is then the likelier one to be wrong.
    fn same_street(&self, row: &Row) -> bool {
        let country = row.country.as_deref();
        let sent = code(row.postcode.as_deref().unwrap_or_default(), country);
        if sent.chars().count() < 3 {
            return false;
        }
        let (mut codes, mut names) = (Vec::new(), Vec::new());
        if let Some(raw) = self.raw() {
            fields(&raw, "", &mut codes, &mut Vec::new());
            streets(&raw, "", &mut names);
        }
        let label = self.label.unwrap_or_default();
        let in_label = || {
            let number = words(self.number.unwrap_or_default());
            let label: Vec<String> = words(label).into_iter().filter(|w| !number.contains(w)).collect();
            label.contains(&sent) || label.windows(2).any(|w| w.concat() == sent)
        };
        if !codes.iter().any(|c| code(c, country) == sent) && !in_label() {
            return false;
        }
        if names.is_empty() {
            // The label's part with the number, or those on either side when the number stands alone.
            let number = digit_runs(self.number.unwrap_or_default());
            let parts: Vec<&str> = label.split(',').collect();
            let at = parts.iter().position(|p| number.iter().all(|n| digit_runs(p).contains(n)));
            if let Some(at) = at.filter(|_| !number.is_empty()) {
                let alone = !words(parts[at]).iter().any(|w| w.chars().all(char::is_alphabetic));
                let near = if alone { at.saturating_sub(1)..parts.len().min(at + 2) } else { at..at + 1 };
                names.extend(parts[near].iter().map(|p| p.to_string()));
            }
        }
        names.iter().any(|name| shares_a_name(name, &row.street))
    }

    fn same_place(&self, row: &Row, line: &str) -> bool {
        let (mut codes, mut places) = (Vec::new(), Vec::new());
        if let Some(raw) = self.raw() {
            fields(&raw, "", &mut codes, &mut places);
        }
        let number = digit_runs(self.number.unwrap_or_default());
        let label = self.label.unwrap_or_default();
        codes.extend(label.split(|c: char| !c.is_alphanumeric()).map(str::to_owned));
        let postcode = row.postcode.as_deref().unwrap_or_default();
        let code = contains_words(label, postcode)
            || codes.iter().any(|c| {
                let long = c.chars().count() >= 4 && c.chars().any(|c| c.is_ascii_digit());
                long && !number.contains(c) && (contains_words(line, c) || norm_number(c) == norm_number(postcode))
            });
        if !code {
            return false;
        }
        // The label's parts but the street's: the one with the number, and the next when the
        // number stands alone ("289, Gentsesteenweg, Zele").
        let mut street = false;
        for part in label.split(',') {
            let words: Vec<&str> = part.split_whitespace().collect();
            let name: Vec<&str> = words.iter().copied().filter(|w| !w.contains(|c: char| c.is_ascii_digit())).collect();
            let numbered = !number.is_empty() && number.iter().all(|n| digit_runs(part).contains(n));
            if !numbered && !std::mem::take(&mut street) {
                places.push(name.join(" "));
            }
            street = numbered && name.is_empty();
        }
        places.iter().any(|p| p.chars().filter(|c| c.is_alphabetic()).count() >= 3 && contains_words(line, p))
    }
}

/// Words that many streets share, so that one of them alone does not make it the same street.
const COMMON: &[&str] = &[
    "street",
    "road",
    "avenue",
    "drive",
    "lane",
    "close",
    "court",
    "place",
    "square",
    "terrace",
    "crescent",
    "way",
    "boulevard",
    "parade",
    "gardens",
    "grove",
    "highway",
    "parkway",
    "circle",
    "north",
    "south",
    "east",
    "west",
    "northeast",
    "northwest",
    "southeast",
    "southwest",
    "the",
    "and",
    "rue",
    "chemin",
    "route",
    "calle",
    "avenida",
    "carrera",
    "avda",
    "via",
    "viale",
    "piazza",
    "strasse",
    "straße",
    "platz",
    "weg",
    "allee",
    "del",
    "della",
    "delle",
    "des",
    "rua",
    "estrada",
    "unit",
    "suite",
];

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// A postcode to compare: letters and digits only, and a ZIP code without its extension.
fn code(s: &str, country: Option<&str>) -> String {
    let all = words(s).concat();
    if country == Some("US") { all.chars().take(5).collect() } else { all }
}

/// Whether a word of the street's name in `answer` is in `sent`, on its own or as part of a longer
/// one ("Voorbeeld" and "Voorbeeldstraat").
fn shares_a_name(answer: &str, sent: &str) -> bool {
    let sent = words(sent);
    // A short word can be part of another by chance, but not where words are written together.
    let long = |w: &str| w.chars().count() >= 4 || w.chars().any(|c| c >= '\u{2e80}');
    words(answer)
        .iter()
        .filter(|w| w.chars().count() >= 3 && w.chars().all(char::is_alphabetic) && !COMMON.contains(&w.as_str()))
        .any(|w| {
            sent.iter().any(|s| {
                let either = long(w) && long(s) && !COMMON.contains(&s.as_str());
                s == w || long(w) && s.contains(w.as_str()) || either && w.contains(s.as_str())
            })
        })
}

/// The streets among an answer's saved fields, by the fields' names.
fn streets(raw: &Value, key: &str, out: &mut Vec<String>) {
    match raw {
        Value::Object(o) => o.iter().for_each(|(k, v)| streets(v, k, out)),
        Value::Array(a) => a.iter().for_each(|v| streets(v, key, out)),
        Value::String(s) if matches!(key.rsplit('.').next(), Some("street" | "road")) => out.push(s.clone()),
        _ => {}
    }
}

/// The postcodes and town names among an answer's saved fields, by the fields' names.
fn fields(raw: &Value, key: &str, codes: &mut Vec<String>, places: &mut Vec<String>) {
    match raw {
        Value::Object(o) => o.iter().for_each(|(k, v)| fields(v, k, codes, places)),
        Value::Array(a) => a.iter().for_each(|v| fields(v, key, codes, places)),
        Value::String(s) => match key.rsplit('.').next().unwrap_or(key) {
            "postcode" | "postalcode" | "postal_code" | "zip" => codes.push(s.clone()),
            "city" | "town" | "village" | "hamlet" | "locality" | "municipality" | "suburb" | "district" => {
                places.push(s.clone())
            }
            _ => {}
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(street: &str, city: &str, postcode: &str, country: &str) -> Row {
        let mut r: Row = serde_json::from_value(serde_json::json!({
            "id": "atp:1", "corpus": "atp", "source": "s", "source_id": "1", "street": street, "city": city, "country": country
        }))
        .unwrap();
        r.postcode = (!postcode.is_empty()).then(|| postcode.into());
        r
    }

    fn check(row: &Row, number: &str, country: &'static str, label: &str, raw: Option<&str>) -> Option<OtherHouse> {
        other_house(
            row,
            &Answered {
                number: Some(number),
                country: Some(country),
                label: Some(label),
                raw,
                same_number: false,
                distance: None,
            },
        )
    }

    #[test]
    fn a_house_with_another_number() {
        let r = row("37 Sample Road", "Leeds", "", "GB");
        assert_eq!(check(&r, "50", "GB", "50 Sample Road, Leeds", None), Some(OtherHouse::Number));
        // Which number is the house's is not known here, but it is not 50.
        let r = row("Example House, 37 Sample Road", "Leeds", "", "GB");
        assert_eq!(r.number(), None);
        assert_eq!(check(&r, "50", "GB", "50 Sample Road, Leeds", None), Some(OtherHouse::Number));
        assert_eq!(check(&r, "37", "GB", "37 Sample Road, Leeds", None), None);
        // no number to hold it to
        let r = row("Example House, Sample Road", "Leeds", "", "GB");
        assert_eq!(check(&r, "50", "GB", "50 Sample Road, Leeds", None), None);
    }

    #[test]
    fn a_house_in_another_country() {
        let r = row("5 Example Road", "Leeds", "", "GB");
        assert_eq!(check(&r, "5", "US", "5 Example Rd, Leeds, AL 35094", None), Some(OtherHouse::Country));
        assert_eq!(check(&r, "5", "GB", "5 Example Road, Leeds", None), None);
        assert_eq!(check(&r, "5", "GG", "5 Example Road", None), None);
        // the address says which country it is in
        let r = row("Eksempelvej 5", "Prøveby, Denmark, UK", "", "GB");
        assert_eq!(check(&r, "5", "DK", "Eksempelvej 5, 1699 Prøveby", None), None);
        // the answer's postcode and town are the ones sent, from its label or its fields
        let r = row("Voorbeeldstraat 5", "Prøveby", "1699", "NL");
        assert_eq!(check(&r, "5", "DK", "Voorbeeldstraat 5, 1699 Prøveby", None), None);
        let raw = r#"{"properties":{"city":"Prøveby","postcode":"1699","street":"Voorbeeldstraat"}}"#;
        assert_eq!(check(&r, "5", "DK", "", Some(raw)), None);
        assert_eq!(check(&r, "5", "DK", "5, Voorbeeldstraat, Andenby, 1699", None), Some(OtherHouse::Country));
        assert_eq!(check(&r, "5", "DK", "Voorbeeldstraat 5, 2699 Prøveby", None), Some(OtherHouse::Country));
        // uspto's country is not reliable
        let mut r = row("5 Example Road", "Leeds", "", "GB");
        r.corpus = "uspto".into();
        assert_eq!(check(&r, "5", "US", "5 Example Rd, Leeds", None), None);
    }

    #[test]
    fn a_house_far_from_the_sources_point() {
        let r = row("5 Example Road", "Leeds", "", "GB");
        let at = |distance| {
            let (number, label) = (Some("5"), Some("5 Example Road, Leeds"));
            other_house(&r, &Answered { number, country: Some("GB"), label, raw: None, same_number: true, distance })
        };
        assert_eq!(at(Some(1_000.0)), None);
        assert_eq!(at(Some(1_000.1)), Some(OtherHouse::Far));
        // no point to measure from
        assert_eq!(at(None), None);
    }

    #[test]
    fn a_far_house_on_the_street_and_in_the_postcode_sent() {
        let far = |r: &Row, label: &str, raw: Option<&str>| {
            let country = r.country.as_deref().and_then(country::code);
            let a = Answered {
                number: Some("5"),
                country,
                label: Some(label),
                raw,
                same_number: true,
                distance: Some(3_000.0),
            };
            other_house(r, &a) == Some(OtherHouse::Far)
        };
        let r = row("5 Sample Road", "Leeds", "ZZ28 7ZZ", "GB");
        assert!(!far(&r, "5 Sample Rd, Leeds, ZZ28 7ZZ", None));
        assert!(!far(&r, "5, Sample Road, Leeds, ZZ287ZZ", None));
        assert!(!far(&r, "Sample Road, 5, ZZ28 7ZZ Leeds", None));
        assert!(far(&r, "5 Sample Road, Leeds", None));
        assert!(far(&r, "5 Sample Road, Leeds, ZZ28 9ZZ", None));
        // another street, though both are roads, or it is named after the town
        assert!(far(&r, "5 Example Road, Leeds, ZZ28 7ZZ", None));
        assert!(far(&r, "5 Leeds Road, ZZ28 7ZZ", None));
        // from the saved fields
        let raw = r#"{"address":{"road":"Sample Road","postcode":"ZZ28 7ZZ"}}"#;
        assert!(!far(&r, "Sample Works", Some(raw)));
        let r = row("5 Sample Road", "Sampletown", "00000-1234", "US");
        assert!(!far(&r, "5 Sample Rd, Sampletown, GA 00000", None));
        // no postcode to compare
        assert!(far(&row("5 Sample Road", "Leeds", "", "GB"), "5 Sample Road, Leeds, ZZ28 7ZZ", None));
        let r = row("示例路5号", "示例市", "999999", "CN");
        assert!(!far(&r, "示例市示例路5号 999999", Some(r#"{"street":"示例路","postcode":"999999"}"#)));
    }

    #[test]
    fn the_sources_own_number_settles_it() {
        let mut r = row("Carretera Modelo km 38", "Villa Ejemplo", "", "MX");
        assert_eq!(check(&r, "38", "MX", "Avenida Modelo 38", None), Some(OtherHouse::NotANumber));
        r.number = Some("38".into());
        assert_eq!(check(&r, "38", "MX", "Avenida Modelo 38", None), None);
    }
}
