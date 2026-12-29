//! Scoring: answers files in, [`Report`] out. Never talks to a geocoder.
//!
//! For each batch, every run directory under `runs/<batch>/` is read: `run.toml` (optional: an
//! answers file dropped in by hand is scored under its directory's name),
//! `answers.jsonl` and `speed.json`. Definitions are in `docs/methodology.md` and the doc
//! comments of [`crate::report::schema`].

mod accuracy;
mod agreement;
mod blocks;
pub mod compare;
#[cfg(test)]
mod legacy;
mod other_house;
mod speed;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::answer::{Level, Outcome, RunMeta, SpeedFile};
use crate::batch::{self, Manifest};
use crate::machine::Machine;
use crate::paths::{Data, files};
use crate::report::schema::{
    Accuracy, BatchInfo, CountryAccuracy, CountryCounts, CountryRows, ExampleRow, Latency, Miss, MissFile, PairedForms,
    Report, RunInfo, SCHEMA, SetAside, SpeedRate, SpeedSummary, SystemInfo,
};
use crate::row::{Form, Row, in_the_address, norm_number};
use crate::util;
use other_house::{Answered, OtherHouse, other_house};

/// Rows shown of each open batch.
const EXAMPLE_ROWS: usize = 8;

/// Only read scoring fields and optional legacy country codes.
#[derive(Deserialize)]
struct LiteAnswer<'a> {
    #[serde(borrow)]
    id: Text<'a>,
    form: Form,
    outcome: Outcome,
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
    #[serde(default)]
    level: Option<Level>,
    #[serde(default, borrow)]
    number: Option<Text<'a>>,
    #[serde(default, borrow)]
    cfg: Option<Text<'a>>,
    #[serde(default, borrow)]
    country: Option<Text<'a>>,
    #[serde(default, borrow)]
    label: Option<Text<'a>>,
    /// Read only where needed: an older run's country code, a Japanese number's chōme.
    #[serde(default, borrow)]
    raw: Option<&'a serde_json::value::RawValue>,
    #[serde(default)]
    mutation: Option<crate::answer::Mutation>,
    #[serde(default)]
    ms: f64,
}

// Read only country codes from older raw response objects.
#[derive(Deserialize)]
struct RawCountry {
    #[serde(default, rename = "properties.countrycode")]
    photon: Option<String>,
    #[serde(default, rename = "properties.country_a")]
    pelias: Option<String>,
    #[serde(default, rename = "address.country_code")]
    nominatim: Option<String>,
    #[serde(default, rename = "components.country")]
    components: Option<String>,
}
impl RawCountry {
    fn code(&self) -> Option<&'static str> {
        [&self.components, &self.nominatim, &self.photon, &self.pelias]
            .into_iter()
            .find_map(|s| crate::country::code(s.as_deref()?))
    }
}

/// A JSON string borrowed from the line it was read from, or owned when it held an escape.
pub(crate) struct Text<'a>(pub Cow<'a, str>);

impl std::ops::Deref for Text<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Text<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Text<'a>, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Cow<'de, str>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string")
            }
            fn visit_borrowed_str<E>(self, v: &'de str) -> std::result::Result<Cow<'de, str>, E> {
                Ok(Cow::Borrowed(v))
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<Cow<'de, str>, E> {
                Ok(Cow::Owned(v.to_owned()))
            }
            fn visit_string<E>(self, v: String) -> std::result::Result<Cow<'de, str>, E> {
                Ok(Cow::Owned(v))
            }
        }
        d.deserialize_str(V).map(Text)
    }
}

/// One answer, placed against its row.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cell {
    pub outcome: Outcome,
    pub point: Option<(f64, f64)>,
    pub level: Option<Level>,
    pub ms: f64,
    /// The answer's house number against the one sent: `None` when the answer carries none.
    pub same_number: Option<bool>,
    /// The answer's house number cannot be compared: it carries none, or the address has none.
    pub unchecked: bool,
    /// A house answer that is clearly not the house asked for, and why.
    pub other_house: Option<OtherHouse>,
    /// Not the same number, but its leading parts: a Japanese chōme and block without the
    /// building ([`blocks`]).
    pub block_number: bool,
    pub country: Option<&'static str>,
    pub mutation_from_field: Option<bool>,
    /// Where the answer's line starts in answers.jsonl.
    pub at: u64,
}

