//! The scorer as it was before it streamed (commit 0502c4e), for the test that the streaming
//! scorer writes the same report and the same misses: every answers file read whole. Only what
//! the streaming scorer changed is kept here; the figures themselves (`accuracy`, `speed`,
//! agreement's clustering) are shared.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{Answered, Cell, SystemRun, accuracy, agreement, miss, norm_number, other_house, speed};
use crate::answer::{Level, Outcome};
use crate::batch::{self, Manifest};
use crate::machine::Machine;
use crate::paths::{Data, files};
use crate::report::schema::{Miss, Report, SCHEMA};
use crate::row::{Form, Row};
use crate::thresholds::AGREE_M;
use crate::util;

#[derive(Deserialize, Clone, Debug)]
struct LiteAnswer {
    id: String,
    form: Form,
    outcome: Outcome,
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
    #[serde(default)]
    level: Option<Level>,
    #[serde(default)]
    number: Option<String>,
    #[serde(default)]
    ms: f64,
}

pub(super) fn build(data: &Data, batches: &[String], systems: &[String], command: &str) -> Result<Report> {
    let mut report =
        Report { schema: SCHEMA, tool: crate::TOOL_VERSION.to_string(), run: util::today(), ..Report::default() };
    let mut machine: Option<Machine> = None;

    for id in batches {
        let (manifest, rows) = batch::load(data, id)?;
        report.batches.push(super::batch_info(&manifest, &rows));
        report.commands.push(manifest.command.clone());

        let mut runs = Vec::new();
        for (name, dir) in super::run_dirs(&data.runs_of(id), systems)? {
            let meta = super::read_meta(&dir)?;
            if let Some(m) = &meta {
                report.commands.extend(m.commands.iter().cloned());
                if machine.is_none() {
                    machine = m.machine.clone();
                }
            }
            let mut info = super::system_info(&name, meta.as_ref());
            info.declared = crate::disclosure::load(&dir)?;
            if info.version.is_none() {
                info.version = info.declared.as_ref().and_then(|d| d.version.clone());
            }
            match report.systems.iter_mut().find(|s| s.name == info.name) {
                None => report.systems.push(info.clone()),
                Some(s) if s.declared.is_none() && info.declared.is_some() => {
                    s.declared = info.declared.clone();
                    s.version = s.version.take().or_else(|| info.version.clone());
                }
                Some(_) => {}
            }
            let speed = super::read_speed(&dir)?;
            if let Some(s) = &speed {
                report.commands.push(s.command.clone());
                if machine.is_none() {
                    machine = s.machine.clone();
                }
            }
            let answers = read_answers(&dir, &manifest, &rows)?;
            runs.push(SystemRun { info, dir, answers, speed, expected_cfg: None });
        }

        score_batch(&mut report, &manifest, &rows, &runs)?;
    }

    report.commands.push(command.to_string());
    let mut seen = BTreeSet::new();
    report.commands.retain(|c| !c.trim().is_empty() && seen.insert(c.clone()));
    report.machine = machine.unwrap_or_else(|| Machine::detect(&data.root));
    Ok(report)
}

fn score_batch(report: &mut Report, manifest: &Manifest, rows: &[Row], runs: &[SystemRun]) -> Result<()> {
    for run in runs {
        let mut primary_latency = (None, None);
        for (form, cells) in &run.answers {
            let acc = accuracy::accuracy(manifest, rows, run, *form, cells);
            if Some(*form) == run.primary().map(|(f, _)| f) {
                primary_latency = (acc.latency_p50_ms, acc.latency_p99_ms);
            }
            report.accuracy.push(acc);
        }
        let (by_country, country_counts) = accuracy::by_country(manifest, rows, run);
        report.by_country.extend(by_country);
        report.country_counts.extend(country_counts);
        report.paired_forms.extend(accuracy::paired_forms(manifest, rows, run));

        let misses = misses(manifest, rows, run);
        if !run.answers.is_empty() {
            util::write_jsonl(&run.dir.join(files::MISSES), &misses)
                .with_context(|| format!("writing misses for {}", run.info.name))?;
        }
        if manifest.is_open() {
            let mut sampler = accuracy::Sampler::default();
            report.misses.extend(misses.into_iter().filter(|m| sampler.take(m)));
        }

        let (rates, summary) = speed::score(manifest, run, primary_latency);
        report.speed.extend(rates);
        report.speed_summary.extend(summary);
    }
    // Agreement as it was: every run's line-form house points, taken from the answers all held.
    let points: Vec<Vec<Option<(f64, f64)>>> = runs
        .iter()
        .map(|run| {
            let cells = run.form(Form::Line);
            (0..rows.len()).map(|i| cells.and_then(|c| c[i]).filter(Cell::house).and_then(|c| c.point)).collect()
        })
        .collect();
    report.agreement.extend(agreement::score(manifest, runs, &points));
    report.agreement_counts.extend(agreement::by_country(manifest, rows, runs, &points));
    Ok(())
}

fn read_answers(dir: &std::path::Path, manifest: &Manifest, rows: &[Row]) -> Result<Vec<(Form, Vec<Option<Cell>>)>> {
    let path = dir.join(files::ANSWERS);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let index: HashMap<&str, usize> = rows.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect();
    let mut by_form: Vec<(Form, Vec<Option<Cell>>)> = Vec::new();
    for a in util::read_jsonl::<LiteAnswer>(&path)? {
        let Some(&i) = index.get(a.id.as_str()) else { continue };
        let slot = match by_form.iter().position(|(f, _)| *f == a.form) {
            Some(p) => p,
            None => {
                by_form.push((a.form, vec![None; rows.len()]));
                by_form.len() - 1
            }
        };
        let point = match (a.lat, a.lon) {
            (Some(lat), Some(lon)) if lat.is_finite() && lon.is_finite() => Some((lat, lon)),
            _ => None,
        };
        let same_number = a.number.as_deref().and_then(|got| {
            let sent = match a.form {
                Form::MadeUpNumber => None, // legacy files lack an auditable sent number
                _ => rows[i].number().map(norm_number),
            };
            sent.map(|s| s == norm_number(got))
        });
        let is_house = a.form != Form::MadeUpNumber && a.level.is_some_and(Level::is_house);
        let other_house = is_house
            .then(|| Answered {
                number: a.number.as_deref(),
                country: None,
                label: None,
                raw: None,
                same_number: same_number == Some(true),
                distance: super::reference(manifest, &rows[i]).zip(point).map(|(p, q)| util::haversine_m(p, q)),
            })
            .and_then(|house| other_house(&rows[i], &house));
        by_form[slot].1[i] = Some(Cell {
            outcome: a.outcome,
            point,
            level: a.level,
            ms: a.ms,
            same_number,
            unchecked: same_number.is_none(),
            other_house,
            block_number: false,
            country: None,
            mutation_from_field: None,
            at: 0,
        });
    }
    by_form.sort_by_key(|(f, _)| *f);
    Ok(by_form)
}

fn misses(manifest: &Manifest, rows: &[Row], run: &SystemRun) -> Vec<Miss> {
    let Some((_, cells)) = run.primary() else { return Vec::new() };
    let mut out = Vec::new();
    for (row, cell) in rows.iter().zip(cells) {
        let Some(cell) = cell.filter(|_| run.covers(row)) else { continue };
        let d = accuracy::distance(manifest, row, &cell);
        let with_ref = super::reference(manifest, row).is_some();
        let missed = !cell.answered() || (with_ref && d.is_none_or(|d| d > AGREE_M));
        if missed {
            out.push(miss(manifest, run, row, &cell, d));
        }
    }
    out
}
