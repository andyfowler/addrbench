//! The speed run: open-loop replay at fixed rates -> `speed.json`.
//!
//! The batch's own addresses are sent again at each rate of the ladder on a fixed schedule
//! (`sender`), after an unrecorded warm-up at the first rate. A rate holds when p99 latency,
//! timed from each request's due time, is at most [`thresholds::HELD_P99_MS`] and errors plus
//! dropped requests are at most [`thresholds::HELD_ERRORS`] of those scheduled. The ladder
//! stops at the first rate that fails. With `--runs` above one, a rate is judged on its median
//! run by p99.
//!
//! Rows of `uls` and `ppp` are replayed to the operator's own system only, and nothing here
//! prints a row, a request URL or a transport error's text.

mod sender;

use std::io::Write;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::adapter::Adapter;
use crate::answer::{RunMeta, SpeedFile, SpeedRun};
use crate::batch;
use crate::cli::SpeedArgs;
use crate::machine::Machine;
use crate::paths::{Data, files};
use crate::row::Form;
use crate::thresholds;
use crate::util;

use sender::{Measured, Sender, ms_at, ms_max};

/// One request, built by the adapter's own templates, exactly as `run` sends it.
pub type Prepared = crate::adapter::http::BuiltRequest;

pub fn cmd(data: &Data, args: &SpeedArgs) -> Result<()> {
    let t = &args.target;
    if args.rates.is_empty() || args.rates.contains(&0) {
        bail!("--rates needs one or more rates above zero, e.g. --rates 100,500,1000");
    }
    if args.runs == 0 || args.duration == 0 {
        bail!("--runs and --duration must be at least 1");
    }
    let adapter = Adapter::load(&t.system, t.adapter.as_deref())?;
    let system = crate::run::run_name(t, &adapter, args.country_hint)?;
    let recorded = SpeedArgs { target: t.recorded(&adapter.file.name), ..args.clone() };
    let machine = Machine::detect(&data.root);
    if let Some(d) = &args.disclosure {
        crate::disclosure::read(d)?;
    }
    let next = format!("next:  addrbench report --name {}", t.batch.join(","));

    if adapter.is_remote() {
        let config_hash = adapter.config_hash(t.base_url.as_deref(), args.country_hint);
        for id in &t.batch {
            let manifest = batch::load_manifest(data, id)?;
            let file = SpeedFile {
                system: system.clone(),
                batch: manifest.id.clone(),
                config_hash: config_hash.clone(),
                command: recorded.canonical(),
                machine: Some(machine.clone()),
                form: args.form,
                remote: true,
                ..SpeedFile::default()
            };
            write_speed(data, &file, args.disclosure.as_deref())?;
            record_command(data, &adapter, &file, t.base_url.as_deref())?;
        }
        println!("{system}: no speed run: remote public service.");
        println!("  Its one-at-a-time latency from `addrbench run` is in the report, labelled as not a speed result.");
        println!();
        println!("{next}");
        return Ok(());
    }

    let Some(base) = t.base_url.as_deref() else {
        bail!("--base-url is required: where {system} listens, e.g. --base-url http://localhost:8080");
    };
    let config_hash = adapter.config_hash(Some(base), args.country_hint);
    let vcpus = args.vcpus.unwrap_or(machine.threads).max(1);
    // Replaying on a different sender must preserve the original per-vCPU divisor.
    let command = SpeedArgs { vcpus: Some(vcpus), ..recorded }.canonical();
    let timeout = Duration::from_secs_f64(adapter.file.limits.timeout_s.max(0.001));

    // Load and prepare every batch before sending anything, so a bad batch fails fast.
    let mut work = Vec::new();
    for id in &t.batch {
        let (manifest, rows) = batch::load(data, id)?;
        let builder = crate::adapter::http::Builder::new(&adapter, base)?.with_country_hint(args.country_hint);
        let prepared: Vec<Prepared> = rows
            .iter()
            .filter(|r| adapter.covers(r.country.as_deref()))
            .filter(|_| args.form != Form::MadeUpNumber || manifest.is_open())
            .filter_map(|r| builder.build(r, args.form))
            .collect();
        if prepared.is_empty() {
            bail!(
                "batch {id}: no row can be sent to {system} in the {} form (outside its countries, or no request \
                 for that form). Nothing to replay.",
                args.form
            );
        }
        work.push((manifest, rows.len(), prepared));
    }

    match pinned_cpus() {
        Some(cpus) => println!("sender pinned to CPUs {cpus}"),
        None => println!("hint: the sender is not pinned; to keep it off the system's CPUs: taskset -c 0-3 {command}"),
    }

    for (manifest, rows, prepared) in work {
        let mut sender = Sender::new(&prepared, timeout, args.max_inflight)?;
        println!();
        println!(
            "SPEED   {}: {} of {} rows replayed open loop, {} form,",
            manifest.id,
            util::thousands(prepared.len() as u64),
            util::thousands(rows as u64),
            args.form,
        );
        println!(
            "        {} s per rate after a {} s warm-up, {} per rate, at most {} in flight",
            args.duration,
            args.warmup,
            if args.runs == 1 { "one run".to_string() } else { format!("{} runs", args.runs) },
            util::thousands(args.max_inflight as u64),
        );
        let mut file = SpeedFile {
            system: system.clone(),
            batch: manifest.id.clone(),
            config_hash: config_hash.clone(),
            command: command.clone(),
            machine: Some(machine.clone()),
            form: args.form,
            warmup_s: args.warmup as f64,
            duration_s: args.duration as f64,
            max_inflight: args.max_inflight,
            vcpus,
            remote: false,
            rates: Vec::new(),
        };
        record_command(data, &adapter, &file, Some(base))?;

        if args.warmup > 0 {
            print!("  warm-up  {} s at {}/s, not recorded ...", args.warmup, util::thousands(u64::from(args.rates[0])));
            std::io::stdout().flush()?;
            let w = sender.run(args.rates[0], Duration::from_secs(args.warmup));
            println!(" done ({} ok, {} not)", util::thousands(w.ok), util::thousands(w.errors + w.dropped));
        }
        println!("                  rate/s  achieved   p50 ms   p99 ms  p99.9 ms  errors");

        let mut held_rate: Option<u32> = None;
        let mut label = system.clone();
        for &rate in &args.rates {
            let mut runs = Vec::new();
            for run in 1..=args.runs {
                let m = sender.run(rate, Duration::from_secs(args.duration));
                let r = speed_run(&m, run);
                let suffix = if args.runs > 1 { format!("  run {run}") } else { String::new() };
                println!("{}{suffix}", row_line(&label, &r));
                label.clear();
                notes(&m);
                runs.push(r);
            }
            let median = median_run(&runs);
            if args.runs > 1 {
                let lo = runs.iter().map(|r| r.p99_ms).fold(f64::MAX, f64::min);
                let hi = runs.iter().map(|r| r.p99_ms).fold(f64::MIN, f64::max);
                println!("{}  median of {}, p99 spread {} ms", row_line("", &median), args.runs, ms(hi - lo));
            }
            file.rates.extend(runs);
            write_speed(data, &file, args.disclosure.as_deref())?;
            if !median.held {
                break;
            }
            held_rate = Some(rate);
        }

        println!();
        println!(
            "  highest rate held (p99 <= {} ms, errors <= {}%)",
            thresholds::HELD_P99_MS,
            thresholds::HELD_ERRORS * 100.0
        );
        match held_rate {
            Some(rate) => println!(
                "    {:<14}{:>7} /s{:>9} /s per vCPU   ({vcpus} vCPU)",
                system,
                util::thousands(u64::from(rate)),
                per_vcpu(f64::from(rate) / f64::from(vcpus))
            ),
            None => {
                println!(
                    "    {system:<14}none: the first rate, {}/s, failed",
                    util::thousands(u64::from(args.rates[0]))
                )
            }
        }
        println!("  wrote {}", data.run(&manifest.id, &system).join(files::SPEED).display());
    }
    println!();
    println!("{next}");
    Ok(())
}

