//! `report.json`, schema 4 (`docs/report-schema.md`). Every figure in report.txt and
//! report.html is read from this, so the three cannot disagree.
//!
//! Shares are fractions (0.931, not 93.1). A figure for a group of fewer than
//! [`crate::thresholds::MIN_GROUP`] rows is `null`. Arrays of `[x, y]` pairs are what a chart reads.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::machine::Machine;

pub const SCHEMA: u32 = 4;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub schema: u32,
    pub tool: String,
    /// Date the report was made, `YYYY-MM-DD`.
    pub run: String,
    /// Distinct recorded benchmark commands. See `docs/reproducibility.md` for local inputs.
    pub commands: Vec<String>,
    pub machine: Machine,
    pub batches: Vec<BatchInfo>,
    pub systems: Vec<SystemInfo>,
    /// One per batch, system and form.
    pub accuracy: Vec<Accuracy>,
    /// One per batch, system and country with at least MIN_GROUP rows (batches spanning countries).
    pub by_country: Vec<CountryAccuracy>,
    /// The same groups as counts, every country however small (`""`: rows with no country), so
    /// that batches and countries can be added up.
    #[serde(default)]
    pub country_counts: Vec<CountryCounts>,
    /// The one-line and fielded forms scored on the same rows; one per batch and system sent two
    /// or more of them, where the batch has reference points.
    #[serde(default)]
    pub paired_forms: Vec<PairedForms>,
    /// Accuracy-run latency over every batch together; one per system, with two batches or more.
    #[serde(default)]
    pub latency: Vec<Latency>,
    /// When and how each accuracy run was made; one per batch and system with a `run.toml`.
    #[serde(default)]
    pub runs: Vec<RunInfo>,
    /// One per batch with two or more systems.
    pub agreement: Vec<Agreement>,
    /// The pairs of `agreement` as counts per country, every country where both answered at house
    /// level (`""`: rows with no country), so that batches and countries can be added up.
    #[serde(default)]
    pub agreement_counts: Vec<AgreementCounts>,
    pub speed: Vec<SpeedRate>,
    pub speed_summary: Vec<SpeedSummary>,
    /// Example misses, from open corpora only (never a fetch-only row): for each system and
    /// batch, the first few of every country and of every kind, in batch order.
    pub misses: Vec<Miss>,
    /// The full list of misses of each system and open batch, where it has any.
    #[serde(default)]
    pub miss_files: Vec<MissFile>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct BatchInfo {
    pub id: String,
    pub corpus: String,
    /// Corpus title, e.g. "All The Places".
    pub title: String,
    pub class: String,
    pub snapshot: String,
    pub seed: u64,
    pub rows: usize,
    pub size: usize,
    pub countries: Vec<String>,
    pub named_only: bool,
    /// Most of the batch one source could supply (1: no limit).
    pub max_source_share: f64,
    /// Most of the batch one country could supply (1: no limit).
    #[serde(default = "one")]
    pub max_country_share: f64,
    /// Most rows kept at one address (0: no limit).
    #[serde(default)]
    pub max_per_address: usize,
    pub sources: usize,
    pub largest_source: String,
    pub largest_share: f64,
    /// `publisher` or `none`.
    pub reference: String,
    pub command: String,
    /// Rows whose reference point the benchmark does not trust, by source (`[[untrusted]]` in the
    /// corpus manifest): left out of every figure measured against the reference point, still
    /// counted for outcome, level and agreement. Absent when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_aside: Vec<SetAside>,
    /// Rows of the batch per country, most rows first, then by code (`""`: rows with no
    /// country). Counts only, so given for fetch-only batches too.
    #[serde(default)]
    pub country_rows: Vec<CountryRows>,
    /// The first few rows of an open batch, to show what it holds. Batches are in seeded order,
    /// so they are a random pick. Absent for a fetch-only batch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<ExampleRow>,
}

/// One row of an open batch, as shown in the report.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ExampleRow {
    /// The street line, or the whole address where the source gives only that.
    pub address: String,
    pub city: Option<String>,
    pub postcode: Option<String>,
    pub country: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

