//! The commands behind a report in the short form the page shows: options left at their defaults
//! are dropped, addresses and paths of this machine become placeholders, and commands that differ
//! only in their batch share a line. The original strings are in report.json.

use serde::Serialize;

use crate::cli::SAMPLE_ALL;
use crate::report::schema::BatchInfo;
use crate::row::Form;
use crate::thresholds::{
    MAX_COUNTRY_SHARE, MAX_INFLIGHT, MAX_PER_ADDRESS, MAX_SOURCE_SHARE, RATE_SECONDS, RATES, SAMPLE_SIZE,
    WARMUP_SECONDS,
};

#[derive(Serialize, Clone, Debug, PartialEq)]
pub(super) struct Command {
    /// The geocoder it ran; `None` for every other command.
    pub system: Option<String>,
    pub text: String,
}

/// The order the commands are shown in, which is the order to run them in.
const VERBS: [&str; 4] = ["sample", "run", "speed", "report"];

/// One command taken apart.
struct Parsed {
    verb: String,
    /// The corpus, or the geocoder: a built-in's name, an adapter file's path, or the run's name
    /// when `--adapter` gives the file.
    subject: String,
    options: Vec<(String, String)>,
}

pub(super) fn short(commands: &[String], batches: &[BatchInfo]) -> Vec<Command> {
    let ids: Vec<&str> = batches.iter().map(|b| b.id.as_str()).collect();
    let mut parsed: Vec<Parsed> = commands.iter().filter_map(|c| parse(c)).collect();
    parsed.sort_by_key(|p| VERBS.iter().position(|v| *v == p.verb));

    // Each distinct line, with the batches it was run on.
    let mut lines: Vec<(String, Option<String>, String, Vec<String>)> = Vec::new();
    for p in &parsed {
        let (system, head, tail) = shorten(p);
        let on = p.options.iter().filter(|(o, _)| on_batch(p, o)).flat_map(|(_, v)| v.split(',').map(str::to_string));
        match lines.iter_mut().find(|(h, s, t, _)| (h, s, t) == (&head, &system, &tail)) {
            Some((_, _, _, all)) => {
                for b in on {
                    if !all.contains(&b) {
                        all.push(b);
                    }
                }
            }
            None => lines.push((head, system, tail, on.collect())),
        }
    }

    // One `sample all`, when every corpus was drawn alike.
    let samples: Vec<&str> =
        lines.iter().filter(|(h, ..)| h.starts_with("addrbench sample ")).map(|(_, _, t, _)| t.as_str()).collect();
    let corpora = |c: &str| lines.iter().any(|(h, ..)| *h == format!("addrbench sample {c}"));
    if samples.len() == SAMPLE_ALL.len()
        && samples.iter().all(|t| *t == samples[0])
        && SAMPLE_ALL.iter().all(|c| corpora(c.as_str()))
    {
        let tail = samples[0].to_string();
        lines.drain(..SAMPLE_ALL.len());
        lines.insert(0, ("addrbench sample all".into(), None, tail, Vec::new()));
    }

    let mut out = Vec::new();
    if ids.len() > 1 {
        out.push(Command { system: None, text: format!("BATCHES={}", ids.join(",")) });
    }
    for (head, system, tail, on) in lines {
        let batch = match on.len() {
            0 => String::new(),
            n if n > 1 && n == ids.len() => " --name $BATCHES".into(),
            _ => format!(" --name {}", on.join(",")),
        };
        out.push(Command { system, text: format!("{head}{batch}{tail}") });
    }
    out
}

/// Whether `option` names the batches a command works on: `--name`, or `--batch` in older records.
/// For `sample`, `--name` is the batch it makes, and stays with its other options.
fn on_batch(p: &Parsed, option: &str) -> bool {
    option == "--batch" || (option == "--name" && p.verb != "sample")
}

