//! report.txt: fixed width, under 90 columns, pastes into an issue unchanged.
//!
//! Every figure is read from the [`Report`]; a missing one prints as `-`. Sections with nothing
//! to show are left out. With many systems, tables wrap into several blocks of columns.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::schema::{Accuracy, Agreement, BatchInfo, Declared, Report, SpeedRate, SpeedSummary, SystemInfo};
use crate::thresholds::{HELD_ERRORS, HELD_P99_MS, MIN_GROUP};
use crate::util::{pct, thousands};

/// Widest line written.
const WIDTH: usize = 88;
/// Countries listed in the text; the rest are in report.json.
const MAX_COUNTRIES: usize = 25;

pub fn render(report: &Report) -> String {
    let mut out = String::new();
    header(&mut out, report);
    commands(&mut out, report);
    results(&mut out, report);
    out
}

/// The same for report.html, without the recorded commands: they can hold local paths and
/// addresses, which that page leaves out.
pub fn without_commands(report: &Report) -> String {
    let mut out = String::new();
    header(&mut out, report);
    out.push('\n');
    results(&mut out, report);
    out
}

fn results(out: &mut String, report: &Report) {
    systems(out, report);
    for b in &report.batches {
        accuracy(out, report, b);
    }
    for b in &report.batches {
        by_country(out, report, b);
    }
    for b in &report.batches {
        countries(out, b);
    }
    speed(out, report);
    for b in &report.batches {
        if let Some(a) = report.agreement.iter().find(|a| a.batch == b.id)
            && b.reference == "none"
        {
            agreement(out, b, a);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Header, batches, commands, systems

fn header(out: &mut String, r: &Report) {
    let right = format!("run {}   tool {}   schema {}", r.run, r.tool, r.schema);
    let _ = writeln!(out, "{:<width$}{right}", "addrbench report", width = 82usize.saturating_sub(right.len()).max(18));
    out.push('\n');
    let m = &r.machine;
    let mut text = String::new();
    if !m.cpu.is_empty() {
        text += &format!("{}, ", m.cpu);
    }
    text += &format!("{} cores / {} threads, {} GB", m.cores, m.threads, m.memory_gb);
    if !m.os.is_empty() {
        text += &format!(", {}", m.os);
    }
    if !m.kernel.is_empty() {
        text += &format!(", Linux {}", m.kernel);
    }
    text += &format!(", load {:.1} at start.", m.load_1m);
    if let Some(n) = m.notes.as_deref().filter(|n| !n.is_empty()) {
        text += &format!(" {}", n.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    wrap_into(out, "machine   ", "          ", &text);
    let rules = "same batch, forms and order for every system; documented default configurations; \
                 caches warm (a warm-up before any timed rate); see docs/methodology.md";
    wrap_into(out, "rules     ", "          ", rules);
    for b in &r.batches {
        batch_block(out, b);
    }
}

/// `atp-us-100k: All The Places 2026-12-06, seed 1, 100,000 rows, US only`
fn batch_summary(b: &BatchInfo) -> String {
    let mut s = format!("{}: {} {}, seed {}, {} rows", b.id, b.title, b.snapshot, b.seed, thousands(b.rows as u64));
    if b.rows < b.size {
        s += &format!(" (of {} asked: not enough were eligible)", thousands(b.size as u64));
    }
    s += &match b.countries.len() {
        0 if b.corpus == "uls" || b.corpus == "ppp" => ", US only".to_string(),
        0 => ", all countries".to_string(),
        1 => format!(", {} only", b.countries[0]),
        _ => format!(", {}", b.countries.join(", ")),
    };
    // A batch of one country gets its count here; one of several, a COUNTRIES section.
    if let [only] = b.country_rows.as_slice() {
        s += &format!(" ({}: {} rows)", country_code(&only.country), thousands(only.rows));
    }
    s
}

/// A country's code as printed: `--` for rows with no country.
fn country_code(c: &str) -> &str {
    if c.is_empty() { "--" } else { c }
}

fn batch_block(out: &mut String, b: &BatchInfo) {
    let mut s = batch_summary(b);
    if b.corpus == "atp" && b.named_only {
        s += ", named places";
    }
    if let Some(caps) = b.caps_line() {
        s += &format!(", {caps}");
    }
    if b.corpus == "atp" {
        s += &format!(" ({} scrapers, largest {})", thousands(b.sources as u64), pct_short(b.largest_share));
    }
    wrap_into(out, "batch     ", "          ", &s);
    let reference = if b.reference == "none" {
        "no reference point: systems are compared by agreement, not accuracy".to_string()
    } else {
        "reference point = the publisher's own coordinate".to_string()
    };
    wrap_into(out, "          ", "          ", &reference);
    if let Some(line) = b.set_aside_line() {
        wrap_into(out, "          ", "          ", &line);
    }
    if !crate::corpus::country_scored(&b.corpus) {
        wrap_into(
            out,
            "          ",
            "          ",
            "country not scored: the source's code is often not the address's country",
        );
    }
    if b.class != "open" {
        wrap_into(out, "          ", "          ", "fetch-only: its rows are in no report and never published");
    }
}

fn commands(out: &mut String, r: &Report) {
    if r.commands.is_empty() {
        return;
    }
    out.push_str("commands  recorded benchmark settings (see docs/reproducibility.md)\n");
    for c in &r.commands {
        command_lines(out, c, "  ", "    ");
    }
    out.push('\n');
}

/// A command broken before its options, ` \` at the end of each line but the last.
fn command_lines(out: &mut String, cmd: &str, first: &str, rest: &str) {
    let mut pieces: Vec<String> = Vec::new();
    // Never insert a line break or collapse spaces inside a quoted argument.
    let (mut quoted, mut escaped) = (false, false);
    let tokens = cmd.split(|c: char| {
        if escaped {
            escaped = false;
        } else if c == '\'' {
            quoted = !quoted;
        } else if !quoted && c == '\\' {
            escaped = true;
        } else {
            return !quoted && c.is_whitespace();
        }
        false
    });
    for tok in tokens.filter(|t| !t.is_empty()) {
        match pieces.last_mut() {
            Some(last) if last.starts_with("--") && !last.contains(' ') && !tok.starts_with("--") => {
                last.push(' ');
                last.push_str(tok);
            }
            _ => pieces.push(tok.to_string()),
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let mut line = first.to_string();
    let mut empty = true;
    for p in pieces {
        if !empty && line.len() + 1 + p.len() + 2 > WIDTH {
            lines.push(line);
            line = rest.to_string();
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(&p);
        empty = false;
    }
    lines.push(line);
    let n = lines.len();
    for (i, l) in lines.into_iter().enumerate() {
        out.push_str(&l);
        out.push_str(if i + 1 < n { " \\\n" } else { "\n" });
    }
}

fn systems(out: &mut String, r: &Report) {
    let sys: Vec<&SystemInfo> = r.systems.iter().collect();
    if sys.is_empty() {
        return;
    }
    out.push_str("SYSTEMS\n");
    let nw = sys.iter().map(|s| s.name.len()).max().unwrap_or(0) + 3;
    let vw = sys.iter().map(|s| s.version.as_deref().unwrap_or("-").len()).max().unwrap_or(0).max(6) + 3;
    for s in sys {
        let hosting = if s.hosting == "remote" { "remote" } else { "self-hosted" };
        let declared_data = s.declared.as_ref().map(|d| d.data.as_slice()).unwrap_or_default();
        let data = if !declared_data.is_empty() {
            let each = declared_data.iter().map(|d| match &d.date {
                Some(date) => format!("{} {date}", d.name),
                None => d.name.clone(),
            });
            each.collect::<Vec<_>>().join(", ")
        } else {
            "not declared".to_string()
        };
        let mut tail = format!("data: {data}");
        if !s.countries.is_empty() {
            tail += &format!("; covers {}", crate::util::short_list(&s.countries));
        }
        if s.hosting == "remote" {
            tail += "; public service, one request at a time";
        }
        if s.adapter == "private" {
            tail += "; private adapter";
        } else if s.adapter == "answers file" {
            tail += "; answers file, no run record";
        }
        let first = format!("  {:<nw$}{:<vw$}{:<14}", s.name, s.version.as_deref().unwrap_or("-"), hosting);
        // On the same line when it fits, else under the version across the full width.
        if first.len() + tail.len() <= WIDTH {
            let _ = writeln!(out, "{first}{tail}");
        } else {
            let _ = writeln!(out, "{}", first.trim_end());
            let rest = " ".repeat(2 + nw);
            wrap_into(out, &rest, &rest, &tail);
        }
    }
    out.push('\n');
}

// ---------------------------------------------------------------------------------------------
// Accuracy

fn accuracy(out: &mut String, r: &Report, b: &BatchInfo) {
    let mut names: Vec<&str> = Vec::new();
    for a in r.accuracy.iter().filter(|a| a.batch == b.id) {
        if !names.contains(&a.system.as_str()) {
            names.push(&a.system);
        }
    }
    if names.is_empty() {
        return;
    }
    let get = |sys: &str, form: &str| r.accuracy.iter().find(|a| a.batch == b.id && a.system == sys && a.form == form);
    let line: Vec<Option<&Accuracy>> = names.iter().map(|n| get(n, "line")).collect();
    let rows = line.iter().flatten().map(|a| a.rows).max().unwrap_or(b.rows as u64);
    let has_ref = b.reference != "none";

    let head = if has_ref {
        format!("{}, one-line form, all {} rows (a miss is beyond every distance)", b.id, thousands(rows))
    } else {
        format!("{}, one-line form, all {} rows: no reference point, so no distances", b.id, thousands(rows))
    };
    wrap_into(out, "ACCURACY   ", "           ", &head);

    let mut t = Table::new(names.iter().map(|n| n.to_string()).collect());
    let col = |f: &dyn Fn(&Accuracy) -> String| -> Vec<String> {
        line.iter().map(|a| a.map(f).unwrap_or_else(|| "-".into())).collect()
    };
    if line.iter().flatten().any(|a| a.out_of_coverage > 0) {
        t.row("out of coverage", col(&|a| thousands(a.out_of_coverage)));
    }
    if line.iter().flatten().any(|a| a.missing > 0) {
        t.row("not answered yet (run unfinished)", col(&|a| thousands(a.missing)));
    }
    t.row("answered", col(&|a| pct_of(a, a.answered)));
    t.row("no match", col(&|a| pct_of(a, a.no_match)));
    t.row("errors", col(&|a| pct_of(a, a.errors)));
    t.row("claims house level", col(&|a| pct_of(a, a.house_level)));
    let share = |a: &Accuracy, s: Option<f64>| s.map_or_else(|| "-".into(), |s| pct_of(a, s));
    t.row("    house match", col(&|a| share(a, a.house_match)));
    t.row("    doubtful addresses", col(&|a| share(a, a.house_match.map(|m| (a.house_level - m).max(0.0)))));
    t.row("    number not checked", col(&|a| share(a, a.house_unchecked)));
    if line.iter().flatten().any(|a| a.house_same_number.is_some()) {
        t.row("    with the number sent", col(&|a| opt_pct(a.house_same_number)));
    }
    if line.iter().flatten().any(|a| a.house_block_number.is_some()) {
        t.row("    its chome and block only (Japan)", col(&|a| opt_pct(a.house_block_number)));
    }
    t.row("countries checked", col(&|a| thousands(a.country_checked)));
    t.row("wrong country / checked", col(&|a| opt_pct(a.wrong_country)));
    if has_ref {
        t.row("trusted reference rows", col(&|a| thousands(a.with_reference)));
        t.row("house within 100 m", col(&|a| opt_pct(a.house_within_100m)));
        t.row("house over 10 km", col(&|a| opt_pct(a.house_over_10km)));
        for (m, label) in [("10", "within 10 m"), ("100", "within 100 m"), ("1000", "within 1 km")] {
            t.row(label, col(&|a| opt_pct(a.within_m.as_ref().and_then(|w| w.get(m).copied()))));
        }
        t.row(
            "answered, within 100 m",
            col(&|a| opt_pct(a.within_m_answered.as_ref().and_then(|w| w.get("100").copied()))),
        );
        t.row("p50 distance, answered", col(&|a| opt_metres(a.p50_m)));
        t.row("p95 distance, answered", col(&|a| opt_metres(a.p95_m)));
    } else {
        let mut levels: Vec<&str> = Vec::new();
        for l in crate::answer::Level::ALL {
            if line.iter().flatten().any(|a| a.levels.get(l.as_str()).is_some_and(|v| *v > 0.0)) {
                levels.push(l.as_str());
            }
        }
        for l in levels {
            t.row(&format!("at {l} level"), col(&|a| pct_of(a, a.levels.get(l).copied().unwrap_or(0.0))));
        }
    }
    let forms_sent =
        ["fielded", "line", "line-nopostcode"].iter().filter(|f| names.iter().any(|n| get(n, f).is_some())).count();
    if forms_sent >= 2 {
        t.row(
            "forms compared / rows",
            col(&|a| format!("{} / {}", a.consistency_forms, thousands(a.consistency_rows))),
        );
        t.row("same answer across forms", col(&|a| opt_pct(a.same_all_forms)));
    }
    let made_up = |f: &dyn Fn(&Accuracy) -> String| -> Vec<String> {
        names.iter().map(|n| get(n, "made-up-number").map(f).unwrap_or_else(|| "-".into())).collect()
    };
    let at_house = made_up(&|a| opt_pct(a.made_up_at_house));
    let made_up_shown = at_house.iter().any(|v| v != "-");
    if made_up_shown {
        // Counted per system: a row out of a system's coverage is not sent to it.
        t.row("made-up numbers sent", made_up(&|a| thousands(a.counted)));
        t.row("    number from its own field", made_up(&|a| thousands(a.mutations_from_field)));
        t.row("    number read from the street", made_up(&|a| thousands(a.mutations_inferred)));
        if names.iter().any(|n| get(n, "made-up-number").is_some_and(|a| a.mutations_unverified > 0)) {
            t.row("    not recorded (older run)", made_up(&|a| thousands(a.mutations_unverified)));
        }
        t.row("    house answer, any number*", at_house);
        let echoed = made_up(&|a| opt_pct(a.made_up_echoed));
        if echoed.iter().any(|v| v != "-") {
            t.row("    house answer, the made-up number*", echoed);
        }
    }
    t.render(out);
    if made_up_shown {
        out.push_str("  * lower is better: the house number sent was made up\n");
    }

    // The other forms, compactly.
    let mut other = Table::new(names.iter().map(|n| n.to_string()).collect());
    other.label_min = t.label_width();
    for form in ["fielded", "line-nopostcode"] {
        let cells: Vec<String> = names
            .iter()
            .map(|n| match get(n, form) {
                None => "-".into(),
                Some(a) if has_ref => format!(
                    "{} {}",
                    pct_of(a, a.answered),
                    opt_pct(a.within_m.as_ref().and_then(|w| w.get("100").copied()))
                ),
                Some(a) => pct_of(a, a.answered),
            })
            .collect();
        if cells.iter().any(|c| c != "-") {
            other.row(if form == "fielded" { "  fielded" } else { "  one line, no postcode" }, cells);
        }
    }
    if !other.rows.is_empty() {
        out.push_str(if has_ref { "  other forms: answered, within 100 m\n" } else { "  other forms: answered\n" });
        other.render(out);
    }
    if !has_ref && names.len() < 2 {
        out.push_str("  agreement needs a second system\n");
    }
    out.push('\n');
}

fn by_country(out: &mut String, r: &Report, b: &BatchInfo) {
    let rows: Vec<_> = r.by_country.iter().filter(|c| c.batch == b.id).collect();
    if rows.is_empty() {
        return;
    }
    let mut names: Vec<&str> = Vec::new();
    let mut countries: BTreeMap<&str, u64> = BTreeMap::new();
    for c in &rows {
        if !names.contains(&c.system.as_str()) {
            names.push(&c.system);
        }
        let e = countries.entry(&c.country).or_default();
        *e = (*e).max(c.rows);
    }
    let mut order: Vec<(&str, u64)> = countries.into_iter().collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let has_ref = b.reference != "none";
    let what = if has_ref { "answered / within 100 m" } else { "answered / house match" };
    wrap_into(
        out,
        "BY COUNTRY   ",
        "             ",
        &format!("{}, one-line form: {what} (countries with {MIN_GROUP}+ rows)", b.id),
    );
    let mut heads = vec!["rows".to_string()];
    heads.extend(names.iter().map(|n| n.to_string()));
    let mut t = Table::new(heads);
    t.corner = "  country".into();
    t.label_min = 12;
    t.sticky = 1;
    for (country, n) in order.iter().take(MAX_COUNTRIES) {
        let mut cells = vec![thousands(*n)];
        for name in &names {
            cells.push(match rows.iter().find(|c| c.country == *country && c.system == *name) {
                None => "-".into(),
                Some(c) if has_ref => format!("{} / {}", pct(c.answered), opt_pct(c.within_100m)),
                Some(c) => format!("{} / {}", pct(c.answered), opt_pct(c.house_match)),
            });
        }
        t.row(&format!("  {country}"), cells);
    }
    t.render(out);
    if order.len() > MAX_COUNTRIES {
        let _ = writeln!(out, "  and {} more countries in report.json", order.len() - MAX_COUNTRIES);
    }
    out.push('\n');
}

/// Rows per country, for a batch of several: every country, in columns read downwards, most
/// rows first.
fn countries(out: &mut String, b: &BatchInfo) {
    if b.country_rows.len() < 2 {
        return;
    }
    let n = b.country_rows.len();
    wrap_into(out, "COUNTRIES   ", "            ", &format!("{}: rows per country ({n} countries)", b.id));
    let total: u64 = b.country_rows.iter().map(|c| c.rows).sum();
    let cells: Vec<[String; 3]> = b
        .country_rows
        .iter()
        .map(|c| {
            let share = if total > 0 { c.rows as f64 / total as f64 } else { 0.0 };
            [country_code(&c.country).to_string(), thousands(c.rows), pct(share)]
        })
        .collect();
    let w: [usize; 3] = std::array::from_fn(|i| cells.iter().map(|c| c[i].chars().count()).max().unwrap_or(0));
    let (indent, gap) = (2, 3);
    let cell_w = w[0] + 1 + w[1] + 1 + w[2];
    let cols = ((WIDTH - indent + gap) / (cell_w + gap)).max(1);
    let lines = n.div_ceil(cols);
    for line in 0..lines {
        let mut s = " ".repeat(indent);
        for col in 0..cols {
            let Some(c) = cells.get(col * lines + line) else { break };
            if col > 0 {
                s += &" ".repeat(gap);
            }
            s += &format!("{:<a$} {:>r$} {:>p$}", c[0], c[1], c[2], a = w[0], r = w[1], p = w[2]);
        }
        out.push_str(s.trim_end());
        out.push('\n');
    }
    out.push('\n');
}

// ---------------------------------------------------------------------------------------------
// Speed

fn speed(out: &mut String, r: &Report) {
    let declared: Vec<(&str, &Declared)> =
        r.systems.iter().filter_map(|s| Some((s.name.as_str(), s.declared.as_ref()?))).collect();
    if r.speed_summary.is_empty() {
        if declared.iter().any(|(_, d)| !declared_line(d).is_empty()) {
            out.push_str(
                "SPEED   no speed run
",
            );
            declared_block(out, &declared);
            out.push('\n');
        }
        return;
    }
    let mut batches: Vec<&str> = Vec::new();
    for s in &r.speed_summary {
        if !batches.contains(&s.batch.as_str()) {
            batches.push(&s.batch);
        }
    }
    // A batch with only remote systems (one-at-a-time latency) is shown only when no batch has
    // a speed run, and then just the first.
    let measured = |b: &str| r.speed_summary.iter().any(|s| s.batch == b && !s.remote);
    if batches.iter().any(|b| measured(b)) {
        batches.retain(|b| measured(b));
    } else {
        batches.truncate(1);
    }
    for batch in &batches {
        let sums: Vec<&SpeedSummary> = r.speed_summary.iter().filter(|s| &s.batch == batch).collect();
        let rates: Vec<&SpeedRate> = r.speed.iter().filter(|s| &s.batch == batch).collect();
        speed_batch(out, batch, batches.len() > 1, &sums, &rates);
    }
    // After the last batch's block, before its blank line.
    if declared.iter().any(|(_, d)| !declared_line(d).is_empty()) {
        out.pop();
        declared_block(out, &declared);
        out.push('\n');
    }
}

/// "212 GB on disk, 38 GB resident, build 19 h, start-up 45 s": the disclosure file's figures.
fn declared_line(d: &Declared) -> String {
    let fig = |v: f64| num(v, if v < 10.0 { 1 } else { 0 });
    let mut parts = Vec::new();
    if let Some(v) = d.index_gb {
        parts.push(format!("{} GB on disk", fig(v)));
    }
    if let Some(v) = d.resident_gb {
        parts.push(format!("{} GB resident", fig(v)));
    }
    if let Some(v) = d.build_hours {
        parts.push(format!("build {} h", fig(v)));
    }
    if let Some(v) = d.startup_s {
        parts.push(format!("start-up {} s", fig(v)));
    }
    parts.join(", ")
}

/// The "declared by the operator" lines under SPEED: figures, then tuning when given.
fn declared_block(out: &mut String, declared: &[(&str, &Declared)]) {
    out.push_str("  declared by the operator\n");
    let nw = declared.iter().map(|(n, _)| n.len()).max().unwrap_or(0).max(12) + 1;
    for (name, d) in declared {
        let line = declared_line(d);
        let tuning = d.tuning.as_deref().map(str::trim).filter(|t| !t.is_empty());
        if line.is_empty() && tuning.is_none() {
            continue;
        }
        let lead = format!("    {name:<nw$}");
        let rest = " ".repeat(lead.len());
        if !line.is_empty() {
            wrap_into(out, &lead, &rest, &line);
        }
        if let Some(t) = tuning {
            wrap_into(out, if line.is_empty() { &lead } else { &rest }, &rest, &format!("tuning: {t}"));
        }
    }
}

fn speed_batch(out: &mut String, batch: &str, name_batch: bool, sums: &[&SpeedSummary], rates: &[&SpeedRate]) {
    let measured: Vec<&&SpeedSummary> = sums.iter().filter(|s| !s.remote).collect();
    let mut head = String::new();
    if name_batch {
        head += &format!("{batch}: ");
    }
    if let Some(s) = measured.first() {
        let runs = rates.iter().map(|r| r.runs).max().unwrap_or(1);
        let form = s.command.split_whitespace().skip_while(|t| *t != "--form").nth(1).unwrap_or("line");
        head += &format!(
            "the batch replayed open loop, {} s per rate after a {} s warm-up, {}, {}",
            num(s.duration_s, 0),
            num(s.warmup_s, 0),
            if runs > 1 {
                format!("median of {runs} runs per rate by p99 (spread: the p99 range)")
            } else {
                "one run per rate".into()
            },
            form_name(form)
        );
    } else {
        head += "no speed run";
    }
    wrap_into(out, "SPEED   ", "        ", &head);

    if !rates.is_empty() {
        let nw = rates.iter().map(|r| r.system.len()).max().unwrap_or(0).max(12) + 2;
        let spread = rates.iter().any(|r| r.runs > 1);
        let mut h = format!(
            "{:<w$}{:>8}{:>10}{:>9}{:>10}{:>10}{:>8}",
            "",
            "rate/s",
            "achieved",
            "p50 ms",
            "p99 ms",
            "p99.9 ms",
            "errors",
            w = nw + 2
        );
        if spread {
            h += &format!("{:>9}", "spread");
        }
        out.push_str(h.trim_end());
        out.push('\n');
        let mut last = "";
        for r in rates {
            let name = if r.system == last { "" } else { r.system.as_str() };
            last = &r.system;
            let mut l = format!(
                "  {:<nw$}{:>8}{:>10}{:>9}{:>10}{:>10}{:>8}",
                name,
                thousands(r.rate as u64),
                thousands(r.achieved.round() as u64),
                num(r.p50_ms, 1),
                num(r.p99_ms, 1),
                num(r.p999_ms, 1),
                format!("{:.2}%", r.errors * 100.0),
            );
            if spread {
                l += &format!("{:>9}", num(r.p99_spread_ms, 1));
            }
            if !r.held {
                l += "  FAILED";
            }
            out.push_str(&l);
            out.push('\n');
        }
        out.push('\n');
    }

    let _ =
        writeln!(out, "  highest rate held (p99 <= {} ms, errors <= {})", num(HELD_P99_MS, 0), pct_short(HELD_ERRORS));
    let nw = sums.iter().map(|s| s.system.len()).max().unwrap_or(0).max(12) + 2;
    for s in sums {
        let lead = format!("    {:<nw$}", s.system);
        if s.remote {
            let _ = writeln!(out, "{lead}no speed run: remote public service.");
            let _ = writeln!(
                out,
                "{}One at a time: p50 {}, p99 {} (not a speed result)",
                " ".repeat(lead.len()),
                opt_ms(s.one_at_a_time_p50_ms),
                opt_ms(s.one_at_a_time_p99_ms)
            );
            continue;
        }
        match s.held_rate {
            Some(rate) => {
                let per = s.per_vcpu.map(|p| num(p, if p < 10.0 { 1 } else { 0 })).unwrap_or_else(|| "-".into());
                let _ = writeln!(
                    out,
                    "{lead}{:>6} /s   {:>6} /s per vCPU   ({} vCPU)",
                    thousands(rate as u64),
                    per,
                    s.vcpus
                );
            }
            None => {
                let _ = writeln!(out, "{lead}none held");
            }
        }
    }
    out.push('\n');
}

// ---------------------------------------------------------------------------------------------
// Agreement

fn agreement(out: &mut String, b: &BatchInfo, a: &Agreement) {
    let mut head = format!("{}: no reference point", b.id);
    if b.class != "open" {
        head += "; rows are not published";
    }
    wrap_into(out, "AGREEMENT   ", "            ", &head);
    let mut names: Vec<&str> = Vec::new();
    for p in &a.pairs {
        for n in [&p.a, &p.b] {
            if !names.contains(&n.as_str()) {
                names.push(n);
            }
        }
    }
    out.push_str("  within 100 m of each other, of the rows both answered at house level\n");
    let mut t = Table::new(names[1..].iter().map(|n| n.to_string()).collect());
    for (i, row) in names[..names.len() - 1].iter().enumerate() {
        let cells = names[1..]
            .iter()
            .enumerate()
            .map(|(j, col)| {
                if j < i {
                    return String::new();
                }
                match a.pairs.iter().find(|p| p.a == *row && p.b == *col) {
                    Some(p) => format!("{} of {}", opt_pct(p.within_100m), thousands(p.both)),
                    None => "-".into(),
                }
            })
            .collect();
        t.row(&format!("    {row}"), cells);
    }
    t.render(out);
    out.push('\n');
}

// ---------------------------------------------------------------------------------------------
// Tables and formatting

/// Labels down the left, one right-aligned column per system; columns that do not fit in
/// [`WIDTH`] wrap into further blocks.
struct Table {
    heads: Vec<String>,
    rows: Vec<(String, Vec<String>)>,
    /// Text over the label column on the head line.
    corner: String,
    label_min: usize,
    min_col: usize,
    /// Leading columns repeated in every block (e.g. a row count).
    sticky: usize,
}

impl Table {
    fn new(heads: Vec<String>) -> Table {
        Table { heads, rows: Vec::new(), corner: String::new(), label_min: 28, min_col: 13, sticky: 0 }
    }
    fn row(&mut self, label: &str, cells: Vec<String>) {
        let label = if label.starts_with(' ') { label.to_string() } else { format!("  {label}") };
        self.rows.push((label, cells));
    }

    fn label_width(&self) -> usize {
        self.rows.iter().map(|r| r.0.len() + 2).max().unwrap_or(0).max(self.label_min).max(self.corner.len() + 1)
    }

    fn render(&self, out: &mut String) {
        if self.heads.is_empty() {
            return;
        }
        let lw = self.label_width();
        let widths: Vec<usize> = (0..self.heads.len())
            .map(|j| {
                let cells = self.rows.iter().filter_map(|r| r.1.get(j)).map(|c| c.len());
                cells.chain([self.heads[j].len()]).max().unwrap_or(0).saturating_add(2).max(self.min_col)
            })
            .collect();
        // Blocks of columns that fit.
        let sticky: Vec<usize> = (0..self.sticky.min(self.heads.len())).collect();
        let sticky_w: usize = sticky.iter().map(|j| widths[*j]).sum();
        let mut blocks: Vec<Vec<usize>> = Vec::new();
        let mut cur: Vec<usize> = Vec::new();
        let mut used = lw + sticky_w;
        for (j, w) in widths.iter().enumerate().skip(sticky.len()) {
            if !cur.is_empty() && used + w > WIDTH {
                blocks.push(std::mem::take(&mut cur));
                used = lw + sticky_w;
            }
            used += w;
            cur.push(j);
        }
        if !cur.is_empty() || blocks.is_empty() {
            blocks.push(cur);
        }
        for (bi, block) in blocks.iter().enumerate() {
            if bi > 0 {
                out.push('\n');
            }
            let cols: Vec<usize> = sticky.iter().chain(block.iter()).copied().collect();
            let mut h = format!("{:<lw$}", self.corner);
            for j in &cols {
                h += &format!("{:>w$}", self.heads[*j], w = widths[*j]);
            }
            out.push_str(h.trim_end());
            out.push('\n');
            for (label, cells) in &self.rows {
                let mut l = format!("{label:<lw$}");
                for j in &cols {
                    l += &format!("{:>w$}", cells.get(*j).map(String::as_str).unwrap_or("-"), w = widths[*j]);
                }
                out.push_str(l.trim_end());
                out.push('\n');
            }
        }
    }
}

/// Greedy word wrap at [`WIDTH`]: `first` before the first line, `rest` before the others.
fn wrap_into(out: &mut String, first: &str, rest: &str, text: &str) {
    let mut line = first.to_string();
    let mut empty = true;
    for word in text.split_whitespace() {
        if !empty && line.len() + 1 + word.len() > WIDTH {
            out.push_str(line.trim_end());
            out.push('\n');
            line = rest.to_string();
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    out.push_str(line.trim_end());
    out.push('\n');
}

/// A share of the counted rows, `-` when nothing was counted.
fn pct_of(a: &Accuracy, v: f64) -> String {
    if a.counted == 0 { "-".into() } else { pct(v) }
}

fn opt_pct(v: Option<f64>) -> String {
    v.map(pct).unwrap_or_else(|| "-".into())
}

/// 0.01 -> "1%", 0.125 -> "12.5%", 0.001 -> "0.1%".
fn pct_short(v: f64) -> String {
    let s = format!("{:.1}", v * 100.0);
    format!("{}%", s.strip_suffix(".0").unwrap_or(&s))
}

/// A number with thousands separators and `decimals` places: 1940.04 -> "1,940.0".
fn num(v: f64, decimals: usize) -> String {
    if !v.is_finite() {
        return "-".into();
    }
    let s = format!("{:.decimals$}", v.abs());
    let (int, frac) = s.split_once('.').map(|(i, f)| (i, Some(f))).unwrap_or((&s, None));
    let mut out = if v < 0.0 && s.chars().any(|c| c != '0' && c != '.') { "-".to_string() } else { String::new() };
    out += &thousands(int.parse().unwrap_or(0));
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

fn opt_metres(v: Option<f64>) -> String {
    v.map(|m| format!("{} m", num(m, 0))).unwrap_or_else(|| "-".into())
}

fn opt_ms(v: Option<f64>) -> String {
    v.map(|m| format!("{} ms", num(m, 0))).unwrap_or_else(|| "-".into())
}

fn form_name(f: &str) -> &str {
    match f {
        "line" => "one-line form",
        "fielded" => "fielded form",
        "line-nopostcode" => "one-line form without the postcode",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::schema::{AgreementPair, CountryRows, DeclaredData};

    #[test]
    fn rows_per_country_in_columns() {
        let codes: Vec<String> =
            (0..30).map(|i| format!("{}{}", (b'A' + i / 26) as char, (b'A' + i % 26) as char)).collect();
        // 30 countries, rows 30,000 down to 1,000 (already in the report's order).
        let country_rows: Vec<CountryRows> = codes
            .iter()
            .enumerate()
            .map(|(i, c)| CountryRows { country: c.clone(), rows: (30 - i as u64) * 1000 })
            .collect();
        let rows: u64 = country_rows.iter().map(|c| c.rows).sum();
        let atp = BatchInfo {
            id: "atp-x".into(),
            corpus: "atp".into(),
            title: "All The Places".into(),
            class: "open".into(),
            rows: rows as usize,
            size: rows as usize,
            named_only: true,
            max_source_share: 0.01,
            max_country_share: 0.05,
            max_per_address: 1,
            reference: "publisher".into(),
            country_rows,
            ..BatchInfo::default()
        };
        let uls = BatchInfo {
            id: "uls-x".into(),
            corpus: "uls".into(),
            title: "ULS".into(),
            class: "fetch-only".into(),
            rows: 500,
            size: 500,
            max_source_share: 1.0,
            max_country_share: 1.0,
            max_per_address: 1,
            reference: "none".into(),
            country_rows: vec![CountryRows { country: "US".into(), rows: 500 }],
            ..BatchInfo::default()
        };
        let report = Report { batches: vec![atp, uls], ..Report::default() };
        let txt = render(&report);
        let flat = txt.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("at most 1% from one scraper, 5% from one country, one row per address"), "{txt}");
        assert!(flat.contains("uls-x: ULS , seed 0, 500 rows, US only (US: 500 rows), one row per address"), "{txt}");
        assert!(txt.contains("COUNTRIES   atp-x: rows per country (30 countries)\n"), "{txt}");
        assert!(!txt.contains("COUNTRIES   uls-x"));
        assert!(txt.lines().all(|l| l.chars().count() <= WIDTH), "{txt}");
        // Every country once, read down the columns: the first line starts with the largest
        // and the next line with the second.
        let section: Vec<&str> =
            txt.lines().skip_while(|l| !l.starts_with("COUNTRIES")).skip(1).take_while(|l| !l.is_empty()).collect();
        assert!(section.len() > 1 && section.len() < 30, "{section:?}");
        assert!(
            section[0].starts_with("  AA 30,000 6.5%   AG 24,000") && section[1].starts_with("  AB 29,000"),
            "{section:?}"
        );
        for c in &codes {
            assert_eq!(section.iter().map(|l| l.matches(&format!("{c} ")).count()).sum::<usize>(), 1, "{c}");
        }
    }
    #[test]
    fn systems_wrap_wide_and_agreement_fits() {
        let sys = |name: &str, data: &[&str], countries: usize| SystemInfo {
            name: name.into(),
            version: Some("a long version string, with a build id 0123456789abcdef".into()),
            hosting: "self".into(),
            countries: (0..countries).map(|i| format!("C{i}")).collect(),
            adapter: "private".into(),
            declared: (!data.is_empty()).then(|| Declared {
                data: data.iter().map(|d| DeclaredData { name: d.to_string(), date: None }).collect(),
                ..Declared::default()
            }),
            ..SystemInfo::default()
        };
        let b = BatchInfo { id: "x".into(), reference: "none".into(), class: "open".into(), ..BatchInfo::default() };
        let pair = |a: &str, b: &str| AgreementPair { a: a.into(), b: b.into(), both: 1200, within_100m: Some(0.5) };
        let mut agreement = Agreement { batch: "x".into(), pairs: vec![pair("one", "two")] };
        let mut report = Report {
            batches: vec![b],
            systems: vec![sys("one", &[], 0), sys("two", &["oa", "osm"], 200)],
            agreement: vec![agreement.clone()],
            ..Report::default()
        };
        let txt = render(&report);
        let section: Vec<&str> =
            txt.lines().skip_while(|l| *l != "SYSTEMS").skip(1).take_while(|l| !l.is_empty()).collect();
        assert!(section.len() <= 5 && section[1].trim_start().starts_with("data: not declared"), "{txt}");
        assert!(section[3].trim_start().starts_with("data: oa, osm; covers C0"), "{txt}");
        assert!(txt.contains("50.0% of 1,200"), "{txt}");
        report.systems.push(sys("three", &[], 0));
        agreement.pairs.extend([pair("one", "three"), pair("two", "three")]);
        report.agreement = vec![agreement];
        let txt = render(&report);
        assert_eq!(txt.matches("50.0% of 1,200").count(), 3, "{txt}");
        assert!(txt.lines().all(|l| l.chars().count() <= WIDTH), "{txt}");
    }
}
