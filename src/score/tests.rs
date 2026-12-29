//! Scoring worked by hand on a small invented batch.

use std::collections::BTreeMap;

use crate::answer::{Answer, Level, Outcome};
use crate::batch::{self, Manifest};
use crate::paths::{Data, files};
use crate::row::{Form, Row};
use crate::util;

/// Metres per degree of latitude on the sphere `haversine_m` uses: an answer `d` metres due
/// north of its reference point is exactly `d` metres away.
const M_PER_DEG: f64 = 6_371_008.8 * std::f64::consts::PI / 180.0;

fn answer(row: &Row, form: Form, outcome: Outcome, level: Level, north_m: f64) -> Answer {
    let m = outcome == Outcome::Match;
    Answer {
        id: row.id.clone(),
        form,
        outcome,
        lat: m.then(|| row.lat.unwrap() + north_m / M_PER_DEG),
        lon: m.then(|| row.lon.unwrap()),
        level: m.then_some(level),
        label: None,
        number: None,
        ms: 10.0,
        raw: serde_json::Value::Null,
        error: None,
        cfg: "test".into(),
        country: None,
        mutation: None,
    }
}

/// Row ids chosen for made-up numbers ([`Row::made_up_selected`]), so a small test batch has its
/// made-up form scored on every row.
fn chosen_ids(n: usize) -> Vec<String> {
    (0u64..).map(|j| format!("atp:{j:012}")).filter(|id| crate::row::made_up_selected(id)).take(n).collect()
}

fn of(counts: &[(&str, u64)]) -> BTreeMap<String, u64> {
    counts.iter().map(|(k, n)| (k.to_string(), *n)).collect()
}

