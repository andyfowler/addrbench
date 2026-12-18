//! The accuracy run: `addrbench run` -> `runs/<batch>/<system>/answers.jsonl` and `run.toml`.
//!
//! Each row of each batch is sent in each form, one answer line per (row, form), appended as it
//! comes so a stopped run resumes where it left off. Rows outside the adapter's countries are
//! not sent. Progress goes to stderr and never shows a row, an address or a URL.
//!
//! Every query that gets no answer (no match, an error, a timeout) is also written, exactly as
//! sent, to `failures.jsonl` beside the answers: the local record for looking into why. It holds
//! addresses, so it stays on this machine: `export` leaves it out.

use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::adapter::Adapter;
use crate::adapter::command::Process;
use crate::adapter::http::{self, Engine, SendError};
use crate::answer::{Answer, Failure, Outcome, RunMeta};
use crate::batch;
use crate::cli::RunArgs;
use crate::identity::{self, Identity};
use crate::machine::Machine;
use crate::paths::{Data, files};
use crate::perf::{self, Tally};
use crate::row::{Form, Row};
use crate::util::{self, pct, thousands};

/// Connection failures are retried this many times, with these pauses, before the run stops.
const CONNECT_RETRIES: [u64; 3] = [200, 1_000, 3_000];

pub fn cmd(data: &Data, args: &RunArgs) -> Result<()> {
    let adapter = Adapter::load(&args.target.system, args.target.adapter.as_deref())?;
    let system = run_name(&args.target, &adapter, args.country_hint)?;
    let use_http = adapter.file.geocode.is_some();
    let base = args.target.base_url.as_deref().map(|b| b.trim().trim_end_matches('/').to_string());
    if use_http && base.is_none() && http::needs_base(&adapter) {
        let hint = http::usual_base(&adapter)
            .map(|b| format!(" (the usual one for {}: {b})", adapter.file.name))
            .unwrap_or_else(|| ", e.g. --base-url http://localhost:8080".into());
        bail!("--base-url is required: where {} listens{hint}", adapter.file.name);
    }
    let cfg = adapter.config_hash(base.as_deref(), args.country_hint);
    if let Some(d) = &args.disclosure {
        crate::disclosure::read(d)?;
    }

    // Forms: as asked, in the standard order, less those the adapter cannot send.
    let offered = http::forms_offered(&adapter);
    let mut forms: Vec<Form> = Form::ALL.into_iter().filter(|f| args.forms.contains(f)).collect();
    let unsent: Vec<Form> = forms.iter().copied().filter(|f| !offered.contains(f)).collect();
    if unsent.contains(&Form::Fielded) {
        println!("{} takes one line only: the fielded form is not sent.", adapter.file.name);
    }
    if let Some(f) = unsent.iter().find(|f| **f != Form::Fielded) {
        println!("{} has no request for the {f} form: it is not sent.", adapter.file.name);
    }
    forms.retain(|f| offered.contains(f));
    if forms.is_empty() {
        bail!("none of the forms asked for ({}) can be sent to {}", join_forms(&args.forms), adapter.file.name);
    }

    let engine = if use_http {
        Some(Engine::new(&adapter, base.as_deref().unwrap_or(""))?.with_country_hint(args.country_hint))
    } else {
        None
    };
    let concurrency = args.concurrency.unwrap_or(adapter.file.limits.concurrency).max(1);
    let ctx = Ctx {
        data,
        args,
        adapter: &adapter,
        system: &system,
        base: base.as_deref(),
        cfg: &cfg,
        forms: &forms,
        engine: engine.as_ref(),
        concurrency,
    };
    for id in &args.target.batch {
        run_batch(&ctx, id)?;
    }

    let batches = if args.target.batch == crate::batch::standard() {
        String::new()
    } else {
        format!(" --name {}", args.target.batch.join(","))
    };
    println!();
    println!("next:  addrbench report{batches}");
    if adapter.is_remote() {
        println!("       ({} is a remote public service: it gets no speed run)", adapter.file.name);
    } else if use_http {
        let mut target = args.target.system.clone();
        if let Some(a) = &args.target.adapter {
            target += &format!(" --adapter {}", a.display());
        }
        if let Some(b) = &base {
            target += &format!(" --base-url {b}");
        }
        if let Some(l) = &args.target.label {
            target += &format!(" --label {l}");
        }
        let hint = if args.country_hint { " --country-hint" } else { "" };
        println!("       optional, before it:  addrbench speed {target} --name {}{hint}", args.target.batch.join(","));
    }
    Ok(())
}

