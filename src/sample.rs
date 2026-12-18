//! Seeded batches: `addrbench sample` and `addrbench batches`.
//!
//! Rows are ordered by a key made from the seed and the source's own id (the first 8 bytes of
//! sha256 of `"{seed}:{corpus}:{source_id}"`), so the same seed gives everyone the same rows, and
//! a re-fetch keeps the rows that still exist. The filters (country, named, source, and a
//! reference point where the corpus has one) come first; with `--max-per-address N`, only the
//! first N rows in key order at each address stay; then rows are taken in key order, at most
//! `floor(max_source_share * size)` (at least 1) from one source and
//! `floor(max_country_share * size)` from one country, until the batch is full.
//!
//! By default, `sample all` draws up to [`crate::thresholds::SAMPLE_SIZE`] rows per corpus
//! with seed 1 and one row per address. [`caps`] limits each source to 1% for grouped corpora
//! and each country to 5% for unfiltered worldwide draws (atp, fsq, lei, openalex, uspto).
//!
//! Both limits count across the whole batch: a source's rows count against its limit in every
//! country (an ATP spider in thirty countries still fills at most 1%), and a country's rows
//! count against its limit whatever their source.
//!
//! Two reads of the corpus. The first holds every eligible row as an `Entry` of 32 bytes (its
//! key, a tie-break, its address and a number for its source and country), never the row
//! itself: memory grows with the eligible rows at 32 bytes each (fsq's 47 million: 1.5 GB),
//! whatever their size. On the entries the rule runs exactly as written: one row per source
//! id, then the first rows in key order at each address, then the rows in key order, each taken
//! unless its source, its country or the batch is full (`choose`). Nothing is set aside on
//! the way, so the batch is the rule's with nothing further to prove. The second read keeps the
//! full rows of the keys chosen (at most `size`).
//!
//! Setting rows aside while reading, as draws did before, is exact only when every source lies
//! in one country. With sources across countries, neither "a row past its source's first
//! `cap` keys is never taken" nor the same for its country holds: an earlier row of the source
//! may have been refused because *its* country was full, leaving room for a later one. The
//! bound that does hold, a row's rank within its (source, country) pair, leaves fsq with
//! millions of candidates anyway, and rows sharing a source id break it (a namesake in another
//! pair can take a candidate's place), so it is not worth its proof.

//! A source id given to several rows (an ATP spider gives one id to its offices in seventeen
//! countries) is one row: the one whose JSON hashes lowest (`tie`), the same whatever the
//! order the corpus is read in. Before 2026-12-14 a later namesake replaced a held row without
//! the limits being checked again, which let one country into a batch one row over its limit.

use std::collections::{BTreeMap, HashMap};
use std::io::{IsTerminal, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::batch::{self, Manifest};
use crate::cli::{self, CorpusName, SampleArgs};
use crate::corpus::{self, ReadStats, Snapshot, Source};
use crate::paths::{Data, files};
use crate::row::Row;
use crate::util::{self, thousands};

/// The sampling order of a row: first 8 bytes, big-endian, of sha256("{seed}:{corpus}:{source_id}").
pub fn sample_key(seed: u64, corpus: &str, source_id: &str) -> u64 {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(format!("{seed}:{corpus}:{source_id}").as_bytes());
    u64::from_be_bytes(h[..8].try_into().unwrap())
}

/// Most rows one source may fill: `floor(share * size)`, at least 1.
pub fn per_source_cap(size: usize, share: f64) -> usize {
    ((share * size as f64 + 1e-9).floor() as usize).max(1)
}

/// How much of a batch one group may fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caps {
    /// Share of the batch one source may fill (1: no limit).
    pub source_share: f64,
    /// Share of the batch one country may fill (1: no limit).
    pub country_share: f64,
    /// Rows at one address ([`address_key`]); 0: no limit.
    pub per_address: usize,
}

impl Caps {
    pub fn sources_only(source_share: f64) -> Caps {
        Caps { source_share, country_share: 1.0, per_address: 0 }
    }
}

/// What `--max-per-address` counts as one address: street, city, country and postcode, case
/// and punctuation folded (the unit is not part of it: one building is one address).
pub fn address_key(row: &Row) -> u64 {
    use crate::corpus::clean::norm;
    let postcode: String = row.postcode.as_deref().unwrap_or("").chars().filter(|c| c.is_alphanumeric()).collect();
    let key = format!(
        "{}\x1f{}\x1f{}\x1f{}",
        norm(&row.street),
        norm(row.city.as_deref().unwrap_or("")),
        row.country.as_deref().unwrap_or("").to_uppercase(),
        postcode.to_uppercase()
    );
    // The first 8 bytes of the sha256, as its first 16 hex digits read as a number would be.
    let h = <sha2::Sha256 as sha2::Digest>::digest(key.as_bytes());
    u64::from_be_bytes(h[..8].try_into().unwrap())
}

/// What a row must be to be eligible.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Upper-case ISO codes; empty: every country.
    pub countries: Vec<String>,
    /// A name (ATP: name or brand) is needed.
    pub named_only: bool,
    /// A reference point is needed (corpora that have one: a row without it cannot be scored).
    pub need_reference: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

/// Rows and sources at one stage of the filters.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Stage {
    pub rows: u64,
    pub sources: usize,
    pub largest_source: String,
    pub largest_rows: u64,
    pub largest_share: f64,
}

/// Every stage counted: written beside the batch as `funnel.toml`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Funnel {
    /// Records in the download.
    pub read: u64,
    /// Records left out by the corpus reader, by reason.
    pub skipped: BTreeMap<String, u64>,
    /// Rows with an address (everywhere).
    pub with_address: u64,
    /// ... in the countries asked for.
    pub in_countries: Stage,
    /// ... named (when only named places count).
    pub named: Stage,
    /// ... through the source filters.
    pub sources_kept: Stage,
    /// ... with a reference point, for corpora that have one (a row without it cannot be
    /// scored): the eligible rows.
    pub eligible: Stage,
    /// Most rows kept at one address (0: no limit), and the eligible rows within it.
    #[serde(default)]
    pub per_address_cap: usize,
    #[serde(default)]
    pub address_capped: Stage,
    /// Most rows one source may fill.
    pub per_source_cap: usize,
    /// Most rows one country may fill (the batch size when there is no limit).
    #[serde(default)]
    pub per_country_cap: usize,
    /// Rows the rule takes, both limits held, when the batch's size does not stop it: a batch of
    /// up to this many rows fills.
    pub within_cap: u64,
    /// Rows in the batch.
    pub batch: Stage,
    /// Countries in the batch ("sources" here are countries).
    #[serde(default)]
    pub batch_countries: Stage,
}