impl Cell {
    pub fn answered(&self) -> bool {
        self.outcome == Outcome::Match
    }
    pub fn wrong_country(&self, row: &Row) -> Option<bool> {
        if !self.answered() || !crate::corpus::country_scored(&row.corpus) {
            return None;
        }
        Some(self.country? != crate::country::code(row.country.as_deref()?)?)
    }
    /// Claims house level, with any number.
    pub fn house(&self) -> bool {
        self.answered() && self.level.is_some_and(Level::is_house)
    }
    /// A house answer that is not clearly another house.
    pub fn house_match(&self) -> bool {
        self.house() && self.other_house.is_none()
    }
}

/// One geocoder's run directory on one batch.
pub(crate) struct SystemRun {
    pub info: SystemInfo,
    pub dir: PathBuf,
    /// Per form, one slot per batch row (the last answer wins when a resumed run repeated one).
    pub answers: Vec<(Form, Vec<Option<Cell>>)>,
    pub speed: Option<SpeedFile>,
    expected_cfg: Option<String>,
}

impl SystemRun {
    pub fn form(&self, form: Form) -> Option<&[Option<Cell>]> {
        self.answers.iter().find(|(f, _)| *f == form).map(|(_, v)| v.as_slice())
    }
    /// The form the headline figures use: the one-line form, else the first form sent.
    pub fn primary(&self) -> Option<(Form, &[Option<Cell>])> {
        self.form(Form::Line).map(|v| (Form::Line, v)).or_else(|| self.answers.first().map(|(f, v)| (*f, v.as_slice())))
    }
    pub fn covers(&self, row: &Row) -> bool {
        let c = &self.info.countries;
        c.is_empty() || row.country.as_deref().is_some_and(|rc| c.iter().any(|k| k.eq_ignore_ascii_case(rc)))
    }
}

