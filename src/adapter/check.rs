//! `addrbench adapter check` and `adapter list`.
//!
//! An adapter's test is its fixture: `fixture/<case>.response.json` is a response as the system
//! sent it, `fixture/<case>.expected.json` the answer it must read to. No network.
//!
//! `expected.json`: `{"outcome": "match", "level": "address", "lat": 44.97, "lon": -93.26,
//! "label": "..."}`. Optional: `"status"` (the response's HTTP status, default 200).
//! A field left out must be absent from the answer too.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::http;
use super::{Adapter, builtin_names};
use crate::answer::{Level, Outcome};

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Expected {
    outcome: Outcome,
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    level: Option<Level>,
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
    #[serde(default)]
    label: Option<String>,
    /// Checked only when given.
    #[serde(default)]
    number: Option<String>,
    /// Free text for the contributor; ignored.
    #[serde(default)]
    #[allow(dead_code)]
    note: Option<String>,
}

/// One fixture case, read and compared.
#[derive(Debug, Clone)]
pub struct CaseResult {
    pub case: String,
    /// What the response read to, in short: `match address 44.977431,-93.265141`.
    pub got: String,
    /// Empty when the case passes.
    pub problems: Vec<String>,
}

impl CaseResult {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Read every fixture case of an adapter through it. `Err` when the fixtures themselves are
/// unusable (none, half a pair, an expected file that does not parse).
pub fn check(adapter: &Adapter) -> Result<Vec<CaseResult>> {
    let name = &adapter.file.name;
    if adapter.file.geocode.is_none() {
        bail!("{name} has no [geocode] section: a [command] adapter is checked by running it");
    }
    let mut cases: BTreeMap<String, (Option<&str>, Option<&str>)> = BTreeMap::new();
    for (file, text) in &adapter.fixtures {
        if let Some(stem) = file.strip_suffix(".response.json") {
            cases.entry(stem.to_string()).or_default().0 = Some(text);
        } else if let Some(stem) = file.strip_suffix(".expected.json") {
            cases.entry(stem.to_string()).or_default().1 = Some(text);
        }
    }
    if cases.is_empty() {
        bail!(
            "{name} has no fixture: add fixture/<case>.response.json (a recorded response) and \
             fixture/<case>.expected.json (the answer it should read to)"
        );
    }
    let mut out = Vec::new();
    for (case, pair) in cases {
        let (Some(response), Some(expected)) = pair else {
            bail!("fixture case {case:?} needs both {case}.response.json and {case}.expected.json");
        };
        let want: Expected = serde_json::from_str(expected).with_context(|| format!("fixture/{case}.expected.json"))?;
        out.push(check_case(adapter, &case, response, &want)?);
    }
    Ok(out)
}

fn check_case(adapter: &Adapter, case: &str, response: &str, want: &Expected) -> Result<CaseResult> {
    let status = want.status.unwrap_or(200);
    let Some(g) = &adapter.file.geocode else {
        bail!("{} has no [geocode] section", adapter.file.name);
    };
    let read = http::read_answer(&g.reading, status, response);

    let mut problems = Vec::new();
    if read.outcome != want.outcome {
        let why = read.error.as_deref().filter(|e| !e.is_empty()).map(|e| format!(" ({e})")).unwrap_or_default();
        problems.push(format!("outcome: expected {}, got {}{why}", want.outcome.as_str(), read.outcome.as_str()));
    }
    if read.level != want.level {
        problems.push(format!("level: expected {}, got {}", opt_level(want.level), opt_level(read.level)));
    }
    for (what, w, g) in [("lat", want.lat, read.lat), ("lon", want.lon, read.lon)] {
        let same = match (w, g) {
            (Some(w), Some(g)) => (w - g).abs() <= 1e-6,
            (None, None) => true,
            _ => false,
        };
        if !same {
            problems.push(format!("{what}: expected {}, got {}", opt_num(w), opt_num(g)));
        }
    }
    if read.label != want.label {
        let show = |l: &Option<String>| l.as_ref().map(|l| format!("{l:?}")).unwrap_or_else(|| "none".into());
        problems.push(format!("label: expected {}, got {}", show(&want.label), show(&read.label)));
    }
    if let Some(n) = &want.number
        && read.number.as_ref() != Some(n)
    {
        problems.push(format!("number: expected {n:?}, got {:?}", read.number));
    }
    let mut got = read.outcome.as_str().to_string();
    if let Some(l) = read.level {
        got += &format!(" {}", l.as_str());
    }
    if let (Some(a), Some(o)) = (read.lat, read.lon) {
        got += &format!(" {a:.6},{o:.6}");
    }
    Ok(CaseResult { case: case.to_string(), got, problems })
}

fn opt_level(l: Option<Level>) -> &'static str {
    l.map(Level::as_str).unwrap_or("none")
}
fn opt_num(n: Option<f64>) -> String {
    n.map(|n| n.to_string()).unwrap_or_else(|| "none".into())
}

