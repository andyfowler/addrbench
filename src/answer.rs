//! What a run writes: the answers file and the run's own record, plus the speed track's file. The scorer reads only these, never a geocoder.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::machine::Machine;
use crate::row::Form;

/// One query that got no answer, exactly as it was sent: a line of the run's local failures
/// log (`failures.jsonl`). It carries the address, so it stays on this machine: `export` never
/// copies it and nothing in a report reads it. An API key is masked as `{key}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Failure {
    pub id: String,
    pub form: Form,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `GET <url>` (the whole query string), or the JSON line written to a command adapter.
    pub request: String,
    /// A POST request's body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The HTTP status, when a response came back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// The start of the response (at most [`FAILURE_RESPONSE_CHARS`] characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
    pub ms: f64,
}

/// How much of a response a failures-log line keeps.
pub const FAILURE_RESPONSE_CHARS: usize = 2_000;

impl Failure {
    /// The log line for an answer that is not a match; `None` for a match. `mask` hides an API
    /// key in everything that came from the request or the response.
    pub fn of(
        answer: &Answer,
        request: String,
        body: Option<&str>,
        status: Option<u16>,
        response: Option<&str>,
        mask: impl Fn(&str) -> String,
    ) -> Option<Failure> {
        (answer.outcome != Outcome::Match).then(|| Failure {
            id: answer.id.clone(),
            form: answer.form,
            outcome: answer.outcome,
            error: answer.error.clone(),
            request: mask(&request),
            body: body.map(&mask),
            status,
            response: response.map(|r| mask(&r.chars().take(FAILURE_RESPONSE_CHARS).collect::<String>())),
            ms: answer.ms,
        })
    }
}

/// What happened to one request. Five, not two: "nothing found" is coverage, a timeout is
/// availability, a parse error is the adapter's own fault.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Parsed, with an in-range coordinate.
    Match,
    /// The system answered and found nothing.
    NoMatch,
    /// A status the adapter does not accept.
    HttpError,
    /// Connect or overall deadline passed.
    Timeout,
    /// An accepted response that could not be read, or broke the contract.
    ParseError,
}

impl Outcome {
    pub const ALL: [Outcome; 5] =
        [Outcome::Match, Outcome::NoMatch, Outcome::HttpError, Outcome::Timeout, Outcome::ParseError];
    pub fn is_error(self) -> bool {
        matches!(self, Outcome::HttpError | Outcome::Timeout | Outcome::ParseError)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Match => "match",
            Outcome::NoMatch => "no_match",
            Outcome::HttpError => "http_error",
            Outcome::Timeout => "timeout",
            Outcome::ParseError => "parse_error",
        }
    }
}

/// The level a system claims for its answer, finest first. A claim, mapped by the adapter;
/// never counted as accuracy. `address` means the system says house level, not that the point
/// is on the building.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Address,
    Parcel,
    Interpolated,
    Street,
    Locality,
    Postcode,
    Region,
    Country,
    Unknown,
}

impl Level {
    pub const ALL: [Level; 9] = [
        Level::Address,
        Level::Parcel,
        Level::Interpolated,
        Level::Street,
        Level::Locality,
        Level::Postcode,
        Level::Region,
        Level::Country,
        Level::Unknown,
    ];
    /// House level for the report's "claims house level" line and the made-up-number check.
    pub fn is_house(self) -> bool {
        matches!(self, Level::Address | Level::Parcel | Level::Interpolated)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Address => "address",
            Level::Parcel => "parcel",
            Level::Interpolated => "interpolated",
            Level::Street => "street",
            Level::Locality => "locality",
            Level::Postcode => "postcode",
            Level::Region => "region",
            Level::Country => "country",
            Level::Unknown => "unknown",
        }
    }
}

/// Auditable change to the original line. Offset is in UTF-8 bytes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Mutation {
    pub original: String,
    pub sent: String,
    pub offset: usize,
    pub from_field: bool,
    pub line_sha256: String,
}

/// One line of `answers.jsonl`: one row in one form.
///
/// `{"id":"atp:9f31c2a1b2c3","form":"line","outcome":"match","lat":44.97712,"lon":-93.2651,
///   "level":"address","label":"...","ms":3.41,"raw":{"addresstype":"house"},"cfg":"5d0c1a2b3c4d"}`
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Answer {
    pub id: String,
    pub form: Form,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<Level>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The house number the system answered with, when its adapter reads one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    /// Reported by the selected candidate, never inferred from the query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutation: Option<Box<Mutation>>,
    /// Wall time of this request in milliseconds at the selected concurrency.
    #[serde(default)]
    pub ms: f64,
    /// The fields the level was read from, as the system gave them.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub raw: serde_json::Value,
    /// What went wrong, for example `HTTP 503` or `no lat at features[0]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The run identity hash (legacy files used the adapter config hash).
    #[serde(default)]
    pub cfg: String,
}

/// `run.toml` in a run directory: who answered, how, and the command that did it. Written by
/// `run`; `speed` adds its own file beside it.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct RunMeta {
    #[serde(default)]
    pub identity: Option<crate::identity::Identity>,
    pub system: String,
    /// `builtin:<name>`, or `private` for an adapter file given by path (its path is not kept).
    pub adapter: String,
    pub config_hash: String,
    #[serde(default)]
    pub version: Option<String>,
    /// `self` or `remote`.
    pub hosting: String,
    /// Countries the system covers; empty is worldwide.
    pub countries: Vec<String>,
    #[serde(default)]
    pub base: Option<String>,
    pub forms: Vec<Form>,
    /// Recorded commands in the order they wrote to this directory.
    pub commands: Vec<String>,
    pub started: String,
    #[serde(default)]
    pub finished: Option<String>,
    /// Requests in flight (the last command's, when a run was resumed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<usize>,
    /// Counts by stage: rows, sent, out_of_coverage, answers, and each outcome.
    pub counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub machine: Option<Machine>,
}

/// `speed.json`: the open-loop replay of one system on one batch.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SpeedFile {
    pub system: String,
    pub batch: String,
    pub config_hash: String,
    pub command: String,
    pub machine: Option<Machine>,
    pub form: Form,
    pub warmup_s: f64,
    pub duration_s: f64,
    pub max_inflight: usize,
    pub vcpus: u32,
    /// Remote public service: one-at-a-time latency only, labelled, no rates.
    pub remote: bool,
    pub rates: Vec<SpeedRun>,
}

/// One run at one rate.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SpeedRun {
    pub rate: u32,
    /// 1-based run number at this rate.
    pub run: u32,
    pub scheduled: u64,
    pub ok: u64,
    pub errors: u64,
    /// Not sent because the in-flight cap was reached; counted as errors for "held".
    pub dropped: u64,
    pub achieved: f64,
    pub p50_ms: f64,
    pub p90_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub max_ms: f64,
    /// The generator's own lateness, due time to send.
    pub lag_p99_ms: f64,
    pub held: bool,
}
