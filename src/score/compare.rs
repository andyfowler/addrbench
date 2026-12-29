//! Offline comparison. A recorded refusal is a result, an absent request is not.
use super::{Cell, SystemRun, accuracy, read_answers, read_meta, reference, row_index, system_info, verify};
use crate::{
    batch::{self, Manifest},
    cli::CompareArgs,
    identity,
    paths::Data,
    row::{Form, Row},
    util::{self, JsonlWriter},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Default, Serialize)]
struct Delta {
    rows: u64,
    baseline: u64,
    candidate: u64,
    gained: u64,
    lost: u64,
    net: i64,
}
impl Delta {
    fn add(&mut self, a: bool, b: bool) {
        self.rows += 1;
        self.baseline += u64::from(a);
        self.candidate += u64::from(b);
        self.gained += u64::from(!a && b);
        self.lost += u64::from(a && !b);
        self.net += i64::from(b) - i64::from(a);
    }
}
#[derive(Default, Serialize)]
struct Summary {
    batch: String,
    batch_sha256: String,
    baseline_version: Option<String>,
    candidate_version: Option<String>,
    baseline_identity: Option<String>,
    candidate_identity: Option<String>,
    rows: usize,
    ineligible: u64,
    baseline_out_of_coverage: u64,
    candidate_out_of_coverage: u64,
    baseline_missing: u64,
    candidate_missing: u64,
    paired: u64,
    metrics: BTreeMap<&'static str, Delta>,
}
#[derive(Serialize)]
struct Observation {
    outcome: crate::answer::Outcome,
    level: Option<crate::answer::Level>,
    country: Option<&'static str>,
    distance_m: Option<f64>,
    wrong_country: Option<bool>,
    same_number: Option<bool>,
}
impl Observation {
    fn new(m: &Manifest, r: &Row, c: Cell) -> Self {
        Self {
            outcome: c.outcome,
            level: c.level,
            country: c.country,
            distance_m: accuracy::distance(m, r, &c),
            wrong_country: c.wrong_country(r),
            same_number: c.same_number,
        }
    }
}
/// Whether a gain in the metric is for the worse: errors, a wrong country, a house far from the
/// reference point, and, for a made-up number, a house answer at all. `None`: neither better nor
/// worse (answering a made-up number, or claiming a house whatever its number).
fn adverse(metric: &str, made_up: bool) -> Option<bool> {
    match metric {
        "error" | "wrong_country" | "house_over_10km" | "echoed_number" => Some(true),
        "house" if made_up => Some(true),
        // a house of any number: `house_match` and `within_100m` say whether it is for the better
        "house" | "house_within_100m" => None,
        "answered" if made_up => None,
        _ => Some(false),
    }
}

/// `Some(false)` for a regression (a good metric lost or an adverse one gained), `Some(true)`
/// for an improvement (a good one gained or an adverse one lost, and no regression), else `None`.
fn verdict(gained: &[&str], lost: &[&str], made_up: bool) -> Option<bool> {
    let worse = gained.iter().any(|m| adverse(m, made_up) == Some(true))
        || lost.iter().any(|m| adverse(m, made_up) == Some(false));
    let better = gained.iter().any(|m| adverse(m, made_up) == Some(false))
        || lost.iter().any(|m| adverse(m, made_up) == Some(true));
    if worse {
        Some(false)
    } else if better {
        Some(true)
    } else {
        None
    }
}

struct Files {
    improved: JsonlWriter,
    regressed: JsonlWriter,
    changes: JsonlWriter,
}
fn load(data: &Data, id: &str, name: &str, manifest: &Manifest, rows: &[Row], digest: &str) -> Result<SystemRun> {
    let dir = data.run(id, name);
    let meta = read_meta(&dir)?;
    let expected_cfg = verify(&dir, meta.as_ref(), digest)?;
    let info = system_info(name, meta.as_ref());
    let index = row_index(rows);
    ensure!(index.len() == rows.len(), "duplicate row IDs in {id}");
    let answers = read_answers(&dir, manifest, rows, &index, expected_cfg.as_deref())?;
    Ok(SystemRun { info, dir, answers, speed: None, expected_cfg })
}