/// A drawn batch: rows in key order, and the counts.
pub struct Drawn {
    pub rows: Vec<Row>,
    pub stats: ReadStats,
    pub funnel: Funnel,
}

const SHARDS: usize = 64;

const FNV_START: u64 = 0xcbf29ce484222325;

/// 64-bit FNV-1a, carried on from `h`.
fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    h
}

/// Stages a row is counted at: in the countries, named, through the source filters,
/// eligible, within the per-address limit.
const STAGES: usize = 5;

/// Per-source counts at each stage, sharded by source so reader threads rarely meet.
struct Counter {
    shards: Vec<Mutex<HashMap<String, [u64; STAGES]>>>,
}

impl Counter {
    fn new() -> Counter {
        Counter { shards: (0..SHARDS).map(|_| Mutex::new(HashMap::new())).collect() }
    }
    /// Count the row at stages `0..=upto`.
    fn add(&self, source: &str, upto: usize) {
        let mut shard = self.shards[(fnv(FNV_START, source.as_bytes()) % SHARDS as u64) as usize].lock().unwrap();
        let c = match shard.get_mut(source) {
            Some(c) => c,
            None => shard.entry(source.to_string()).or_default(),
        };
        for v in c.iter_mut().take(upto + 1) {
            *v += 1;
        }
    }
    fn into_map(self) -> HashMap<String, [u64; STAGES]> {
        self.shards.into_iter().flat_map(|s| s.into_inner().unwrap()).collect()
    }
}

fn stage<'a>(counts: impl Iterator<Item = (&'a String, u64)>) -> Stage {
    let mut s = Stage::default();
    for (name, n) in counts.filter(|(_, n)| *n > 0) {
        s.rows += n;
        s.sources += 1;
        if n > s.largest_rows || (n == s.largest_rows && *name < s.largest_source) {
            s.largest_rows = n;
            s.largest_source = name.clone();
        }
    }
    s.largest_share = if s.rows > 0 { s.largest_rows as f64 / s.rows as f64 } else { 0.0 };
    s
}

/// One eligible row, as the first read holds it: 32 bytes, whatever the row.
#[derive(Clone, Copy, Debug)]
struct Entry {
    key: u64,
    /// Between rows that share a source id, the lowest is the row ([`tie`]).
    tie: u64,
    /// [`address_key`]; 0 without a per-address limit.
    addr: u64,
    /// The row's country and source ([`Groups`]).
    group: u32,
}

/// Which of the rows that share a source id is the row: the lowest wins. FNV-1a of the row's
/// JSON, so the choice is the same whatever the order the corpus is read in.
fn tie(row: &Row) -> u64 {
    struct Fnv(u64);
    impl Write for Fnv {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 = fnv(self.0, b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut h = Fnv(FNV_START);
    serde_json::to_writer(&mut h, row).expect("a row serialises");
    h.0
}

/// Every (country, source) pair seen, numbered as it is first seen; sharded by name.
struct Groups {
    shards: Vec<Mutex<HashMap<String, u32>>>,
    next: AtomicU32,
}

impl Groups {
    fn new() -> Groups {
        Groups { shards: (0..SHARDS).map(|_| Mutex::new(HashMap::new())).collect(), next: AtomicU32::new(0) }
    }

    fn id(&self, row: &Row) -> u32 {
        let name = format!("{}\x1f{}", row.country.as_deref().unwrap_or(""), row.source);
        let mut shard = self.shards[(fnv(FNV_START, name.as_bytes()) % SHARDS as u64) as usize].lock().unwrap();
        if let Some(id) = shard.get(&name) {
            return *id;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        shard.insert(name, id);
        id
    }

    /// By group number: its source's name, and numbers for its source and its country.
    fn split(self) -> Vec<(String, usize, usize)> {
        let mut out = vec![(String::new(), 0, 0); self.next.load(Ordering::Relaxed) as usize];
        let (mut sources, mut countries) = (HashMap::<String, usize>::new(), HashMap::<String, usize>::new());
        for (name, id) in self.shards.into_iter().flat_map(|s| s.into_inner().unwrap()) {
            let (country, source) = name.split_once('\x1f').unwrap_or(("", &name));
            let n = sources.len();
            let s = *sources.entry(source.to_string()).or_insert(n);
            let n = countries.len();
            let c = *countries.entry(country.to_string()).or_insert(n);
            out[id as usize] = (source.to_string(), s, c);
        }
        out
    }
}

/// The rule as written, on the eligible rows' entries: one row per source id; the first
/// `per_address` rows in key order at each address (0: no limit); then, in key order, each row
/// taken unless its source holds `cap` rows taken, or its country `country_cap`. Returns the
/// rows within the per-address limit (in key order) and the rows taken (in key order), the
/// batch's size not stopping it: the batch is the first `size` of them, as a row's being
/// taken depends only on the rows before it.
fn choose(
    mut entries: Vec<Entry>,
    groups: &[(String, usize, usize)],
    per_address: usize,
    cap: usize,
    country_cap: usize,
) -> (Vec<Entry>, Vec<Entry>) {
    entries.sort_unstable_by_key(|e| (e.key, e.tie));
    entries.dedup_by_key(|e| e.key);
    if per_address > 0 {
        entries.sort_unstable_by_key(|e| (e.addr, e.key));
        let (mut at, mut here) = (None, 0);
        entries.retain(|e| {
            if at != Some(e.addr) {
                (at, here) = (Some(e.addr), 0);
            }
            here += 1;
            here <= per_address
        });
        entries.sort_unstable_by_key(|e| e.key);
    }
    let sources = groups.iter().map(|g| g.1 + 1).max().unwrap_or(0);
    let countries = groups.iter().map(|g| g.2 + 1).max().unwrap_or(0);
    let (mut by_source, mut by_country) = (vec![0; sources], vec![0; countries]);
    let mut taken = Vec::new();
    for e in &entries {
        let (_, s, c) = groups[e.group as usize];
        if by_source[s] < cap && by_country[c] < country_cap {
            by_source[s] += 1;
            by_country[c] += 1;
            taken.push(*e);
        }
    }
    (entries, taken)
}

/// How far a row gets through the filters: `None` outside the countries asked for, else the
/// stage it stops at (`3`: eligible).
fn stage_of(filter: &Filter, row: &Row) -> Option<usize> {
    if !filter.countries.is_empty() && !row.country.as_ref().is_some_and(|c| filter.countries.contains(c)) {
        return None;
    }
    if filter.named_only && row.name.is_none() {
        return Some(0);
    }
    if (!filter.include.is_empty() && !filter.include.contains(&row.source)) || filter.exclude.contains(&row.source) {
        return Some(1);
    }
    if filter.need_reference && row.reference().is_none() {
        return Some(2);
    }
    Some(3)
}

/// Read the corpus and draw the batch, at most `max_source_share` of it from one source.
pub fn draw(
    src: &dyn Source,
    snap: &Snapshot,
    filter: &Filter,
    size: usize,
    seed: u64,
    max_source_share: f64,
) -> Result<Drawn> {
    draw_capped(src, snap, filter, size, seed, &Caps::sources_only(max_source_share))
}

/// Run `read` with a progress line on a terminal; `read` counts the rows it is given.
fn with_progress<T>(src: &dyn Source, snap: &Snapshot, read: impl FnOnce(&AtomicU64) -> Result<T>) -> Result<T> {
    let seen = AtomicU64::new(0);
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        if std::io::stderr().is_terminal() {
            s.spawn(|| {
                let started = Instant::now();
                while !done.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                    if started.elapsed() > Duration::from_secs(1) && !done.load(Ordering::Relaxed) {
                        eprint!(
                            "\rreading {} {}: {} addresses\x1b[K",
                            src.title(),
                            snap.id,
                            thousands(seen.load(Ordering::Relaxed))
                        );
                    }
                }
                eprint!("\r\x1b[K");
                let _ = std::io::stderr().flush();
            });
        }
        let result = read(&seen);
        done.store(true, Ordering::Relaxed);
        result
    })
}

