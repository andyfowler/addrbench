//! Text checks shared by the `fsq` and `lei` readers: placeholders, phone numbers, web
//! addresses, care-of lines and post office boxes. The patterns are the ones the feasibility
//! review measured the two sources with, so the funnel counts can be compared with it.

use std::sync::LazyLock;

use regex::Regex;

/// A placeholder rather than a value: `N/A`, `-`, `.`, `NULL`, `0`, `TBD`, ...
pub fn is_na(s: &str) -> bool {
    const NA: [&str; 21] = [
        "N/A",
        "NA",
        "N.A.",
        "N.A",
        "NONE",
        "-",
        "--",
        ".",
        "NULL",
        "UNKNOWN",
        "0",
        "X",
        "XX",
        "TBD",
        "NOT APPLICABLE",
        "NOT AVAILABLE",
        "NIL",
        "?",
        "00000",
        "000000",
        "XXX",
    ];
    let t = s.trim().to_uppercase();
    t.is_empty() || NA.contains(&t.as_str())
}

/// Trimmed, whitespace collapsed, a placeholder as `None`.
pub fn value(s: &str) -> Option<String> {
    let out = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!is_na(&out)).then_some(out)
}

pub fn has_letter(s: &str) -> bool {
    s.chars().any(char::is_alphabetic)
}

/// A digit in any script (`１` counts; `一` does not).
pub fn has_digit(s: &str) -> bool {
    s.chars().any(char::is_numeric)
}

static PHONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(\b(tel|phone|fax|mob|mobile)\b\.?\s*:?\s*\+?[0-9]|\+[0-9][0-9\s\-()]{8,}|\([0-9]{3}\)\s*[0-9]{3}[\s\-][0-9]{4}|\b[0-9]{3}[\-.][0-9]{3}[\-.][0-9]{4}\b)",
    )
    .unwrap()
});
static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(https?://|www\.|[a-z0-9._-]+@[a-z0-9-]+\.[a-z]|\.(com|net|org)(/|\b))").unwrap()
});
static CARE_OF_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(c/o|c\\o|care of|attn|attention)(\b|[\s.:])").unwrap());
static CARE_OF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(^|[^a-z])(c/o|c\\o|care of)([^a-z]|$)").unwrap());
// The review's pattern less its `C.P. nnn` branch: in Mexico and Spain that is the postcode.
static PO_BOX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(\bp\.?\s?o\.?\s?box\b|\bpost office box\b|\bpostfach\b|\bapartado\b|\bcaixa postal\b|\bbo[iî]te postale\b|\bb\.?p\.?\s?[0-9]|\bpostbus\b|\bpostboks\b|\bbox\s+[0-9]|\bcasilla\b|\bp\.?\s?o\.?\s?b\.?\s?[0-9]|\bpobox\b)",
    )
    .unwrap()
});

/// A phone number: `Tel: 0711 ...`, `+62 711 416268`, `(231) 526-7800`, `231-526-7800`.
pub fn has_phone(s: &str) -> bool {
    PHONE.is_match(s)
}

/// A web or e-mail address.
pub fn has_url(s: &str) -> bool {
    URL.is_match(s)
}

/// A line that starts as a care-of or attention line: `c/o ...`, `Care of ...`, `Attn: ...`.
pub fn starts_care_of(s: &str) -> bool {
    CARE_OF_START.is_match(s)
}

/// `c/o` or `care of` anywhere, as words.
pub fn has_care_of(s: &str) -> bool {
    CARE_OF.is_match(s)
}

/// Where a `c/o` or `care of` starts in `s` (after the character before it, if any).
pub fn care_of_at(s: &str) -> Option<usize> {
    let m = CARE_OF.captures(s)?;
    m.get(2).map(|g| g.start())
}

/// A post office box in any of the forms seen: `PO Box`, `Postfach`, `Apartado`, `Caixa
/// Postal`, `B.P. 12`, `Box 12`, ...
pub fn has_po_box(s: &str) -> bool {
    PO_BOX.is_match(s)
}

/// Lower case, every run of characters that are neither letters nor digits made one space.
pub fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.extend(c.to_lowercase());
        } else {
            gap = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checks() {
        assert!(is_na(" n/a ") && is_na("-") && is_na("") && !is_na("A1"));
        assert_eq!(value("  12   Main St "), Some("12 Main St".into()));
        assert_eq!(value("N/A"), None);
        assert!(has_digit("新栄１丁目") && !has_digit("本町一丁目") && has_letter("本町"));
        assert!(has_phone("359 Highway 335(307) 672-0601") && has_phone("Palembang Tlp. +62 (711) 416268"));
        assert!(has_phone("Tel: 0711 22") && !has_phone("Plot No. 7, Gondal Road 360004"));
        assert!(has_url("www.autodetalhe.com") && has_url("Mapped by www.ngis.gr") && has_url("a@b.de"));
        assert!(!has_url("12 Main St.") && !has_url("Calle Comercio 3"));
        assert!(starts_care_of("C/O CORPORATION SERVICE COMPANY") && starts_care_of("Attn: Legal"));
        assert!(starts_care_of("care of Smith") && !starts_care_of("Attenborough Rd 5"));
        assert!(has_care_of("251 Little Falls Dr c/o CSC") && !has_care_of("Disco Rd"));
        assert_eq!(care_of_at("251 Little Falls Dr c/o CSC"), Some(20));
        for s in ["PO Box 12", "P.O. Box 9", "Postfach 10 20", "Apartado 4", "Caixa Postal 3", "B.P. 123", "Box 77"] {
            assert!(has_po_box(s), "{s}");
        }
        for s in ["C.P. 06600", "12 Boxwood Ln", "Postbusweg 3x", "Boxberg 1"] {
            assert!(!has_po_box(s), "{s}");
        }
        assert_eq!(norm("Corporation Trust Center / 1209 Orange St."), "corporation trust center 1209 orange st");
        assert_eq!(norm("  晴海1丁目8番12号 "), "晴海1丁目8番12号");
    }
}