#[test]
fn scores_a_small_batch_by_hand() {
    use Level::*;
    use Outcome::*;
    let root = std::env::temp_dir().join(format!("addrbench-score-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = Data::new(Some(&root));

    // 50 rows: ten kinds of row (k = i % 10), five of each, so every share below is out of 10.
    let ids = chosen_ids(50);
    let rows: Vec<Row> = (0..50)
        .map(|i| Row {
            id: ids[i].clone(),
            corpus: "atp".into(),
            source: "test".into(),
            source_id: i.to_string(),
            name: Some("Shop".into()),
            street: format!("{} Main St", i + 1),
            number: None,
            unit: None,
            city: Some("Springfield".into()),
            region: Some("XX".into()),
            postcode: Some("12345".into()),
            country: Some("US".into()),
            full: None,
            lat: Some(40.0 + i as f64 * 0.01),
            lon: Some(-75.0),
        })
        .collect();
    let manifest = Manifest {
        id: "atp-test".into(),
        corpus: "atp".into(),
        class: "open".into(),
        rows: 50,
        size: 50,
        reference: "publisher".into(),
        command: "addrbench sample atp --snapshot test --seed 1 --size 50".into(),
        ..Manifest::default()
    };
    batch::write(&data, &manifest, &rows).unwrap();

    // geocoder-a, line form, by kind (metres north of the reference point):
    //   k0 address 5 | k1 address 50 | k2 interpolated 50 | k3 street 500 | k4 locality 5000
    //   k5 address 5 | k6 address 150 | k7 no match | k8 timeout | k9 HTTP error
    let a_line = [
        (Match, Address, 5.0),
        (Match, Address, 50.0),
        (Match, Interpolated, 50.0),
        (Match, Street, 500.0),
        (Match, Locality, 5000.0),
        (Match, Address, 5.0),
        (Match, Address, 150.0),
        (NoMatch, Address, 0.0),
        (Timeout, Address, 0.0),
        (HttpError, Address, 0.0),
    ];
    let mut a = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let k = i % 10;
        let (o, l, d) = a_line[k];
        a.push(answer(row, Form::Line, o, l, d));
        // Fielded: as the line form, but k6 finds nothing.
        a.push(if k == 6 { answer(row, Form::Fielded, NoMatch, l, 0.0) } else { answer(row, Form::Fielded, o, l, d) });
        // No postcode: as the line form, but k1 lands 250 m north (200 m from its line answer).
        a.push(answer(row, Form::LineNopostcode, o, l, if k == 1 { 250.0 } else { d }));
        // Made-up number: k0 at house level, k1 at street level, the rest nothing.
        a.push(match k {
            0 => answer(row, Form::MadeUpNumber, Match, Address, 5.0),
            1 => answer(row, Form::MadeUpNumber, Match, Street, 5.0),
            _ => answer(row, Form::MadeUpNumber, NoMatch, Address, 0.0),
        });
    }
    for x in a.iter_mut().filter(|x| x.outcome == Match) {
        x.label = Some("geocoder-a's place".into());
    }
    let dir_a = data.run("atp-test", "geocoder-a");
    std::fs::create_dir_all(&dir_a).unwrap();
    util::write_jsonl(&dir_a.join(files::ANSWERS), &a).unwrap();
    let run_toml = r#"system = "geocoder-a"
kind = "geocoder"
adapter = "builtin:geocoder-a"
config_hash = "test"
hosting = "self"
lineage = ["openstreetmap"]  # dropped from run.toml: an older file still reads
countries = []
forms = ["fielded", "line", "line-nopostcode", "made-up-number"]
commands = ["addrbench run geocoder-a --batch atp-test --forms fielded,line,line-nopostcode,made-up-number"]
started = "2026-12-11T00:00:00Z"
counts = {}
"#;
    std::fs::write(dir_a.join(files::RUN), run_toml).unwrap();

    // geocoder-b: an answers file dropped in by hand (no run.toml), line only.
    //   k0 address 5 | k1 address 50 | k2 street 50 | k3 address 500 | k4 no match
    //   k5 address 300 | k6 interpolated 150 | k7 address 5 | k8, k9 no match
    let b_line = [
        (Match, Address, 5.0),
        (Match, Address, 50.0),
        (Match, Street, 50.0),
        (Match, Address, 500.0),
        (NoMatch, Address, 0.0),
        (Match, Address, 300.0),
        (Match, Interpolated, 150.0),
        (Match, Address, 5.0),
        (NoMatch, Address, 0.0),
        (NoMatch, Address, 0.0),
    ];
    let b: Vec<Answer> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let (o, l, d) = b_line[i % 10];
            answer(row, Form::Line, o, l, d)
        })
        .collect();
    let dir_b = data.run("atp-test", "geocoder-b");
    std::fs::create_dir_all(&dir_b).unwrap();
    util::write_jsonl(&dir_b.join(files::ANSWERS), &b).unwrap();

    let report = super::build(&data, &["atp-test".into()], &[], "addrbench report --batch atp-test").unwrap();
    let acc = |sys: &str, form: &str| {
        report.accuracy.iter().find(|x| x.system == sys && x.form == form).unwrap_or_else(|| panic!("{sys} {form}"))
    };
    let close = |x: f64, y: f64| assert!((x - y).abs() < 1e-9, "{x} != {y}");

    let line = acc("geocoder-a", "line");
    assert_eq!((line.rows, line.counted, line.with_reference), (50, 50, 50));
    close(line.answered, 0.7); // k0..k6
    close(line.no_match, 0.1); // k7
    close(line.errors, 0.2); // k8, k9
    close(line.house_level, 0.5); // k0, k1, k2, k5, k6
    let within = line.within_m.as_ref().unwrap();
    close(within["10"], 0.2); // k0, k5
    close(within["100"], 0.4); // k0, k1, k2, k5
    close(within["1000"], 0.6); // and k3, k6
    close(line.within_m_answered.as_ref().unwrap()["100"], 4.0 / 7.0);
    // 35 answered distances: 5 x10, 50 x10, 150 x5, 500 x5, 5000 x5. Nearest rank: p50 is the
    // 18th (50 m), p95 the 34th (5000 m).
    close(line.p50_m.unwrap(), 50.0);
    close(line.p95_m.unwrap(), 5000.0);
    // Answered in the line form: k0..k6. Same in all three forms: not k1 (no postcode 200 m
    // off) nor k6 (fielded found nothing): 5 of 7.
    close(line.same_all_forms.unwrap(), 5.0 / 7.0);
    close(acc("geocoder-a", "made-up-number").made_up_at_house.unwrap(), 0.1); // k0

    let b_acc = acc("geocoder-b", "line");
    close(b_acc.no_match, 0.3);
    close(b_acc.errors, 0.0);
    assert!(report.by_country.is_empty(), "one country: no per-country table");

    // Both at house level: k0, k1, k5, k6 (20 rows). Within 100 m: k0, k1 (0 m), k6 (0 m); not
    // k5 (295 m): 15 of 20.
    let pair = &report.agreement[0].pairs[0];
    assert_eq!((pair.a.as_str(), pair.b.as_str(), pair.both), ("geocoder-a", "geocoder-b", 20));
    close(pair.within_100m.unwrap(), 0.75);
    // The same pair as counts, in the one country.
    let ac: Vec<_> = report
        .agreement_counts
        .iter()
        .map(|c| (c.a.as_str(), c.b.as_str(), c.country.as_str(), c.both, c.within_100m))
        .collect();
    assert_eq!(ac, [("geocoder-a", "geocoder-b", "US", 20, 15)]);

    // The same as counts, in the one country (within 100 m: k0, k1, k2, k5).
    let counts = &report.country_counts[0];
    assert_eq!((counts.system.as_str(), counts.country.as_str()), ("geocoder-a", "US"));
    assert_eq!((counts.counted, counts.answered, counts.house_level), (50, 35, 25));
    assert_eq!((counts.with_reference, counts.answered_with_reference), (50, 35));
    assert_eq!((counts.within_100m, counts.within_1km, counts.within_10km), (20, 30, 35));
    // Every row went out in all three forms; without the postcode k1 is 250 m off.
    assert_eq!(report.paired_forms.len(), 1, "geocoder-b was sent one form");
    let paired = &report.paired_forms[0];
    assert_eq!(
        (paired.rows, &paired.within_100m),
        (50, &of(&[("fielded", 20), ("line", 20), ("line-nopostcode", 15)]))
    );
    assert_eq!((report.runs.len(), report.runs[0].concurrency), (1, None));
    assert!(report.latency.is_empty(), "one batch: accuracy[] has its latency");
    assert_eq!(report.batches[0].examples.len(), 8);

    // Misses of geocoder-a, line form: k3, k4, k6 (beyond 100 m), k7, k8, k9: 30 rows locally,
    // and in the report the first 14 of each kind.
    let local: Vec<crate::report::schema::Miss> = util::read_jsonl(&dir_a.join(files::MISSES)).unwrap();
    assert_eq!(local.len(), 30);
    let shown =
        |problem: &str| report.misses.iter().filter(|m| m.system == "geocoder-a" && m.problem == problem).count();
    assert_eq!((shown("over_100m"), shown("no_answer"), report.misses.len()), (14, 14, 28 + 28));
    let k3 = report.misses.iter().find(|m| m.system == "geocoder-a" && m.id == rows[3].id).unwrap();
    assert_eq!(k3.returned.as_deref(), Some("geocoder-a's place"));
    assert_eq!(report.miss_files[0].rows, 30);
    assert_eq!(report.commands.first().unwrap(), &manifest.command);
    assert_eq!(report.commands.last().unwrap(), "addrbench report --batch atp-test");

    let text = crate::report::text::render(&report);
    assert!(text.contains("same answer across forms") && text.lines().all(|l| l.chars().count() < 90));
    let _ = std::fs::remove_dir_all(&root);
}

