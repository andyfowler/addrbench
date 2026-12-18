//! Command-line options and the command strings recorded in manifests and reports.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::row::Form;
use crate::thresholds;

#[derive(Parser, Debug)]
#[command(
    name = "addrbench",
    version,
    about = "Send the same real addresses to any geocoder; report how accurate and how fast it is.",
    after_help = "Start with:  addrbench sample all   (or one source: addrbench sample atp)"
)]
pub struct Cli {
    /// Where downloads, batches, runs and reports live [default: $XDG_DATA_HOME/addrbench].
    #[arg(long, global = true, env = "ADDRBENCH_DATA", value_name = "DIR")]
    pub data: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Download a data source ahead of time (`sample` does this on its own when needed).
    Fetch(FetchArgs),
    /// Draw a seeded batch of addresses from a data source (or one from each: `all`) and print its name.
    ///
    /// The rule, by default: 50,000 rows from each source, seed 1. Each address appears once. No
    /// group (an All The Places scraper, a Foursquare city, an OpenAlex institution) supplies more
    /// than 1% of a batch, and no country more than 5%. (The country limit is for a batch drawn
    /// from every country of a worldwide source: atp, fsq, lei, openalex, uspto. With
    /// --country, or for uls and ppp, which are US only, there is none unless --max-country-share
    /// is given.)
    Sample(SampleArgs),
    /// List the batches on this machine.
    Batches,
    /// Send a batch to a geocoder and write one answer per row and form.
    Run(RunArgs),
    /// Replay a batch open loop at fixed request rates and record latency.
    Speed(SpeedArgs),
    /// Score every answers file for the batches and write report.txt, .json and .html.
    Report(ReportArgs),
    /// Pair recorded answers by batch and row, without contacting a geocoder.
    Compare(CompareArgs),
    /// Write this machine's runs as the results repository lays them out, for a pull request.
    Export(ExportArgs),
    /// Inspect and check adapter files.
    Adapter {
        #[command(subcommand)]
        command: AdapterCommand,
    },
    /// A recorded-response geocoder for development and tests (Nominatim- or Pelias-shaped).
    #[command(hide = true)]
    Mock(MockArgs),
}

