//! Agreement between systems: for each pair, how often both answer at house level within 100 m
//! of each other.

use std::collections::BTreeMap;

use super::{Cell, SystemRun, enough, share};
use crate::batch::Manifest;
use crate::report::schema::{Agreement, AgreementCounts, AgreementPair};
use crate::row::{Form, Row};
use crate::thresholds::AGREE_M;
use crate::util::haversine_m;

/// Per row, the run's house-level point in the line form, if any.
pub(super) fn house_points(run: &SystemRun, rows: usize) -> Vec<Option<(f64, f64)>> {
    let cells = run.form(Form::Line);
    (0..rows).map(|i| cells.and_then(|c| c[i]).filter(Cell::house).and_then(|c| c.point)).collect()
}

/// One per batch with two or more geocoders; line form, house-level answers only. `points` are
/// each run's [`house_points`], in the order of `runs`.
pub(super) fn score(manifest: &Manifest, runs: &[SystemRun], points: &[Vec<Option<(f64, f64)>>]) -> Option<Agreement> {
    if runs.len() < 2 {
        return None;
    }
    let rows = points.first().map_or(0, Vec::len);
    let mut pairs = Vec::new();
    for a in 0..runs.len() {
        for b in a + 1..runs.len() {
            let (both, close) = pair_counts(&points[a], &points[b], 0..rows);
            pairs.push(AgreementPair {
                a: runs[a].info.name.clone(),
                b: runs[b].info.name.clone(),
                both,
                within_100m: enough(both).then(|| share(close, both)),
            });
        }
    }
    Some(Agreement { batch: manifest.id.clone(), pairs })
}

/// Rows where both of a pair answered at house level, and those of them within 100 m of each other.
fn pair_counts(p: &[Option<(f64, f64)>], q: &[Option<(f64, f64)>], rows: impl Iterator<Item = usize>) -> (u64, u64) {
    let (mut both, mut close) = (0, 0);
    for i in rows {
        if let (Some(p), Some(q)) = (p[i], q[i]) {
            both += 1;
            close += u64::from(haversine_m(p, q) <= AGREE_M);
        }
    }
    (both, close)
}

/// The pairs of [`score`] as counts per country of `rows` (`""`: no country), every country where
/// both answered at house level, so that batches and countries can be added up.
pub(super) fn by_country(
    manifest: &Manifest,
    rows: &[Row],
    runs: &[SystemRun],
    points: &[Vec<Option<(f64, f64)>>],
) -> Vec<AgreementCounts> {
    let mut countries: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        countries.entry(r.country.as_deref().unwrap_or("")).or_default().push(i);
    }
    let mut out = Vec::new();
    for a in 0..runs.len() {
        for b in a + 1..runs.len() {
            for (country, group) in &countries {
                let (both, within_100m) = pair_counts(&points[a], &points[b], group.iter().copied());
                if both > 0 {
                    out.push(AgreementCounts {
                        batch: manifest.id.clone(),
                        a: runs[a].info.name.clone(),
                        b: runs[b].info.name.clone(),
                        country: country.to_string(),
                        both,
                        within_100m,
                    });
                }
            }
        }
    }
    out
}
