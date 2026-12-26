//! Outcome, level and distance per batch, system and form; per country; the misses.

use std::collections::{BTreeMap, HashMap};

use super::{Cell, SystemRun, enough, miss, percentile, reference, share};
use crate::answer::{Level, Outcome};
use crate::batch::Manifest;
use crate::report::schema::{Accuracy, CountryAccuracy, CountryCounts, Miss, PairedForms};
use crate::row::{Form, Row};
use crate::thresholds::{AGREE_M, CDF_M, WITHIN_M};
use crate::util::haversine_m;

/// Counts over one group of rows (a batch, or one country of it) in one form.
#[derive(Default)]
struct Stats {
    rows: u64,
    out_of_coverage: u64,
    counted: u64,
    missing: u64,
    outcomes: BTreeMap<Outcome, u64>,
    levels: BTreeMap<Level, u64>,
    house: u64,
    /// Of those, the ones not clearly another house.
    house_match: u64,
    /// Of those, the ones without a number to compare.
    house_unchecked: u64,
    house_close: u64,
    house_far: u64,
    country_checked: u64,
    wrong_country: u64,
    mutations_from_field: u64,
    mutations_inferred: u64,
    /// Answered at house level with a house number in the answer, and of those with the one sent.
    house_numbered: u64,
    house_same: u64,
    /// Of those, the ones with only the leading parts of a Japanese number (chōme and block).
    house_block: u64,
    /// Counted rows with a reference point (not set aside).
    with_ref: u64,
    /// Of those, the answered ones.
    answered_ref: u64,
    /// Distances of answered rows with a reference point and a coordinate.
    dists: Vec<f64>,
    ms: Vec<f64>,
}

impl Stats {
    fn answered(&self) -> u64 {
        self.outcomes.get(&Outcome::Match).copied().unwrap_or(0)
    }
    fn within(&self, m: f64) -> u64 {
        self.dists.iter().filter(|d| **d <= m).count() as u64
    }
    /// Share of rows with a reference within each distance; `None` without enough of them.
    fn within_all(&self, at: &[u32]) -> Option<BTreeMap<String, f64>> {
        enough(self.with_ref)
            .then(|| at.iter().map(|m| (m.to_string(), share(self.within(*m as f64), self.with_ref))).collect())
    }
}

/// The distance to the reference point, for an answered row that has one (not set aside).
pub(super) fn distance(manifest: &Manifest, row: &Row, cell: &Cell) -> Option<f64> {
    if !cell.answered() {
        return None;
    }
    Some(haversine_m(reference(manifest, row)?, cell.point?))
}

fn stats(
    manifest: &Manifest,
    rows: &[Row],
    run: &SystemRun,
    form: Form,
    cells: &[Option<Cell>],
    group: impl Iterator<Item = usize>,
) -> Stats {
    let mut s = Stats::default();
    for i in group {
        let row = &rows[i];
        let cell = cells[i];
        // Made-up numbers are scored on the chosen rows only, so a run that sent every row
        // (before the share) is scored on the same rows as one that sent the share.
        if form == Form::MadeUpNumber && !row.made_up_selected() {
            continue;
        }
        if cell.is_none() && !row.eligible(manifest.is_open(), form) {
            continue;
        }
        s.rows += 1;
        if !run.covers(row) {
            s.out_of_coverage += 1;
            continue;
        }
        let Some(cell) = cell else {
            s.missing += 1;
            continue;
        };
        s.counted += 1;
        if let Some(wrong) = cell.wrong_country(row) {
            s.country_checked += 1;
            s.wrong_country += u64::from(wrong);
        }
        match cell.mutation_from_field {
            Some(true) => s.mutations_from_field += 1,
            Some(false) => s.mutations_inferred += 1,
            None => {}
        }
        *s.outcomes.entry(cell.outcome).or_default() += 1;
        s.ms.push(cell.ms);
        if cell.answered() {
            *s.levels.entry(cell.level.unwrap_or(Level::Unknown)).or_default() += 1;
            s.house += u64::from(cell.house());
            s.house_match += u64::from(cell.house_match());
            s.house_unchecked += u64::from(cell.house_match() && cell.same_number.is_none());
            if cell.house()
                && let Some(same) = cell.same_number
            {
                s.house_numbered += 1;
                s.house_same += u64::from(same);
                s.house_block += u64::from(cell.block_number);
            }
        }
        if reference(manifest, row).is_some() {
            s.with_ref += 1;
            if cell.answered() {
                s.answered_ref += 1;
            }
            if let Some(d) = distance(manifest, row, &cell) {
                if cell.house() {
                    s.house_close += u64::from(d <= 100.);
                    s.house_far += u64::from(d > 10_000.);
                }
                s.dists.push(d);
            }
        }
    }
    s
}