/// The name a run's results are kept under, in `runs/<batch>/`: `--label`, else the geocoder as
/// typed (the name inside the file, for an adapter file given by path), with `+country` added
/// under `--country-hint`. `run` and `speed` share it, so both write to the same run.
pub fn run_name(target: &crate::cli::Target, adapter: &Adapter, country_hint: bool) -> Result<String> {
    let name = match &target.label {
        Some(label) => {
            let ok = !label.is_empty()
                && !label.starts_with('.')
                && !label.chars().any(|c| c == '/' || c == '\\' || c.is_whitespace() || c.is_control());
            anyhow::ensure!(ok, "--label {label:?}: a label is one word, without '/' and not starting with '.'");
            label.clone()
        }
        None if target.adapter.is_none() && target.system.ends_with(".toml") => adapter.file.name.clone(),
        None => target.system.clone(),
    };
    Ok(if country_hint { format!("{name}+country") } else { name })
}

struct Ctx<'a> {
    data: &'a Data,
    args: &'a RunArgs,
    adapter: &'a Adapter,
    system: &'a str,
    base: Option<&'a str>,
    cfg: &'a str,
    forms: &'a [Form],
    engine: Option<&'a Engine>,
    concurrency: usize,
}

// Nearly every message carries an answer. Keep it inline to avoid a heap allocation
// for every successful request just to shrink the rare terminal error.
#[allow(clippy::large_enum_variant)]
enum Msg {
    /// An answer, and its failures-log line when it is not a match.
    Answer(Answer, Option<Box<Failure>>),
    /// The system could not be reached (or the command died): the run stops.
    Lost(String),
}

/// Where the workers' time goes, summed over every worker (see `perf`).
#[derive(Default)]
struct Timing {
    /// Waiting on the system: from sending a request to holding the whole answer.
    wait: Tally,
    /// addrbench's own work for each request: building it, reading the answer, the failure line.
    own: Tally,
    /// Held back by the adapter's rate limit.
    pause: Tally,
    /// The writer (one thread): answers and failures to disk.
    write: Tally,
}

/// The `runs` record of `perf.jsonl`: one per batch a run sends.
#[derive(serde::Serialize)]
struct RunPerf<'a> {
    batch: &'a str,
    system: &'a str,
    sent: u64,
    workers: usize,
    send_wall_s: f64,
    /// This process's CPU over the send, every thread (the HTTP client's work included).
    send_cpu_s: f64,
    cpu_us_per_request: f64,
    worker_wait_s: f64,
    worker_own_s: f64,
    own_us_per_request: f64,
    worker_pause_s: f64,
    writer_s: f64,
    /// Share of the workers' time spent waiting on the system.
    wait_share: f64,
}