/// A measured run as `speed.json` keeps it.
fn speed_run(m: &Measured, run: u32) -> SpeedRun {
    let p99_ms = ms_at(&m.from_due, 0.99);
    let failed = m.errors + m.dropped;
    let held = m.scheduled > 0
        && m.ok > 0
        && p99_ms <= thresholds::HELD_P99_MS
        && failed as f64 / m.scheduled as f64 <= thresholds::HELD_ERRORS;
    SpeedRun {
        rate: m.rate,
        run,
        scheduled: m.scheduled,
        ok: m.ok,
        errors: m.errors,
        dropped: m.dropped,
        achieved: m.achieved,
        p50_ms: ms_at(&m.from_due, 0.5),
        p90_ms: ms_at(&m.from_due, 0.9),
        p99_ms,
        p999_ms: ms_at(&m.from_due, 0.999),
        max_ms: ms_max(&m.from_due),
        lag_p99_ms: ms_at(&m.lag, 0.99),
        held,
    }
}

/// The median run by p99; with an even count, the slower of the middle two.
fn median_run(runs: &[SpeedRun]) -> SpeedRun {
    let mut sorted = runs.to_vec();
    sorted.sort_by(|a, b| a.p99_ms.total_cmp(&b.p99_ms));
    sorted[sorted.len() / 2].clone()
}