pub(super) fn accuracy(
    manifest: &Manifest,
    rows: &[Row],
    run: &SystemRun,
    form: Form,
    cells: &[Option<Cell>],
) -> Accuracy {
    let s = stats(manifest, rows, run, form, cells, 0..rows.len());
    let n = s.counted;
    let count = |o: Outcome| s.outcomes.get(&o).copied().unwrap_or(0);
    let errors = Outcome::ALL.iter().filter(|o| o.is_error()).map(|o| count(*o)).sum();
    let ref_ok = enough(s.with_ref);
    let ans_ok = ref_ok && !s.dists.is_empty();
    let (consistency_forms, consistency_rows, same_all_forms) =
        if form == Form::Line { same_all_forms(rows, run, cells) } else { (0, 0, None) };
    Accuracy {
        batch: manifest.id.clone(),
        system: run.info.name.clone(),
        form: form.as_str().to_string(),
        rows: s.rows,
        out_of_coverage: s.out_of_coverage,
        counted: n,
        missing: s.missing,
        outcomes: Outcome::ALL.iter().map(|o| (o.as_str().to_string(), share(count(*o), n))).collect(),
        answered: share(s.answered(), n),
        no_match: share(count(Outcome::NoMatch), n),
        errors: share(errors, n),
        levels: s.levels.iter().map(|(l, c)| (l.as_str().to_string(), share(*c, n))).collect(),
        house_level: share(s.house, n),
        house_match: (form != Form::MadeUpNumber).then(|| share(s.house_match, n)),
        house_unchecked: (form != Form::MadeUpNumber).then(|| share(s.house_unchecked, n)),
        house_within_100m: (ref_ok && form != Form::MadeUpNumber).then(|| share(s.house_close, s.with_ref)),
        house_over_10km: (ref_ok && form != Form::MadeUpNumber).then(|| share(s.house_far, s.with_ref)),
        country_checked: s.country_checked,
        wrong_country: enough(s.country_checked).then(|| share(s.wrong_country, s.country_checked)),
        house_same_number: (s.house_numbered > 0).then(|| share(s.house_same, n)),
        house_block_number: (s.house_block > 0).then(|| share(s.house_block, n)),
        with_reference: s.with_ref,
        within_m: s.within_all(&WITHIN_M),
        within_m_answered: (ref_ok && s.answered_ref > 0)
            .then(|| WITHIN_M.iter().map(|m| (m.to_string(), share(s.within(*m as f64), s.answered_ref))).collect()),
        p50_m: ans_ok.then(|| percentile(s.dists.clone(), 50.0)).flatten(),
        p95_m: ans_ok.then(|| percentile(s.dists.clone(), 95.0)).flatten(),
        distance_cdf: if ref_ok {
            CDF_M.iter().map(|m| (*m, share(s.within(*m as f64), s.with_ref))).collect()
        } else {
            Vec::new()
        },
        latency_p50_ms: enough(n).then(|| percentile(s.ms.clone(), 50.0)).flatten(),
        latency_p90_ms: enough(n).then(|| percentile(s.ms.clone(), 90.0)).flatten(),
        latency_p99_ms: enough(n).then(|| percentile(s.ms.clone(), 99.0)).flatten(),
        same_all_forms,
        consistency_rows,
        consistency_forms,
        mutations_from_field: s.mutations_from_field,
        mutations_inferred: s.mutations_inferred,
        mutations_unverified: if form == Form::MadeUpNumber {
            n - s.mutations_inferred - s.mutations_from_field
        } else {
            0
        },
        made_up_at_house: (form == Form::MadeUpNumber && enough(n)).then(|| share(s.house, n)),
        made_up_echoed: (form == Form::MadeUpNumber
            && enough(n)
            && s.house_numbered > 0
            && s.mutations_from_field + s.mutations_inferred == n)
            .then(|| share(s.house_same, n)),
    }
}

