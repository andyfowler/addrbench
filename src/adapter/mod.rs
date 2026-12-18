//! Adapters: how to ask a system and where to find its answer.
//!
//! A contributor adds a geocoder with one TOML file (`adapters/<name>/adapter.toml`) and a
//! recorded response, and writes no Rust. The file format is [`AdapterFile`]; `docs/adapters.md`
//! describes it for contributors. Three ways in:
//!
//! - `[geocode]`: an HTTP API, driven by the file (`http.rs`).
//! - `[command]`: a program reading requests as JSON lines on stdin and writing answers as JSON
//!   lines on stdout (`command.rs`): libraries, odd protocols.
//! - An answers file the contributor made their own way, dropped into a run directory.

pub mod check;
pub mod command;
pub mod http;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::answer::Level;

#[allow(clippy::type_complexity)]
mod builtin {
    include!(concat!(env!("OUT_DIR"), "/builtin.rs"));
}

/// The adapter file.
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct AdapterFile {
    pub name: String,
    /// `self` (default): runs on the operator's machine. `remote`: a public service; no speed run.
    #[serde(default = "default_hosting")]
    pub hosting: String,
    /// No longer used: read and ignored, so that an older adapter file still loads. The built-in
    /// files keep the line, since the config hash covers their text: removing it would stop
    /// existing runs from being resumed.
    #[serde(default, rename = "lineage", skip_serializing)]
    _lineage: Option<serde::de::IgnoredAny>,
    /// ISO codes the system covers; empty is worldwide. Rows elsewhere are not sent.
    #[serde(default)]
    pub countries: Vec<String>,
    /// Environment variable holding an API key, available to templates as `{key}`. The value
    /// never enters an answers file or the config hash; only its presence does.
    #[serde(default)]
    pub key_env: Option<String>,
    #[serde(default)]
    pub geocode: Option<Geocode>,
    #[serde(default)]
    pub command: Option<Command>,
    #[serde(default)]
    pub limits: Limits,
}

fn default_hosting() -> String {
    "self".into()
}

/// One HTTP request, as a template. Placeholders in `url`, `query` values, `headers` values and
/// `body`: `{base}`, `{line}`, `{street}`, `{housenumber}`, `{street_name}`, `{unit}`, `{city}`,
/// `{region}`, `{postcode}`,
/// `{country}`, `{country_lower}`, `{key}`. In the one-line forms `{country}` and
/// `{country_lower}` are empty unless the run asks for the country hint. A query parameter whose value expands to empty is
/// left out. In `body` (JSON), values are JSON-escaped.
#[derive(Deserialize, Serialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// `GET` (default) or `POST`.
    #[serde(default)]
    pub method: Option<String>,
    pub url: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
}

/// Where the candidates are in a response and how to read one. Paths are dotted, with `[n]`
/// for an index: `features`, `geometry.coordinates[1]`, `result.addressMatches`. `$` is the
/// response itself.
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    /// The candidate list. An empty list is "no match".
    pub results: String,
    /// Within a candidate. A string holding a number is read as the number.
    pub lat: String,
    pub lon: String,
    #[serde(default)]
    pub label: Option<String>,
    /// Within a candidate: the house number the system answered with, so a house-level claim
    /// can be checked against the number sent.
    #[serde(default)]
    pub housenumber: Option<String>,
    /// Path to a returned ISO 3166-1 code, alpha-2 or alpha-3.
    #[serde(default)]
    pub country: Option<String>,
    /// No house-number field: read the number that starts the label ("123 N Main St, ...").
    #[serde(default)]
    pub housenumber_in_label: bool,
    /// Within a candidate: fields copied into the answer's `raw` (and offered to level rules).
    #[serde(default)]
    pub raw: Vec<String>,
    /// First matching rule wins.
    #[serde(default)]
    pub levels: Vec<LevelRule>,
    /// When no rule matches.
    #[serde(default = "default_level")]
    pub level_default: Level,
    /// Statuses read as "no match" rather than an HTTP error (some services answer 404).
    #[serde(default)]
    pub no_match_status: Vec<u16>,
}

fn default_level() -> Level {
    Level::Unknown
}