/// A house number written after the street ("Hauptstraße 7", "Via Roma, 12/A") is the number
/// sent: an answer at house level with it counts "with the number sent", and the made-up form
/// raises it in place. A number that names the road ("Route 66") is not one.
#[test]
fn counts_a_number_after_the_street_as_sent() {
    let root = std::env::temp_dir().join(format!("addrbench-score-after-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = Data::new(Some(&root));

    // 40 rows, four kinds (k = i % 4): k0 DE "Hauptstraße n", k1 IT "Via Roma, n/A", k2 DE
    // "Route 66" (no house number), k3 US "n Main St".
    let ids = chosen_ids(40);
    let rows: Vec<Row> = (0..40)
        .map(|i| {
            let n = i + 1;
            let (street, country) = match i % 4 {
                0 => (format!("Hauptstraße {n}"), "DE"),
                1 => (format!("Via Roma, {n}/A"), "IT"),
                2 => ("Route 66".to_string(), "DE"),
                _ => (format!("{n} Main St"), "US"),
            };
            Row {
                id: ids[i].clone(),
                corpus: "atp".into(),
                source: "test".into(),
                source_id: i.to_string(),
                name: Some("Shop".into()),
                street,
                number: None,
                unit: None,
                city: Some("Springfield".into()),
                region: None,
                postcode: Some("12345".into()),
                country: Some(country.into()),
                full: None,
                lat: Some(40.0 + i as f64 * 0.01),
                lon: Some(-75.0),
            }
        })
        .collect();
    assert_eq!(rows[0].number(), Some("1"));
    assert_eq!(rows[1].number(), Some("2/A"));
    assert_eq!(rows[2].number(), None);
    assert_eq!(rows[0].made_up_number().unwrap().street, "Hauptstraße 100001");
    assert_eq!(rows[1].made_up_number().unwrap().street, "Via Roma, 100002/A");
    assert!(rows[2].made_up_number().is_none());
    let manifest = Manifest {
        id: "atp-after".into(),
        corpus: "atp".into(),
        class: "open".into(),
        rows: 40,
        size: 40,
        reference: "publisher".into(),
        command: "addrbench sample atp --size 40".into(),
        ..Manifest::default()
    };
    batch::write(&data, &manifest, &rows).unwrap();

    // Every row answered at address level, 5 m off, with the number as a system writes it:
    // "1", "2a", "66" for Route 66, "4". The made-up form (k2 has none) echoes the made-up number.
    let mut answers = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let n = i + 1;
        let mut line = answer(row, Form::Line, Outcome::Match, Level::Address, 5.0);
        line.number = Some(if i % 4 == 2 {
            "66".into()
        } else if i % 4 == 1 {
            format!("{n}a")
        } else {
            n.to_string()
        });
        answers.push(line);
        if i % 4 != 2 {
            let mut made_up = answer(row, Form::MadeUpNumber, Outcome::Match, Level::Address, 5.0);
            made_up.mutation = row.mutation().map(Box::new);
            made_up.number = Some(if i % 4 == 1 { format!("{}a", n + 100_000) } else { (n + 100_000).to_string() });
            answers.push(made_up);
        }
    }
    let dir = data.run("atp-after", "geocoder-a");
    std::fs::create_dir_all(&dir).unwrap();
    util::write_jsonl(&dir.join(files::ANSWERS), &answers).unwrap();

    let report = super::build(&data, &["atp-after".into()], &[], "addrbench report --batch atp-after").unwrap();
    let acc = |form: &str| report.accuracy.iter().find(|x| x.form == form).unwrap();
    let close = |x: f64, y: f64| assert!((x - y).abs() < 1e-9, "{x} != {y}");
    let line = acc("line");
    close(line.house_level, 1.0);
    close(line.house_match.unwrap(), 1.0); // Route 66 too: no number was sent to compare
    close(line.house_same_number.unwrap(), 0.75); // k0, k1, k3; not Route 66
    let made_up = acc("made-up-number");
    assert_eq!((made_up.rows, made_up.counted, made_up.missing), (30, 30, 0)); // k2 has no made-up form
    close(made_up.made_up_echoed.unwrap(), 1.0);
    assert_eq!(made_up.house_match, None);

    // Another number's house is no house match: k0 is answered with the house two doors on. k1
    // loses its suffix ("2" for "2/A"), k2 had no number, k3 is answered without one: all count.
    // For a made-up number, the real house is still a house answer.
    for (a, i) in answers.iter_mut().zip((0..40).flat_map(|i| std::iter::repeat_n(i, 1 + usize::from(i % 4 != 2)))) {
        a.number = match i % 4 {
            0 if a.form == Form::Line => Some((i + 3).to_string()),
            2 => Some("102".into()),
            3 => None,
            _ => Some((i + 1).to_string()),
        };
    }
    util::write_jsonl(&dir.join(files::ANSWERS), &answers).unwrap();
    let report = super::build(&data, &["atp-after".into()], &[], "addrbench report --batch atp-after").unwrap();
    let acc = |form: &str| report.accuracy.iter().find(|x| x.form == form).unwrap();
    let line = acc("line");
    close(line.house_level, 1.0);
    close(line.house_match.unwrap(), 0.75);
    close(line.house_unchecked.unwrap(), 0.5); // k2 and k3
    close(line.house_within_100m.unwrap(), 1.0); // a distance, whatever the number
    let matches: u64 = report.country_counts.iter().filter_map(|c| c.house_match).sum();
    assert_eq!(matches, 30);
    close(acc("made-up-number").made_up_at_house.unwrap(), 1.0);

    // Nor is a house in another country, whatever its number.
    for a in answers.iter_mut().filter(|a| a.form == Form::Line && a.number.is_none()) {
        a.country = Some("FR".into());
    }
    util::write_jsonl(&dir.join(files::ANSWERS), &answers).unwrap();
    let report = super::build(&data, &["atp-after".into()], &[], "addrbench report --batch atp-after").unwrap();
    let line = report.accuracy.iter().find(|x| x.form == "line").unwrap();
    close(line.house_level, 1.0);
    close(line.house_match.unwrap(), 0.5);
    close(line.house_unchecked.unwrap(), 0.25); // k2: k3 is no match any more

    // Nor is one over 1 km from the source's own point: k2 moves 1.1 km away.
    for (a, row) in answers.iter_mut().filter(|a| a.form == Form::Line).zip(&rows).filter(|(_, r)| r.number().is_none())
    {
        a.lat = Some(row.lat.unwrap() + 1_100.0 / M_PER_DEG);
    }
    util::write_jsonl(&dir.join(files::ANSWERS), &answers).unwrap();
    let report = super::build(&data, &["atp-after".into()], &[], "addrbench report --batch atp-after").unwrap();
    let line = report.accuracy.iter().find(|x| x.form == "line").unwrap();
    close(line.house_level, 1.0);
    close(line.house_match.unwrap(), 0.25);
    close(line.house_unchecked.unwrap(), 0.0);
    close(line.within_m.as_ref().unwrap()["1000"], 0.75);
    let _ = std::fs::remove_dir_all(&root);
}

/// Rows from a source the corpus manifest lists as untrusted (`sok_tr`, latitude and longitude
/// swapped) count for outcome, level and agreement, and take no part in any distance figure.
#[test]
fn sets_aside_untrusted_reference_points() {
    use Level::*;
    use Outcome::*;
    let root = std::env::temp_dir().join(format!("addrbench-score-aside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = Data::new(Some(&root));

    // 60 rows: 40 trusted (US), then 20 from sok_tr (TR) with their coordinates swapped.
    let rows: Vec<Row> = (0..60)
        .map(|i| {
            let tr = i >= 40;
            Row {
                id: format!("atp:{i:012}"),
                corpus: "atp".into(),
                source: if tr { "sok_tr" } else { "test" }.into(),
                source_id: i.to_string(),
                name: Some("Shop".into()),
                street: format!("{} Main St", i + 1),
                number: None,
                unit: None,
                city: Some(if tr { "Afyon" } else { "Springfield" }.into()),
                region: None,
                postcode: Some("12345".into()),
                country: Some(if tr { "TR" } else { "US" }.into()),
                full: None,
                lat: Some(if tr { 30.54 } else { 40.0 + i as f64 * 0.01 }),
                lon: Some(if tr { 38.75 } else { -75.0 }),
            }
        })
        .collect();
    let manifest = Manifest {
        id: "atp-aside".into(),
        corpus: "atp".into(),
        class: "open".into(),
        rows: 60,
        size: 60,
        reference: "publisher".into(),
        command: "addrbench sample atp --size 60".into(),
        ..Manifest::default()
    };
    batch::write(&data, &manifest, &rows).unwrap();

    // Both systems: trusted rows at house level 5 m off. sok_tr rows: 15 answered at house level
    // at the swapped point (over 1,000 km from the stored one), both systems together; 5 not
    // answered by geocoder-a.
    for name in ["geocoder-a", "geocoder-b"] {
        let answers: Vec<Answer> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| match i {
                0..40 => answer(row, Form::Line, Match, Address, 5.0),
                55..60 if name == "geocoder-a" => answer(row, Form::Line, NoMatch, Address, 0.0),
                _ => Answer { lat: Some(38.75), lon: Some(30.54), ..answer(row, Form::Line, Match, Address, 0.0) },
            })
            .collect();
        let dir = data.run("atp-aside", name);
        std::fs::create_dir_all(&dir).unwrap();
        util::write_jsonl(&dir.join(files::ANSWERS), &answers).unwrap();
    }

    let report = super::build(&data, &["atp-aside".into()], &[], "addrbench report --batch atp-aside").unwrap();
    let close = |x: f64, y: f64| assert!((x - y).abs() < 1e-9, "{x} != {y}");

    let set_aside = &report.batches[0].set_aside;
    assert_eq!(set_aside.len(), 1);
    assert_eq!((set_aside[0].source.as_str(), set_aside[0].rows), ("sok_tr", 20));
    assert_eq!(set_aside[0].reason, "latitude and longitude swapped");

    let line = report.accuracy.iter().find(|x| x.system == "geocoder-a" && x.form == "line").unwrap();
    // Outcome and level over all 60 rows; distances over the 40 trusted ones only.
    assert_eq!((line.rows, line.counted, line.with_reference), (60, 60, 40));
    close(line.answered, 55.0 / 60.0);
    close(line.house_level, 55.0 / 60.0);
    close(line.within_m.as_ref().unwrap()["100"], 1.0);
    close(line.within_m_answered.as_ref().unwrap()["100"], 1.0);
    close(line.p95_m.unwrap(), 5.0);
    assert!(line.distance_cdf.iter().all(|(_, s)| *s == 1.0));

    // Per country: TR has its 20 counted rows, answered and level, and no distance figure.
    let tr = report.by_country.iter().find(|c| c.system == "geocoder-a" && c.country == "TR").unwrap();
    assert_eq!(tr.rows, 20);
    close(tr.answered, 0.75);
    assert_eq!((tr.within_100m, tr.p50_m), (None, None));

    // Misses: only the five sok_tr rows not answered; none for the 15 answered far away.
    let local: Vec<crate::report::schema::Miss> =
        util::read_jsonl(&data.run("atp-aside", "geocoder-a").join(files::MISSES)).unwrap();
    assert_eq!(local.len(), 5);
    assert!(local.iter().all(|m| m.outcome == "no_match" && m.distance_m.is_none()));
    let b_misses = std::fs::read_to_string(data.run("atp-aside", "geocoder-b").join(files::MISSES)).unwrap();
    assert!(b_misses.is_empty());

    // Agreement still counts them: 40 trusted + 15 sok_tr rows answered by both, all together.
    let pair = &report.agreement[0].pairs[0];
    assert_eq!(pair.both, 55);
    close(pair.within_100m.unwrap(), 1.0);

    // One line per batch, in every format.
    let want = "20 rows set aside from distances, their reference point not trusted: \
                sok_tr 20 (latitude and longitude swapped)";
    assert_eq!(report.batches[0].set_aside_line().as_deref(), Some(want));
    let text = crate::report::text::render(&report);
    assert!(text.split_whitespace().collect::<Vec<_>>().join(" ").contains(want), "{text}");
    assert!(text.lines().all(|l| l.chars().count() < 90));
    let json: serde_json::Value = serde_json::to_value(&report).unwrap();
    assert_eq!(json["batches"][0]["set_aside"][0]["rows"], 20);
    assert_eq!(json["batches"][0]["set_aside"][0]["listed"], "2026-12-13");
    let _ = std::fs::remove_dir_all(&root);
}

/// A seeded generator for the comparison below (xorshift64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
    fn pick<T: Copy>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())]
    }
}