/// Score every run directory of the batches (only `systems`, when given).
///
/// One batch at a time. Within a batch, each geocoder's answers file is read line by line into
/// one slot per row and form, scored, and let go: only its house-level points in the line form
/// are kept, for agreement. Runs are scored on up to [`util::threads`] threads, so memory is the
/// batch's rows and a few runs at a time, however many systems there are.
pub fn build(data: &Data, batches: &[String], systems: &[String], command: &str) -> Result<Report> {
    let mut report =
        Report { schema: SCHEMA, tool: crate::TOOL_VERSION.to_string(), run: util::today(), ..Report::default() };
    let mut machine: Option<Machine> = None;
    if !systems.is_empty() {
        for id in batches {
            batch::load_manifest(data, id)?;
        }
        ensure_runs(data, batches, systems)?;
    }
    // Accuracy-run times per system, in the primary form, over every batch.
    let mut times: Vec<(String, Vec<f64>)> = Vec::new();

    for id in batches {
        let (manifest, rows) = batch::load(data, id)?;
        report.batches.push(batch_info(&manifest, &rows));
        report.commands.push(manifest.command.clone());

        let digest = crate::identity::batch_hash(&manifest, &rows)?;
        let mut runs = Vec::new();
        for (name, dir) in run_dirs(&data.runs_of(id), systems)? {
            let meta = read_meta(&dir)?;
            if let Some(m) = &meta {
                report.commands.extend(m.commands.iter().cloned());
                if machine.is_none() {
                    machine = m.machine.clone();
                }
            }
            let mut info = system_info(&name, meta.as_ref());
            info.declared = crate::disclosure::load(&dir)?;
            if info.version.is_none() {
                info.version = info.declared.as_ref().and_then(|d| d.version.clone());
            }
            if let Some(prev) = report.systems.iter().find(|s| s.name == info.name) {
                anyhow::ensure!(
                    prev.version == info.version && prev.config_hash == info.config_hash,
                    "mixed versions or configurations for {} across batches",
                    info.name
                );
            }
            match report.systems.iter_mut().find(|s| s.name == info.name) {
                None => report.systems.push(info.clone()),
                // The first batch with a disclosure file gives the system's declared figures.
                Some(s) if s.declared.is_none() && info.declared.is_some() => {
                    s.declared = info.declared.clone();
                    s.version = s.version.take().or_else(|| info.version.clone());
                }
                Some(_) => {}
            }
            if let Some(m) = meta.as_ref().filter(|_| dir.join(files::ANSWERS).is_file()) {
                report.runs.push(run_info(id, &info.name, m));
            }
            let speed = read_speed(&dir)?;
            if let Some(s) = &speed {
                report.commands.push(s.command.clone());
                if machine.is_none() {
                    machine = s.machine.clone();
                }
            }
            let expected_cfg = verify(&dir, meta.as_ref(), &digest)?;
            if let Some(s) = &speed
                && expected_cfg.is_some()
            {
                anyhow::ensure!(s.config_hash == info.config_hash, "speed configuration mismatch in {}", dir.display());
            }
            runs.push(SystemRun { info, dir, answers: Vec::new(), speed, expected_cfg });
        }

        let index = row_index(&rows);
        let scored = score_runs(&manifest, &rows, &index, &mut runs);
        let mut points = Vec::new();
        for s in scored? {
            report.accuracy.extend(s.accuracy);
            report.by_country.extend(s.by_country);
            report.country_counts.extend(s.country_counts);
            report.paired_forms.extend(s.paired_forms);
            report.misses.extend(s.misses);
            report.miss_files.extend(s.miss_file);
            if batches.len() > 1 && !s.times.is_empty() {
                match times.iter_mut().find(|(name, _)| *name == s.system) {
                    Some((_, all)) => all.extend(s.times),
                    None => times.push((s.system, s.times)),
                }
            }
            report.speed.extend(s.speed);
            report.speed_summary.extend(s.summary);
            points.push(s.points);
        }
        report.agreement.extend(agreement::score(&manifest, &runs, &points));
        report.agreement_counts.extend(agreement::by_country(&manifest, &rows, &runs, &points));
    }

    report.latency = times.into_iter().map(|(system, ms)| latency(system, ms)).collect();
    report.commands.push(command.to_string());
    let mut seen = BTreeSet::new();
    report.commands.retain(|c| !c.trim().is_empty() && seen.insert(c.clone()));
    report.machine = machine.unwrap_or_else(|| Machine::detect(&data.root));
    Ok(report)
}

/// Each row id's place in the batch (the last place, should an id repeat).
pub(crate) fn row_index(rows: &[Row]) -> HashMap<&str, usize> {
    rows.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect()
}

/// One geocoder run's figures on one batch, in report order.
struct Scored {
    system: String,
    accuracy: Vec<Accuracy>,
    by_country: Vec<CountryAccuracy>,
    country_counts: Vec<CountryCounts>,
    paired_forms: Option<PairedForms>,
    /// Request times in the primary form.
    times: Vec<f64>,
    /// Example misses, and the size of the full list (open corpora only).
    misses: Vec<Miss>,
    miss_file: Option<MissFile>,
    speed: Vec<SpeedRate>,
    summary: Option<SpeedSummary>,
    /// Per row, the house-level point of the line form, for agreement.
    points: Vec<Option<(f64, f64)>>,
}

/// Every run of the batch, a few at a time; the figures in run order.
fn score_runs(
    manifest: &Manifest,
    rows: &[Row],
    index: &HashMap<&str, usize>,
    runs: &mut [SystemRun],
) -> Result<Vec<Scored>> {
    let runs: Vec<&mut SystemRun> = runs.iter_mut().collect();
    util::par_map(runs, util::threads(), |run| score_run(manifest, rows, index, run)).into_iter().collect()
}