/// Draw the batch under every limit in `caps`: two reads of the corpus.
pub fn draw_capped(
    src: &dyn Source,
    snap: &Snapshot,
    filter: &Filter,
    size: usize,
    seed: u64,
    caps: &Caps,
) -> Result<Drawn> {
    let cap = per_source_cap(size, caps.source_share);
    let country_cap = if caps.country_share < 1.0 { per_source_cap(size, caps.country_share) } else { size };
    let corpus = src.name();

    // The first read: every eligible row as an entry, and every stage counted.
    let counter = Counter::new();
    let groups = Groups::new();
    let shards: Vec<Mutex<Vec<Entry>>> = (0..SHARDS).map(|_| Mutex::new(Vec::new())).collect();
    let timer = crate::perf::phase(format!("sample {corpus}: first read"));
    let stats = with_progress(src, snap, |seen| {
        src.read(snap, &|row: Row| {
            seen.fetch_add(1, Ordering::Relaxed);
            let Some(stage) = stage_of(filter, &row) else { return };
            counter.add(&row.source, stage);
            if stage < 3 {
                return;
            }
            let key = sample_key(seed, corpus, &row.source_id);
            let addr = if caps.per_address > 0 { src.address_key(&row) } else { 0 };
            let e = Entry { key, tie: tie(&row), addr, group: groups.id(&row) };
            shards[(key % SHARDS as u64) as usize].lock().unwrap().push(e);
        })
    })?;
    let mut entries = Vec::with_capacity(shards.iter().map(|s| s.lock().unwrap().len()).sum());
    for shard in shards {
        entries.append(&mut shard.into_inner().unwrap());
    }
    timer.end();
    let timer = crate::perf::phase(format!("sample {corpus}: choose"));
    let groups = groups.split();
    let (capped, taken) = choose(entries, &groups, caps.per_address, cap, country_cap);
    let mut counts = counter.into_map();
    let mut per_group = vec![0u64; groups.len()];
    for e in &capped {
        per_group[e.group as usize] += 1;
    }
    drop(capped);
    for (g, n) in per_group.into_iter().enumerate().filter(|(_, n)| *n > 0) {
        counts.entry(groups[g].0.clone()).or_default()[4] += n;
    }
    let within_cap = taken.len() as u64;
    let batch = &taken[..taken.len().min(size)];

    timer.end();
    // The second read: the rows chosen.
    let timer = crate::perf::phase(format!("sample {corpus}: second read"));
    let chosen: HashMap<u64, u64> = batch.iter().map(|e| (e.key, e.tie)).collect();
    let found: Mutex<HashMap<u64, Row>> = Mutex::new(HashMap::with_capacity(chosen.len()));
    if !chosen.is_empty() {
        with_progress(src, snap, |seen| {
            let want = |source_id: &str| chosen.contains_key(&sample_key(seed, corpus, source_id));
            src.read_wanted(snap, &want, &|row: Row| {
                seen.fetch_add(1, Ordering::Relaxed);
                if stage_of(filter, &row) != Some(3) {
                    return;
                }
                let key = sample_key(seed, corpus, &row.source_id);
                if chosen.get(&key).is_some_and(|t| *t == tie(&row)) {
                    found.lock().unwrap().entry(key).or_insert(row);
                }
            })
        })?;
    }
    timer.end();
    let mut found = found.into_inner().unwrap();
    let mut rows = Vec::with_capacity(batch.len());
    for e in batch {
        match found.remove(&e.key) {
            Some(row) => rows.push(row),
            None => {
                bail!("{} {} changed between its two reads: a row chosen in the first is gone", src.title(), snap.id)
            }
        }
    }

    let mut in_batch: HashMap<String, u64> = HashMap::new();
    let mut countries: HashMap<String, u64> = HashMap::new();
    for r in &rows {
        *in_batch.entry(r.source.clone()).or_default() += 1;
        *countries.entry(r.country.clone().unwrap_or_default()).or_default() += 1;
    }
    let funnel = Funnel {
        read: stats.read,
        skipped: stats.skipped.iter().cloned().collect(),
        with_address: stats.rows,
        in_countries: stage(counts.iter().map(|(k, v)| (k, v[0]))),
        named: stage(counts.iter().map(|(k, v)| (k, v[1]))),
        sources_kept: stage(counts.iter().map(|(k, v)| (k, v[2]))),
        eligible: stage(counts.iter().map(|(k, v)| (k, v[3]))),
        per_address_cap: caps.per_address,
        address_capped: stage(counts.iter().map(|(k, v)| (k, v[4]))),
        per_source_cap: cap,
        per_country_cap: country_cap,
        within_cap,
        batch: stage(in_batch.iter().map(|(k, v)| (k, *v))),
        batch_countries: stage(countries.iter().map(|(k, v)| (k, *v))),
    };
    Ok(Drawn { rows, stats, funnel })
}