fn mixed_rows(rng: &mut Rng, corpus: &str, n: usize, reference: bool) -> Vec<Row> {
    let streets = ["Main St", "Elm Rd", "Rue de la Paix", "Hauptstraße", "Ocean Blvd", "5th Ave."];
    let cities = ["Springfield", "Berlin", "Montréal", "O\"Fallon", "Paris", "New York"];
    (0..n)
        .map(|i| {
            let number = match rng.below(6) {
                0 => String::new(),
                1 => "0042 ".into(),
                2 => format!("{}A ", rng.below(900) + 1),
                3 => "85-42 ".into(),
                _ => format!("{} ", rng.below(9999) + 1),
            };
            let mut street = format!("{number}{}", rng.pick(&streets));
            // Every other street without a leading number gets one after it, which counts in DE
            // rows (no draw from `rng`: the rest of the rows are as they were).
            if number.is_empty() && i % 2 == 0 {
                street.push_str(" 7b");
            }
            let (city, region, postcode) = (rng.pick(&cities), rng.pick(&["XX", "BE", "QC", "DC"]), "12345");
            let full = match rng.below(10) {
                0 => Some(format!("{street}, {city}, {region} {postcode}")),
                1 => Some(postcode.to_string()),
                2 => Some(format!("{street}, {city} ").repeat(12)),
                _ => None,
            };
            if rng.chance(0.08) {
                street.clear();
            }
            // Some All The Places rows come from sources the corpus manifest lists as untrusted,
            // so both scorers set their reference points aside (no draw from `rng`: the rest of
            // the rows are as they were).
            let source = match (corpus, i % 11, i % 29) {
                ("atp", 0, _) => "sok_tr",
                ("atp", _, 0) => "square_habitat_fr",
                _ => "test",
            };
            Row {
                id: format!("{corpus}:{i:012x}"),
                corpus: corpus.into(),
                source: source.into(),
                source_id: i.to_string(),
                name: Some("Shop".into()),
                street,
                number: None,
                unit: rng.chance(0.2).then(|| "Suite 5".into()),
                city: rng.chance(0.95).then(|| city.into()),
                region: rng.chance(0.9).then(|| region.into()),
                postcode: rng.chance(0.9).then(|| postcode.into()),
                country: [Some("US"), Some("DE"), Some("FR"), None][rng.below(4)].map(String::from),
                full,
                lat: (reference && rng.chance(0.9)).then(|| 40.0 + rng.below(1000) as f64 * 0.001),
                lon: (reference && rng.chance(0.95)).then(|| -75.0 + rng.below(1000) as f64 * 0.001),
            }
        })
        .collect()
}