/// One run: its answers read, every figure of it, its misses.jsonl written; then its answers
/// are let go.
fn score_run(manifest: &Manifest, rows: &[Row], index: &HashMap<&str, usize>, run: &mut SystemRun) -> Result<Scored> {
    run.answers = read_answers(&run.dir, manifest, rows, index, run.expected_cfg.as_deref())?;
    let primary = run.primary().map(|(f, _)| f);
    let mut primary_latency = (None, None);
    let mut accuracy = Vec::new();
    for (form, cells) in &run.answers {
        let acc = accuracy::accuracy(manifest, rows, run, *form, cells);
        if Some(*form) == primary {
            primary_latency = (acc.latency_p50_ms, acc.latency_p99_ms);
        }
        accuracy.push(acc);
    }
    let (by_country, country_counts) = accuracy::by_country(manifest, rows, run);
    let paired_forms = accuracy::paired_forms(manifest, rows, run);
    let times = run.primary().map_or_else(Vec::new, |(_, cells)| {
        rows.iter().zip(cells).filter(|(row, _)| run.covers(row)).filter_map(|(_, c)| Some((*c)?.ms)).collect()
    });

    // Every miss to misses.jsonl as it is found; a few of them, of an open corpus only (never a
    // fetch-only row), for the report, with the place returned read back from the answers.
    let (mut misses, mut miss_file) = (Vec::new(), None);
    if !run.answers.is_empty() {
        let writing = || format!("writing misses for {}", run.info.name);
        let (answers, path) = (run.dir.join(files::ANSWERS), run.dir.join(files::MISSES));
        let mut sampler = accuracy::Sampler::default();
        let mut w = util::JsonlWriter::create(&path).with_context(writing)?;
        accuracy::misses(manifest, rows, run, |m, cell| {
            if manifest.is_open() && sampler.take(&m) {
                let returned =
                    if cell.answered() { util::read_line_at::<Returned>(&answers, cell.at)?.label } else { None };
                misses.push(Miss { returned, ..m.clone() });
            }
            w.write(&m)
        })
        .with_context(writing)?;
        let written = w.finish().with_context(writing)?;
        if manifest.is_open() && written > 0 {
            let bytes = std::fs::metadata(&path).with_context(writing)?.len();
            let (batch, system) = (manifest.id.clone(), run.info.name.clone());
            miss_file = Some(MissFile { batch, system, rows: written, bytes, file: None });
        }
    }

    let (speed, summary) = speed::score(manifest, run, primary_latency);
    let points = agreement::house_points(run, rows.len());
    run.answers = Vec::new();
    let system = run.info.name.clone();
    Ok(Scored {
        system,
        accuracy,
        by_country,
        country_counts,
        paired_forms,
        times,
        misses,
        miss_file,
        speed,
        summary,
        points,
    })
}

/// The part of an answer read back for an example miss.
#[derive(Deserialize)]
struct Returned {
    #[serde(default)]
    label: Option<String>,
}

fn latency(system: String, mut ms: Vec<f64>) -> Latency {
    ms.sort_by(f64::total_cmp);
    let at = |p| enough(ms.len() as u64).then(|| util::percentile(&ms, p)).flatten();
    Latency { system, requests: ms.len() as u64, p50_ms: at(50.0), p90_ms: at(90.0), p99_ms: at(99.0) }
}

fn run_info(batch: &str, system: &str, m: &RunMeta) -> RunInfo {
    // Runs made before run.toml recorded it: the last `run` command's option, if it had one.
    let given = || {
        let last = m.commands.iter().rfind(|c| c.starts_with("addrbench run "))?;
        last.split(" --concurrency ").nth(1)?.split(' ').next()?.parse().ok()
    };
    RunInfo {
        batch: batch.to_string(),
        system: system.to_string(),
        started: m.started.clone(),
        finished: m.finished.clone(),
        concurrency: m.concurrency.or_else(given),
    }
}