#[derive(Subcommand, Debug)]
pub enum AdapterCommand {
    /// Parse each recorded response and compare it with the expected answer. No network.
    Check {
        /// A built-in system's name, or the path of an adapter file.
        system: String,
    },
    /// List the built-in systems.
    List,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CorpusName {
    /// All The Places: worldwide, with the publisher's point as reference. Open.
    Atp,
    /// FCC amateur radio licensees' mailing addresses (US). Fetch-only.
    Uls,
    /// SBA Paycheck Protection Program borrowers (US). Fetch-only.
    Ppp,
    /// Foursquare Open Source Places: worldwide, with Foursquare's point as reference. Open.
    Fsq,
    /// GLEIF LEI legal entities' headquarters: worldwide, no reference point. Open.
    Lei,
    /// Street addresses in OpenAlex affiliation strings: worldwide, no reference point. Open.
    Openalex,
    /// USPTO trademark owners' addresses: worldwide, no reference point. Open.
    Uspto,
}

impl CorpusName {
    pub fn as_str(self) -> &'static str {
        match self {
            CorpusName::Atp => "atp",
            CorpusName::Uls => "uls",
            CorpusName::Ppp => "ppp",
            CorpusName::Fsq => "fsq",
            CorpusName::Lei => "lei",
            CorpusName::Openalex => "openalex",
            CorpusName::Uspto => "uspto",
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct FetchArgs {
    /// The data source to download.
    #[arg(value_name = "SOURCE")]
    pub corpus: CorpusName,
    /// Snapshot to fetch. Defaults to the source's pinned release or latest snapshot.
    #[arg(long)]
    pub snapshot: Option<String>,
    /// Register a local copy of the download instead of fetching it (the sha256 is still
    /// recorded). fsq and lei take a directory (or one file), checked against the pinned sha256s
    /// and recorded where it is, not copied.
    #[arg(long, value_name = "PATH")]
    pub from: Option<PathBuf>,
}

/// What `sample` draws from: one corpus, or `all` of them in turn.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleCorpus {
    /// All The Places: worldwide, with the publisher's point as reference. Open.
    Atp,
    /// FCC amateur radio licensees' mailing addresses (US). Fetch-only.
    Uls,
    /// SBA Paycheck Protection Program borrowers (US). Fetch-only.
    Ppp,
    /// Foursquare Open Source Places: worldwide, with Foursquare's point as reference. Open.
    Fsq,
    /// GLEIF LEI legal entities' headquarters: worldwide, no reference point. Open.
    Lei,
    /// Street addresses in OpenAlex affiliation strings: worldwide, no reference point. Open.
    Openalex,
    /// USPTO trademark owners' addresses: worldwide, no reference point. Open.
    Uspto,
    /// One batch from each source in turn (atp, fsq, lei, openalex, uspto, uls, ppp): the
    /// default benchmark.
    All,
}

impl SampleCorpus {
    /// The corpus, or `None` for `all`.
    pub fn one(self) -> Option<CorpusName> {
        match self {
            SampleCorpus::Atp => Some(CorpusName::Atp),
            SampleCorpus::Uls => Some(CorpusName::Uls),
            SampleCorpus::Ppp => Some(CorpusName::Ppp),
            SampleCorpus::Fsq => Some(CorpusName::Fsq),
            SampleCorpus::Lei => Some(CorpusName::Lei),
            SampleCorpus::Openalex => Some(CorpusName::Openalex),
            SampleCorpus::Uspto => Some(CorpusName::Uspto),
            SampleCorpus::All => None,
        }
    }
}

/// The corpora `sample all` draws from, in order.
pub const SAMPLE_ALL: [CorpusName; 7] = [
    CorpusName::Atp,
    CorpusName::Fsq,
    CorpusName::Lei,
    CorpusName::Openalex,
    CorpusName::Uspto,
    CorpusName::Uls,
    CorpusName::Ppp,
];

#[derive(Args, Debug, Clone)]
pub struct SampleArgs {
    /// The data source to draw from, or `all` for one batch from each.
    #[arg(value_name = "SOURCE")]
    pub corpus: SampleCorpus,
    /// Countries to keep, ISO two-letter codes [default: every country].
    #[arg(long, value_delimiter = ',')]
    pub country: Vec<String>,
    /// Rows in the batch.
    #[arg(long, default_value_t = thresholds::SAMPLE_SIZE)]
    pub size: usize,
    /// Random seed. The same seed and snapshot always give the same addresses.
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    /// Snapshot to sample. Defaults to the source's pinned release or latest snapshot.
    #[arg(long)]
    pub snapshot: Option<String>,
    /// All The Places: keep only these scrapers, by name.
    #[arg(long, value_delimiter = ',', value_name = "SCRAPER")]
    pub source: Vec<String>,
    /// All The Places: leave out these scrapers, by name.
    #[arg(long, value_delimiter = ',', value_name = "SCRAPER")]
    pub exclude_source: Vec<String>,
    /// All The Places: keep rows with neither a name nor a brand too.
    #[arg(long)]
    pub all_rows: bool,
    /// Most of the batch one group may supply (atp: a scraper; fsq: a city; openalex: an
    /// institution). Other sources have no groups.
    #[arg(long, default_value_t = thresholds::MAX_SOURCE_SHARE)]
    pub max_source_share: f64,
    /// Most of the batch one country may supply. 1: no limit [default: 0.05 when the batch
    /// draws on every country of a worldwide source (atp, fsq, lei, openalex, uspto); 1 with
    /// --country, or for uls and ppp, which are US only].
    #[arg(long)]
    pub max_country_share: Option<f64>,
    /// Most rows at one address (street, city, postcode and country, case and punctuation
    /// folded); the first in seed order are kept. 0: no limit.
    #[arg(long, default_value_t = thresholds::MAX_PER_ADDRESS)]
    pub max_per_address: usize,
    /// The batch's name [default: made from source, country and size]. `run`, `report` and the
    /// other commands take the same name with `--name`.
    #[arg(long, alias = "batch", value_name = "BATCH")]
    pub name: Option<String>,
    /// Replace an existing batch of the same name.
    #[arg(long)]
    pub force: bool,
    /// Use a local copy of the download (see `fetch --from`).
    #[arg(long, value_name = "PATH")]
    pub from: Option<PathBuf>,
}

/// Keep each recorded value a single shell argument, including paths, URLs and source filters.
fn shell_word(value: &str) -> String {
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"@%_+=:,./-".contains(&b)) {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

impl SampleArgs {
    /// The command that draws `corpus`'s batch, with its sampling settings: `snapshot` is the
    /// resolved one and `caps` the limits used, defaults included, so the line redraws the same
    /// batch whatever the defaults later become.
    pub fn canonical(&self, corpus: CorpusName, snapshot: &str, caps: &crate::sample::Caps) -> String {
        let mut s = format!(
            "addrbench sample {} --snapshot {} --seed {} --size {}",
            corpus.as_str(),
            shell_word(snapshot),
            self.seed,
            self.size
        );
        if !self.country.is_empty() {
            s += &format!(" --country {}", shell_word(&self.country.join(",")));
        }
        if corpus == CorpusName::Atp {
            if !self.source.is_empty() {
                s += &format!(" --source {}", shell_word(&self.source.join(",")));
            }
            if !self.exclude_source.is_empty() {
                s += &format!(" --exclude-source {}", shell_word(&self.exclude_source.join(",")));
            }
            if self.all_rows {
                s += " --all-rows";
            }
        }
        s += &format!(
            " --max-source-share {} --max-country-share {} --max-per-address {}",
            caps.source_share, caps.country_share, caps.per_address
        );
        if let Some(n) = &self.name {
            s += &format!(" --name {n}");
        }
        s
    }
}

/// Which system to talk to and where: shared by run and speed.
#[derive(Args, Debug, Clone)]
pub struct Target {
    /// The geocoder: a built-in one (`addrbench adapter list`) or the path of an adapter file.
    pub system: String,
    /// A label for this run [default: the geocoder's name]. Its results are kept under it, and
    /// `compare` and the report use it. Give each build or setup of a geocoder its own label to
    /// keep their results side by side.
    #[arg(long, value_name = "LABEL")]
    pub label: Option<String>,
    /// Where the geocoder listens, e.g. http://localhost:8080.
    #[arg(long, alias = "base")]
    pub base_url: Option<String>,
    /// The batches to use, by name, comma separated [run: default the batches `sample all`
    /// makes].
    #[arg(long = "name", alias = "batch", value_delimiter = ',', value_name = "BATCH")]
    pub batch: Vec<String>,
    /// The older way to use an adapter file: the first argument is then the run's name.
    #[arg(long, value_name = "FILE", hide = true)]
    pub adapter: Option<PathBuf>,
}

impl Target {
    /// As the records keep it. An adapter file given by path is filed under the name inside it,
    /// which the path does not show, so the record carries that name as the label.
    pub fn recorded(&self, adapter_name: &str) -> Target {
        let mut target = self.clone();
        if target.label.is_none() && target.adapter.is_none() && target.system.ends_with(".toml") {
            target.label = Some(adapter_name.to_string());
        }
        target
    }

    fn canonical(&self) -> String {
        let mut s = shell_word(&self.system);
        if let Some(a) = &self.adapter {
            s += &format!(" --adapter {}", shell_word(&a.to_string_lossy()));
        }
        if let Some(b) = &self.base_url {
            s += &format!(" --base-url {}", shell_word(b));
        }
        if let Some(l) = &self.label {
            s += &format!(" --label {}", shell_word(l));
        }
        s += &format!(" --name {}", shell_word(&self.batch.join(",")));
        s
    }
}

#[derive(Args, Debug, Clone)]
pub struct CompareArgs {
    /// The run to compare from, by its label (a geocoder's name unless `--label` was given).
    pub baseline: String,
    /// The run to compare to.
    pub candidate: String,
    /// The batches both ran on, by name, comma separated.
    #[arg(long = "name", alias = "batch", value_delimiter = ',', value_name = "BATCH", required = true)]
    pub batch: Vec<String>,
    /// Compare this form on both sides.
    #[arg(long, default_value = "line")]
    pub form: Form,
    /// Explicitly vary the input form for the candidate.
    #[arg(long)]
    pub candidate_form: Option<Form>,
    /// Destination for comparison summaries and local row differences.
    #[arg(long)]
    pub out: Option<PathBuf>,
}

#[derive(Args, Debug, Clone)]
pub struct RunArgs {
    #[command(flatten)]
    pub target: Target,
    /// Forms to send each address in.
    /// The default is the one-line form with its postcode, plus made-up house numbers on a
    /// tenth of the rows; add `fielded` and `line-nopostcode` to compare address formats.
    #[arg(long, value_delimiter = ',', default_value = "line,made-up-number")]
    pub forms: Vec<Form>,
    /// Requests in flight [default: the adapter's].
    #[arg(long)]
    pub concurrency: Option<usize>,
    /// Send only the first N rows of each batch.
    #[arg(long)]
    pub rows: Option<usize>,
    /// Start a new run, replacing this run's answers, auxiliary results and disclosure.
    #[arg(long)]
    pub fresh: bool,
    /// The system's version, as a disclosure file's `version` gives it. Recorded commands carry
    /// it; to keep two builds apart, use `--label`.
    #[arg(long, alias = "system-version", hide = true)]
    pub system_label: Option<String>,
    /// Tell the system the row's country in the one-line forms too, through its adapter's
    /// country parameter (a system without one gets none). Off by default: a one-line query is
    /// the text alone, as a caller with a typed address has it. Answers are filed under
    /// `<label>+country`. The fielded form always carries the country, as an address field.
    #[arg(long)]
    pub country_hint: bool,
    /// The operator's disclosure file (template: docs/disclosure.toml), copied into the run
    /// directory as disclosure.toml.
    #[arg(long, value_name = "FILE")]
    pub disclosure: Option<PathBuf>,
}

impl RunArgs {
    pub fn canonical(&self) -> String {
        let forms: Vec<&str> = self.forms.iter().map(|f| f.as_str()).collect();
        let mut s = format!("addrbench run {} --forms {}", self.target.canonical(), forms.join(","));
        if let Some(v) = &self.system_label {
            s += &format!(" --system-label {}", shell_word(v));
        }
        if let Some(c) = self.concurrency {
            s += &format!(" --concurrency {c}");
        }
        if let Some(r) = self.rows {
            s += &format!(" --rows {r}");
        }
        if self.country_hint {
            s += " --country-hint";
        }
        s
    }
}

#[derive(Args, Debug, Clone)]
pub struct SpeedArgs {
    #[command(flatten)]
    pub target: Target,
    /// Request rates to climb, per second; stops at the first that fails.
    #[arg(long, value_delimiter = ',', default_values_t = thresholds::RATES.to_vec())]
    pub rates: Vec<u32>,
    /// Runs per rate; the report gives the median and the spread.
    #[arg(long, default_value_t = 1)]
    pub runs: u32,
    /// Seconds per rate.
    #[arg(long, default_value_t = thresholds::RATE_SECONDS)]
    pub duration: u64,
    /// Seconds of warm-up before the first timed rate.
    #[arg(long, default_value_t = thresholds::WARMUP_SECONDS)]
    pub warmup: u64,
    /// The form replayed.
    #[arg(long, default_value = "line")]
    pub form: Form,
    /// Requests in flight at most; one that would exceed it is counted as dropped.
    #[arg(long, default_value_t = thresholds::MAX_INFLIGHT)]
    pub max_inflight: usize,
    /// vCPUs the system runs on, for the rate per vCPU [default: this machine's threads].
    #[arg(long)]
    pub vcpus: Option<u32>,
    /// The operator's disclosure file (template: docs/disclosure.toml), copied into the run
    /// directory as disclosure.toml.
    #[arg(long, value_name = "FILE")]
    pub disclosure: Option<PathBuf>,
    /// Tell the system the row's country in the one-line forms too, through its adapter's
    /// country parameter (a system without one gets none). Off by default: a one-line query is
    /// the text alone, as a caller with a typed address has it. Answers are filed under
    /// `<label>+country`. The fielded form always carries the country, as an address field.
    #[arg(long)]
    pub country_hint: bool,
}

impl SpeedArgs {
    pub fn canonical(&self) -> String {
        let rates: Vec<String> = self.rates.iter().map(|r| r.to_string()).collect();
        let mut s = format!(
            "addrbench speed {} --rates {} --runs {} --duration {} --warmup {} --form {} --max-inflight {}",
            self.target.canonical(),
            rates.join(","),
            self.runs,
            self.duration,
            self.warmup,
            self.form.as_str(),
            self.max_inflight
        );
        if let Some(vcpus) = self.vcpus {
            s += &format!(" --vcpus {vcpus}");
        }
        if self.country_hint {
            s += " --country-hint";
        }
        s
    }
}

#[derive(Args, Debug, Clone)]
pub struct ReportArgs {
    /// The batches to report on, by name, comma separated [default: the batches `sample all`
    /// makes]. Every run with answers for them is reported.
    #[arg(long = "name", alias = "batch", value_delimiter = ',', value_name = "BATCH")]
    pub batch: Vec<String>,
    /// Report only these runs, by label.
    #[arg(long, value_delimiter = ',')]
    pub system: Vec<String>,
    /// Directory for the three report files. Defaults to `<data>/reports/<batches>`.
    #[arg(long)]
    pub out: Option<PathBuf>,
}

impl ReportArgs {
    pub fn canonical(&self) -> String {
        let mut s = format!("addrbench report --name {}", shell_word(&self.batch.join(",")));
        if !self.system.is_empty() {
            s += &format!(" --system {}", shell_word(&self.system.join(",")));
        }
        s
    }
}

#[derive(Args, Debug, Clone)]
pub struct ExportArgs {
    /// The batches to export, by name, comma separated.
    #[arg(long = "name", alias = "batch", value_delimiter = ',', value_name = "BATCH", required = true)]
    pub batch: Vec<String>,
    /// Export only these runs, by label [default: every run on the batches].
    #[arg(long, value_delimiter = ',')]
    pub system: Vec<String>,
    /// The results tree to write into (a checkout of the results repository, or any directory).
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,
    /// Machine name for `<YYYYMMDD>-<machine>`. Defaults to `name` in
    /// `<data>/machine.toml`, then "local".
    #[arg(long)]
    pub machine: Option<String>,
    /// Export systems run through a private adapter file too (their results are not meant for
    /// publishing).
    #[arg(long)]
    pub include_private: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MockMode {
    Nominatim,
    Pelias,
}

#[derive(Args, Debug, Clone)]
pub struct MockArgs {
    #[arg(long, default_value = "nominatim")]
    pub mode: MockMode,
    /// Answer from this batch's reference points.
    #[arg(long = "name", alias = "batch", value_name = "BATCH")]
    pub batch: String,
    #[arg(long, default_value_t = 0)]
    pub port: u16,
    /// Added to every answer.
    #[arg(long, default_value_t = 0.0)]
    pub delay_ms: f64,
    /// Share of requests answered 500.
    #[arg(long, default_value_t = 0.0)]
    pub error_rate: f64,
}