/// Over rows answered in the line form: the share answered within 100 m of each other in every
/// form sent (fielded, line, line-nopostcode). `None` when only one of those forms was sent.
fn same_all_forms(rows: &[Row], run: &SystemRun, line: &[Option<Cell>]) -> (usize, u64, Option<f64>) {
    let others: Vec<&[Option<Cell>]> =
        [Form::Fielded, Form::LineNopostcode].iter().filter_map(|f| run.form(*f)).collect();
    let fielded = run.form(Form::Fielded).is_some();
    if others.is_empty() {
        return (0, 0, None);
    }
    let (mut base, mut same) = (0u64, 0u64);
    for (i, row) in rows.iter().enumerate() {
        let Some(c) = line[i].filter(|c| c.answered() && run.covers(row)) else { continue };
        if !row.eligible(true, if fielded { Form::Fielded } else { Form::Line })
            || others.iter().any(|o| o[i].is_none())
        {
            continue;
        }
        base += 1;
        let mut points = vec![c.point];
        for o in &others {
            points.push(o[i].filter(Cell::answered).and_then(|c| c.point));
        }
        let Some(points) = points.into_iter().collect::<Option<Vec<_>>>() else { continue };
        let close =
            points.iter().enumerate().all(|(a, p)| points[a + 1..].iter().all(|q| haversine_m(*p, *q) <= AGREE_M));
        same += u64::from(close);
    }
    (others.len() + 1, base, enough(base).then(|| share(same, base)))
}

/// The primary form per country: shares, for batches spanning several countries (countries with
/// fewer than MIN_GROUP counted rows are left out), and counts, for every country of any batch.
pub(super) fn by_country(
    manifest: &Manifest,
    rows: &[Row],
    run: &SystemRun,
) -> (Vec<CountryAccuracy>, Vec<CountryCounts>) {
    let mut countries: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        countries.entry(r.country.as_deref().unwrap_or("")).or_default().push(i);
    }
    let Some((form, cells)) = run.primary() else { return (Vec::new(), Vec::new()) };
    let several = countries.keys().filter(|c| !c.is_empty()).count() > 1;
    let (mut out, mut counts) = (Vec::new(), Vec::new());
    for (country, group) in countries {
        let s = stats(manifest, rows, run, form, cells, group.into_iter());
        if s.counted > 0 {
            counts.push(CountryCounts {
                batch: manifest.id.clone(),
                system: run.info.name.clone(),
                country: country.to_string(),
                counted: s.counted,
                answered: s.answered(),
                house_level: s.house,
                house_match: Some(s.house_match),
                with_reference: s.with_ref,
                answered_with_reference: s.answered_ref,
                within_100m: s.within(100.0),
                within_1km: s.within(1_000.0),
                within_10km: s.within(10_000.0),
                country_checked: s.country_checked,
                wrong_country: s.wrong_country,
            });
        }
        if country.is_empty() || !several || !enough(s.counted) {
            continue;
        }
        out.push(CountryAccuracy {
            batch: manifest.id.clone(),
            system: run.info.name.clone(),
            country: country.to_string(),
            rows: s.counted,
            answered: share(s.answered(), s.counted),
            house_level: share(s.house, s.counted),
            house_match: (form != Form::MadeUpNumber).then(|| share(s.house_match, s.counted)),
            house_within_100m: (enough(s.with_ref) && form != Form::MadeUpNumber)
                .then(|| share(s.house_close, s.with_ref)),
            house_over_10km: (enough(s.with_ref) && form != Form::MadeUpNumber).then(|| share(s.house_far, s.with_ref)),
            country_checked: s.country_checked,
            wrong_country: enough(s.country_checked).then(|| share(s.wrong_country, s.country_checked)),
            within_100m: s.within_all(&[100]).and_then(|m| m.get("100").copied()),
            p50_m: (enough(s.with_ref) && !s.dists.is_empty()).then(|| percentile(s.dists.clone(), 50.0)).flatten(),
        });
    }
    (out, counts)
}