fn batch_info(m: &Manifest, rows: &[Row]) -> BatchInfo {
    let mut set_aside: Vec<SetAside> = crate::corpus::untrusted(&m.corpus)
        .iter()
        .map(|u| SetAside { source: u.source.clone(), rows: 0, reason: u.reason.clone(), listed: u.listed.clone() })
        .collect();
    if m.has_reference() && !set_aside.is_empty() {
        for row in rows.iter().filter(|r| r.reference().is_some()) {
            if let Some(s) = set_aside.iter_mut().find(|s| s.source == row.source) {
                s.rows += 1;
            }
        }
    }
    set_aside.retain(|s| s.rows > 0);
    let mut per_country: HashMap<&str, u64> = HashMap::new();
    for row in rows {
        *per_country.entry(row.country.as_deref().unwrap_or("")).or_default() += 1;
    }
    let mut country_rows: Vec<CountryRows> =
        per_country.into_iter().map(|(country, rows)| CountryRows { country: country.to_string(), rows }).collect();
    country_rows.sort_by(|a, b| b.rows.cmp(&a.rows).then_with(|| a.country.cmp(&b.country)));
    let shown = rows.iter().filter(|r| m.is_open() && !self::set_aside(m, r)).take(EXAMPLE_ROWS);
    let examples = shown
        .map(|r| ExampleRow {
            address: if r.street.is_empty() { r.full.clone().unwrap_or_default() } else { r.street.clone() },
            city: r.city.clone(),
            postcode: r.postcode.clone(),
            country: r.country.clone(),
            lat: r.lat,
            lon: r.lon,
        })
        .collect();
    BatchInfo {
        id: m.id.clone(),
        corpus: m.corpus.clone(),
        title: corpus_title(&m.corpus).to_string(),
        class: m.class.clone(),
        snapshot: m.snapshot.clone(),
        seed: m.seed,
        rows: m.rows,
        size: m.size,
        countries: m.countries.clone(),
        named_only: m.named_only,
        max_source_share: m.max_source_share,
        max_country_share: m.max_country_share,
        max_per_address: m.max_per_address,
        sources: m.sources,
        largest_source: m.largest_source.clone(),
        largest_share: m.largest_share,
        reference: m.reference.clone(),
        command: m.command.clone(),
        set_aside,
        country_rows,
        examples,
    }
}

/// Whether the row's reference point is set aside: its source is listed as untrusted in the
/// corpus manifest ([`crate::corpus::untrusted`]).
pub(crate) fn set_aside(manifest: &Manifest, row: &Row) -> bool {
    crate::corpus::untrusted(&manifest.corpus).iter().any(|u| u.source == row.source)
}

/// The reference point every distance is measured to: none when the corpus has none, the row
/// lacks one, or its source is set aside. Never swapped back or otherwise repaired.
pub(crate) fn reference(manifest: &Manifest, row: &Row) -> Option<(f64, f64)> {
    if !manifest.has_reference() || set_aside(manifest, row) {
        return None;
    }
    row.reference()
}

fn corpus_title(corpus: &str) -> &str {
    match corpus {
        "atp" => "All The Places",
        "uls" => "FCC amateur radio licensees",
        "ppp" => "SBA Paycheck Protection Program borrowers",
        "fsq" => "Foursquare Open Source Places",
        "lei" => "GLEIF LEI legal entities (headquarters)",
        "openalex" => "OpenAlex affiliation addresses",
        "uspto" => "USPTO trademark owners",
        other => other,
    }
}

/// Run directories of a batch, by name, filtered by `systems` when given.
pub(crate) fn run_dirs(root: &Path, systems: &[String]) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir(root) else { return Ok(out) };
    for entry in dir.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !systems.is_empty() && !systems.contains(&name) {
            continue;
        }
        let has_any = [files::RUN, files::ANSWERS, files::SPEED].iter().any(|f| path.join(f).is_file());
        if has_any {
            out.push((name, path));
        }
    }
    out.sort();
    Ok(out)
}