// ---------------------------------------------------------------------------------------------
// The commands

/// Countries the summary line names in full; others are given by their code.
const COUNTRY_NAMES: &[(&str, &str)] = &[
    ("AE", "the United Arab Emirates"),
    ("AR", "Argentina"),
    ("AT", "Austria"),
    ("AU", "Australia"),
    ("BE", "Belgium"),
    ("BR", "Brazil"),
    ("CA", "Canada"),
    ("CH", "Switzerland"),
    ("CL", "Chile"),
    ("CN", "China"),
    ("CO", "Colombia"),
    ("CZ", "Czechia"),
    ("DE", "Germany"),
    ("DK", "Denmark"),
    ("ES", "Spain"),
    ("FI", "Finland"),
    ("FR", "France"),
    ("GB", "the United Kingdom"),
    ("GR", "Greece"),
    ("HK", "Hong Kong"),
    ("HU", "Hungary"),
    ("ID", "Indonesia"),
    ("IE", "Ireland"),
    ("IL", "Israel"),
    ("IN", "India"),
    ("IT", "Italy"),
    ("JP", "Japan"),
    ("KR", "South Korea"),
    ("MX", "Mexico"),
    ("MY", "Malaysia"),
    ("NL", "the Netherlands"),
    ("NO", "Norway"),
    ("NZ", "New Zealand"),
    ("PE", "Peru"),
    ("PH", "the Philippines"),
    ("PL", "Poland"),
    ("PT", "Portugal"),
    ("RO", "Romania"),
    ("RU", "Russia"),
    ("SA", "Saudi Arabia"),
    ("SE", "Sweden"),
    ("SG", "Singapore"),
    ("SK", "Slovakia"),
    ("TH", "Thailand"),
    ("TR", "Turkey"),
    ("TW", "Taiwan"),
    ("UA", "Ukraine"),
    ("US", "the United States"),
    ("VN", "Vietnam"),
    ("ZA", "South Africa"),
];

fn country_name(code: &str) -> String {
    COUNTRY_NAMES.iter().find(|(c, _)| *c == code).map(|(_, n)| n.to_string()).unwrap_or_else(|| code.to_string())
}

fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// `0.01` -> `1%`, `0.005` -> `0.5%`.
fn share_text(share: f64) -> String {
    let p = share * 100.0;
    if (p - p.round()).abs() < 1e-9 { format!("{}%", p.round()) } else { format!("{}%", (p * 1000.0).round() / 1000.0) }
}

/// `United States only, named places, at most 1% from one scraper, seed 1`.
fn describe(m: &Manifest) -> String {
    let mut parts = Vec::new();
    if m.countries.is_empty() && (m.corpus == "uls" || m.corpus == "ppp") {
        parts.push("United States only".to_string());
    } else if m.countries.is_empty() {
        parts.push("every country".to_string());
    } else {
        let names: Vec<String> = m.countries.iter().map(|c| country_name(c)).collect();
        parts.push(format!("{} only", capitalise(join_and(&names).trim_start_matches("the "))));
    }
    if m.corpus == "atp" {
        parts.push(if m.named_only { "named places" } else { "named or not" }.to_string());
    }
    if !m.sources_include.is_empty() {
        parts.push(format!("from {}", join_and(&m.sources_include)));
    }
    if !m.sources_exclude.is_empty() {
        parts.push(format!("not from {}", join_and(&m.sources_exclude)));
    }
    if m.max_per_address == 1 {
        parts.push("one row per address".to_string());
    } else if m.max_per_address > 1 {
        parts.push(format!("at most {} rows per address", m.max_per_address));
    }
    if m.max_source_share < 1.0 {
        let group = crate::corpus::group_word(&m.corpus);
        parts.push(format!("at most {} from one {group}", share_text(m.max_source_share)));
    }
    if m.max_country_share < 1.0 {
        parts.push(format!("at most {} from one country", share_text(m.max_country_share)));
    }
    parts.push(format!("seed {}", m.seed));
    parts.join(", ")
}

/// The limits a batch of `src` is drawn under: the options given, else the one rule for every
/// corpus. At most 1% from one source where a source is a group of rows (atp: a spider; fsq: a
/// city; openalex: an institution), at most 5% from one country when the batch draws on every
/// country of a worldwide corpus (none with `--country`, or for the US-only corpora, where it
/// would starve the batch), and one row per address.
pub fn caps(src: &dyn Source, args: &SampleArgs, countries: &[String]) -> Caps {
    // Elsewhere the source is the corpus itself (uls, ppp, lei), and a limit on it would cap
    // the batch at 1% of its size.
    let source_share = if src.source_cap() { args.max_source_share } else { 1.0 };
    let country_default =
        if src.worldwide() && countries.is_empty() { crate::thresholds::MAX_COUNTRY_SHARE } else { 1.0 };
    Caps {
        source_share,
        country_share: args.max_country_share.unwrap_or(country_default),
        per_address: args.max_per_address,
    }
}

