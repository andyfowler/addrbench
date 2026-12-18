//! Japanese house numbers, read by their parts. "3-5-1 Johoku" is chōme 3, block (ban) 5,
//! building (gō) 1. A geocoder may give the chōme in its street, area or label ("城北三丁目") and
//! only the rest as its number, and data that holds blocks but not buildings answers "5" in
//! 城北三丁目. Every system's answer is read the same way: its number, its label and every
//! text in its saved raw fields.

use serde_json::Value;

/// How an answer's number stands against a Japanese number that was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Parts {
    /// Every part sent, with the chōme taken from the answer's text where its number leaves it out.
    Same,
    /// The chōme and the block, or a longer leading run of the parts, but not all of them.
    Block,
}

/// `sent` against `got` for a row in Japan, where the plain comparison found them different.
/// `query`: the street as sent, which may name the chōme apart from the number ("14-10,
/// Nihonbashi Kayabacho 1-chome" is 1-14-10). `texts`: the answer's label and the strings of its
/// raw fields, where a chōme may be named.
pub(crate) fn compare<'a>(
    sent: &str,
    query: &str,
    got: &str,
    texts: impl IntoIterator<Item = &'a str>,
) -> Option<Parts> {
    let mut sent = parts(sent);
    if sent.len() < 3
        && let [chome] = dedup(chomes(query)).as_slice()
    {
        sent.insert(0, chome.clone());
    }
    let got = parts(got);
    if sent.len() < 2 || got.is_empty() {
        return None;
    }
    // "1-8" for "8, Nakase 1-chome"
    if got == sent {
        return Some(Parts::Same);
    }
    // "3-5" of "3-5-1": the chōme and the block, written out in the number
    if got.len() >= 2 && got.len() < sent.len() && sent.starts_with(&got) {
        return Some(Parts::Block);
    }
    let rest = &sent[1..];
    let chome = &sent[0];
    if !texts.into_iter().any(|t| chomes(t).iter().any(|c| c == chome)) {
        return None;
    }
    if got == rest {
        Some(Parts::Same)
    } else if got.len() < rest.len() && rest.starts_with(&got) {
        Some(Parts::Block)
    } else {
        None
    }
}

/// The strings anywhere in a raw value, with `"chome": "3"` given as "3丁目".
pub(crate) fn texts(raw: &Value, out: &mut Vec<String>) {
    match raw {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
        Value::Object(o) => {
            for (k, v) in o {
                match v {
                    Value::String(s) if k == "chome" || k.ends_with(".chome") => out.push(format!("{s}丁目")),
                    _ => texts(v, out),
                }
            }
        }
        _ => {}
    }
}

fn dedup(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v.dedup();
    v
}

/// The digit runs of a number, full-width digits read as ASCII, leading zeros dropped:
/// "3-5-1", "3丁目5番1号" and "３－５－１" are all [3, 5, 1].
fn parts(n: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in n.chars() {
        match ascii_digit(c) {
            Some(d) => cur.push(d),
            None if !cur.is_empty() => out.push(trim(std::mem::take(&mut cur))),
            None => {}
        }
    }
    if !cur.is_empty() {
        out.push(trim(cur));
    }
    out
}

fn ascii_digit(c: char) -> Option<char> {
    match c {
        '0'..='9' => Some(c),
        '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32),
        _ => None,
    }
}

fn trim(s: String) -> String {
    let t = s.trim_start_matches('0');
    if t.is_empty() { "0".into() } else { t.into() }
}

/// The chōme a text names, as ASCII digits: "城北三丁目", "脇浜町３丁目", "3丁目", "3-chome",
/// "1 Chome-2-3".
fn chomes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    // before 丁目: digits or kanji numerals
    for (at, _) in text.match_indices("丁目") {
        // the characters just before it, nearest first
        let before: Vec<char> = text[..at].chars().rev().collect();
        let digits: String =
            before.iter().map_while(|c| ascii_digit(*c)).collect::<Vec<_>>().into_iter().rev().collect();
        if !digits.is_empty() {
            out.push(trim(digits));
            continue;
        }
        let kanji: String = before
            .iter()
            .take_while(|c| kanji_digit(**c).is_some() || **c == '十')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if let Some(n) = kanji_number(&kanji) {
            out.push(n.to_string());
        }
    }
    // romanized: "3-chome", "3 chōme", "1 Chome-2-3"
    let lower = text.to_lowercase();
    for word in ["chome", "chōme"] {
        for (at, _) in lower.match_indices(word) {
            let head = lower[..at].trim_end_matches([' ', '-']);
            let d: String =
                head.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
            if !d.is_empty() {
                out.push(trim(d));
            }
        }
    }
    out
}