fn compare(data: &Data, args: &CompareArgs, id: &str, out: &mut Files) -> Result<Summary> {
    let (m, rows) = batch::load(data, id)?;
    let digest = identity::batch_hash(&m, &rows)?;
    let a = load(data, id, &args.baseline, &m, &rows, &digest)?;
    let b = load(data, id, &args.candidate, &m, &rows, &digest)?;
    let (f, g) = (args.form, args.candidate_form.unwrap_or(args.form));
    if f == Form::MadeUpNumber {
        ensure!(
            a.expected_cfg.is_some() && b.expected_cfg.is_some(),
            "legacy number mutations cannot be paired safely. Re-run both made-up-number forms."
        );
    }
    let left = a.form(f).with_context(|| format!("{} has no {f} answers for {id}", args.baseline))?;
    let right = b.form(g).with_context(|| format!("{} has no {g} answers for {id}", args.candidate))?;
    let mut s = Summary {
        batch: id.into(),
        batch_sha256: digest,
        rows: rows.len(),
        baseline_version: a.info.version.clone(),
        candidate_version: b.info.version.clone(),
        baseline_identity: a.expected_cfg.clone(),
        candidate_identity: b.expected_cfg.clone(),
        ..Summary::default()
    };
    for (i, r) in rows.iter().enumerate() {
        if !r.eligible(m.is_open(), f) || !r.eligible(m.is_open(), g) {
            s.ineligible += 1;
            continue;
        }
        let (ac, bc) = (a.covers(r), b.covers(r));
        s.baseline_out_of_coverage += u64::from(!ac);
        s.candidate_out_of_coverage += u64::from(!bc);
        s.baseline_missing += u64::from(ac && left[i].is_none());
        s.candidate_missing += u64::from(bc && right[i].is_none());
        if !ac || !bc {
            continue;
        }
        let (Some(x), Some(y)) = (left[i], right[i]) else {
            continue;
        };
        s.paired += 1;
        let (before, after) = (Observation::new(&m, r, x), Observation::new(&m, r, y));
        let mut gained = Vec::new();
        let mut lost = Vec::new();
        let mut count = |name, old, new| {
            s.metrics.entry(name).or_default().add(old, new);
            if !old && new {
                gained.push(name);
            } else if old && !new {
                lost.push(name);
            }
        };
        count("answered", x.answered(), y.answered());
        count("error", x.outcome.is_error(), y.outcome.is_error());
        count("house", x.house(), y.house());
        if f != Form::MadeUpNumber {
            count("house_match", x.house_match(), y.house_match());
        }
        if let (Some(p), Some(q)) = (before.wrong_country, after.wrong_country) {
            count("wrong_country", p, q);
        }
        if f == Form::MadeUpNumber {
            if (!x.house() || x.same_number.is_some()) && (!y.house() || y.same_number.is_some()) {
                count(
                    "echoed_number",
                    x.house() && x.same_number == Some(true),
                    y.house() && y.same_number == Some(true),
                );
            }
        } else if reference(&m, r).is_some() {
            let (u, v) = (before.distance_m, after.distance_m);
            let (p, q) = (u.is_some_and(|d| d <= 100.), v.is_some_and(|d| d <= 100.));
            count("within_100m", p, q);
            count("within_1km", u.is_some_and(|d| d <= 1000.), v.is_some_and(|d| d <= 1000.));
            count("house_within_100m", x.house() && p, y.house() && q);
            count(
                "house_over_10km",
                x.house() && u.is_some_and(|d| d > 10000.),
                y.house() && v.is_some_and(|d| d > 10000.),
            );
        }
        if gained.is_empty()
            && lost.is_empty()
            && x.level == y.level
            && x.outcome == y.outcome
            && x.country == y.country
            && x.same_number == y.same_number
            && x.point == y.point
        {
            continue;
        }
        let query = |form| {
            if !m.is_open() {
                None
            } else {
                Some(match form {
                    Form::Fielded => {
                        serde_json::json!({"street":r.street,"city":r.city,"region":r.region,"postcode":r.postcode,"country":r.country})
                    }
                    Form::MadeUpNumber => serde_json::json!(r.made_up_number()?.line(true)),
                    _ => serde_json::json!(r.line(form == Form::Line)),
                })
            }
        };
        let change = serde_json::json!({"batch":id,"id":r.id,"country":r.country,"source":r.source,"input":query(f),"candidate_input":if f!=g {query(g)}else{None},
             "baseline":before,"candidate":after,"gained":gained,"lost":lost});
        out.changes.write(&change)?;
        match verdict(&gained, &lost, f == Form::MadeUpNumber) {
            Some(true) => out.improved.write(&change)?,
            Some(false) => out.regressed.write(&change)?,
            None => {}
        }
    }
    Ok(s)
}