/// The system, the command up to its batch, and what follows the batch.
fn shorten(p: &Parsed) -> (Option<String>, String, String) {
    let has = |name: &str| p.options.iter().any(|(o, _)| o == name);
    // The run's name: its label, else the subject. An adapter file's path stays on this machine:
    // the page shows `<run>.toml` in its place, which names the run without a label.
    let label = p.options.iter().find(|(o, _)| o == "--label").map(|(_, v)| v.as_str());
    let file = p.verb != "sample" && p.subject.ends_with(".toml");
    let run = label.unwrap_or(&p.subject);
    let subject = if file { format!("{run}.toml") } else { p.subject.clone() };
    let (mut base, mut rest, mut adapter) = (String::new(), String::new(), String::new());
    for (name, value) in &p.options {
        match name.as_str() {
            // Given elsewhere on the page: the batches, the source releases, the versions.
            "--snapshot" | "--system-label" | "--system-version" => {}
            _ if on_batch(p, name) => {}
            "--label" if file => {}
            "--base-url" | "--base" => base = " --base-url $URL".into(),
            "--adapter" => adapter = format!(" --adapter {run}.toml"),
            _ if is_default(p, name, value, has("--country")) => {}
            _ if value.is_empty() => rest += &format!(" {name}"),
            _ => rest += &format!(" {name} {value}"),
        }
    }
    let system = (!matches!(p.verb.as_str(), "sample" | "report")).then(|| {
        let hint = if has("--country-hint") { "+country" } else { "" };
        format!("{run}{hint}")
    });
    let head = format!("addrbench {} {subject}", p.verb);
    (system, head.trim_end().to_string(), format!("{base}{rest}{adapter}"))
}

fn is_default(p: &Parsed, option: &str, value: &str, one_country: bool) -> bool {
    let join = |v: Vec<String>| v.join(",");
    let grouped = matches!(p.subject.as_str(), "atp" | "fsq");
    let worldwide = matches!(p.subject.as_str(), "atp" | "fsq" | "lei") && !one_country;
    let default = match (p.verb.as_str(), option) {
        ("sample", "--seed") => "1".to_string(),
        ("sample", "--size") => SAMPLE_SIZE.to_string(),
        ("sample", "--max-source-share") => if grouped { MAX_SOURCE_SHARE } else { 1.0 }.to_string(),
        ("sample", "--max-country-share") => if worldwide { MAX_COUNTRY_SHARE } else { 1.0 }.to_string(),
        ("sample", "--max-per-address") => MAX_PER_ADDRESS.to_string(),
        ("run", "--forms") => join(Form::DEFAULT.iter().map(|f| f.as_str().to_string()).collect()),
        ("speed", "--rates") => join(RATES.iter().map(u32::to_string).collect()),
        ("speed", "--runs") => "1".into(),
        ("speed", "--duration") => RATE_SECONDS.to_string(),
        ("speed", "--warmup") => WARMUP_SECONDS.to_string(),
        ("speed", "--max-inflight") => MAX_INFLIGHT.to_string(),
        ("speed", "--form") => Form::Line.as_str().into(),
        _ => return false,
    };
    value == default
}

/// `None` for a line that is not an addrbench command this knows.
fn parse(command: &str) -> Option<Parsed> {
    let mut words = words(command).into_iter().peekable();
    if words.next()? != "addrbench" {
        return None;
    }
    let verb = words.next().filter(|v| VERBS.contains(&v.as_str()))?;
    let subject = words.next_if(|w| !w.starts_with("--")).unwrap_or_default();
    let mut options = Vec::new();
    while let Some(name) = words.next() {
        let value = words.next_if(|w| !w.starts_with("--")).unwrap_or_default();
        options.push((name, value));
    }
    Some(Parsed { verb, subject, options })
}

