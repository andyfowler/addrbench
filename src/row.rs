//! One address of a batch (a line of `batch.jsonl`) and the forms it is sent in.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::thresholds::{MADE_UP_OFFSET, MADE_UP_SHARE};

mod elsewhere;
mod number;
pub(crate) use elsewhere::{in_the_address, not_a_house_number};
pub use number::NUMBER_AFTER;
pub(crate) use number::{ascii_digit, digit_runs, norm_number, other_number, trim_zeros};

/// A batch row. Every corpus parses to this; every adapter reads only this.
///
/// `uls` and `ppp` rows are people's and small businesses' mailing addresses: they stay on the
/// local machine (never committed, exported, put in a report or sent to a remote server).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Row {
    /// `<corpus>:<12 hex of sha256(source_id)>`: stable, and safe to publish for any corpus.
    pub id: String,
    /// `atp`, `uls` or `ppp`.
    pub corpus: String,
    /// All The Places: the spider. Others: the corpus name.
    pub source: String,
    /// The source's own id (ATP feature id, ULS unique system identifier, PPP loan number).
    pub source_id: String,
    /// Place or business name; ATP falls back to the brand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// House number and street, as one line. Empty when the source gives only [`Row::full`].
    pub street: String,
    /// Suite, unit, floor: kept apart, never sent in the street field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    /// State, province or region, as the source writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postcode: Option<String>,
    /// ISO 3166-1 alpha-2, upper case; `None` when the source does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// The whole address as the source wrote it in one string (ATP `addr:full`), untouched. The
    /// one-line form sends this rather than a line put together from the fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<String>,
    /// The reference point (ATP: the publisher's coordinate). `None` for `uls` and `ppp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    /// The house number as the source gives it in a field of its own (All The Places
    /// `addr:housenumber`, GLEIF `AddressNumber`), when it starts with a digit; it is in
    /// [`Row::street`] too. `None` where the source has no such field (Foursquare, ULS, PPP),
    /// gave none, or the batch was drawn before the field existed: [`Row::number`] then reads
    /// the street. Last, so a batch line is written as before up to it (the sampler's tie-break
    /// between two rows of one source id compares the lines).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
}

impl Row {
    /// `corpus:hash` from the source's own id.
    pub fn make_id(corpus: &str, source_id: &str) -> String {
        format!("{corpus}:{}", &crate::util::sha256_hex(source_id.as_bytes())[..12])
    }

    pub fn reference(&self) -> Option<(f64, f64)> {
        Some((self.lat?, self.lon?))
    }

    /// The one-line form: `street, city, region postcode` (the unit is left off: geocoders
    /// match it poorly and it does not move the point).
    pub fn line(&self, with_postcode: bool) -> String {
        let postcode = self.postcode.as_deref().map(str::trim).filter(|p| !p.is_empty());
        let full = self.full();
        let street = self.street.trim();
        // The source's own string first: nothing is put together that the source did not write.
        if let Some(f) = full
            && (with_postcode || street.is_empty())
        {
            return if with_postcode { f.to_string() } else { without_postcode(f, postcode) };
        }
        // A street field that already holds the rest of the address (some sources put the whole
        // address there) gets only the parts it lacks.
        let mut out = if with_postcode { street.to_string() } else { without_postcode(street, postcode) };
        let has = |part: &str| out.contains(',') && contains_words(&out, part);
        let mut tail = Vec::new();
        for part in [&self.city, &self.region] {
            if let Some(p) = part.as_deref().map(str::trim).filter(|p| !p.is_empty())
                && !has(p)
            {
                tail.push(p.to_string());
            }
        }
        if with_postcode
            && let Some(p) = postcode
            && !out.contains(p)
        {
            match (tail.last_mut(), self.region.is_some()) {
                (Some(last), true) => {
                    last.push(' ');
                    last.push_str(p);
                }
                _ => tail.push(p.to_string()),
            }
        }
        for t in tail {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(&t);
        }
        out
    }

    /// The one-line form as sent, with the postcode taken out: the text to look for a house number in.
    /// Only the last whole "2" is the postcode in "21 Example St, Dublin 2".
    pub(crate) fn sent_without_postcode(&self) -> String {
        let mut line = self.line(true);
        let postcode = self.postcode.as_deref().map(str::trim).filter(|p| !p.is_empty());
        let whole = |at: usize, p: &str| {
            !line[..at].ends_with(char::is_alphanumeric) && !line[at + p.len()..].starts_with(char::is_alphanumeric)
        };
        if let Some(p) = postcode
            && let Some((at, _)) = line.rmatch_indices(p).find(|(at, _)| whole(*at, p))
        {
            line.replace_range(at..at + p.len(), "");
        }
        line
    }