pub fn cmd(data: &Data, args: &CompareArgs) -> Result<()> {
    let g = args.candidate_form.unwrap_or(args.form);
    ensure!(
        (args.form == Form::MadeUpNumber) == (g == Form::MadeUpNumber),
        "compare made-up numbers only with made-up numbers"
    );
    for name in args.batch.iter().chain([&args.baseline, &args.candidate]) {
        ensure!(!name.is_empty() && !name.contains('/') && name != "." && name != "..", "invalid batch or run name");
    }
    for id in &args.batch {
        batch::load_manifest(data, id)?;
        super::ensure_runs(data, std::slice::from_ref(id), &[args.baseline.clone(), args.candidate.clone()])?;
    }
    let out = args.out.clone().unwrap_or_else(|| {
        data.report(&args.batch).join(format!("compare-{}-{}-vs-{}-{}", args.baseline, args.form, args.candidate, g))
    });
    std::fs::create_dir_all(&out)?;
    let lock = std::fs::File::open(&out)?;
    lock.try_lock().context("another comparison is writing this directory")?;
    let mut files = Files {
        improved: JsonlWriter::create(&out.join("improved.jsonl"))?,
        regressed: JsonlWriter::create(&out.join("regressed.jsonl"))?,
        changes: JsonlWriter::create(&out.join("changes.jsonl"))?,
    };
    let mut summaries: Vec<Summary> = Vec::new();
    let mut text = format!(
        "{} ({}) → {} ({g})\nCounts on common rows. Gains in error, house_over_10km and wrong_country are adverse{}\n",
        args.baseline,
        args.form,
        args.candidate,
        if args.form == Form::MadeUpNumber {
            ", as are gains in house and echoed_number for made-up numbers."
        } else {
            ".\nhouse and house_within_100m take a house of any number, so they count neither way."
        }
    );
    for id in &args.batch {
        let s = compare(data, args, id, &mut files)?;
        if let Some(prev) = summaries.first() {
            ensure!(
                prev.baseline_version == s.baseline_version && prev.candidate_version == s.candidate_version,
                "system versions vary between batches. Compare separately."
            );
        }
        writeln!(text, "\n{id}   {} paired / {} rows   {} ineligible", s.paired, s.rows, s.ineligible)?;
        writeln!(
            text,
            "out of coverage {}/{}   missing {}/{}   (baseline/candidate)",
            s.baseline_out_of_coverage, s.candidate_out_of_coverage, s.baseline_missing, s.candidate_missing
        )?;
        if s.baseline_identity.is_none() || s.candidate_identity.is_none() {
            writeln!(text, "Unverified legacy inputs. Original request identity unavailable.")?;
        }
        writeln!(
            text,
            "{:<21}{:>10}{:>10}{:>10}{:>9}{:>9}{:>9}",
            "metric", "paired", "baseline", "candidate", "gained", "lost", "net"
        )?;
        for (name, d) in &s.metrics {
            writeln!(
                text,
                "{name:<21}{:>10}{:>10}{:>10}{:>9}{:>9}{:>+9}",
                d.rows, d.baseline, d.candidate, d.gained, d.lost, d.net
            )?;
        }
        if !s.metrics.contains_key("within_100m") {
            writeln!(text, "Distance comparison unavailable.")?;
        }
        if !s.metrics.contains_key("wrong_country") {
            writeln!(text, "Wrong country unavailable (no pairs with both countries reported).")?;
        }
        summaries.push(s);
    }
    let report = serde_json::json!({"baseline":args.baseline,"candidate":args.candidate,"baseline_form":args.form,"candidate_form":g,"batches":summaries});
    files.changes.finish()?;
    files.improved.finish()?;
    files.regressed.finish()?;
    util::write_atomic(&out.join("compare.json"), &serde_json::to_vec_pretty(&report)?)?;
    util::write_atomic(&out.join("compare.txt"), text.as_bytes())?;
    print!("{text}");
    eprintln!("comparison and local row changes in {}", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::verdict;

    #[test]
    fn a_mixed_row_is_a_regression() {
        assert_eq!(verdict(&["house", "house_match", "house_over_10km"], &[], false), Some(false));
        assert_eq!(verdict(&["house", "house_match"], &["error"], false), Some(true));
        assert_eq!(verdict(&["house"], &[], false), None, "a house, but another number's");
        assert_eq!(verdict(&[], &["within_1km"], false), Some(false));
        assert_eq!(verdict(&["house"], &[], true), Some(false));
        assert_eq!(verdict(&["answered"], &[], true), None);
    }
}