/// A command line's words: single quotes group, a backslash outside them takes the next character
/// as it is (how [`crate::cli`] writes an option that needs quoting).
fn words(command: &str) -> Vec<String> {
    let (mut out, mut word, mut quoted, mut started) = (Vec::new(), String::new(), false, false);
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => (quoted, started) = (!quoted, true),
            '\\' if !quoted => word.extend(chars.next()),
            c if c.is_whitespace() && !quoted => {
                if started || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                started = false;
            }
            c => word.push(c),
        }
    }
    if started || !word.is_empty() {
        out.push(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command as Sub};
    use clap::Parser;

    /// What each command writes into its records, as it would for this command line.
    fn canonical(line: &str) -> String {
        match Cli::try_parse_from(words(line)).unwrap().command {
            Sub::Run(a) => a.canonical(),
            Sub::Speed(a) => a.canonical(),
            Sub::Report(a) => a.canonical(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn speed_settings_survive_replay_and_shortening() {
        let command = canonical(
            "addrbench speed private --name demo --adapter 'my team'\\''s/test.toml' \
             --base 'http://localhost:8000/?a=b&c=d' --max-inflight 32 --vcpus 4 --country-hint",
        );
        let Sub::Speed(replay) = Cli::try_parse_from(words(&command)).unwrap().command else { panic!() };
        assert_eq!(replay.target.adapter.unwrap(), std::path::Path::new("my team's/test.toml"));
        assert_eq!(replay.target.base_url.as_deref(), Some("http://localhost:8000/?a=b&c=d"));
        assert_eq!((replay.max_inflight, replay.vcpus, replay.country_hint), (32, Some(4), true));
        assert_eq!(
            short(&[command], &[])[0].text,
            "addrbench speed private --name demo --base-url $URL --max-inflight 32 --vcpus 4 --country-hint --adapter private.toml"
        );
    }

    /// The defaults written out by the commands themselves come off again, so this fails when a
    /// default changes and `is_default` does not.
    #[test]
    fn defaults_and_local_details_are_left_out() {
        let batches = ["atp-100k", "lei-100k"].map(|id| BatchInfo { id: id.into(), ..BatchInfo::default() });
        let shown =
            |commands: &[String]| -> Vec<String> { short(commands, &batches).into_iter().map(|c| c.text).collect() };
        let mut commands = vec![
            "addrbench sample atp --snapshot 2026 --seed 1 --size 50000 --max-source-share 0.01 \
             --max-country-share 0.05 --max-per-address 1"
                .to_string(),
            "addrbench sample lei --snapshot 2026 --seed 7 --size 50000 --max-source-share 1 \
             --max-country-share 0.05 --max-per-address 1"
                .to_string(),
        ];
        for batch in ["atp-100k", "lei-100k"] {
            let on = format!("--base http://10.0.0.9:1 --name {batch}");
            commands
                .push(canonical(&format!("addrbench run a {on} --system-version 'it''s 1 --size 2' --concurrency 4")));
            commands.push(canonical(&format!("addrbench run b {on} --adapter /home/me/private/x.toml --country-hint")));
        }
        commands.push(canonical("addrbench speed a --base http://10.0.0.9:1 --name atp-100k --runs 3"));
        // A second build of a built-in under its own label, and an adapter file given by path,
        // recorded as the commands record it: with the name inside the file as the label.
        commands.push(canonical("addrbench run a --base http://10.0.0.9:2 --name atp-100k --label a-v2"));
        let Sub::Run(by_path) =
            Cli::try_parse_from(words("addrbench run /home/me/x.toml --name atp-100k")).unwrap().command
        else {
            panic!()
        };
        let by_path = crate::cli::RunArgs { target: by_path.target.recorded("mine"), ..by_path };
        commands.push(by_path.canonical());
        // As versions before `--name` recorded it.
        commands.push("addrbench report --batch atp-100k,lei-100k".to_string());
        assert_eq!(
            shown(&commands),
            [
                "BATCHES=atp-100k,lei-100k",
                "addrbench sample atp",
                "addrbench sample lei --seed 7",
                "addrbench run a --name $BATCHES --base-url $URL --concurrency 4",
                "addrbench run b --name $BATCHES --base-url $URL --country-hint --adapter b.toml",
                "addrbench run a --name atp-100k --base-url $URL --label a-v2",
                "addrbench run mine.toml --name atp-100k",
                "addrbench speed a --name atp-100k --base-url $URL --runs 3",
                "addrbench report --name $BATCHES",
            ]
        );
        let systems: Vec<Option<String>> = short(&commands, &batches).into_iter().map(|c| c.system).collect();
        assert_eq!(systems[4..7], ["b+country", "a-v2", "mine"].map(|s| Some(s.to_string())));

        // Every corpus drawn by the one rule: one command.
        let draws: Vec<String> = SAMPLE_ALL
            .iter()
            .map(|c| format!("addrbench sample {} --snapshot x --seed 1 --size 50 --max-per-address 1", c.as_str()))
            .collect();
        assert_eq!(shown(&draws)[1..], ["addrbench sample all --size 50"]);
    }
}
