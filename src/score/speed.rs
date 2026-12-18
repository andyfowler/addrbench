//! speed.json: the median run of each rate by p99, the spread, held or not, the highest rate held.

use std::collections::BTreeMap;

use super::{SystemRun, share};
use crate::answer::SpeedRun;
use crate::batch::Manifest;
use crate::report::schema::{SpeedRate, SpeedSummary};
use crate::thresholds::{HELD_ERRORS, HELD_P99_MS};

/// Rates and the summary of one system. A remote system gets a summary with its one-at-a-time
/// latency (from the accuracy run) and no rates; a self-hosted one without speed.json gets none.
pub(super) fn score(
    manifest: &Manifest,
    run: &SystemRun,
    one_at_a_time: (Option<f64>, Option<f64>),
) -> (Vec<SpeedRate>, Option<SpeedSummary>) {
    let remote = run.info.hosting == "remote" || run.speed.as_ref().is_some_and(|s| s.remote);
    let Some(file) = &run.speed else {
        let summary = remote.then(|| SpeedSummary {
            system: run.info.name.clone(),
            batch: manifest.id.clone(),
            remote: true,
            one_at_a_time_p50_ms: one_at_a_time.0,
            one_at_a_time_p99_ms: one_at_a_time.1,
            ..SpeedSummary::default()
        });
        return (Vec::new(), summary);
    };

    let mut by_rate: BTreeMap<u32, Vec<&SpeedRun>> = BTreeMap::new();
    if !remote {
        for r in &file.rates {
            by_rate.entry(r.rate).or_default().push(r);
        }
    }
    let mut rates = Vec::new();
    for (rate, mut runs) in by_rate {
        runs.sort_by(|a, b| a.p99_ms.total_cmp(&b.p99_ms));
        let median = runs[(runs.len() - 1) / 2];
        let errors = share(median.errors + median.dropped, median.scheduled);
        let p99_spread_ms = runs.last().unwrap().p99_ms - runs[0].p99_ms;
        rates.push(SpeedRate {
            system: run.info.name.clone(),
            batch: manifest.id.clone(),
            rate,
            runs: runs.len() as u32,
            achieved: median.achieved,
            p50_ms: median.p50_ms,
            p99_ms: median.p99_ms,
            p999_ms: median.p999_ms,
            p99_spread_ms,
            errors,
            held: median.scheduled > 0 && median.p99_ms <= HELD_P99_MS && errors <= HELD_ERRORS,
        });
    }
    // The ladder stops at the first rate that fails: the highest held is the last before it.
    let held_rate = rates.iter().take_while(|r| r.held).last().map(|r| r.rate);
    let summary = SpeedSummary {
        system: run.info.name.clone(),
        batch: manifest.id.clone(),
        held_rate,
        vcpus: file.vcpus,
        per_vcpu: held_rate.filter(|_| file.vcpus > 0).map(|r| r as f64 / file.vcpus as f64),
        warmup_s: file.warmup_s,
        duration_s: file.duration_s,
        remote,
        one_at_a_time_p50_ms: one_at_a_time.0,
        one_at_a_time_p99_ms: one_at_a_time.1,
        command: file.command.clone(),
    };
    (rates, Some(summary))
}