pub fn cmd_check(system: &str) -> Result<()> {
    let adapter = Adapter::load(system, None)?;
    let name = adapter.file.name.clone();
    let results = check(&adapter)?;
    println!("{name}: {} recorded responses, read through the adapter (no network)", results.len());
    let width = results.iter().map(|r| r.case.len()).max().unwrap_or(0);
    for r in &results {
        println!("  {:<4}  {:<width$}  {}", if r.ok() { "ok" } else { "FAIL" }, r.case, r.got);
        for p in &r.problems {
            println!("        {:<width$}  {p}", "");
        }
    }
    let failed = results.iter().filter(|r| !r.ok()).count();
    if failed > 0 {
        bail!("{failed} of {} cases do not read to their expected answer", results.len());
    }
    println!("{} cases, all pass.", results.len());
    println!();
    let target = if adapter.origin.starts_with("builtin:") { name.clone() } else { system.to_string() };
    let base = http::usual_base(&adapter).unwrap_or_else(|| "<url>".into());
    println!("next:  addrbench run {target} --base-url {base}");
    Ok(())
}

pub fn cmd_list() -> Result<()> {
    let mut rows = vec![["name".to_string(), "hosting".into(), "forms".into()]];
    for name in builtin_names() {
        let a = Adapter::builtin(name)?;
        let forms: Vec<&str> = http::forms_offered(&a).iter().map(|f| f.as_str()).collect();
        rows.push([name.to_string(), a.file.hosting.clone(), forms.join(",")]);
    }
    crate::util::ensure_some(rows.len() as u64 - 1, "built-in systems")?;
    let widths: Vec<usize> = (0..3).map(|i| rows.iter().map(|r| r[i].len()).max().unwrap_or(0)).collect();
    for r in &rows {
        let line: Vec<String> = r.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect();
        println!("{}", line.join("  ").trim_end());
    }
    println!();
    println!("next:  addrbench adapter check <name>   (or: addrbench run <name> --base-url <url>)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_adapter_passes_its_fixture() {
        let mut checked = 0;
        for name in builtin_names() {
            let a = Adapter::builtin(name).unwrap();
            if a.file.geocode.is_none() {
                continue;
            }
            let results = check(&a).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            let outcomes: Vec<&str> = results.iter().map(|r| r.got.split(' ').next().unwrap()).collect();
            assert!(outcomes.contains(&"match") && outcomes.contains(&"no_match"), "{name}: needs both cases");
            for r in results {
                assert!(r.ok(), "{name} {}: {:?}", r.case, r.problems);
            }
            checked += 1;
        }
        assert!(checked >= 4, "only {checked} built-in geocoders");
    }

    /// The one-line forms carry no country unless the run asks for the hint, and then only
    /// through a country parameter; the fielded form always carries it.
    #[test]
    fn country_goes_in_one_line_forms_only_with_the_hint() {
        use crate::adapter::http::Builder;
        use crate::row::{Form, Row};
        let row = Row {
            id: "atp:x".into(),
            corpus: "atp".into(),
            source: "s".into(),
            source_id: "1".into(),
            name: None,
            street: "Unter den Linden 77".into(),
            number: None,
            unit: None,
            city: Some("Berlin".into()),
            region: None,
            postcode: Some("10117".into()),
            country: Some("DE".into()),
            full: None,
            lat: None,
            lon: None,
        };
        let url = |system: &str, form: Form, hint: bool| {
            let a = Adapter::builtin(system).unwrap();
            Builder::new(&a, "http://h").unwrap().with_country_hint(hint).build(&row, form).unwrap().url
        };
        assert!(!url("nominatim", Form::LineNopostcode, false).contains("countrycodes"));
        assert!(url("nominatim", Form::LineNopostcode, true).contains("countrycodes=de"));
        assert!(url("pelias", Form::Line, true).contains("boundary.country=DE"));
        assert!(url("tachyon", Form::Fielded, false).contains("countrycode=DE"));
        assert_eq!(url("tachyon", Form::Line, false), url("tachyon", Form::Line, true));
    }
}