fn answer_line(outcome: Outcome) -> Answer {
    Answer {
        id: String::new(),
        form: Form::Line,
        outcome,
        lat: None,
        lon: None,
        level: None,
        label: None,
        number: None,
        ms: 1.0,
        raw: serde_json::Value::Null,
        error: None,
        cfg: "test".into(),
        country: None,
        mutation: None,
    }
}

/// An answers file with every awkward case: missing answers, answers for rows of no form,
/// repeated answers (the last one counts), ids not in the batch, a blank line.
fn mixed_answers(rng: &mut Rng, rows: &[Row], forms: &[Form]) -> String {
    use Outcome::*;
    let mut lines = Vec::new();
    let mut again = Vec::new();
    for row in rows {
        for &form in forms {
            if rng.chance(0.04) {
                continue;
            }
            let outcome =
                rng.pick(&[Match, Match, Match, Match, Match, NoMatch, NoMatch, HttpError, Timeout, ParseError]);
            let m = outcome == Match;
            let (lat, lon) = row.reference().unwrap_or((41.0, -74.0));
            let north =
                [3.0, 40.0, 99.9, 100.1, 450.0, 2500.0, 40_000.0][rng.below(7)] * rng.below(1000) as f64 / 900.0;
            let number = match rng.below(5) {
                0 => row.number().map(String::from),
                1 => Some(format!("{}", rng.below(300))),
                2 => row.made_up_number().and_then(|r| r.number().map(String::from)),
                _ => None,
            };
            let a = Answer {
                id: row.id.clone(),
                form,
                outcome,
                lat: (m && rng.chance(0.97)).then(|| lat + north / M_PER_DEG),
                lon: m.then_some(lon),
                level: m.then(|| rng.pick(&Level::ALL)).filter(|_| rng.chance(0.95)),
                label: Some("Somewhere \"quoted\"".into()),
                number: number.filter(|_| m),
                ms: rng.below(100_000) as f64 / 997.0,
                raw: serde_json::json!({"type": "house"}),
                error: (!m).then(|| "HTTP 500".into()),
                cfg: "test".into(),
                country: None,
                mutation: None,
            };
            let line = serde_json::to_string(&a).unwrap();
            if rng.chance(0.05) {
                let mut b = a.clone();
                b.outcome = rng.pick(&[Match, NoMatch, Timeout]);
                b.lat = (b.outcome == Match).then_some(lat + 7.0 / M_PER_DEG);
                b.lon = (b.outcome == Match).then_some(lon);
                b.level = (b.outcome == Match).then_some(Level::Address);
                again.push(serde_json::to_string(&b).unwrap());
            }
            lines.push(line);
        }
    }
    lines.push(String::new());
    lines.extend(again);
    let stranger = Answer { id: "atp:ffffffffffff".into(), lat: Some(1.0), lon: Some(2.0), ..answer_line(Match) };
    lines.push(serde_json::to_string(&stranger).unwrap());
    lines.join("\n") + "\n"
}

