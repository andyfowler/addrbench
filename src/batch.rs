//! A batch: `batches/<id>/batch.jsonl` (rows in seeded order) and `manifest.toml`, which is
//! enough for anyone to rebuild the same rows from the same download.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::paths::{Data, files};
use crate::row::Row;
use crate::util;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    pub id: String,
    /// `atp`, `fsq`, `lei`, `uls` or `ppp`.
    pub corpus: String,
    /// `open` (rows may be published) or `fetch-only` (rows never leave this machine).
    pub class: String,
    /// The snapshot the rows came from, e.g. `2026-12-05-13-32-33` or `240930`.
    pub snapshot: String,
    /// sha256 of the download the rows came from.
    pub sha256: String,
    pub seed: u64,
    /// Rows asked for.
    pub size: usize,
    /// Rows in the batch: fewer than `size` when not enough were eligible.
    pub rows: usize,
    /// Rows that passed every filter before the per-source limit and the size.
    pub eligible: u64,
    /// Rows read from the download before any filter.
    pub read: u64,
    /// Empty: every country.
    pub countries: Vec<String>,
    pub named_only: bool,
    pub max_source_share: f64,
    /// Most of the batch one country may fill (1: no limit).
    #[serde(default = "one")]
    pub max_country_share: f64,
    /// Most rows at one address (0: no limit).
    #[serde(default)]
    pub max_per_address: usize,
    #[serde(default)]
    pub sources_include: Vec<String>,
    #[serde(default)]
    pub sources_exclude: Vec<String>,
    /// Distinct sources in the batch, and the largest one's share of it.
    pub sources: usize,
    pub largest_source: String,
    pub largest_share: f64,
    /// The country with the most rows in the batch, and its share.
    #[serde(default)]
    pub largest_country: String,
    #[serde(default)]
    pub largest_country_share: f64,
    /// `publisher` (the publisher's own coordinate) or `none`.
    pub reference: String,
    /// The command that made it, every option written out.
    pub command: String,
    pub created: String,
    pub tool: String,
}

fn one() -> f64 {
    1.0
}

impl Manifest {
    pub fn is_open(&self) -> bool {
        self.class == "open"
    }
    pub fn has_reference(&self) -> bool {
        self.reference != "none"
    }
}

/// The batches `addrbench sample all` makes at the default size: what `run` and `report` take
/// when no `--name` is given.
pub fn standard() -> Vec<String> {
    crate::cli::SAMPLE_ALL
        .iter()
        .map(|c| default_id(crate::corpus::source(*c).name(), &[], crate::thresholds::SAMPLE_SIZE))
        .collect()
}

/// `given`, or when it is empty the [`standard`] batches, every one of which must be here.
pub fn or_standard(data: &Data, given: &[String]) -> Result<Vec<String>> {
    if !given.is_empty() {
        return Ok(given.to_vec());
    }
    let all = standard();
    let missing: Vec<&str> = all.iter().filter(|id| !exists(data, id)).map(String::as_str).collect();
    if !missing.is_empty() {
        bail!(
            "no --name given, and the standard batches are not all here (missing {}): run \
             `addrbench sample all` first, or choose batches with --name",
            missing.join(", ")
        );
    }
    Ok(all)
}

pub fn exists(data: &Data, id: &str) -> bool {
    data.batch(id).join(files::MANIFEST).is_file()
}

pub fn load_manifest(data: &Data, id: &str) -> Result<Manifest> {
    let path = data.batch(id).join(files::MANIFEST);
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!("no batch {id:?} here ({}). `addrbench batches` lists the ones there are.", path.display())
    })?;
    toml::from_str(&text).with_context(|| format!("reading {}", path.display()))
}

pub fn load(data: &Data, id: &str) -> Result<(Manifest, Vec<Row>)> {
    let manifest = load_manifest(data, id)?;
    let rows: Vec<Row> = util::read_jsonl_par(&data.batch(id).join(files::BATCH))?;
    if rows.len() != manifest.rows {
        bail!("batch {id}: manifest says {} rows, batch.jsonl has {}", manifest.rows, rows.len());
    }
    util::ensure_some(rows.len() as u64, &format!("rows in batch {id}"))?;
    Ok((manifest, rows))
}

pub fn write(data: &Data, manifest: &Manifest, rows: &[Row]) -> Result<()> {
    util::ensure_some(rows.len() as u64, "rows sampled")?;
    let dir = data.batch(&manifest.id);
    std::fs::create_dir_all(&dir)?;
    util::write_jsonl(&dir.join(files::BATCH), rows)?;
    util::write_atomic(&dir.join(files::MANIFEST), toml::to_string(manifest)?.as_bytes())?;
    Ok(())
}

/// Every batch on this machine, by id.
pub fn list(data: &Data) -> Result<Vec<Manifest>> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir(data.batches()) else { return Ok(out) };
    for entry in dir.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if exists(data, &id) {
            out.push(load_manifest(data, &id)?);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// The default id: corpus, countries and size, e.g. `atp-us-500k`, `uls-100k`.
pub fn default_id(corpus: &str, countries: &[String], size: usize) -> String {
    let mut id = corpus.to_string();
    if !countries.is_empty() && corpus != "uls" && corpus != "ppp" {
        id.push('-');
        id.push_str(&countries.iter().map(|c| c.to_lowercase()).collect::<Vec<_>>().join("-"));
    }
    format!("{id}-{}", util::short_size(size))
}