/// Every form of the real address the system was sent, scored on the rows it was sent in all of
/// them. `None` with fewer than two such forms, or no row to score.
pub(super) fn paired_forms(manifest: &Manifest, rows: &[Row], run: &SystemRun) -> Option<PairedForms> {
    let forms: Vec<(Form, &[Option<Cell>])> =
        [Form::Line, Form::Fielded, Form::LineNopostcode].into_iter().filter_map(|f| Some((f, run.form(f)?))).collect();
    if forms.len() < 2 {
        return None;
    }
    let mut paired = PairedForms {
        batch: manifest.id.clone(),
        system: run.info.name.clone(),
        rows: 0,
        within_100m: forms.iter().map(|(f, _)| (f.as_str().to_string(), 0)).collect(),
    };
    for (i, row) in rows.iter().enumerate() {
        if reference(manifest, row).is_none() || !run.covers(row) {
            continue;
        }
        let Some(cells) = forms.iter().map(|(f, v)| Some((f, v[i]?))).collect::<Option<Vec<_>>>() else { continue };
        paired.rows += 1;
        for (form, cell) in cells {
            if distance(manifest, row, &cell).is_some_and(|d| d <= 100.0) {
                *paired.within_100m.get_mut(form.as_str()).unwrap() += 1;
            }
        }
    }
    (paired.rows > 0).then_some(paired)
}

/// Rows of the primary form not answered, or answered more than 100 m from the reference
/// point (or with no coordinate to measure), in batch order: each handed to `out` as found. A
/// row whose reference point is set aside is a miss only when not answered.
pub(super) fn misses(
    manifest: &Manifest,
    rows: &[Row],
    run: &SystemRun,
    mut out: impl FnMut(Miss, &Cell) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let Some((_, cells)) = run.primary() else { return Ok(()) };
    for (row, cell) in rows.iter().zip(cells) {
        let Some(cell) = cell.filter(|_| run.covers(row)) else { continue };
        let d = distance(manifest, row, &cell);
        let with_ref = reference(manifest, row).is_some();
        let missed = !cell.answered() || (with_ref && d.is_none_or(|d| d > AGREE_M));
        if missed {
            out(miss(manifest, run, row, &cell, d), &cell)?;
        }
    }
    Ok(())
}

/// Which misses a report shows: the first few of every country and of every kind. Batches are in
/// seeded order, so the first few are a random few.
#[derive(Default)]
pub(super) struct Sampler {
    countries: HashMap<Option<String>, usize>,
    problems: HashMap<String, usize>,
}

impl Sampler {
    const PER_COUNTRY: usize = 5;
    const PER_PROBLEM: usize = 14;

    pub fn take(&mut self, m: &Miss) -> bool {
        let of_country = self.countries.entry(m.country.clone()).or_default();
        let of_problem = self.problems.entry(m.problem.clone()).or_default();
        *of_country += 1;
        *of_problem += 1;
        *of_country <= Self::PER_COUNTRY || *of_problem <= Self::PER_PROBLEM
    }
}