    /// The source's own one-line string, when it reads as one address (see `usable_full`).
    pub fn full(&self) -> Option<&str> {
        self.full.as_deref().filter(|f| usable_full(f, self.postcode.as_deref())).map(str::trim)
    }

    /// Whether the row holds a street address at all: a street, or a usable source string. A
    /// row that does not is sent in no form and scored in none.
    pub fn is_address(&self) -> bool {
        !self.street.trim().is_empty() || self.full().is_some()
    }

    /// The house number sent, as written: `"242A"`, `"85-42"`, `"15 B"`. The source's own
    /// number field ([`Row::number`](#structfield.number)) when it has one. Otherwise read from
    /// the street (or from the source's whole string when there is no street): a street that
    /// starts with a digit gives its first token; else, in countries that write the number after
    /// the street, the number after the street's name ("Calle Mayor 5", "ул. Ленина, д. 5"), by
    /// the rule in `number::after_street`. `None` when there is none.
    pub fn number(&self) -> Option<&str> {
        if let Some(n) = self.number.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            return Some(n);
        }
        let s = if self.street.trim().is_empty() { self.full()? } else { &self.street };
        let s = s.trim();
        if !s.starts_with(|c: char| c.is_ascii_digit()) {
            return number::after_street(s, self.country.as_deref(), self.postcode.as_deref()).map(|r| &s[r]);
        }
        let first = s.split(|c: char| c.is_whitespace() || c == ',').next()?;
        if number::leading_floor_or_unit(s, first, self.country.as_deref()) {
            return None;
        }
        Some(first)
    }

    /// Only change one unambiguous house number in the actual one-line query.
    /// Never substitute a different token if a publisher field conflicts with the street.
    pub fn made_up_number(&self) -> Option<Row> {
        self.mutated().map(|(r, _)| r)
    }

    /// The street without its house number, for geocoders that take the two apart
    /// (`{housenumber}` and `{street_name}`): `("2201", "18th St S")` from "2201 18th St S",
    /// `("5", "Calle Mayor")` from "Calle Mayor 5". `None` when [`Row::number`] cannot be placed
    /// in the street, unambiguously and whole, or no street name would be left.
    pub fn street_parts(&self) -> Option<(&str, String)> {
        let street = self.street.trim();
        let (n, at) = self.number_span()?;
        let after = &street[at + n.len()..];
        let before = street[..at].trim_end_matches([' ', ',']);
        let rest = after.trim_start_matches([' ', ',']);
        let sep = if after.trim_start().starts_with(',') { ", " } else { " " };
        let name = match (before.is_empty(), rest.is_empty()) {
            (true, true) => return None,
            (true, false) => rest.to_string(),
            (false, true) => before.to_string(),
            (false, false) => format!("{before}{sep}{rest}"),
        };
        Some((n, name))
    }

    /// [`Row::number`] and where it starts in the trimmed street: the exact parsed span (a later
    /// unit can repeat the same digits). `None` when it is not there, or only as part of a
    /// longer token.
    fn number_span(&self) -> Option<(&str, usize)> {
        let street = self.street.trim();
        let n = self.number()?;
        let at = if self.number.is_none() && !street.starts_with(n) {
            number::after_street(street, self.country.as_deref(), self.postcode.as_deref())?.start
        } else {
            let at = number::find_in(street, n)?;
            if at > 0 && (number::after_unit(street, at) || street[..at].contains(n)) {
                return None;
            }
            at
        };
        if street[at + n.len()..].starts_with(char::is_alphanumeric) {
            return None;
        }
        Some((n, at))
    }

    fn mutated(&self) -> Option<(Row, usize)> {
        let street = self.street.trim();
        let (n, at) = self.number_span()?;
        let digits = n.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || digits > 9 || n.parse::<u64>().ok() == Some(0) {
            return None;
        }
        // A leading numeric token can itself be an ordinal, a unit, a range or a postcode.
        if self.number.is_none() && at == 0 {
            let suffix = &n[digits..];
            if suffix.chars().count() > 1
                || (!suffix.is_empty() && !suffix.chars().all(char::is_alphabetic))
                || street[n.len()..].trim_start().starts_with(['-', '/'])
                || self.postcode.as_deref() == Some(n)
                || number::unit_before_number(street, n)
            {
                return None;
            }
        }
        // A Czech or Slovak pair ("1421/7") is the building's number and its number on the street:
        // raising the first would leave the second to find the real house.
        if matches!(self.country.as_deref(), Some("CZ" | "SK"))
            && n[digits..].strip_prefix('/').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        {
            return None;
        }
        // The same number again later, not as a unit's ("44, Solnechniy pereulok, 44, ..."):
        // raising one copy would leave the real number in the query.
        if number::repeated_after(street, at + n.len(), n) {
            return None;
        }
        let raised = n[..digits].parse::<u64>().ok()? + MADE_UP_OFFSET;
        let mut row = self.clone();
        row.street = format!("{}{raised}{}", &street[..at], &street[at + digits..]);
        row.number = Some(format!("{raised}{}", &n[digits..]));
        let line = self.line(true);
        // A full publisher string can differ from the street. Require the same
        // prefix through the number, and preserve all other bytes.
        if !line.starts_with(&street[..at + n.len()]) || line[at + n.len()..].starts_with(char::is_alphanumeric) {
            return None;
        }
        row.full = Some(format!("{}{raised}{}", &line[..at], &line[at + digits..]));
        row.full()?;
        Some((row, at))
    }

    pub(crate) fn mutation(&self) -> Option<crate::answer::Mutation> {
        let (made, offset) = self.mutated()?;
        Some(crate::answer::Mutation {
            original: self.number()?.into(),
            sent: made.number()?.into(),
            offset,
            from_field: self.number.is_some(),
            line_sha256: crate::util::sha256_hex(made.line(true).as_bytes()),
        })
    }

    /// Whether this row is among the [`MADE_UP_SHARE`] of a batch asked about a made-up house
    /// number: the first 8 bytes of sha256(`made-up:<id>`), big-endian, below that share of
    /// 2^64. By id alone, so every system and run (and an older run, re-scored) uses the same rows.
    pub fn made_up_selected(&self) -> bool {
        made_up_selected(&self.id)
    }

    pub(crate) fn eligible(&self, open: bool, form: Form) -> bool {
        self.is_address()
            && match form {
                Form::Fielded => !self.street.trim().is_empty(),
                Form::MadeUpNumber => open && self.made_up_selected() && self.made_up_number().is_some(),
                _ => true,
            }
    }
}

