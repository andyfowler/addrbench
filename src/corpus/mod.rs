//! Corpora: fetch a pinned snapshot, verify it, and parse it to [`Row`]s.
//!
//! `atp`, `fsq`, `lei`, `openalex` and `uspto` are open (rows may be published with answers).
//! `uls` and `ppp` are
//! fetch-only: each user downloads them from the public source, and their rows are never
//! committed, exported, put in a report or sent to a remote server. Looking at them on the
//! local machine is fine.

pub mod atp;
pub mod clean;
pub mod fsq;
pub mod lei;
pub mod openalex;
mod pin;
pub mod ppp;
pub mod pq;
pub mod uls;
pub mod uspto;

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::cli::CorpusName;
use crate::paths::Data;
use crate::row::Row;

/// A download on disk, verified.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub corpus: String,
    /// e.g. `2026-12-05-13-32-33` (atp), `2026-12-07` (uls: the week fetched), `240930` (ppp).
    pub id: String,
    /// The file or directory the rows are read from.
    pub path: PathBuf,
    pub url: String,
    /// sha256 of the download (for several files, of their sha256s in name order).
    pub sha256: String,
    pub bytes: u64,
    pub fetched: String,
}

/// Counts from one read of a snapshot. Every stage is counted, so an empty one fails loudly.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadStats {
    /// Records in the download.
    pub read: u64,
    /// Rows produced (records with a usable address).
    pub rows: u64,
    /// Records left out, by reason ("no address", "inactive licence", ...).
    pub skipped: Vec<(String, u64)>,
    /// Files or entries read (ATP spiders, PPP CSV files).
    pub files: u64,
}

pub trait Source: Sync {
    fn name(&self) -> &'static str;
    /// "All The Places", "FCC amateur radio licensees (ULS)", "SBA Paycheck Protection Program".
    fn title(&self) -> &'static str;
    /// `open` or `fetch-only`.
    fn class(&self) -> &'static str;
    /// `publisher` or `none`.
    fn reference(&self) -> &'static str;
    /// Resolve the snapshot (`None`: the latest, or the pinned one where only one exists),
    /// download it unless it is already here, verify it, and say so on stderr.
    /// `from` registers a local copy instead of downloading.
    fn fetch(&self, data: &Data, snapshot: Option<&str>, from: Option<&Path>) -> Result<Snapshot>;
    /// Call `each` for every row with an address. May call it from several threads at once.
    fn read(&self, snap: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats>;
    /// [`Source::read`], calling `each` only for rows whose `source_id` `want` accepts. A
    /// reader may skip the work of making the other rows (the sampler's second read wants
    /// only the rows it chose); its skip counts then cover only the rows wanted.
    fn read_wanted(
        &self,
        snap: &Snapshot,
        want: &(dyn Fn(&str) -> bool + Sync),
        each: &(dyn Fn(Row) + Sync),
    ) -> Result<ReadStats> {
        self.read(snap, &|row: Row| {
            if want(&row.source_id) {
                each(row)
            }
        })
    }
    /// Whether `--max-source-share` applies: `source` groups rows worth capping (ATP's spiders,
    /// Foursquare's cities) rather than naming the corpus.
    fn source_cap(&self) -> bool {
        false
    }
    /// Whether the corpus spans the world (atp, fsq, lei, openalex, uspto) rather than one
    /// country (uls, ppp): a batch drawn from every country of it is held to
    /// [`crate::thresholds::MAX_COUNTRY_SHARE`] by default ([`crate::sample::caps`]).
    fn worldwide(&self) -> bool {
        false
    }
    /// Whether a row's country is good enough to score an answer's country against ("wrong
    /// country"). It still caps the batch's countries and groups the by-country figures. `false`
    /// where the source's code is often not the address's country (uspto: the owner's
    /// nationality); the geocoder is never sent it by default either way.
    fn country_scored(&self) -> bool {
        true
    }
    /// What `--max-per-address` counts as one address: [`crate::sample::address_key`] (street,
    /// city, country and postcode, case and punctuation folded). A corpus that writes one
    /// address many ways keys coarser (openalex).
    fn address_key(&self, row: &Row) -> u64 {
        crate::sample::address_key(row)
    }
    /// Files that must go with the rows wherever they are written (licence, notice), by name.
    fn notices(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
}

/// A source whose reference points the benchmark does not trust: an `[[untrusted]]` entry of
/// `sources/<corpus>/manifest.toml`. Its rows are sampled and sent like any other; scoring sets
/// them aside from every figure measured against the reference point.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Untrusted {
    /// The row's `source` (All The Places: the spider; Foursquare: `<country>/<locality>`).
    pub source: String,
    /// Why, e.g. "latitude and longitude swapped".
    pub reason: String,
    /// The date it was listed, YYYY-MM-DD.
    pub listed: String,
}

#[derive(Deserialize)]
struct UntrustedList {
    #[serde(default)]
    untrusted: Vec<Untrusted>,
}

fn untrusted_in(manifest: &str, corpus: &str) -> Vec<Untrusted> {
    toml::from_str::<UntrustedList>(manifest)
        .unwrap_or_else(|e| panic!("sources/{corpus}/manifest.toml: [[untrusted]] is not valid: {e}"))
        .untrusted
}

static ATP_UNTRUSTED: std::sync::LazyLock<Vec<Untrusted>> =
    std::sync::LazyLock::new(|| untrusted_in(atp::MANIFEST, "atp"));
static FSQ_UNTRUSTED: std::sync::LazyLock<Vec<Untrusted>> =
    std::sync::LazyLock::new(|| untrusted_in(fsq::MANIFEST, "fsq"));

/// The corpus's untrusted sources, as the binary embeds its manifest. Only corpora with a
/// reference point can have any.
pub fn untrusted(corpus: &str) -> &'static [Untrusted] {
    match corpus {
        "atp" => &ATP_UNTRUSTED,
        "fsq" => &FSQ_UNTRUSTED,
        _ => &[],
    }
}