fn write_meta(dir: &std::path::Path, meta: &crate::answer::RunMeta) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(files::RUN), toml::to_string(meta).unwrap()).unwrap();
}

/// The streaming scorer against the one it replaced ([`super::legacy`], which read every file
/// whole): on two seeded batches with every awkward case the generators above make, the same
/// report and the same misses.jsonl, byte for byte. Both apply the corpus manifest's untrusted
/// sources through the same helpers ([`super::reference`], [`super::batch_info`]).
#[test]
fn streaming_scorer_matches_the_old_one() {
    use crate::answer::{RunMeta, SpeedFile, SpeedRun};
    use crate::machine::Machine;
    let root = std::env::temp_dir().join(format!("addrbench-score-same-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = Data::new(Some(&root));
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);

    let open_rows = mixed_rows(&mut rng, "atp", 400, true);
    let open = Manifest {
        id: "atp-mix".into(),
        corpus: "atp".into(),
        class: "open".into(),
        rows: open_rows.len(),
        size: open_rows.len(),
        reference: "publisher".into(),
        command: "addrbench sample atp --size 400".into(),
        ..Manifest::default()
    };
    batch::write(&data, &open, &open_rows).unwrap();
    let closed_rows = mixed_rows(&mut rng, "uls", 150, false);
    let closed = Manifest {
        id: "uls-mix".into(),
        corpus: "uls".into(),
        class: "fetch-only".into(),
        rows: closed_rows.len(),
        size: closed_rows.len(),
        reference: "none".into(),
        command: "addrbench sample uls --size 150".into(),
        ..Manifest::default()
    };
    batch::write(&data, &closed, &closed_rows).unwrap();

    let machine = Machine { cpu: "test".into(), cores: 4, threads: 8, ..Machine::default() };
    let meta = |system: &str, countries: &[&str]| RunMeta {
        system: system.into(),
        adapter: format!("builtin:{system}"),
        hosting: "self".into(),
        countries: countries.iter().map(|s| s.to_string()).collect(),
        commands: vec![format!("addrbench run {system}")],
        machine: Some(machine.clone()),
        ..RunMeta::default()
    };
    let all = [Form::Fielded, Form::Line, Form::LineNopostcode, Form::MadeUpNumber];
    // (system, run.toml, forms) on each batch; gamma is an answers file dropped in by hand.
    let systems: [(&str, Option<RunMeta>, &[Form]); 4] = [
        ("alpha", Some(meta("alpha", &[])), &all),
        ("beta", Some(meta("beta", &["us", "DE"])), &all[..2]),
        ("delta", Some(meta("delta", &[])), &all[2..3]),
        ("gamma", None, &all[1..2]),
    ];
    for (batch, rows) in [("atp-mix", &open_rows), ("uls-mix", &closed_rows)] {
        for (name, meta, forms) in &systems {
            let dir = data.run(batch, name);
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(m) = meta {
                write_meta(&dir, m);
            }
            std::fs::write(dir.join(files::ANSWERS), mixed_answers(&mut rng, rows, forms)).unwrap();
        }
        let speed = SpeedFile {
            system: "alpha".into(),
            command: format!("addrbench speed alpha --batch {batch}"),
            vcpus: 4,
            rates: vec![SpeedRun { rate: 100, run: 1, scheduled: 6000, ok: 6000, p99_ms: 20.0, ..SpeedRun::default() }],
            ..SpeedFile::default()
        };
        std::fs::write(data.run(batch, "alpha").join(files::SPEED), serde_json::to_string(&speed).unwrap()).unwrap();
    }

    let batches = ["atp-mix".to_string(), "uls-mix".to_string()];
    let misses = || -> Vec<(String, String, Vec<u8>)> {
        let mut out = Vec::new();
        for b in &batches {
            for (name, _, _) in &systems {
                let path = data.run(b, name).join(files::MISSES);
                out.push((b.clone(), name.to_string(), std::fs::read(&path).unwrap_or_default()));
                let _ = std::fs::remove_file(path);
            }
        }
        out
    };
    for only in [vec![], vec!["alpha".to_string(), "gamma".to_string()]] {
        let old = super::legacy::build(&data, &batches, &only, "addrbench report").unwrap();
        let old_misses = misses();
        let mut new = super::build(&data, &batches, &only, "addrbench report").unwrap();
        // What the old scorer never gave.
        assert_eq!((new.latency.len(), new.runs.len()), if only.is_empty() { (4, 6) } else { (2, 2) });
        assert!(!new.miss_files.is_empty() && new.miss_files.iter().all(|f| f.batch == "atp-mix" && f.rows > 0));
        (new.latency, new.runs, new.miss_files) = (Vec::new(), Vec::new(), Vec::new());
        new.misses.iter_mut().for_each(|m| m.returned = None);
        let new_misses = misses();
        // Every part of the report is there to compare (none empty by accident).
        assert!(!old.accuracy.is_empty() && !old.by_country.is_empty() && !old.misses.is_empty());
        if only.is_empty() {
            assert!(!old.agreement.is_empty() && !old.speed.is_empty());
        }
        assert!(old_misses.iter().filter(|m| !m.2.is_empty()).count() >= 4);
        // Rows of both untrusted sources are set aside, by the same rule in both scorers.
        assert_eq!(old.batches[0].set_aside.len(), 2);
        assert!(old.batches[1].set_aside.is_empty());
        assert_eq!(serde_json::to_string(&new).unwrap(), serde_json::to_string(&old).unwrap());
        assert_eq!(new_misses, old_misses);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Rows per country in `batches[].country_rows`: most rows first, ties by code, rows with no
/// country under `""`; with the batch's limits. A report.json written before them still reads.
#[test]
fn counts_rows_per_country_most_first() {
    let countries =
        ["DE", "US", "AT", "US", "", "DE", "FR", "AT", "US", "US"].map(|c| (!c.is_empty()).then(|| c.to_string()));
    let rows: Vec<Row> = countries
        .into_iter()
        .enumerate()
        .map(|(i, country)| Row {
            id: format!("lei:{i}"),
            corpus: "lei".into(),
            source: "lei".into(),
            source_id: i.to_string(),
            name: None,
            street: format!("{i} Main St"),
            number: None,
            unit: None,
            city: Some("Town".into()),
            region: None,
            postcode: None,
            country,
            full: None,
            lat: None,
            lon: None,
        })
        .collect();
    let m = Manifest {
        id: "lei-x".into(),
        corpus: "lei".into(),
        max_source_share: 1.0,
        max_country_share: 0.05,
        max_per_address: 1,
        ..Manifest::default()
    };
    let info = super::batch_info(&m, &rows);
    let report = crate::report::schema::Report { batches: vec![info], ..Default::default() };
    let json: serde_json::Value = serde_json::to_value(&report).unwrap();
    let b = &json["batches"][0];
    assert_eq!(
        b["country_rows"],
        serde_json::json!([
            {"country": "US", "rows": 4},
            {"country": "AT", "rows": 2},
            {"country": "DE", "rows": 2},
            {"country": "", "rows": 1},
            {"country": "FR", "rows": 1},
        ])
    );
    assert_eq!((b["max_country_share"].clone(), b["max_per_address"].clone()), (0.05.into(), 1.into()));
    assert_eq!(report.batches[0].caps_line().as_deref(), Some("at most 5% from one country, one row per address"));
    // Without the new fields (an older report.json): no limits, no counts.
    let mut old = b.clone();
    for k in ["country_rows", "max_country_share", "max_per_address"] {
        old.as_object_mut().unwrap().remove(k);
    }
    let old: crate::report::schema::BatchInfo = serde_json::from_value(old).unwrap();
    assert_eq!((old.max_country_share, old.max_per_address, old.country_rows.len()), (1.0, 0, 0));
}