/// [`Row::made_up_selected`] by row id.
pub(crate) fn made_up_selected(id: &str) -> bool {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(format!("made-up:{id}").as_bytes());
    let v = u64::from_be_bytes(d[..8].try_into().expect("8 bytes"));
    (v as f64) < MADE_UP_SHARE * 18_446_744_073_709_551_616.0
}

/// How an address is put to a geocoder.
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub enum Form {
    /// Street, city, region, postcode and country as separate fields.
    Fielded,
    /// One line, postcode included.
    #[default]
    Line,
    /// One line without the postcode.
    LineNopostcode,
    /// One line with the house number raised by 100,000 (open corpora only). An answer at
    /// house level counts against the system.
    MadeUpNumber,
}

impl Form {
    pub const ALL: [Form; 4] = [Form::Fielded, Form::Line, Form::LineNopostcode, Form::MadeUpNumber];
    /// `run`'s forms when `--forms` is not given (its clap default says the same).
    pub const DEFAULT: [Form; 2] = [Form::Line, Form::MadeUpNumber];
    pub fn as_str(self) -> &'static str {
        match self {
            Form::Fielded => "fielded",
            Form::Line => "line",
            Form::LineNopostcode => "line-nopostcode",
            Form::MadeUpNumber => "made-up-number",
        }
    }
}