fn run_batch(ctx: &Ctx, id: &str) -> Result<()> {
    let load = perf::phase(format!("run {} {id}: load and plan", ctx.system));
    let (manifest, mut rows) = batch::load(ctx.data, id)?;
    let digest = identity::batch_hash(&manifest, &rows)?;
    if let Some(n) = ctx.args.rows {
        rows.truncate(n);
    }
    util::ensure_some(rows.len() as u64, &format!("rows of batch {id} to send"))?;
    let dir = ctx.data.run(id, ctx.system);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let lock = std::fs::File::open(&dir)?;
    lock.try_lock().context("another writer is using this run")?;
    let declared = ctx.args.disclosure.as_deref().map(crate::disclosure::read).transpose()?.and_then(|d| d.version);
    let disclosure_bytes = ctx.args.disclosure.as_ref().map(std::fs::read).transpose()?;
    if let (Some(a), Some(b)) = (&declared, &ctx.args.system_label) {
        anyhow::ensure!(a == b, "--system-label conflicts with the disclosure file's version");
    }
    let version = ctx.args.system_label.clone().or(declared);
    let identity = Identity {
        batch_sha256: digest,
        query_version: identity::QUERY_VERSION,
        config_hash: ctx.cfg.to_owned(),
        system_version: version.clone(),
    };
    let run_hash = identity.hash();
    let answers_path = dir.join(files::ANSWERS);
    let run_path = dir.join(files::RUN);
    if ctx.args.fresh {
        // Preserve auxiliary tracks from the previous run outside the active files.
        let aux = [files::SPEED, files::DISCLOSURE];
        if aux.iter().any(|f| dir.join(f).is_file()) {
            let save = dir.join(format!(
                "prior-{}",
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
            ));
            std::fs::create_dir(&save)?;
            for f in aux {
                if dir.join(f).is_file() {
                    std::fs::rename(dir.join(f), save.join(f))?;
                }
            }
        }
        for p in [&answers_path, &run_path, &dir.join(files::MISSES), &dir.join(files::FAILURES)] {
            if p.exists() {
                std::fs::remove_file(p).with_context(|| format!("removing {}", p.display()))?;
            }
        }
    }

    let mut meta =
        crate::score::read_meta(&dir)?.unwrap_or_else(|| RunMeta { started: util::now_utc(), ..RunMeta::default() });
    let resume = "use --fresh to replace it, or --label <label> to keep both";
    if answers_path.exists() || meta.identity.is_some() {
        let old = meta.identity.as_ref().with_context(|| format!("unverified legacy run, {resume}"))?;
        old.check(&identity.batch_sha256, ctx.cfg, version.as_deref())
            .with_context(|| format!("cannot resume {id}, {resume}"))?;
        anyhow::ensure!(
            meta.version == version && meta.config_hash == ctx.cfg && meta.system == ctx.system,
            "inconsistent run metadata, {resume}"
        );
    } else if !meta.config_hash.is_empty() && meta.config_hash != ctx.cfg {
        bail!("existing auxiliary run has another configuration, {resume}");
    }
    let mut answers = load_answers(&answers_path)?;
    anyhow::ensure!(answers.iter().all(|a| a.cfg == run_hash), "answers from another run, {resume}");
    if let Some(bytes) = disclosure_bytes {
        util::write_atomic(&dir.join(files::DISCLOSURE), &bytes)?;
    }
    meta.version = version;
    meta.identity = Some(identity);
    meta.finished = None;
    fill_meta(&mut meta, ctx);
    // Include the adapter's concurrency and any version supplied by disclosure.
    let recorded = RunArgs {
        target: ctx.args.target.recorded(&ctx.adapter.file.name),
        concurrency: Some(ctx.concurrency),
        system_label: meta.version.clone(),
        ..ctx.args.clone()
    };
    meta.commands.push(recorded.canonical());
    for f in ctx.forms {
        if !meta.forms.contains(f) {
            meta.forms.push(*f);
        }
    }
    util::write_atomic(&run_path, toml::to_string(&meta)?.as_bytes())?;
    let done: HashSet<(String, Form)> = answers.iter().map(|a| (a.id.clone(), a.form)).collect();

    // What to send.
    let made_up_ok = manifest.is_open();
    let (mut out_of_coverage, mut no_number, mut already, mut string_only) = (0u64, 0u64, 0u64, 0u64);
    let mut not_selected = 0u64;
    let mut not_address = 0u64;
    let mut planned = 0u64;
    let positions = crate::score::row_index(&rows);
    anyhow::ensure!(positions.len() == rows.len(), "duplicate row IDs in {id}");
    let mut work: Vec<(usize, Form)> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if !ctx.adapter.covers(row.country.as_deref()) {
            out_of_coverage += 1;
            continue;
        }
        if !row.is_address() {
            not_address += 1;
            continue;
        }
        for &form in ctx.forms {
            if form == Form::MadeUpNumber && made_up_ok && !row.made_up_selected() {
                not_selected += 1;
                continue;
            }
            if !row.eligible(made_up_ok, form) {
                no_number += u64::from(form == Form::MadeUpNumber && made_up_ok);
                string_only += u64::from(form == Form::Fielded);
                continue;
            }
            planned += 1;
            if done.contains(&(row.id.clone(), form)) {
                already += 1;
            } else {
                work.push((i, form));
            }
        }
    }
    let in_coverage = rows.len() as u64 - out_of_coverage;

    println!();
    println!(
        "run {} on {id}: {} rows, {} requests ({})",
        ctx.system,
        thousands(rows.len() as u64),
        thousands(planned),
        join_forms(
            &ctx.forms.iter().copied().filter(|f| *f != Form::MadeUpNumber || manifest.is_open()).collect::<Vec<_>>()
        )
    );
    if out_of_coverage > 0 {
        println!(
            "  {} rows outside {}'s countries ({}): not sent, counted as out of coverage",
            thousands(out_of_coverage),
            ctx.adapter.file.name,
            util::short_list(&ctx.adapter.file.countries)
        );
    }
    if not_address > 0 {
        println!(
            "  {} rows have no usable address (the source's string is only a postcode, or several addresses run together): not sent",
            thousands(not_address)
        );
    }
    if string_only > 0 {
        println!(
            "  {} rows have only the source's one-line string: not sent in the fielded form",
            thousands(string_only)
        );
    }
    util::ensure_some(in_coverage, &format!("rows of {id} in {}'s countries", ctx.adapter.file.name))?;
    if ctx.forms.contains(&Form::MadeUpNumber) {
        if !made_up_ok {
            println!("  made-up house numbers are not sent for {id}: its source is {}", manifest.class);
        } else {
            println!(
                "  made-up house numbers: {} of the {} rows chosen for them ({:.0}% of the batch, by row id)",
                thousands(rows.len() as u64 - out_of_coverage - not_address - not_selected - no_number),
                thousands(rows.len() as u64 - out_of_coverage - not_address - not_selected),
                crate::thresholds::MADE_UP_SHARE * 100.0
            );
            if no_number > 0 {
                println!("  {} chosen rows have no house number to make up", thousands(no_number));
            }
        }
    }
    if already > 0 {
        println!("  resuming: {} already answered, {} to go", thousands(already), thousands(work.len() as u64));
    }
    if let Some(rate) = ctx.adapter.file.limits.rate {
        println!("  at most {rate} requests a second ({}'s limit)", ctx.adapter.file.name);
    }

    // Send, appending each answer as it comes.
    let answer_cfg = run_hash.as_str();
    load.end();
    let send_phase = perf::phase(format!("run {} {id}: send", ctx.system));
    let timing = Timing::default();
    let cpu0 = perf::cpu_total();
    let mut workers = 0;
    let started = Instant::now();
    let mut sent = 0u64;
    let mut logged = 0u64;
    let failures_path = dir.join(files::FAILURES);
    let mut lost: Option<String> = None;
    if !work.is_empty() {
        let open = |p: &Path| {
            OpenOptions::new().create(true).append(true).open(p).with_context(|| format!("opening {}", p.display()))
        };
        let mut file = open(&answers_path)?;
        let mut failures = None;
        let mut progress = Progress::new(work.len() as u64);
        let (tx, rx) = mpsc::channel::<Msg>();
        let next = AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let limiter = Limiter::new(ctx.adapter.file.limits.rate);
        workers = ctx.concurrency.min(work.len());
        std::thread::scope(|s| -> Result<()> {
            for _ in 0..workers {
                let tx = tx.clone();
                let (work, rows, next, stop, limiter, timing) = (&work, &rows, &next, &stop, &limiter, &timing);
                s.spawn(move || match ctx.engine {
                    Some(engine) => http_worker(engine, answer_cfg, rows, work, next, stop, limiter, timing, &tx),
                    None => command_worker(
                        ctx.adapter,
                        answer_cfg,
                        ctx.args.country_hint,
                        rows,
                        work,
                        next,
                        stop,
                        limiter,
                        timing,
                        &tx,
                    ),
                });
            }
            drop(tx);
            loop {
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(Msg::Answer(mut a, failure)) => {
                        if a.form == Form::MadeUpNumber {
                            a.mutation =
                                Some(Box::new(rows[positions[a.id.as_str()]].mutation().context("missing mutation")?));
                        }
                        let t = Instant::now();
                        let mut line = serde_json::to_string(&a)?;
                        line.push('\n');
                        file.write_all(line.as_bytes())
                            .with_context(|| format!("writing {}", answers_path.display()))?;
                        if let Some(f) = failure {
                            let out = match &mut failures {
                                Some(out) => out,
                                None => failures.insert(open(&failures_path)?),
                            };
                            let mut line = serde_json::to_string(&f)?;
                            line.push('\n');
                            out.write_all(line.as_bytes())
                                .with_context(|| format!("writing {}", failures_path.display()))?;
                            logged += 1;
                        }
                        timing.write.add(t.elapsed());
                        sent += 1;
                        progress.add(a.outcome);
                        answers.push(a);
                    }
                    Ok(Msg::Lost(why)) => {
                        stop.store(true, Ordering::SeqCst);
                        lost.get_or_insert(why);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                progress.show(false);
            }
            Ok(())
        })?;
        progress.show(true);
        progress.clear();
        file.sync_all().ok();
        if let Some(f) = failures {
            f.sync_all().ok();
        }
    }
    let secs = started.elapsed().as_secs_f64();
    let send_cpu = perf::cpu_total() - cpu0;
    send_phase.end();
    let _finish = perf::phase(format!("run {} {id}: write up", ctx.system));
    let per_request = |s: f64| if sent > 0 { (s / sent as f64 * 1e6).round() } else { 0.0 };
    let (wait, own) = (timing.wait.secs(), timing.own.secs());
    let run_perf = RunPerf {
        batch: id,
        system: ctx.system,
        sent,
        workers,
        send_wall_s: perf::round3(secs),
        send_cpu_s: perf::round3(send_cpu),
        cpu_us_per_request: per_request(send_cpu),
        worker_wait_s: perf::round3(wait),
        worker_own_s: perf::round3(own),
        own_us_per_request: per_request(own),
        worker_pause_s: perf::round3(timing.pause.secs()),
        writer_s: perf::round3(timing.write.secs()),
        wait_share: if wait + own > 0.0 { perf::round3(wait / (wait + own)) } else { 0.0 },
    };
    perf::record("runs", &run_perf);

    // Counts, run.toml, summary.
    let mut counts = BTreeMap::new();
    counts.insert("rows".to_string(), rows.len() as u64);
    counts.insert("out_of_coverage".into(), out_of_coverage);
    counts.insert("requests".into(), planned);
    counts.insert("sent".into(), sent);
    counts.insert("answers".into(), answers.len() as u64);
    counts.insert("no_number".into(), no_number);
    counts.insert("made_up_not_selected".into(), not_selected);
    for o in Outcome::ALL {
        counts.insert(o.as_str().into(), answers.iter().filter(|a| a.outcome == o).count() as u64);
    }
    meta.counts = counts;

    meta.finished = if lost.is_none() { Some(util::now_utc()) } else { None };
    meta.machine = Some(Machine::detect(&ctx.data.root));
    util::write_atomic(&run_path, toml::to_string(&meta)?.as_bytes())?;

    if sent > 0 {
        let rate = (sent as f64 / secs.max(1e-9)).round() as u64;
        println!("  sent {} in {} ({} a second)", thousands(sent), duration(secs), thousands(rate));
        println!(
            "  addrbench's own time: {:.1} s CPU, {} µs a request; its workers spent {:.1}% of their time waiting on {}",
            send_cpu,
            run_perf.cpu_us_per_request,
            run_perf.wait_share * 100.0,
            ctx.system
        );
    } else if lost.is_none() {
        println!("  nothing to send: every request is already answered");
    }
    if logged > 0 {
        println!(
            "  {} queries got no answer: each is logged as sent in {} (local only, never exported)",
            thousands(logged),
            failures_path.display()
        );
    }
    if let Some(why) = lost {
        bail!(
            "{} stopped answering ({why}) after {} answers this time.\n\
             Every answer so far is saved in {}; run the same command again to resume.",
            ctx.base.map(|b| format!("the geocoder at {b}")).unwrap_or_else(|| ctx.adapter.file.name.clone()),
            thousands(sent),
            answers_path.display()
        );
    }
    summary(&answers, ctx.forms, &answers_path);
    let real = answers.iter().filter(|a| matches!(a.outcome, Outcome::Match | Outcome::NoMatch)).count();
    if real == 0 {
        bail!(
            "{id}: not one request got an answer from {} (every one is an error).{}",
            ctx.system,
            ctx.base.map(|b| format!(" Is {b} the right --base-url?")).unwrap_or_default()
        );
    }
    if (answers.len() as u64) < planned {
        println!(
            "  {} requests still unanswered: run the same command again",
            thousands(planned - answers.len() as u64)
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn http_worker(
    engine: &Engine,
    cfg: &str,
    rows: &[Row],
    work: &[(usize, Form)],
    next: &AtomicUsize,
    stop: &AtomicBool,
    limiter: &Limiter,
    timing: &Timing,
    tx: &mpsc::Sender<Msg>,
) {
    while !stop.load(Ordering::SeqCst) {
        let i = next.fetch_add(1, Ordering::SeqCst);
        let Some(&(r, form)) = work.get(i) else { return };
        let mut tries = CONNECT_RETRIES.iter();
        loop {
            let t = Instant::now();
            limiter.wait();
            timing.pause.add(t.elapsed());
            let t = Instant::now();
            let Some((result, exchange)) = engine.geocode(&rows[r], form, cfg) else { break };
            let total = t.elapsed();
            match result {
                Ok(answer) => {
                    // The answer's `ms` is the time from sending to holding the whole body.
                    let waited = Duration::from_secs_f64(answer.ms.max(0.0) / 1000.0).min(total);
                    timing.wait.add(waited);
                    let t = Instant::now();
                    let failure = engine.failure(&answer, &exchange).map(Box::new);
                    timing.own.add(total - waited + t.elapsed());
                    let _ = tx.send(Msg::Answer(answer, failure));
                    break;
                }
                // Refused, reset or closed early: retried, since a keep-alive race or a restart
                // is not the system's answer. Still failing: nothing listening stops the run;
                // anything else is written down as an HTTP error.
                Err(e) => {
                    timing.wait.add(total);
                    match tries.next() {
                        Some(ms) if !stop.load(Ordering::SeqCst) => std::thread::sleep(Duration::from_millis(*ms)),
                        _ => {
                            if let SendError::Connect(why) = e {
                                let _ = tx.send(Msg::Lost(why));
                                return;
                            }
                            let answer = e.into_read().into_answer(&rows[r].id, form, 0.0, cfg);
                            let failure = engine.failure(&answer, &exchange).map(Box::new);
                            let _ = tx.send(Msg::Answer(answer, failure));
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn command_worker(
    adapter: &Adapter,
    cfg: &str,
    country_hint: bool,
    rows: &[Row],
    work: &[(usize, Form)],
    next: &AtomicUsize,
    stop: &AtomicBool,
    limiter: &Limiter,
    timing: &Timing,
    tx: &mpsc::Sender<Msg>,
) {
    let mut proc = match Process::spawn(adapter) {
        Ok(p) => p,
        Err(e) => {
            let _ = tx.send(Msg::Lost(format!("{e:#}")));
            return;
        }
    };
    while !stop.load(Ordering::SeqCst) {
        let i = next.fetch_add(1, Ordering::SeqCst);
        let Some(&(r, form)) = work.get(i) else { break };
        let made_up;
        let row = if form == Form::MadeUpNumber {
            match rows[r].made_up_number() {
                Some(m) => {
                    made_up = m;
                    &made_up
                }
                None => continue,
            }
        } else {
            &rows[r]
        };
        let t = Instant::now();
        let request = command_request(row, form, country_hint);
        let built = t.elapsed();
        let t = Instant::now();
        limiter.wait();
        timing.pause.add(t.elapsed());
        let t0 = Instant::now();
        match proc.ask(&request) {
            Ok(v) => {
                let waited = t0.elapsed();
                timing.wait.add(waited);
                let t = Instant::now();
                let ms = waited.as_secs_f64() * 1000.0;
                let reply = v.to_string();
                let answer = command_answer(v, &rows[r].id, form, ms, cfg);
                let failure =
                    Failure::of(&answer, request.to_string(), None, None, Some(&reply), str::to_string).map(Box::new);
                timing.own.add(built + t.elapsed());
                let _ = tx.send(Msg::Answer(answer, failure));
            }
            Err(e) => {
                let _ = tx.send(Msg::Lost(format!("the command failed: {e:#}")));
                return;
            }
        }
    }
    let _ = proc.finish();
}

/// `{"id","form","line","street","unit","city","region","postcode","country"}`. The country is
/// null in the one-line forms unless the run asks for the country hint.
fn command_request(row: &Row, form: Form, country_hint: bool) -> Value {
    let nopostcode = form == Form::LineNopostcode;
    let country = if form == Form::Fielded || country_hint { row.country.clone() } else { None };
    serde_json::json!({
        "id": row.id,
        "form": form.as_str(),
        "line": row.line(!nopostcode),
        "street": row.street,
        "unit": row.unit,
        "city": row.city,
        "region": row.region,
        "postcode": if nopostcode { None } else { row.postcode.clone() },
        "country": country,
    })
}

/// A command's answer line, held to the same contract as an HTTP answer.
fn command_answer(v: Value, id: &str, form: Form, ms: f64, cfg: &str) -> Answer {
    let failed = |why: &str| http::Read::failed(Outcome::ParseError, why).into_answer(id, form, ms, cfg);
    let Value::Object(mut obj) = v else { return failed("the command's answer is not a JSON object") };
    obj.insert("id".into(), Value::String(id.into()));
    obj.insert("form".into(), Value::String(form.as_str().into()));
    let mut a: Answer = match serde_json::from_value(Value::Object(obj)) {
        Ok(a) => a,
        Err(_) => return failed("the command's answer does not fit the answers schema"),
    };
    a.mutation = None;
    a.ms = http::round_ms(ms);
    a.cfg = cfg.to_string();
    if a.outcome == Outcome::Match {
        match (a.lat, a.lon) {
            (Some(lat), Some(lon)) if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) => {}
            _ => return failed("a match without an in-range coordinate"),
        }
    }
    a
}

/// At most `rate` requests a second across every worker.
struct Limiter {
    gap: Option<Duration>,
    next: Mutex<Instant>,
}

impl Limiter {
    fn new(rate: Option<f64>) -> Limiter {
        let gap = rate.filter(|r| *r > 0.0).map(|r| Duration::from_secs_f64(1.0 / r));
        Limiter { gap, next: Mutex::new(Instant::now()) }
    }
    fn wait(&self) {
        let Some(gap) = self.gap else { return };
        let slot = {
            let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
            let slot = (*next).max(Instant::now());
            *next = slot + gap;
            slot
        };
        let now = Instant::now();
        if slot > now {
            std::thread::sleep(slot - now);
        }
    }
}

/// The live line on stderr: done/total, rate, ETA, matches so far.
struct Progress {
    total: u64,
    done: u64,
    matches: u64,
    errors: u64,
    started: Instant,
    last: Instant,
    tty: bool,
}

impl Progress {
    fn new(total: u64) -> Progress {
        let now = Instant::now();
        let tty = std::io::stderr().is_terminal();
        Progress {
            total,
            done: 0,
            matches: 0,
            errors: 0,
            started: now,
            last: if tty { now - Duration::from_secs(60) } else { now },
            tty,
        }
    }
    fn add(&mut self, o: Outcome) {
        self.done += 1;
        self.matches += u64::from(o == Outcome::Match);
        self.errors += u64::from(o.is_error());
    }
    fn show(&mut self, force: bool) {
        let every = if self.tty { Duration::from_millis(200) } else { Duration::from_secs(10) };
        if !force && self.last.elapsed() < every {
            return;
        }
        if !self.tty && force {
            return;
        }
        self.last = Instant::now();
        let secs = self.started.elapsed().as_secs_f64();
        let rate = self.done as f64 / secs.max(1e-9);
        let eta =
            if rate > 0.0 { duration((self.total - self.done.min(self.total)) as f64 / rate) } else { "-".into() };
        let mut line = format!(
            "  {} / {}  {}  {:.0}/s  ETA {eta}  matches {}",
            thousands(self.done),
            thousands(self.total),
            pct(self.done as f64 / self.total.max(1) as f64),
            rate,
            thousands(self.matches),
        );
        if self.errors > 0 {
            line += &format!("  errors {}", thousands(self.errors));
        }
        let mut err = std::io::stderr().lock();
        if self.tty {
            let _ = write!(err, "\r{line}\x1b[K");
        } else {
            let _ = writeln!(err, "{line}");
        }
        let _ = err.flush();
    }
    fn clear(&self) {
        if self.tty {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[K");
            let _ = err.flush();
        }
    }
}

/// Per form: answers, outcomes, house level, one-at-a-time latency. Error kinds below.
fn summary(answers: &[Answer], forms: &[Form], path: &Path) {
    println!("  answers in {}", path.display());
    println!(
        "    {:<16} {:>9} {:>7} {:>9} {:>7} {:>12} {:>7}",
        "form", "answers", "match", "no match", "errors", "house level", "p50 ms"
    );
    let mut errors: BTreeMap<(String, String), u64> = BTreeMap::new();
    for &form in forms {
        let of: Vec<&Answer> = answers.iter().filter(|a| a.form == form).collect();
        if of.is_empty() {
            continue;
        }
        let n = of.len() as f64;
        let share = |f: &dyn Fn(&Answer) -> bool| of.iter().filter(|a| f(a)).count() as f64 / n;
        let mut ms: Vec<f64> = of.iter().filter(|a| !a.outcome.is_error()).map(|a| a.ms).collect();
        ms.sort_by(f64::total_cmp);
        let p50 = util::percentile(&ms, 50.0).map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into());
        println!(
            "    {:<16} {:>9} {:>7} {:>9} {:>7} {:>12} {:>7}",
            form.as_str(),
            thousands(of.len() as u64),
            pct(share(&|a| a.outcome == Outcome::Match)),
            pct(share(&|a| a.outcome == Outcome::NoMatch)),
            pct(share(&|a| a.outcome.is_error())),
            pct(share(&|a| a.level.is_some_and(|l| l.is_house()))),
            p50
        );
        for a in of.iter().filter(|a| a.outcome.is_error()) {
            let why = a.error.clone().unwrap_or_default();
            *errors.entry((a.outcome.as_str().to_string(), why)).or_default() += 1;
        }
    }
    if !errors.is_empty() {
        let mut kinds: Vec<_> = errors.into_iter().collect();
        kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
        println!("    errors by kind:");
        for ((outcome, why), n) in kinds.iter().take(5) {
            println!("      {:>7}  {outcome}: {why}", thousands(*n));
        }
    }
}

/// Every answer line already written. A last line cut short by a kill is dropped (and cut off
/// the file, so the next append starts on a fresh line).
fn load_answers(path: &Path) -> Result<Vec<Answer>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(path)?;
    let good = match bytes.iter().rposition(|b| *b == b'\n') {
        Some(i) => i + 1,
        None => 0,
    };
    if good < bytes.len() {
        let f = OpenOptions::new().write(true).open(path)?;
        f.set_len(good as u64)?;
    }
    let text = String::from_utf8_lossy(&bytes[..good]);
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        out.push(serde_json::from_str::<Answer>(line).with_context(|| format!("{} line {}", path.display(), i + 1))?);
    }
    Ok(out)
}

fn fill_meta(meta: &mut RunMeta, ctx: &Ctx) {
    let a = &ctx.adapter.file;
    meta.system = ctx.system.to_string();
    meta.adapter = ctx.adapter.origin.clone();
    meta.config_hash = ctx.cfg.to_string();

    meta.hosting = a.hosting.clone();
    meta.countries = a.countries.clone();
    meta.base = ctx.base.map(str::to_string);
    meta.concurrency = Some(ctx.concurrency);
}

fn join_forms(forms: &[Form]) -> String {
    forms.iter().map(|f| f.as_str()).collect::<Vec<_>>().join(", ")
}

/// 75.2 -> "1:15", 4000 -> "1:06:40".
fn duration(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