/// Lines under a run, only when there is something to say: what the errors were (kinds and
/// statuses, never their text), dropped requests, and a late sender.
fn notes(m: &Measured) {
    const INDENT: &str = "                  ";
    if !m.failures.is_empty() {
        let kinds: Vec<String> = m.failures.iter().map(|(f, n)| format!("{f} x{}", util::thousands(*n))).collect();
        println!("{INDENT}errors: {}", kinds.join(", "));
    }
    if m.dropped > 0 {
        println!("{INDENT}dropped: {} not sent, the in-flight cap was reached", util::thousands(m.dropped));
    }
    let lag_p99 = ms_at(&m.lag, 0.99);
    if lag_p99 > 1.0 {
        println!(
            "{INDENT}the sender itself ran late: lag p99 {} ms, max {} ms; from the send: p50 {}, p99 {} ms",
            ms(lag_p99),
            ms(ms_max(&m.lag)),
            ms(ms_at(&m.from_send, 0.5)),
            ms(ms_at(&m.from_send, 0.99))
        );
    }
}

/// One line of the SPEED block: `  label  rate/s  achieved  p50  p99  p99.9  errors  [FAILED]`.
fn row_line(label: &str, r: &SpeedRun) -> String {
    let share = if r.scheduled == 0 { 0.0 } else { (r.errors + r.dropped) as f64 / r.scheduled as f64 };
    format!(
        "  {:<14}{:>8}{:>10}{:>9}{:>9}{:>10}{:>8}{}",
        label,
        util::thousands(u64::from(r.rate)),
        util::thousands(r.achieved.round() as u64),
        ms(r.p50_ms),
        ms(r.p99_ms),
        ms(r.p999_ms),
        format!("{:.2}%", share * 100.0),
        if r.held { "" } else { "  FAILED" }
    )
}

/// 1940.04 -> "1,940.0".
fn ms(v: f64) -> String {
    let s = format!("{v:.1}");
    match s.split_once('.').and_then(|(int, frac)| Some((int.parse::<u64>().ok()?, frac))) {
        Some((n, frac)) => format!("{}.{frac}", util::thousands(n)),
        None => s,
    }
}

/// 25.0 -> "25", 20.83 -> "20.8".
fn per_vcpu(v: f64) -> String {
    if v >= 100.0 || v.fract() == 0.0 { util::thousands(v.round() as u64) } else { format!("{v:.1}") }
}

/// The CPUs this process may run on, when fewer than the machine has (pinned with taskset).
fn pinned_cpus() -> Option<String> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let list = status.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:"))?.trim().to_string();
    let allowed = std::thread::available_parallelism().ok()?.get();
    let online = std::fs::read_to_string("/proc/cpuinfo").ok()?.lines().filter(|l| l.starts_with("processor")).count();
    (allowed < online).then_some(list)
}

fn write_speed(data: &Data, file: &SpeedFile, disclosure: Option<&std::path::Path>) -> Result<()> {
    let dir = data.run(&file.batch, &file.system);
    util::write_atomic(&dir.join(files::SPEED), serde_json::to_string_pretty(file)?.as_bytes())?;
    match disclosure {
        Some(d) => crate::disclosure::copy_into(d, &dir),
        None => Ok(()),
    }
}

/// Append the command to `run.toml`, made minimal when there is no accuracy run yet.
fn record_command(data: &Data, adapter: &Adapter, file: &SpeedFile, base: Option<&str>) -> Result<()> {
    let path = data.run(&file.batch, &file.system).join(files::RUN);
    let mut meta: RunMeta = if path.is_file() {
        let text = std::fs::read_to_string(&path)?;
        toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?
    } else {
        RunMeta {
            system: file.system.clone(),
            adapter: adapter.origin.clone(),
            config_hash: file.config_hash.clone(),
            hosting: adapter.file.hosting.clone(),
            countries: adapter.file.countries.clone(),
            base: base.map(str::to_string),
            started: util::now_utc(),
            machine: file.machine.clone(),
            ..RunMeta::default()
        }
    };
    if meta.config_hash != file.config_hash {
        println!(
            "note: run.toml has config {} for {}; this speed run is under {} (adapter file or --base-url changed)",
            meta.config_hash, file.system, file.config_hash
        );
    }
    meta.commands.push(file.command.clone());
    util::write_atomic(&path, toml::to_string(&meta)?.as_bytes())
}