/// Checks the options shared by every corpus.
fn check_shared(args: &SampleArgs) -> Result<()> {
    if args.size == 0 {
        bail!("--size 0: a batch needs at least one row");
    }
    if !(args.max_source_share > 0.0 && args.max_source_share <= 1.0) {
        bail!("--max-source-share {}: give a share above 0 and at most 1 (0.01 is 1%)", args.max_source_share);
    }
    if let Some(c) = args.max_country_share
        && !(c > 0.0 && c <= 1.0)
    {
        bail!("--max-country-share {c}: give a share above 0 and at most 1 (0.05 is 5%)");
    }
    Ok(())
}

fn check_args(args: &SampleArgs, corpus: CorpusName) -> Result<Vec<String>> {
    check_shared(args)?;
    if corpus != CorpusName::Atp && (!args.source.is_empty() || !args.exclude_source.is_empty() || args.all_rows) {
        bail!("--source, --exclude-source and --all-rows are for All The Places (atp) only");
    }
    let mut countries = Vec::new();
    for c in &args.country {
        let c = c.trim().to_uppercase();
        if c.len() != 2 || !c.bytes().all(|b| b.is_ascii_uppercase()) {
            bail!("--country {c:?}: give ISO two-letter codes, e.g. --country US,CA");
        }
        if !countries.contains(&c) {
            countries.push(c);
        }
    }
    if let Some(n) = &args.name
        && (n.is_empty() || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) || n.starts_with('.'))
    {
        bail!("--name {n:?}: use letters, digits, '.', '_' and '-' only");
    }
    Ok(countries)
}

/// `addrbench sample`.
pub fn cmd(data: &Data, args: &SampleArgs) -> Result<()> {
    let Some(corpus) = args.corpus.one() else { return cmd_all(data, args) };
    let id = sample_one(data, args, corpus)?;
    println!("\nnext:  addrbench run <system> --base-url <url> --name {id}");
    Ok(())
}

/// `addrbench sample all`: one batch from each corpus in turn, with the shared options.
fn cmd_all(data: &Data, args: &SampleArgs) -> Result<()> {
    let mut given = Vec::new();
    for (set, flag) in [
        (args.name.is_some(), "--name"),
        (!args.country.is_empty(), "--country"),
        (!args.source.is_empty(), "--source"),
        (!args.exclude_source.is_empty(), "--exclude-source"),
        (args.all_rows, "--all-rows"),
        (args.snapshot.is_some(), "--snapshot"),
        (args.from.is_some(), "--from"),
    ] {
        if set {
            given.push(flag);
        }
    }
    if !given.is_empty() {
        bail!(
            "`sample all` takes only the options every source shares (--size, --seed, --max-source-share, \
             --max-country-share, --max-per-address, --force); {} {} for one source: \
             draw that batch with `addrbench sample <source>`",
            given.join(", "),
            if given.len() == 1 { "is" } else { "are" }
        );
    }
    check_shared(args)?;
    // Every id is checked before anything is drawn, so a clash cannot stop the run halfway.
    let ids: Vec<String> =
        cli::SAMPLE_ALL.iter().map(|c| batch::default_id(corpus::source(*c).name(), &[], args.size)).collect();
    if !args.force {
        let mut here = Vec::new();
        for id in ids.iter().filter(|id| batch::exists(data, id)) {
            let old = batch::load_manifest(data, id)?;
            here.push(format!("{id} (made {})", old.created));
        }
        if !here.is_empty() {
            bail!(
                "{} here already: {}. Nothing was drawn. --force replaces them; \
                 `addrbench sample <source> --name <id>` draws one under another id.",
                if here.len() == 1 { "a batch is" } else { "batches are" },
                here.join(", ")
            );
        }
    }
    for (i, c) in cli::SAMPLE_ALL.iter().enumerate() {
        if i > 0 {
            println!();
        }
        let id = sample_one(data, args, *c)?;
        debug_assert_eq!(id, ids[i]);
    }
    let standard = args.size == crate::thresholds::SAMPLE_SIZE;
    let list = if standard { String::new() } else { format!(" --name {}", ids.join(",")) };
    println!("\nnext:  addrbench run <system> --base-url <url>{list}");
    println!("       addrbench report{list}");
    Ok(())
}