/// Whether the corpus's row country is scored (see [`Source::country_scored`]); an unknown
/// corpus is.
pub fn country_scored(corpus: &str) -> bool {
    source_by_name(corpus).is_none_or(|s| s.country_scored())
}

pub fn source(name: CorpusName) -> &'static dyn Source {
    match name {
        CorpusName::Atp => &atp::Atp,
        CorpusName::Uls => &uls::Uls,
        CorpusName::Ppp => &ppp::Ppp,
        CorpusName::Fsq => &fsq::Fsq,
        CorpusName::Lei => &lei::Lei,
        CorpusName::Openalex => &openalex::OpenAlex,
        CorpusName::Uspto => &uspto::Uspto,
    }
}

pub fn source_by_name(name: &str) -> Option<&'static dyn Source> {
    match name {
        "atp" => Some(&atp::Atp),
        "uls" => Some(&uls::Uls),
        "ppp" => Some(&ppp::Ppp),
        "fsq" => Some(&fsq::Fsq),
        "lei" => Some(&lei::Lei),
        "openalex" => Some(&openalex::OpenAlex),
        "uspto" => Some(&uspto::Uspto),
        _ => None,
    }
}

/// What a group of rows limited by `--max-source-share` is called in output (`Row::source`).
pub fn group_word(corpus: &str) -> &'static str {
    match corpus {
        "atp" => "scraper",
        "fsq" => "city",
        "openalex" => "institution",
        _ => "group",
    }
}

/// `addrbench fetch`.
pub fn cmd_fetch(data: &Data, args: &crate::cli::FetchArgs) -> Result<()> {
    let snap = source(args.corpus).fetch(data, args.snapshot.as_deref(), args.from.as_deref())?;
    eprintln!("{} {} is here: {}", source(args.corpus).title(), snap.id, snap.path.display());
    eprintln!("\nnext:  addrbench sample {} --snapshot {}", args.corpus.as_str(), snap.id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untrusted_sources_are_listed_with_a_reason_and_a_date() {
        let atp: Vec<&str> = untrusted("atp").iter().map(|u| u.source.as_str()).collect();
        assert_eq!(atp, ["sok_tr", "square_habitat_fr"]);
        for corpus in ["atp", "fsq"] {
            for u in untrusted(corpus) {
                assert!(!u.reason.trim().is_empty(), "{corpus} {}: no reason", u.source);
                assert!(
                    u.listed.len() == 10 && is_date(&u.listed),
                    "{corpus} {}: listed {:?} is not YYYY-MM-DD",
                    u.source,
                    u.listed
                );
            }
        }
        assert!(untrusted("uls").is_empty() && untrusted("lei").is_empty());
    }

    #[test]
    fn uspto_countries_are_not_scored() {
        assert!(!country_scored("uspto"));
        for corpus in ["atp", "fsq", "lei", "uls", "ppp", "openalex", "no-such-corpus"] {
            assert!(country_scored(corpus), "{corpus}");
        }
    }

    fn is_date(s: &str) -> bool {
        s.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
    }
}