/// `{ level = "interpolated", when = { layer = "address", match_type = "interpolated" } }`
///
/// Every condition in `when` must hold. Keys are paths within the candidate. A value is:
/// a string (equal, ignoring case); `"*"` (present and not null); a list of strings (any of
/// them); `">=30"`, `"<=27"` or `"26..27"` (a number in range, inclusive).
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct LevelRule {
    pub level: Level,
    pub when: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Geocode {
    /// The request for the fielded form. Absent: the system takes one line only, and the
    /// fielded form is not sent.
    #[serde(default)]
    pub fielded: Option<Request>,
    /// The request for the one-line forms (`{line}`).
    #[serde(default)]
    pub line: Option<Request>,
    #[serde(flatten)]
    pub reading: Reading,
}

/// A program speaking JSON lines.
///
/// Requests: `{"id","form","line","street","unit","city","region","postcode","country"}`;
/// answers: an [`crate::answer::Answer`] without `ms` and `cfg`.
/// One request is written and its answer read before the next, so `ms` is per request.
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Program and arguments. `{dir}` expands to the adapter file's directory.
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Requests in flight during an accuracy run.
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default = "default_timeout")]
    pub timeout_s: f64,
    /// At most this many requests a second (public services' usage policies).
    #[serde(default)]
    pub rate: Option<f64>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { concurrency: default_concurrency(), timeout_s: default_timeout(), rate: None }
    }
}
fn default_concurrency() -> usize {
    8
}
fn default_timeout() -> f64 {
    30.0
}

/// A loaded adapter: the file, where it came from, and its recorded fixtures.
#[derive(Clone, Debug)]
pub struct Adapter {
    pub file: AdapterFile,
    /// The file's text, for the config hash.
    pub text: String,
    /// `builtin:<name>` or `private`.
    pub origin: String,
    /// The adapter file's directory (`{dir}`); `None` for a built-in.
    pub dir: Option<PathBuf>,
    /// `(file name, contents)` of every file under `fixture/`.
    pub fixtures: Vec<(String, String)>,
}

impl Adapter {
    /// A built-in system by name, or an adapter file: `system` when it is a path, or `--adapter`'s.
    pub fn load(system: &str, path: Option<&Path>) -> Result<Adapter> {
        match path {
            Some(p) => Adapter::from_path(p),
            None if system.ends_with(".toml") => Adapter::from_path(Path::new(system)),
            None => Adapter::builtin(system),
        }
    }

    pub fn builtin(name: &str) -> Result<Adapter> {
        let Some((_, text, fixtures)) = builtin::BUILTIN.iter().find(|(n, _, _)| *n == name) else {
            bail!(
                "no built-in system {name:?}. Built in: {}. For another, give the path of its adapter file.",
                builtin_names().join(", ")
            );
        };
        let file = parse(text).with_context(|| format!("built-in adapter {name}"))?;
        Ok(Adapter {
            file,
            text: text.to_string(),
            origin: format!("builtin:{name}"),
            dir: None,
            fixtures: fixtures.iter().map(|(n, c)| (n.to_string(), c.to_string())).collect(),
        })
    }

    pub fn from_path(path: &Path) -> Result<Adapter> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let file = parse(&text).with_context(|| format!("adapter file {}", path.display()))?;
        let dir =
            path.parent().map(|d| if d.as_os_str().is_empty() { Path::new(".") } else { d }).map(Path::to_path_buf);
        let mut fixtures = Vec::new();
        if let Some(fdir) = dir.as_ref().map(|d| d.join("fixture"))
            && let Ok(entries) = std::fs::read_dir(&fdir)
        {
            for e in entries.flatten().filter(|e| e.path().is_file()) {
                fixtures.push((e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path())?));
            }
        }
        fixtures.sort();
        Ok(Adapter { file, text, origin: "private".into(), dir, fixtures })
    }

    /// sha256 over the adapter file, the base URL, whether a key is present and whether the
    /// one-line forms carry the country, first 12 hex. A changed parameter gives a new hash, so
    /// answers made under it never mix with older ones.
    pub fn config_hash(&self, base: Option<&str>, country_hint: bool) -> String {
        let key_present = self.file.key_env.as_deref().is_some_and(|k| std::env::var_os(k).is_some());
        let material = format!(
            "{}\n--\nbase={}\nkey={key_present}\ncountry_hint={country_hint}\n",
            self.text,
            base.unwrap_or("").trim_end_matches('/')
        );
        crate::util::sha256_hex(material.as_bytes())[..12].to_string()
    }

    pub fn is_remote(&self) -> bool {
        self.file.hosting == "remote"
    }
    /// Whether a row's country is one the system covers (worldwide when `countries` is empty).
    pub fn covers(&self, country: Option<&str>) -> bool {
        self.file.countries.is_empty()
            || country.is_some_and(|c| self.file.countries.iter().any(|k| k.eq_ignore_ascii_case(c)))
    }
}

fn parse(text: &str) -> Result<AdapterFile> {
    let file: AdapterFile = toml::from_str(text)?;
    if file.geocode.is_none() && file.command.is_none() {
        bail!("a geocoder needs a [geocode] or a [command] section");
    }
    if !matches!(file.hosting.as_str(), "self" | "remote") {
        bail!("hosting must be \"self\" or \"remote\", not {:?}", file.hosting);
    }
    Ok(file)
}

pub fn builtin_names() -> Vec<&'static str> {
    builtin::BUILTIN.iter().map(|(n, _, _)| *n).collect()
}