/// Fails when a run asked for by label is on none of the batches, naming the runs that are.
pub(crate) fn ensure_runs(data: &Data, batches: &[String], labels: &[String]) -> Result<()> {
    let mut have: Vec<String> = Vec::new();
    for id in batches {
        have.extend(run_dirs(&data.runs_of(id), &[])?.into_iter().map(|(name, _)| name));
    }
    have.sort();
    have.dedup();
    for label in labels {
        if !have.contains(label) {
            let there = if have.is_empty() { "none".to_string() } else { have.join(", ") };
            anyhow::bail!("no run labelled {label} on {}. Runs there: {there}", batches.join(", "));
        }
    }
    Ok(())
}

pub(crate) fn read_meta(dir: &Path) -> Result<Option<RunMeta>> {
    let path = dir.join(files::RUN);
    if !path.try_exists()? {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)?;
    Ok(Some(toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?))
}

fn read_speed(dir: &Path) -> Result<Option<SpeedFile>> {
    let path = dir.join(files::SPEED);
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(None) };
    Ok(Some(serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?))
}

fn system_info(name: &str, meta: Option<&RunMeta>) -> SystemInfo {
    match meta {
        Some(m) => SystemInfo {
            name: if m.system.is_empty() { name.to_string() } else { m.system.clone() },
            version: m.version.clone(),
            hosting: m.hosting.clone(),
            countries: m.countries.clone(),
            config_hash: m.config_hash.clone(),
            adapter: m.adapter.clone(),
            declared: None,
        },
        // An answers file dropped in by hand: the directory's name.
        None => SystemInfo {
            name: name.to_string(),
            hosting: "self".into(),
            adapter: "answers file".into(),
            ..SystemInfo::default()
        },
    }
}

fn verify(dir: &Path, meta: Option<&RunMeta>, digest: &str) -> Result<Option<String>> {
    if let Some(m) = meta
        && let Some(id) = &m.identity
    {
        id.check(digest, &m.config_hash, m.version.as_deref())
            .with_context(|| format!("incompatible run {}", dir.display()))?;
        return Ok(Some(id.hash()));
    }
    if dir.join(files::ANSWERS).is_file() {
        eprintln!(
            "warning: {} has unverified legacy inputs. Re-run made-up numbers before drawing conclusions.",
            dir.display()
        );
    }
    Ok(None)
}