/// Draws one corpus's batch, writes it and prints its summary; returns its id.
fn sample_one(data: &Data, args: &SampleArgs, corpus: CorpusName) -> Result<String> {
    let countries = check_args(args, corpus)?;
    let src = corpus::source(corpus);
    let id = args.name.clone().unwrap_or_else(|| batch::default_id(src.name(), &countries, args.size));
    if batch::exists(data, &id) && !args.force {
        let old = batch::load_manifest(data, &id)?;
        bail!(
            "batch {id} is here already ({} rows from {} {}, made {}). \
             --force replaces it; --name gives the new one another id.",
            thousands(old.rows as u64),
            src.title(),
            old.snapshot,
            old.created
        );
    }

    let timer = crate::perf::phase(format!("sample {}: find and check the download", src.name()));
    let snap = src.fetch(data, args.snapshot.as_deref(), args.from.as_deref())?;
    timer.end();
    let filter = Filter {
        countries: countries.clone(),
        named_only: corpus == CorpusName::Atp && !args.all_rows,
        need_reference: src.reference() != "none",
        include: args.source.clone(),
        exclude: args.exclude_source.clone(),
    };
    let caps = caps(src, args, &countries);
    let drawn = draw_capped(src, &snap, &filter, args.size, args.seed, &caps)?;
    let f = &drawn.funnel;
    let what = format!("{} {}", src.title(), snap.id);
    util::ensure_some(f.read, &format!("records read from {what}"))?;
    util::ensure_some(f.with_address, &format!("rows with an address in {what}"))?;
    let place = if countries.is_empty() { String::new() } else { format!(" in {}", countries.join(",")) };
    util::ensure_some(f.in_countries.rows, &format!("rows{place}"))?;
    if filter.named_only {
        util::ensure_some(f.named.rows, &format!("named rows{place}"))?;
    }
    util::ensure_some(f.sources_kept.rows, &format!("rows{place} through the source filters"))?;
    util::ensure_some(f.eligible.rows, &format!("rows{place} with a reference point"))?;
    util::ensure_some(f.address_capped.rows, &format!("rows{place} within the per-address limit"))?;

    let manifest = Manifest {
        id: id.clone(),
        corpus: src.name().into(),
        class: src.class().into(),
        snapshot: snap.id.clone(),
        sha256: snap.sha256.clone(),
        seed: args.seed,
        size: args.size,
        rows: drawn.rows.len(),
        eligible: f.eligible.rows,
        read: f.read,
        countries,
        named_only: filter.named_only,
        max_source_share: caps.source_share,
        max_country_share: caps.country_share,
        max_per_address: caps.per_address,
        sources_include: args.source.clone(),
        sources_exclude: args.exclude_source.clone(),
        sources: f.batch.sources,
        largest_source: f.batch.largest_source.clone(),
        largest_share: f.batch.largest_share,
        largest_country: f.batch_countries.largest_source.clone(),
        largest_country_share: f.batch_countries.largest_share,
        reference: src.reference().into(),
        command: args.canonical(corpus, &snap.id, &caps),
        created: util::now_utc(),
        tool: crate::TOOL_VERSION.into(),
    };
    if args.force && data.runs_of(&id).is_dir() {
        eprintln!("replacing batch {id}: the runs under {} were made from the old one", data.runs_of(&id).display());
    }
    let timer = crate::perf::phase(format!("sample {}: write {id}", src.name()));
    batch::write(data, &manifest, &drawn.rows)?;
    util::write_atomic(&data.batch(&id).join("funnel.toml"), toml::to_string(f)?.as_bytes())?;
    for (name, text) in src.notices() {
        util::write_atomic(&data.batch(&id).join(name), text.as_bytes())?;
    }
    timer.end();

    let rows = drawn.rows.len();
    let mut head = format!("sampled {} of {} eligible rows", thousands(rows as u64), thousands(f.eligible.rows));
    if f.per_address_cap > 0 {
        let at = if f.per_address_cap == 1 {
            "one per address".to_string()
        } else {
            format!("{} per address", f.per_address_cap)
        };
        head += &format!(" ({} at {at})", thousands(f.address_capped.rows));
    }
    if rows < args.size {
        let group = crate::corpus::group_word(src.name());
        let why = if f.address_capped.rows < args.size as u64 && f.within_cap == f.address_capped.rows {
            "that is all there are".to_string()
        } else if f.per_country_cap < args.size {
            format!(
                "at most {} come from one {group} and {} from one country",
                thousands(f.per_source_cap as u64),
                thousands(f.per_country_cap as u64)
            )
        } else {
            format!("at most {} come from one {group}", thousands(f.per_source_cap as u64))
        };
        head += &format!(": fewer than the {} asked, as {why}", thousands(args.size as u64));
    }
    println!("{head}");
    println!("  {}", describe(&manifest));
    // Rows of untrusted sources are drawn like any other (they still test answering and
    // level); `report` sets their reference point aside.
    let untrusted = crate::corpus::untrusted(src.name());
    let aside = drawn.rows.iter().filter(|r| untrusted.iter().any(|u| u.source == r.source)).count();
    if aside > 0 {
        println!(
            "  {} rows whose reference point is not trusted (sources/{}/manifest.toml): \
             sent as usual, set aside from distances when scored",
            thousands(aside as u64),
            src.name()
        );
    }
    println!("\nbatch name:  {id}");
    Ok(id)
}

/// Whether the download a batch was drawn from is still here, unchanged.
fn aligned(data: &Data, m: &Manifest) -> &'static str {
    let path = data.downloads(&m.corpus, &m.snapshot).join(files::DOWNLOAD);
    let Ok(text) = std::fs::read_to_string(&path) else { return "no download" };
    let sha = text.parse::<toml::Table>().ok().and_then(|t| t.get("sha256").and_then(|v| v.as_str().map(String::from)));
    match sha {
        Some(s) if s == m.sha256 => "yes",
        Some(_) => "changed",
        None => "unknown",
    }
}

