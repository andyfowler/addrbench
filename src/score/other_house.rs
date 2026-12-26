//! Whether a house-level answer is clearly not the house asked for, from the address sent and the
//! answer alone. One rule for every geocoder; what is unclear stays a match.

use serde_json::Value;

use super::blocks;
use crate::country;
use crate::row::{Row, contains_words, digit_runs, norm_number, not_a_house_number, other_number};

/// Why an answer is another house's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OtherHouse {
    /// Its number is not the one sent.
    Number,
    /// Its number stands in the address only as a floor, a unit, a kilometre or the postcode.
    NotANumber,
    /// It is in another country than the source gives.
    Country,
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
}

pub(crate) fn other_house(row: &Row, a: &Answered) -> Option<OtherHouse> {
    if let Some(got) = a.number {
        if !a.same_number && row.number().is_some_and(|sent| other_number(&row.sent_without_postcode(), sent, got)) {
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
    a.other_country(row).then_some(OtherHouse::Country)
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
            &Answered { number: Some(number), country: Some(country), label: Some(label), raw, same_number: false },
        )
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
    fn the_sources_own_number_settles_it() {
        let mut r = row("Carretera Modelo km 38", "Villa Ejemplo", "", "MX");
        assert_eq!(check(&r, "38", "MX", "Avenida Modelo 38", None), Some(OtherHouse::NotANumber));
        r.number = Some("38".into());
        assert_eq!(check(&r, "38", "MX", "Avenida Modelo 38", None), None);
    }
}