/// answers.jsonl placed against the batch rows, per form in [`Form::ALL`] order. Read a line at
/// a time; only the [`Cell`]s are kept.
fn read_answers(
    dir: &Path,
    manifest: &Manifest,
    rows: &[Row],
    index: &HashMap<&str, usize>,
    expected: Option<&str>,
) -> Result<Vec<(Form, Vec<Option<Cell>>)>> {
    let path = dir.join(files::ANSWERS);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let mut legacy_cfg: Option<String> = None;
    let mut by_form: Vec<(Form, Vec<Option<Cell>>)> = Vec::new();
    util::for_each_line(&path, |at, line| {
        let a: LiteAnswer = serde_json::from_str(line)?;
        if let Some(cfg) = expected {
            anyhow::ensure!(a.cfg.as_deref() == Some(cfg), "answer identity mismatch in {}", dir.display());
            anyhow::ensure!(index.contains_key(&*a.id), "answer outside verified batch");
        } else if let Some(cfg) = a.cfg.as_deref() {
            let first = legacy_cfg.get_or_insert_with(|| cfg.to_owned());
            anyhow::ensure!(first == cfg, "mixed answer configurations in {}", dir.display());
        }
        let Some(&i) = index.get(&*a.id) else { return Ok(()) };
        if expected.is_some() && a.form == Form::MadeUpNumber {
            anyhow::ensure!(
                a.mutation.is_some() && rows[i].mutation() == a.mutation,
                "missing or changed mutation in {}",
                dir.display()
            );
        }
        let slot = match by_form.iter().position(|(f, _)| *f == a.form) {
            Some(p) => p,
            None => {
                by_form.push((a.form, vec![None; rows.len()]));
                by_form.len() - 1
            }
        };
        let point = match (a.lat, a.lon) {
            (Some(lat), Some(lon)) if lat.is_finite() && lon.is_finite() => Some((lat, lon)),
            _ => None,
        };
        let sent = match a.form {
            Form::MadeUpNumber => a.mutation.as_ref().map(|m| m.sent.as_str()),
            _ => rows[i].number(),
        };
        let numbers = sent.zip(a.number.as_deref());
        let same_number = numbers.map(|(sent, got)| norm_number(sent) == norm_number(got));
        // A Japanese number read by its parts, its chōme looked for in all of the answer's text.
        let mut same_number = same_number;
        let mut block_number = false;
        if same_number == Some(false)
            && a.form != Form::MadeUpNumber
            && rows[i].country.as_deref() == Some("JP")
            && let (Some(sent), Some(got)) = (rows[i].number(), a.number.as_deref())
        {
            let mut texts: Vec<String> = a.label.as_deref().map(str::to_owned).into_iter().collect();
            if let Some(raw) = a.raw.and_then(|r| serde_json::from_str(r.get()).ok()) {
                blocks::texts(&raw, &mut texts);
            }
            match blocks::compare(sent, &rows[i].street, got, texts.iter().map(String::as_str)) {
                Some(blocks::Parts::Same) => same_number = Some(true),
                Some(blocks::Parts::Block) => block_number = true,
                None => {}
            }
        }
        let country = a
            .country
            .as_deref()
            .and_then(crate::country::code)
            .or_else(|| serde_json::from_str::<RawCountry>(a.raw?.get()).ok()?.code());
        let found = || a.number.as_deref().and_then(|got| in_the_address(&rows[i], got));
        let unchecked = same_number.is_none() && found().is_none();
        let is_house = a.form != Form::MadeUpNumber && a.level.is_some_and(Level::is_house);
        let other_house = is_house
            .then(|| Answered {
                number: a.number.as_deref(),
                country,
                label: a.label.as_deref(),
                raw: a.raw.map(|r| r.get()),
                same_number: same_number == Some(true) || block_number,
                distance: reference(manifest, &rows[i]).zip(point).map(|(p, q)| util::haversine_m(p, q)),
            })
            .and_then(|house| other_house(&rows[i], &house));
        by_form[slot].1[i] = Some(Cell {
            outcome: a.outcome,
            point,
            level: a.level,
            ms: a.ms,
            same_number,
            unchecked,
            other_house,
            block_number,
            country,
            mutation_from_field: a.mutation.map(|m| m.from_field),
            at,
        });
        Ok(())
    })?;
    by_form.sort_by_key(|(f, _)| *f);
    Ok(by_form)
}

/// Nearest-rank percentile of unsorted values.
pub(crate) fn percentile(mut values: Vec<f64>, p: f64) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    util::percentile(&values, p)
}

pub(crate) fn share(n: u64, of: u64) -> f64 {
    if of == 0 { 0.0 } else { n as f64 / of as f64 }
}

/// A figure is given only for a group of at least MIN_GROUP rows.
pub(crate) fn enough(n: u64) -> bool {
    n >= crate::thresholds::MIN_GROUP as u64
}

pub(crate) fn miss(manifest: &Manifest, run: &SystemRun, row: &Row, cell: &Cell, distance: Option<f64>) -> Miss {
    Miss {
        batch: manifest.id.clone(),
        system: run.info.name.clone(),
        id: row.id.clone(),
        line: row.line(true),
        outcome: cell.outcome.as_str().to_string(),
        level: cell.answered().then(|| cell.level.unwrap_or(Level::Unknown).as_str().to_string()),
        distance_m: distance,
        country: row.country.clone(),
        problem: match distance {
            _ if !cell.answered() => "no_answer",
            _ if cell.wrong_country(row) == Some(true) => "wrong_country",
            Some(d) if d <= 10_000.0 => "over_100m",
            _ => "over_10km",
        }
        .to_string(),
        returned: None,
    }
}