/// `addrbench batches`.
pub fn cmd_batches(data: &Data) -> Result<()> {
    let all = batch::list(data)?;
    if all.is_empty() {
        println!("no batches here yet ({})", data.batches().display());
        println!("\nnext:  addrbench sample all   (or one source: addrbench sample atp)");
        return Ok(());
    }
    let table: Vec<[String; 7]> = all
        .iter()
        .map(|m| {
            [
                m.id.clone(),
                m.corpus.clone(),
                m.snapshot.clone(),
                thousands(m.rows as u64),
                if m.countries.is_empty() { "all".into() } else { m.countries.join(",") },
                m.created.get(..10).unwrap_or(&m.created).to_string(),
                aligned(data, m).into(),
            ]
        })
        .collect();
    let head = ["id", "source", "snapshot", "rows", "countries", "created", "aligned"];
    let mut width = head.map(str::len);
    for r in &table {
        for (w, c) in width.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    let line = |cells: [&str; 7]| {
        let mut s = String::new();
        for (i, (c, w)) in cells.iter().zip(width).enumerate() {
            if i == 3 {
                s += &format!("{c:>w$}  ");
            } else {
                s += &format!("{c:<w$}  ");
            }
        }
        println!("{}", s.trim_end());
    };
    line(head);
    for r in &table {
        line(r.each_ref().map(String::as_str));
    }
    println!("\naligned: the download the batch was drawn from is here, unchanged (so it can be rebuilt)");
    println!("\nnext:  addrbench run <system> --base-url <url> --name {}", all[0].id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    /// A corpus held in memory.
    struct Fake(Vec<Row>);

    impl Source for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn title(&self) -> &'static str {
            "fake"
        }
        fn class(&self) -> &'static str {
            "open"
        }
        fn reference(&self) -> &'static str {
            "publisher"
        }
        fn fetch(&self, _: &Data, _: Option<&str>, _: Option<&Path>) -> Result<Snapshot> {
            unreachable!()
        }
        fn read(&self, _: &Snapshot, each: &(dyn Fn(Row) + Sync)) -> Result<ReadStats> {
            for r in &self.0 {
                each(r.clone());
            }
            let n = self.0.len() as u64;
            Ok(ReadStats { read: n, rows: n, ..Default::default() })
        }
    }

    fn row(i: usize, country: &str, source: &str, street: &str) -> Row {
        Row {
            id: format!("fake:{i}"),
            corpus: "fake".into(),
            source: source.into(),
            source_id: i.to_string(),
            name: None,
            street: street.into(),
            number: None,
            unit: None,
            city: Some("Town".into()),
            region: None,
            postcode: Some("1000".into()),
            country: Some(country.into()),
            full: None,
            lat: Some(1.0),
            lon: Some(1.0),
        }
    }

    /// The rule as written, straight from the rows: one row per source id (the lowest
    /// [`tie`]); the first `per_address` rows in key order at each address; then rows in key
    /// order, each taken unless its source, its country or the batch is full. A source counts
    /// across every country (`per_pair` counts it per country instead, as draws did before
    /// 2026-12-14). The rows taken, as JSON, in key order.
    fn rule(rows: &[Row], size: usize, caps: &Caps, seed: u64, per_pair: bool) -> Vec<String> {
        let cap = per_source_cap(size, caps.source_share);
        let country_cap = if caps.country_share < 1.0 { per_source_cap(size, caps.country_share) } else { size };
        let mut by_key: BTreeMap<u64, &Row> = BTreeMap::new();
        for r in rows {
            let k = sample_key(seed, "fake", &r.source_id);
            if by_key.get(&k).is_none_or(|old| tie(r) < tie(old)) {
                by_key.insert(k, r);
            }
        }
        let mut at = HashMap::<u64, usize>::new();
        let (mut by_source, mut by_country) = (HashMap::<String, usize>::new(), HashMap::<String, usize>::new());
        let mut out = Vec::new();
        for r in by_key.into_values() {
            if caps.per_address > 0 {
                let n = at.entry(address_key(r)).or_default();
                *n += 1;
                if *n > caps.per_address {
                    continue;
                }
            }
            let c = r.country.clone().unwrap();
            let s = if per_pair { format!("{c}\x1f{}", r.source) } else { r.source.clone() };
            if out.len() == size
                || by_source.get(&s).copied().unwrap_or(0) >= cap
                || by_country.get(&c).copied().unwrap_or(0) >= country_cap
            {
                continue;
            }
            *by_source.entry(s).or_default() += 1;
            *by_country.entry(c).or_default() += 1;
            out.push(serde_json::to_string(r).unwrap());
        }
        out
    }

    /// 3,000 rows over 8 countries, one of them most of the corpus; sources nested in a
    /// country ("CC/n") and sources that span countries (as ATP's spiders do); 500 streets a
    /// country, so addresses repeat; and 150 rows that reuse another row's source id in another
    /// country and source (as one ATP spider does).
    fn corpus() -> Vec<Row> {
        const COUNTRIES: [&str; 10] = ["US", "US", "US", "US", "TR", "ID", "JP", "DE", "GB", "IN"];
        let mut rows: Vec<Row> = (0..3000)
            .map(|i| {
                let h = sample_key(99, "gen", &i.to_string());
                let country = COUNTRIES[(h % 10) as usize];
                let source = if h.is_multiple_of(3) {
                    format!("brand{}", (h >> 8) % 7)
                } else {
                    format!("{country}/{}", (h >> 16) % 40)
                };
                row(i, country, &source, &format!("{} Main St", (h >> 24) % 500))
            })
            .collect();
        for i in 0..150 {
            let h = sample_key(98, "gen", &i.to_string());
            let mut r = row(3000 + i, COUNTRIES[(h % 10) as usize], "brand0", &format!("{} Side St", h % 50));
            r.source_id = (i * 13).to_string();
            r.id = format!("fake:{}", r.source_id);
            rows.push(r);
        }
        rows
    }

    #[test]
    fn country_and_source_caps_match_the_rule() {
        let rows = corpus();
        let src = Fake(rows.clone());
        let snap = Snapshot::default();
        let mut per_pair_differs = false;
        for (size, source_share, country_share, per_address) in [
            (100, 0.05, 0.2, 0),
            (300, 0.02, 0.3, 0),
            (50, 1.0, 0.1, 0),
            (1000, 0.01, 0.25, 0),
            (2500, 0.01, 0.05, 0),
            (200, 0.01, 1.0, 0),
            (300, 0.02, 0.3, 1),
            (1000, 0.02, 0.2, 1),
            (2000, 0.05, 0.15, 2),
            (3000, 1.0, 1.0, 1),
        ] {
            let caps = Caps { source_share, country_share, per_address };
            let d = draw_capped(&src, &snap, &Filter::default(), size, 7, &caps).unwrap();
            let got: Vec<String> = d.rows.iter().map(|r| serde_json::to_string(r).unwrap()).collect();
            let want = rule(&rows, size, &caps, 7, false);
            assert_eq!(got, want, "{caps:?} size {size}");
            per_pair_differs |= rule(&rows, size, &caps, 7, true) != want;
            assert_eq!(d.funnel.within_cap.min(size as u64), got.len() as u64, "{caps:?} size {size}");
            let (mut by_source, mut by_country) = (HashMap::<&str, usize>::new(), HashMap::<&str, usize>::new());
            let mut ids = BTreeSet::new();
            for r in &d.rows {
                *by_source.entry(&r.source).or_default() += 1;
                *by_country.entry(r.country.as_deref().unwrap()).or_default() += 1;
                assert!(ids.insert(&r.source_id), "source id {} twice", r.source_id);
            }
            let cap = d.funnel.per_source_cap;
            assert!(by_source.values().all(|n| *n <= cap), "{caps:?}: {by_source:?} over {cap}");
            let country_cap = d.funnel.per_country_cap;
            assert!(by_country.values().all(|n| *n <= country_cap), "{caps:?}: {by_country:?} over {country_cap}");
            assert_eq!(d.funnel.batch.largest_rows as usize, *by_source.values().max().unwrap());
            assert_eq!(d.funnel.batch_countries.largest_rows as usize, *by_country.values().max().unwrap());
        }
        // The limits bind: counted per country, the same sources would have given other batches.
        assert!(per_pair_differs);
    }

    #[test]
    fn a_source_id_in_two_countries_is_one_row_within_the_limit() {
        // Country A is full (2 of 2) before the id `d` comes, first from B, then from A. Draws
        // before 2026-12-14 let A's namesake replace B's without checking A: 3 rows from A.
        let mut rows = vec![row(1, "A", "s1", "5 X St"), row(2, "A", "s2", "6 X St")];
        for (country, street) in [("B", "9 Y St"), ("A", "1 Y St")] {
            let mut r = row(3, country, "s3", street);
            r.source_id = "d".into();
            rows.push(r);
        }
        let caps = Caps { source_share: 1.0, country_share: 0.2, per_address: 0 };
        for seed in 0..20 {
            let d =
                draw_capped(&Fake(rows.clone()), &Snapshot::default(), &Filter::default(), 10, seed, &caps).unwrap();
            let from_a = d.rows.iter().filter(|r| r.country.as_deref() == Some("A")).count();
            assert!(from_a <= 2, "seed {seed}: {from_a} rows from A");
            assert!(d.rows.iter().filter(|r| r.source_id == "d").count() <= 1);
            let got: Vec<String> = d.rows.iter().map(|r| serde_json::to_string(r).unwrap()).collect();
            assert_eq!(got, rule(&rows, 10, &caps, seed, false), "seed {seed}");
        }
    }

    #[test]
    fn per_address_keeps_the_first_in_seed_order() {
        // 40 rows at 4 addresses (written differently: case and punctuation do not count).
        let rows: Vec<Row> = (0..40)
            .map(|i| {
                let street = ["1 Main St", "1 MAIN ST.", "2 Main St", "3 Oak Rd", "4 Elm Ave"][i % 5];
                row(i, "IN", "fake", street)
            })
            .collect();
        let src = Fake(rows.clone());
        for n in [1, 3] {
            let caps = Caps { source_share: 1.0, country_share: 1.0, per_address: n };
            let d = draw_capped(&src, &Snapshot::default(), &Filter::default(), 100, 3, &caps).unwrap();
            assert_eq!(d.rows.len(), 4 * n);
            assert_eq!(d.funnel.address_capped.rows, 4 * n as u64);
            assert_eq!(d.funnel.eligible.rows, 40);
            let mut by_address: HashMap<u64, Vec<u64>> = HashMap::new();
            for r in &rows {
                by_address.entry(address_key(r)).or_default().push(sample_key(3, "fake", &r.source_id));
            }
            for r in &d.rows {
                let keys = by_address.get_mut(&address_key(r)).unwrap();
                keys.sort();
                assert!(keys[..n].contains(&sample_key(3, "fake", &r.source_id)), "not among the first {n}");
            }
        }
        assert_eq!(address_key(&rows[0]), address_key(&rows[1]));
        assert_ne!(address_key(&rows[0]), address_key(&rows[2]));
    }

    fn sample_args(line: &str) -> SampleArgs {
        use clap::Parser;
        let argv = std::iter::once("addrbench").chain(line.split_whitespace());
        match crate::cli::Cli::try_parse_from(argv).unwrap().command {
            crate::cli::Command::Sample(a) => a,
            other => panic!("{other:?}"),
        }
    }

    fn caps_of(line: &str, corpus: CorpusName) -> Caps {
        let a = sample_args(line);
        let countries = check_args(&a, corpus).unwrap();
        caps(corpus::source(corpus), &a, &countries)
    }

    #[test]
    fn one_rule_for_every_corpus() {
        use CorpusName::*;
        // (corpus, sources are groups, country limit when worldwide)
        for (c, grouped, country_share) in [
            (Atp, true, 0.05),
            (Fsq, true, 0.05),
            (Lei, false, 0.05),
            (Openalex, true, 0.05),
            (Uspto, false, 0.05),
            (Uls, false, 1.0),
            (Ppp, false, 1.0),
        ] {
            let name = c.as_str();
            let source_share = if grouped { 0.01 } else { 1.0 };
            let want = Caps { source_share, country_share, per_address: 1 };
            assert_eq!(caps_of(&format!("sample {name}"), c), want, "{name}");
            // With --country (any list) there is no country limit by default.
            for country in ["US", "US,CA,MX"] {
                let got = caps_of(&format!("sample {name} --country {country}"), c);
                assert_eq!(got, Caps { country_share: 1.0, ..want }, "{name} --country {country}");
            }
            // An option given always wins.
            let got = caps_of(&format!("sample {name} --country DE --max-country-share 0.2 --max-per-address 0"), c);
            assert_eq!((got.country_share, got.per_address), (0.2, 0), "{name}");
            assert_eq!(caps_of(&format!("sample {name} --max-country-share 1"), c).country_share, 1.0);
            // The command written into the manifest carries every limit used, defaults included.
            let a = sample_args(&format!("sample {name}"));
            assert_eq!(
                a.canonical(c, "S", &want),
                format!(
                    "addrbench sample {name} --snapshot S --seed 1 --size 50000 --max-source-share {source_share} \
                     --max-country-share {country_share} --max-per-address 1"
                )
            );
        }
    }

    #[test]
    fn sample_all_refuses_one_corpus_options_and_ids_here_already() {
        let root = std::env::temp_dir().join(format!("addrbench-sample-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = Data::new(Some(&root));
        for opt in ["--name mine", "--country US", "--snapshot 2026-12-05", "--from x.zip", "--all-rows"] {
            let err = cmd(&data, &sample_args(&format!("sample all {opt}"))).unwrap_err().to_string();
            let flag = opt.split(' ').next().unwrap();
            assert!(err.contains(flag) && err.contains("addrbench sample <source>"), "{opt}: {err}");
        }
        // One id of the seven already here: refused before anything is fetched or drawn.
        let m = Manifest {
            id: "lei-50k".into(),
            corpus: "lei".into(),
            rows: 1,
            created: "then".into(),
            ..Default::default()
        };
        batch::write(&data, &m, &[row(1, "DE", "lei", "1 Hauptstraße")]).unwrap();
        let err = cmd(&data, &sample_args("sample all")).unwrap_err().to_string();
        assert!(err.contains("lei-50k (made then)") && err.contains("Nothing was drawn"), "{err}");
        assert!(!root.join("downloads").exists());
        assert_eq!(batch::list(&data).unwrap().len(), 1);
        // `all` is for `sample` only.
        use clap::Parser;
        assert!(crate::cli::Cli::try_parse_from(["addrbench", "fetch", "all"]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