fn kanji_digit(c: char) -> Option<u32> {
    "〇一二三四五六七八九".chars().position(|k| k == c).map(|p| p as u32)
}

/// 三 = 3, 十 = 10, 十二 = 12, 二十 = 20, 二十三 = 23.
fn kanji_number(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    match s.split_once('十') {
        None => s.chars().try_fold(0, |n, c| Some(n * 10 + kanji_digit(c)?)),
        Some((tens, ones)) => {
            let tens =
                if tens.is_empty() { 1 } else { tens.chars().try_fold(0, |n, c| Some(n * 10 + kanji_digit(c)?))? };
            let ones =
                if ones.is_empty() { 0 } else { ones.chars().try_fold(0, |n, c| Some(n * 10 + kanji_digit(c)?))? };
            Some(tens * 10 + ones)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chomes_are_read_in_every_writing() {
        assert_eq!(chomes("城北三丁目 5"), ["3"]);
        assert_eq!(chomes("脇浜町３丁目 6, 神戸市中央区"), ["3"]);
        assert_eq!(chomes("赤坂九丁目"), ["9"]);
        assert_eq!(chomes("西新宿二十三丁目"), ["23"]);
        assert_eq!(chomes("中町十丁目"), ["10"]);
        assert_eq!(chomes("3丁目"), ["3"]);
        assert_eq!(chomes("1 Chome-2-3, Ōsaka"), ["1"]);
        assert_eq!(chomes("Kamiosaki 2-chome"), ["2"]);
        assert!(chomes("Johoku, Hamamatsu").is_empty());
    }

    #[test]
    fn japanese_numbers_are_compared_by_their_parts() {
        let none: [&str; 0] = [];
        // chōme in the label, the block as the number, no gō
        assert_eq!(compare("3-5-1", "", "5", ["城北三丁目 5, 浜松市"]), Some(Parts::Block));
        // the chōme and the block in fields of their own
        let raw = serde_json::json!({"components": {"local": {"chome": "3", "block": "5"}}});
        let mut t = Vec::new();
        texts(&raw, &mut t);
        assert_eq!(compare("3-5-1", "", "5", t.iter().map(String::as_str)), Some(Parts::Block));
        // OpenGeocoding: chōme in the road, the rest as the number
        assert_eq!(compare("2-2-1", "", "2-1", ["中町二丁目"]), Some(Parts::Same));
        // the chōme and the block in the number itself
        assert_eq!(compare("3-5-1", "", "3-5", none), Some(Parts::Block));
        assert_eq!(compare("3丁目5番1号", "", "３－５", none), Some(Parts::Block));
        // a different block, or a different chōme, is not a match
        assert_eq!(compare("3-5-1", "", "6", ["城北三丁目"]), None);
        assert_eq!(compare("3-5-1", "", "5", ["城北四丁目"]), None);
        // no chōme anywhere: a lone block number is not read as one
        assert_eq!(compare("3-5-1", "", "5", ["サンライズ"]), None);
        // the chōme alone is not a block
        assert_eq!(compare("3-5-1", "", "3", none), None);
        // the chōme named after the street, apart from the number
        let q = "14-10, Nihonbashi Kayabacho 1-chome";
        assert_eq!(compare("14-10", q, "14", ["日本橋茅場町１丁目 14"]), Some(Parts::Block));
        assert_eq!(compare("8", "8, NAKASE 1-CHOME", "1-8", none), Some(Parts::Same));
        assert_eq!(compare("2-11", "2-11, Ginza, 4-Chome", "11", ["銀座二丁目 11"]), None);
        // a number of one part has nothing to read by parts
        assert_eq!(compare("12", "", "1", ["一丁目"]), None);
    }
}