fn one() -> f64 {
    1.0
}

/// One country's rows in a batch.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct CountryRows {
    /// ISO two-letter code, as the corpus gives it; `""` for rows with no country.
    pub country: String,
    pub rows: u64,
}

/// One untrusted source's rows in a batch.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SetAside {
    pub source: String,
    pub rows: u64,
    pub reason: String,
    /// When the source was listed, YYYY-MM-DD.
    pub listed: String,
}

impl BatchInfo {
    /// The limits the batch was drawn under, for the report header: `at most 1% from one scraper,
    /// 5% from one country, one row per address`. `None` when there were none.
    pub fn caps_line(&self) -> Option<String> {
        let mut shares = Vec::new();
        if self.max_source_share > 0.0 && self.max_source_share < 1.0 {
            let group = crate::corpus::group_word(&self.corpus);
            shares.push(format!("{} from one {group}", share_text(self.max_source_share)));
        }
        if self.max_country_share > 0.0 && self.max_country_share < 1.0 {
            shares.push(format!("{} from one country", share_text(self.max_country_share)));
        }
        let mut parts = Vec::new();
        if !shares.is_empty() {
            parts.push(format!("at most {}", shares.join(", ")));
        }
        match self.max_per_address {
            0 => {}
            1 => parts.push("one row per address".into()),
            n => parts.push(format!("at most {n} rows per address")),
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// One line for the report header: how many rows were set aside, from which sources, why.
    /// `None` when no row was.
    pub fn set_aside_line(&self) -> Option<String> {
        if self.set_aside.is_empty() {
            return None;
        }
        let total: u64 = self.set_aside.iter().map(|s| s.rows).sum();
        // Sources grouped by reason, in list order.
        let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
        for s in &self.set_aside {
            let entry = format!("{} {}", s.source, crate::util::thousands(s.rows));
            match groups.iter_mut().find(|(r, _)| *r == s.reason) {
                Some((_, v)) => v.push(entry),
                None => groups.push((&s.reason, vec![entry])),
            }
        }
        let why: Vec<String> = groups.iter().map(|(r, v)| format!("{} ({r})", v.join(", "))).collect();
        Some(format!(
            "{} rows set aside from distances, their reference point not trusted: {}",
            crate::util::thousands(total),
            why.join("; ")
        ))
    }
}

/// `0.01` -> `1%`, `0.025` -> `2.5%`.
fn share_text(share: f64) -> String {
    let p = share * 100.0;
    if (p - p.round()).abs() < 1e-9 { format!("{}%", p.round()) } else { format!("{}%", (p * 1000.0).round() / 1000.0) }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SystemInfo {
    pub name: String,
    pub version: Option<String>,
    /// `self` or `remote`.
    pub hosting: String,
    pub countries: Vec<String>,
    pub config_hash: String,
    /// `builtin:<name>` or `private`.
    pub adapter: String,
    /// What the operator declared in the disclosure file (`--disclosure` on `run` or `speed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
}

/// A disclosure file (`docs/disclosure.toml`), as the operator wrote it: not measured. The TOML
/// keys are these field names. Every field is optional.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Declared {
    /// The system's own version, e.g. "4.5.0".
    pub version: Option<String>,
    /// The data it was built from, with the date of each.
    pub data: Vec<DeclaredData>,
    /// Index or database size on disk, GB.
    pub index_gb: Option<f64>,
    /// Resident memory while serving, GB.
    pub resident_gb: Option<f64>,
    /// Time to build or import the index, hours.
    pub build_hours: Option<f64>,
    /// Time from start to answering, seconds.
    pub startup_s: Option<f64>,
    /// How it was started: the command, container image or service unit.
    pub started: Option<String>,
    /// Any change from the documented defaults; "none" for a default configuration.
    pub tuning: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct DeclaredData {
    /// e.g. "openstreetmap", "openaddresses".
    pub name: String,
    /// The extract's or release's date, e.g. "2026-11-30".
    pub date: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Accuracy {
    pub batch: String,
    pub system: String,
    pub form: String,
    /// Rows of the batch in this form (out-of-coverage rows included).
    pub rows: u64,
    /// Rows in countries the system does not cover: not sent, not counted below.
    pub out_of_coverage: u64,
    /// Rows counted below: in coverage, with an answer of some outcome.
    pub counted: u64,
    /// Rows in coverage with no answer line (an unfinished run).
    pub missing: u64,
    /// Shares of `counted` by outcome: match, no_match, http_error, timeout, parse_error.
    pub outcomes: BTreeMap<String, f64>,
    pub answered: f64,
    pub no_match: f64,
    /// http_error + timeout + parse_error.
    pub errors: f64,
    /// Shares of `counted` by claimed level (answered rows only; they sum to `answered`).
    pub levels: BTreeMap<String, f64>,
    /// Claims house level (address, parcel or interpolated), with any number.
    pub house_level: f64,
    /// Of `counted`: claims house level, and is not clearly another house: by its number, by being in
    /// another country than the source gives, or by being over 1 km from the source's own point and
    /// not on the street and in the postcode sent. An answer that cannot be checked counts. `null`
    /// for `made-up-number`.
    #[serde(default)]
    pub house_match: Option<f64>,
    /// Of `house_match`, those whose number cannot be compared: no house number was found in the address, or none came back.
    #[serde(default)]
    pub house_unchecked: Option<f64>,
    #[serde(default)]
    pub house_within_100m: Option<f64>,
    #[serde(default)]
    pub house_over_10km: Option<f64>,
    #[serde(default)]
    pub country_checked: u64,
    #[serde(default)]
    pub wrong_country: Option<f64>,
    /// Claims house level with the house number that was sent (case, spaces, hyphens and leading
    /// zeros aside). `null` when the system reports no house numbers to check.
    #[serde(default)]
    pub house_same_number: Option<f64>,
    /// Claims house level with only the leading parts of a Japanese number sent: the chōme and
    /// block (ban) without the building (gō), the chōme read from any of the answer's text.
    /// Not in `house_same_number`. `null` when there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub house_block_number: Option<f64>,
    /// Rows with a reference point, not counting those set aside ([`BatchInfo::set_aside`]);
    /// distance figures are over these. 0 when the corpus has none.
    pub with_reference: u64,
    /// Share of rows with a reference within each distance (metres as keys); a miss counts as
    /// beyond every distance. `null` without a reference point.
    pub within_m: Option<BTreeMap<String, f64>>,
    /// The same over answered rows only.
    pub within_m_answered: Option<BTreeMap<String, f64>>,
    /// Distance percentiles over answered rows, metres.
    pub p50_m: Option<f64>,
    pub p95_m: Option<f64>,
    /// `[[metres, share of all rows within]], ...]` at thresholds::CDF_M.
    pub distance_cdf: Vec<(u32, f64)>,
    /// Accuracy-run latency at the configured concurrency.
    pub latency_p50_ms: Option<f64>,
    #[serde(default)]
    pub latency_p90_ms: Option<f64>,
    pub latency_p99_ms: Option<f64>,
    /// `line` form only: share of rows answered within 100 m of each other in every form sent
    /// (fielded, line, line-nopostcode), over complete eligible sets with an answered line.
    pub same_all_forms: Option<f64>,
    #[serde(default)]
    pub consistency_rows: u64,
    #[serde(default)]
    pub consistency_forms: usize,
    #[serde(default)]
    pub mutations_from_field: u64,
    #[serde(default)]
    pub mutations_inferred: u64,
    #[serde(default)]
    pub mutations_unverified: u64,
    /// `made-up-number` form only: share of rows answered at house level. Lower is better.
    pub made_up_at_house: Option<f64>,
    /// `made-up-number` form only: share answered at house level with the made-up number itself.
    /// Lower is better; `null` when the system reports no house numbers.
    #[serde(default)]
    pub made_up_echoed: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct CountryAccuracy {
    pub batch: String,
    pub system: String,
    pub country: String,
    pub rows: u64,
    pub answered: f64,
    pub house_level: f64,
    #[serde(default)]
    pub house_match: Option<f64>,
    #[serde(default)]
    pub house_within_100m: Option<f64>,
    #[serde(default)]
    pub house_over_10km: Option<f64>,
    #[serde(default)]
    pub country_checked: u64,
    #[serde(default)]
    pub wrong_country: Option<f64>,
    pub within_100m: Option<f64>,
    pub p50_m: Option<f64>,
}

/// Counts of one batch, system and country in the primary form (`line`, else the first sent).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct CountryCounts {
    pub batch: String,
    pub system: String,
    /// `""` for rows with no country.
    pub country: String,
    pub counted: u64,
    pub answered: u64,
    pub house_level: u64,
    /// `null` in a report from before it was counted.
    #[serde(default)]
    pub house_match: Option<u64>,
    /// Counted rows with a trusted reference point, and those of them answered.
    pub with_reference: u64,
    pub answered_with_reference: u64,
    /// Answered within each distance of the reference point.
    pub within_100m: u64,
    pub within_1km: u64,
    pub within_10km: u64,
    pub country_checked: u64,
    pub wrong_country: u64,
}

/// The same rows in each form: those with a trusted reference point that the system was sent in
/// every one of them. ([`Accuracy`] scores each form over all the rows sent in it, and not every
/// row can be put in fields.)
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PairedForms {
    pub batch: String,
    pub system: String,
    pub rows: u64,
    /// form -> rows answered within 100 m of the reference point.
    pub within_100m: BTreeMap<String, u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Latency {
    pub system: String,
    /// Requests measured, in the primary form.
    pub requests: u64,
    pub p50_ms: Option<f64>,
    pub p90_ms: Option<f64>,
    pub p99_ms: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct RunInfo {
    pub batch: String,
    pub system: String,
    /// UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub started: String,
    pub finished: Option<String>,
    /// Requests in flight; `null` when an older run did not record it.
    pub concurrency: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Agreement {
    pub batch: String,
    /// Line form, rows where both systems answered at house level.
    pub pairs: Vec<AgreementPair>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct AgreementPair {
    pub a: String,
    pub b: String,
    /// Rows where both answered at house level.
    pub both: u64,
    pub within_100m: Option<f64>,
}

/// One pair of systems in one batch and country, in the one-line form.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct AgreementCounts {
    pub batch: String,
    pub a: String,
    pub b: String,
    /// `""` for rows with no country.
    pub country: String,
    /// Rows where both answered at house level, and those of them within 100 m of each other.
    pub both: u64,
    pub within_100m: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SpeedRate {
    pub system: String,
    pub batch: String,
    pub rate: u32,
    pub runs: u32,
    /// Median run's figures; spread is max - min of p99 across runs (0 with one run).
    pub achieved: f64,
    pub p50_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub p99_spread_ms: f64,
    /// (errors + dropped) / scheduled.
    pub errors: f64,
    pub held: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SpeedSummary {
    pub system: String,
    pub batch: String,
    /// Highest rate held; `None` when none held or no speed run.
    pub held_rate: Option<u32>,
    pub vcpus: u32,
    pub per_vcpu: Option<f64>,
    pub warmup_s: f64,
    pub duration_s: f64,
    /// Remote public service: no speed run; one-at-a-time latency only.
    pub remote: bool,
    pub one_at_a_time_p50_ms: Option<f64>,
    pub one_at_a_time_p99_ms: Option<f64>,
    pub command: String,
}

/// A row a system missed or placed far off: open corpora only.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Miss {
    pub batch: String,
    pub system: String,
    pub id: String,
    pub line: String,
    pub outcome: String,
    pub level: Option<String>,
    pub distance_m: Option<f64>,
    /// The row's country, as the corpus gives it.
    #[serde(default)]
    pub country: Option<String>,
    /// `no_answer` (no match, or an error), `wrong_country`, `over_10km` or `over_100m`: the
    /// first that holds.
    #[serde(default)]
    pub problem: String,
    /// The place the system returned, as it names it. In report.json only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct MissFile {
    pub batch: String,
    pub system: String,
    pub rows: u64,
    pub bytes: u64,
    /// Where `report` put the list, relative to the report's directory; `null` in an export.
    pub file: Option<String>,
}