impl fmt::Display for Form {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Form {
    type Err = String;
    fn from_str(s: &str) -> Result<Form, String> {
        Form::ALL.into_iter().find(|f| f.as_str() == s).ok_or_else(|| format!("unknown form {s:?}"))
    }
}

/// `part` appears in `s` as whole words, case folded ("DC" in "Washington, DC 20001", not in
/// "DCA Rd").
pub(crate) fn contains_words(s: &str, part: &str) -> bool {
    let words = |x: &str| {
        x.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>()
    };
    let (s, p) = (words(s), words(part));
    !p.is_empty() && s.windows(p.len()).any(|w| w == p.as_slice())
}

/// The longest source string read as one address: longer ones seen are several run together.
const FULL_MAX_CHARS: usize = 200;

/// Whether a source's one-line string reads as one address: not so long it must be several,
/// and holding more than its postcode (some sources put only the postcode there).
pub(crate) fn usable_full(s: &str, postcode: Option<&str>) -> bool {
    let s = s.trim();
    let postcode = postcode.map(str::trim).filter(|p| !p.is_empty());
    !s.is_empty()
        && s.chars().count() <= FULL_MAX_CHARS
        && without_postcode(s, postcode).chars().any(char::is_alphabetic)
}

/// `s` with the postcode (and a ZIP+4 extension after it) taken out, and the separators left
/// around it tidied.
fn without_postcode(s: &str, postcode: Option<&str>) -> String {
    let Some(p) = postcode.filter(|p| s.contains(*p)) else { return s.to_string() };
    let at = s.find(p).unwrap_or(0);
    let mut end = at + p.len();
    let rest = &s[end..];
    if let Some(ext) = rest.strip_prefix('-')
        && ext.as_bytes().get(..4).is_some_and(|d| d.iter().all(u8::is_ascii_digit))
    {
        end += 5;
    }
    let joined = format!("{} {}", s[..at].trim_end(), s[end..].trim_start());
    let mut out = joined.trim().trim_end_matches(',').trim().to_string();
    while out.contains(", ,") {
        out = out.replace(", ,", ",");
    }
    out.replace(" ,", ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(street: &str, full: Option<&str>) -> Row {
        Row {
            id: "atp:x".into(),
            corpus: "atp".into(),
            source: "s".into(),
            source_id: "1".into(),
            name: None,
            street: street.into(),
            number: None,
            unit: None,
            city: Some("Washington".into()),
            region: Some("DC".into()),
            postcode: Some("20001".into()),
            country: Some("US".into()),
            full: full.map(String::from),
            lat: None,
            lon: None,
        }
    }

    #[test]
    fn postcode_followed_by_a_dash_and_letters() {
        assert_eq!(without_postcode("2 Rue Haute, 1000-Agrè", Some("1000")), "2 Rue Haute, -Agrè");
        assert_eq!(without_postcode("71 Quillfeather Ln, 12345-6789", Some("12345")), "71 Quillfeather Ln");
    }

    /// The source's own string goes as written; parts already in the street are not added again;
    /// without the postcode, the postcode leaves the string too.
    #[test]
    fn line_prefers_the_source_string_and_adds_nothing_twice() {
        let plain = row("501 Florida Ave NW", None);
        assert_eq!(plain.line(true), "501 Florida Ave NW, Washington, DC 20001");
        assert_eq!(plain.line(false), "501 Florida Ave NW, Washington, DC");
        let whole = row("501 Florida Ave NW, Washington, DC 20001-1234", None);
        assert_eq!(whole.line(true), "501 Florida Ave NW, Washington, DC 20001-1234");
        assert_eq!(whole.line(false), "501 Florida Ave NW, Washington, DC");
        let full = row("501 Florida Ave NW", Some("501 Florida Avenue Northwest, Washington, D.C. 20001"));
        assert_eq!(full.line(true), "501 Florida Avenue Northwest, Washington, D.C. 20001");
        assert_eq!(full.line(false), "501 Florida Ave NW, Washington, DC");
        let only = row("", Some("501 Florida Avenue Northwest, Washington, D.C. 20001"));
        assert_eq!(only.line(false), "501 Florida Avenue Northwest, Washington, D.C.");
        assert_eq!(only.number(), Some("501"));
        assert!(only.made_up_number().is_none());
        let made_up = full.made_up_number().unwrap();
        assert_eq!(made_up.line(true), "100501 Florida Avenue Northwest, Washington, D.C. 20001");
        // A string that is only the postcode, or several addresses run together, is no address.
        let postcode_only = row("", Some("20001"));
        assert!(!postcode_only.is_address());
        let long = "501 Florida Avenue Northwest, Washington, D.C. 20001 ".repeat(5);
        let run_together = row("501 Florida Ave NW", Some(&long));
        assert!(run_together.is_address());
        assert_eq!(run_together.line(true), "501 Florida Ave NW, Washington, DC 20001");
    }
    #[test]
    fn mutation_preserves_units_and_publisher_text() {
        let mut r = row("Hauptstraße 5, Wohnung 5", None);
        r.country = Some("DE".into());
        assert_eq!(r.made_up_number().unwrap().street, "Hauptstraße 100005, Wohnung 5");
        let mut r = row("5 Main Street", Some("5 Main St, Suite 5, Dover"));
        r.number = Some("5".into());
        let m = r.mutation().unwrap();
        assert_eq!(m.offset, 0);
        assert!(m.from_field);
        assert_eq!(r.made_up_number().unwrap().line(true), "100005 Main St, Suite 5, Dover");
        assert_eq!(m.line_sha256, crate::util::sha256_hex(b"100005 Main St, Suite 5, Dover"));
    }

    /// A floor or unit before the real number is not the house number, and a number written
    /// twice is not raised: either way the real number would stay in the made-up query.
    #[test]
    fn floors_units_and_repeated_numbers_are_not_made_up() {
        let at = |street: &str, country: &str| Row { country: Some(country.into()), ..row(street, None) };
        for (street, country) in [
            ("8F oak meguro, 2-13-30, Kamiosaki, Shinagawa-ku", "JP"),
            ("6A Shibuya INCS, 1-18-1 Dougenzaka", "JP"),
            ("7F 2-14-2 Oomorikita Ota-ku", "JP"),
            ("3F Daeryung Bldg", "KR"),
            ("5階 丸の内ビル", "JP"),
        ] {
            let r = at(street, country);
            assert_eq!(r.number(), None, "{street}");
            assert!(r.made_up_number().is_none(), "{street}");
        }
        let r = at("44, Solnechniy pereulok, 44, Solnechniy pereulok", "UA");
        assert_eq!(r.number(), Some("44"));
        assert!(r.made_up_number().is_none());
        // Still raised: a letter suffix with nothing after it, a unit repeating the number.
        assert_eq!(at("12B Main St", "US").made_up_number().unwrap().street, "100012B Main St");
        assert_eq!(at("8F Main St", "US").number(), Some("8F"));
        assert_eq!(at("12B Main St, Suite 4", "US").number(), Some("12B"));
        assert_eq!(at("5 Main St, Suite 5", "US").made_up_number().unwrap().street, "100005 Main St, Suite 5");
        // A number later in the street's own name, or a unit after "#", leaves the first as the number.
        assert_eq!(at("5A Engineering Drive 1", "SG").number(), Some("5A"));
        assert_eq!(at("320A Route 61", "VN").number(), Some("320A"));
        assert_eq!(at("7500A Beach Road, # 06-302 The Plaza", "SG").number(), Some("7500A"));
        assert_eq!(at("9B Amtel Building, 148 Des Voeux Road Central", "HK").number(), None);
        // A unit's number straight before the house number is not raised: the house would
        // still be found. A second number naming the street leaves the first to be raised.
        for (street, country) in [
            ("200, 15511 - 123 Avenue NW", "CA"),
            ("401 10514 - 67 Avenue", "CA"),
            ("3103 609 8 Street SW", "CA"),
            ("6 4444 Eastgate Pkwy", "CA"),
            ("3 26 Larkins Street", "NZ"),
        ] {
            assert!(at(street, country).made_up_number().is_none(), "{street}");
        }
        // A Czech or Slovak building and street number pair is left alone; elsewhere a slash
        // is a flat or a corner, and the first number is still raised.
        for (street, country) in [("Kopretinová 1421/7", "CZ"), ("Javorová 2318/15a", "SK")] {
            assert!(at(street, country).made_up_number().is_none(), "{street}");
        }
        assert_eq!(at("Kopretinová 7", "CZ").made_up_number().unwrap().street, "Kopretinová 100007");
        assert_eq!(at("ul. Kopretinowa 12/3", "PL").made_up_number().unwrap().street, "ul. Kopretinowa 100012/3");
        assert_eq!(at("609 8 Street SW", "CA").made_up_number().unwrap().street, "100609 8 Street SW");
        assert_eq!(at("12 7 Mile Rd", "US").made_up_number().unwrap().street, "100012 7 Mile Rd");
    }

    /// A tenth of the rows, by id alone: the same ones on every run, and only they are eligible.
    #[test]
    fn made_up_numbers_on_a_tenth_of_the_rows() {
        let chosen = (0..20_000).filter(|i| made_up_selected(&format!("fsq:{i:012x}"))).count();
        assert!((1_800..=2_200).contains(&chosen), "{chosen} of 20,000");
        let mut r = row("5 Main St", None);
        let (mut yes, mut no) = (None, None);
        for i in 0.. {
            r.id = format!("atp:{i:012}");
            if r.made_up_selected() {
                yes.get_or_insert(r.id.clone())
            } else {
                no.get_or_insert(r.id.clone())
            };
            if yes.is_some() && no.is_some() {
                break;
            }
        }
        r.id = yes.unwrap();
        assert!(r.eligible(true, Form::MadeUpNumber) && !r.eligible(false, Form::MadeUpNumber));
        r.id = no.unwrap();
        assert!(!r.eligible(true, Form::MadeUpNumber) && r.eligible(true, Form::Line));
        assert!(r.made_up_number().is_some(), "the number is still there to raise; the row is just not chosen");
    }

    /// `{housenumber}` and `{street_name}`: the number taken out where the made-up form would
    /// raise it, the separator beside it with it; nothing when it cannot be placed.
    #[test]
    fn street_parts_split_where_the_number_is() {
        let at = |street: &str, country: &str| Row { country: Some(country.into()), ..row(street, None) };
        let parts = |r: &Row| r.street_parts().map(|(n, s)| (n.to_string(), s));
        let p = |n: &str, s: &str| Some((n.to_string(), s.to_string()));
        assert_eq!(parts(&at("2201 18th St S", "US")), p("2201", "18th St S"));
        assert_eq!(parts(&at("Industrieweg 7", "NL")), p("7", "Industrieweg"));
        assert_eq!(parts(&at("Hauptstraße 5, Wohnung 5", "DE")), p("5", "Hauptstraße, Wohnung 5"));
        let r = Row { number: Some("7".into()), ..at("Calle 25 de Mayo 7", "AR") };
        assert_eq!(parts(&r), p("7", "Calle 25 de Mayo"));
        let r = Row { number: Some("15 B".into()), ..at("Kivimäentie 15 B", "FI") };
        assert_eq!(parts(&r), p("15 B", "Kivimäentie"));
        // No number, a number not in the street, or a number with no street left.
        assert_eq!(parts(&at("Main Street", "US")), None);
        assert_eq!(parts(&Row { number: Some("7".into()), ..at("5 Main St", "US") }), None);
        assert_eq!(parts(&at("5", "US")), None);
        // The made-up row splits at its raised number.
        let m = at("Industrieweg 7", "NL").made_up_number().unwrap();
        assert_eq!(parts(&m), p("100007", "Industrieweg"));
    }

    /// The source's own number field is the number sent, and the made-up form raises it where
    /// it sits in the street; without it, or when it is not in the street, skip the mutation.
    #[test]
    fn number_field_comes_first() {
        let with = |street: &str, n: &str, country: &str| Row {
            number: Some(n.into()),
            country: Some(country.into()),
            ..row(street, None)
        };
        let r = with("Calle 25 de Mayo 7", "7", "AR");
        assert_eq!(r.number(), Some("7"));
        let m = r.made_up_number().unwrap();
        assert_eq!((m.street.as_str(), m.number()), ("Calle 25 de Mayo 100007", Some("100007")));
        // At the start: the same made-up street as without the field.
        let r = with("242A Main St", "242A", "US");
        let m = r.made_up_number().unwrap();
        assert_eq!((m.street.as_str(), m.number()), ("100242A Main St", Some("100242A")));
        assert_eq!(m.street, row("242A Main St", None).made_up_number().unwrap().street);
        // A field written apart from the street's own number is still the number sent.
        let r = with("Kivimäentie 15 B 1", "15 B", "FI");
        assert_eq!(r.made_up_number().unwrap().street, "Kivimäentie 100015 B 1");
        // Not in the street, or only as the start of a longer number: skip the mutation.
        let r = with("5 Main St", "7", "US");
        assert_eq!(r.number(), Some("7"));
        assert!(r.made_up_number().is_none());
        assert!(with("2425 Main St", "242", "US").made_up_number().is_none());
        for street in ["4th Street", "101-100 Main St", "4660 - 100 Main St", "20001 Main St"] {
            assert!(row(street, None).made_up_number().is_none());
        }
        assert!(row("5 Main St", Some("7 Main St")).made_up_number().is_none());
        // The field is optional in batch files, and written only when present.
        let plain = row("5 Main St", None);
        assert!(!serde_json::to_string(&plain).unwrap().contains("\"number\""));
        let back: Row =
            serde_json::from_str(&serde_json::to_string(&with("Calle Mayor 5", "5", "ES")).unwrap()).unwrap();
        assert_eq!(back.number.as_deref(), Some("5"));
    }
}
