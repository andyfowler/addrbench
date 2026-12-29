//! report.html: one self-contained page, made only from the [`Report`].
//!
//! The figures go into the page as JSON; `html/page.js` draws them and `html/page.css` styles them.
//! Nothing is loaded from elsewhere. The map (`html/world.json`) is Natural Earth's 1:50m countries,
//! public domain, in the Equal Earth projection, simplified for a map 960 wide: for each ISO
//! two-letter code an SVG path in tenths of a unit, the centre of the largest part, and the area;
//! a territory too small to see is drawn as a dot at its centre. `html/countries.json` has the
//! countries' English names.

mod commands;

use serde_json::{Value, json};

use super::schema::Report;
use crate::thresholds::{HELD_ERRORS, HELD_P99_MS, MIN_GROUP};

const SCRIPT: &str = include_str!("html/page.js");
const STYLE: &str = include_str!("html/page.css");
const WORLD: &str = include_str!("html/world.json");
const COUNTRIES: &str = include_str!("html/countries.json");

/// The page is drawn by its script, so a reader without a browser, such as an AI agent, would find
/// nothing. The text report comes first for them, and the script after it takes it out again. It is
/// not in a noscript element, because many tools that turn a page into text drop those.
const TEXT_INTRO: &str = "This is the report as text. report.json, beside this page, has every figure.";

pub fn render(report: &Report) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>addrbench run</title>\n<style>\n{STYLE}</style>\n</head>\n<body>\n\
         <pre id=\"text\">{}</pre>\n<script>document.getElementById(\"text\").remove()</script>\n\
         <script type=\"application/json\" id=\"report\">{}</script>\n\
         <script type=\"application/json\" id=\"world\">{}</script>\n\
         <script type=\"application/json\" id=\"countries\">{}</script>\n\
         <script>\n{SCRIPT}</script>\n</body>\n</html>\n",
        escape(&format!("{TEXT_INTRO}\n\n{}", super::text::without_commands(report))),
        inert(&page(report).to_string()),
        inert(WORLD),
        inert(COUNTRIES),
    )
}

/// Text as it can stand in an element.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// JSON as it can stand in a script element: with no `<`, nothing in it can end the element.
fn inert(json: &str) -> String {
    json.trim_end().replace('<', "\\u003c")
}

/// What the page reads. Rows are from open corpora only, whatever the [`Report`] holds. The two
/// longest lists go in as arrays, batches and systems by their place in the report.
fn page(r: &Report) -> Value {
    let batch = |id: &str| r.batches.iter().position(|b| b.id == id);
    let system = |name: &str| r.systems.iter().position(|s| s.name == name);
    let open = |id: &str| r.batches.iter().any(|b| b.id == id && b.class == "open");

    let mut batches = r.batches.clone();
    for b in batches.iter_mut().filter(|b| b.class != "open") {
        b.examples.clear();
    }
    let counts: Vec<Value> = r
        .country_counts
        .iter()
        .map(|c| {
            json!([
                batch(&c.batch),
                system(&c.system),
                c.country,
                c.counted,
                c.answered,
                c.house_level,
                c.house_match,
                c.with_reference,
                c.answered_with_reference,
                c.within_100m,
                c.within_1km,
                c.within_10km,
                c.wrong_country
            ])
        })
        .collect();
    let agreed: Vec<Value> = r
        .agreement_counts
        .iter()
        .map(|c| json!([batch(&c.batch), system(&c.a), system(&c.b), c.country, c.both, c.within_100m]))
        .collect();
    let misses: Vec<Value> = r
        .misses
        .iter()
        .filter(|m| open(&m.batch))
        .map(|m| {
            let distance = m.distance_m.map(|d| d.round() as u64);
            json!([batch(&m.batch), system(&m.system), m.country, m.problem, m.line, m.level, distance, m.returned])
        })
        .collect();
    json!({
        "tool": r.tool,
        "run": r.run,
        "min_group": MIN_GROUP,
        "held": { "p99_ms": HELD_P99_MS, "errors": HELD_ERRORS },
        "machine": r.machine,
        "commands": commands::short(&r.commands, &r.batches),
        "batches": batches,
        "systems": r.systems,
        "runs": r.runs,
        "accuracy": r.accuracy,
        "paired_forms": r.paired_forms,
        "latency": r.latency,
        "counts": counts,
        "agreement": agreed,
        "speed": r.speed,
        "speed_summary": r.speed_summary,
        "misses": misses,
        "miss_files": r.miss_files.iter().filter(|f| open(&f.batch)).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::schema::{BatchInfo, CountryCounts, ExampleRow, Miss, SystemInfo};

    /// The page's "House match" leaves out houses that are clearly not the one asked for: those are
    /// its "Doubtful addresses", the rest of the house level.
    #[test]
    fn the_page_counts_house_matches() {
        let report = Report {
            country_counts: vec![CountryCounts {
                counted: 10,
                answered: 9,
                house_level: 8,
                house_match: Some(7),
                ..CountryCounts::default()
            }],
            ..Report::default()
        };
        let fields = SCRIPT.split_once("const FIELDS = ['").unwrap().1.split_once("']").unwrap().0;
        let at = |name| 3 + fields.split("', '").position(|f| f == name).unwrap(); // after batch, system, country
        let counts = &page(&report)["counts"][0];
        assert_eq!((&counts[at("level")], &counts[at("house")]), (&json!(8), &json!(7)));
    }

    /// A fetch-only row stays off the page even if a Report held one, and no text from a row can
    /// end the script element it stands in.
    #[test]
    fn the_page_holds_open_rows_only_and_stays_in_its_script() {
        let batch = |id: &str, class: &str| BatchInfo {
            id: id.into(),
            class: class.into(),
            examples: vec![ExampleRow { address: format!("{class} example"), ..ExampleRow::default() }],
            ..BatchInfo::default()
        };
        let miss = |id: &str, line: &str| Miss { batch: id.into(), line: line.into(), ..Miss::default() };
        let report = Report {
            batches: vec![batch("a", "open"), batch("u", "fetch-only")],
            misses: vec![miss("a", "1 </script><b>Main St"), miss("u", "fetch-only miss")],
            ..Report::default()
        };
        let html = render(&report);
        for kept in ["open example", "1 \\u003c/script>\\u003cb>Main St"] {
            assert!(html.contains(kept), "{kept}");
        }
        for left_out in ["fetch-only example", "fetch-only miss"] {
            assert!(!html.contains(left_out), "{left_out}");
        }
        assert_eq!(html.matches("</script").count(), 5);
    }

    /// The page can be read without running it, but doesn't give away the recorded commands.
    #[test]
    fn the_page_has_the_text_report_without_commands() {
        let report = Report {
            commands: vec!["addrbench run x --base-url http://private.example".into()],
            systems: vec![SystemInfo { name: "x".into(), version: Some("1 <b>&".into()), ..SystemInfo::default() }],
            ..Report::default()
        };
        assert!(crate::report::text::render(&report).contains("private.example"));
        let html = render(&report);
        let text = html.split_once("<pre id=\"text\">").unwrap().1.split_once("</pre>").unwrap().0;
        assert!(text.contains("SYSTEMS") && text.contains("1 &lt;b&gt;&amp;"), "{text}");
        assert!(!text.contains('<') && !text.contains("private.example"), "{text}");
    }
}
