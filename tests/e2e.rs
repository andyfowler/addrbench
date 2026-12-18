//! End to end on the committed All The Places fixture, against the mock geocoder (port 0, no
//! network): sample, run two systems, speed, report; then check the three report files and a
//! few numbers.

use addrbench::cli::{Cli, MockMode};
use addrbench::report::schema::Report;
use clap::Parser;

fn ab(data: &std::path::Path, args: &str) {
    let mut argv = vec!["addrbench".to_string(), "--data".into(), data.display().to_string()];
    argv.extend(args.split_whitespace().map(String::from));
    addrbench::dispatch(Cli::try_parse_from(&argv).unwrap()).unwrap_or_else(|e| panic!("{args}: {e:#}"));
}

/// The error a command stops with.
fn ab_err(data: &std::path::Path, args: &str) -> String {
    let mut argv = vec!["addrbench".to_string(), "--data".into(), data.display().to_string()];
    argv.extend(args.split_whitespace().map(String::from));
    format!("{:#}", addrbench::dispatch(Cli::try_parse_from(&argv).unwrap()).expect_err(args))
}

#[test]
fn sample_run_speed_report() {
    let data = std::env::temp_dir().join(format!("addrbench-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/sources/atp/fixture.zip");

    // The fixture is a small cut: without --max-country-share 1, 5% of 200 rows from one
    // country would starve the batch.
    ab(
        &data,
        &format!(
            "sample atp --from {fixture} --snapshot 2000-01-01-00-00-00 --size 200 --max-source-share 0.5 \
             --max-country-share 1"
        ),
    );
    let d = addrbench::paths::Data::new(Some(&data));
    let (manifest, rows) = addrbench::batch::load(&d, "atp-200").unwrap();
    assert!(manifest.rows > 100 && manifest.rows <= 200, "{} rows", manifest.rows);
    assert!(
        manifest.command.ends_with("--max-source-share 0.5 --max-country-share 1 --max-per-address 1"),
        "{}",
        manifest.command
    );

    let nominatim = addrbench::mock::start(MockMode::Nominatim, rows.clone(), 0.0, 0.0).unwrap();
    let pelias = addrbench::mock::start(MockMode::Pelias, rows, 1.0, 0.02).unwrap();
    let disclosure = data.join("operator.toml");
    std::fs::write(&disclosure, "version = \"build-7  map-3\"\n").unwrap();
    ab(
        &data,
        &format!("run nominatim --base {} --name atp-200 --disclosure {}", nominatim.base(), disclosure.display()),
    );
    ab(&data, &format!("run pelias --base {} --name atp-200", pelias.base()));
    for (sys, mock, options) in [("nominatim", &nominatim, ""), ("pelias", &pelias, "--max-inflight 32 --vcpus 4")] {
        ab(
            &data,
            &format!(
                "speed {sys} --base {} --name atp-200 --rates 50,100 --duration 1 --warmup 0 {options}",
                mock.base()
            ),
        );
    }
    ab(&data, "report --name atp-200");

    let out = d.report(&["atp-200".to_string()]);
    for f in ["report.txt", "report.json", "report.html"] {
        assert!(out.join(f).is_file(), "{f} missing");
    }
    // Every command logged its own time; the runs say how long they waited on each system.
    let perf: Vec<serde_json::Value> = addrbench::util::read_jsonl(&data.join("perf.jsonl")).unwrap();
    assert!(perf.len() >= 5 && perf.iter().all(|l| l["ok"] == true && l["phases"].is_array()));
    let runs: Vec<&serde_json::Value> = perf.iter().filter_map(|l| l["runs"].as_array()).flatten().collect();
    let pelias_run = runs.iter().find(|r| r["system"] == "pelias").unwrap();
    assert!(pelias_run["sent"].as_u64().unwrap() > 0 && pelias_run["wait_share"].as_f64().unwrap() > 0.0);
    let report: Report = serde_json::from_slice(&std::fs::read(out.join("report.json")).unwrap()).unwrap();
    let line = |sys: &str| report.accuracy.iter().find(|a| a.system == sys && a.form == "line").unwrap();
    for sys in ["nominatim", "pelias"] {
        let a = line(sys);
        assert_eq!(a.rows as usize, manifest.rows);
        assert!(a.answered > 0.5 && a.answered < 1.0, "{sys} answered {}", a.answered);
        let within = a.within_m.as_ref().unwrap();
        assert!(within["10"] <= within["100"] && within["100"] <= within["1000"]);
        assert!(within["100"] > 0.3, "{sys} within 100 m {}", within["100"]);
    }
    // The mock's errors (2% of requests answered 500) show up as errors, not as misses.
    assert!(line("pelias").errors > 0.0 && line("nominatim").errors == 0.0);
    // Every query without an answer is logged locally as sent, and export leaves the log out.
    let run_dir = d.run("atp-200", "pelias");
    let answers: Vec<addrbench::answer::Answer> = addrbench::util::read_jsonl(&run_dir.join("answers.jsonl")).unwrap();
    let failures: Vec<addrbench::answer::Failure> =
        addrbench::util::read_jsonl(&run_dir.join("failures.jsonl")).unwrap();
    let unanswered = answers.iter().filter(|a| a.outcome != addrbench::answer::Outcome::Match).count();
    assert!(unanswered > 0 && failures.len() == unanswered, "{} logged, {unanswered} unanswered", failures.len());
    assert!(failures.iter().all(|f| f.request.starts_with(&format!("GET {}/", pelias.base()))));
    assert!(failures.iter().any(|f| f.status == Some(500)));
    let exported = data.join("export");
    ab(&data, &format!("export --name atp-200 --out {}", exported.display()));
    let mut stack = vec![exported];
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            stack.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        } else {
            assert_ne!(p.file_name().unwrap(), "failures.jsonl", "export copied the failures log");
        }
    }
    // Speed: the mock with 2% errors fails the first rate and stops. What the clean one holds
    // depends on how busy this computer is, so it is not checked.
    assert_eq!(report.speed_summary.iter().find(|s| s.system == "pelias").unwrap().held_rate, None);
    assert_eq!(report.speed.iter().filter(|s| s.system == "pelias").count(), 1);
    assert!(
        report
            .commands
            .iter()
            .any(|c| c.starts_with("addrbench sample atp --snapshot 2000-01-01-00-00-00 --seed 1 --size 200"))
    );
    let txt = std::fs::read_to_string(out.join("report.txt")).unwrap();
    assert!(txt.contains("ACCURACY"));
    // The report carries the resolved settings even when the operator relied on defaults.
    let run = report.commands.iter().find(|c| c.starts_with("addrbench run nominatim ")).unwrap();
    assert!(run.contains("--concurrency 8") && run.contains("--system-label 'build-7  map-3'"));
    assert!(!run.contains("operator.toml"));
    assert!(txt.contains("--system-label 'build-7  map-3'"));
    for summary in &report.speed_summary {
        let path = d.run("atp-200", &summary.system).join("speed.json");
        let speed: addrbench::answer::SpeedFile = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let (cap, cpus) = match summary.system.as_str() {
            "nominatim" => (4096, speed.machine.unwrap().threads),
            "pelias" => (32, 4),
            sys => panic!("unexpected speed result for {sys}"),
        };
        assert_eq!((speed.max_inflight, speed.vcpus), (cap, cpus));
        assert!(speed.command.contains(&format!("--max-inflight {cap} --vcpus {cpus}")));
        assert_eq!(summary.command, speed.command);
        assert!(report.commands.contains(&speed.command));
    }
    // Rows per country, in report.json and the text, adding up to the batch.
    let countries = &report.batches[0].country_rows;
    assert_eq!(countries.iter().map(|c| c.rows).sum::<u64>(), manifest.rows as u64);
    assert!(countries.windows(2).all(|w| w[0].rows >= w[1].rows));
    assert!(countries.len() > 1 && txt.contains("COUNTRIES   atp-200: rows per country"));
    assert!(txt.contains("one row per address"));

    // --label: a second run of the same built-in geocoder under its own name, for run and speed
    // alike, which compare and report then take.
    let base = pelias.base();
    assert!(ab_err(&data, &format!("run pelias --base {base} --name atp-200 --label a/b")).contains("--label"));
    ab(&data, &format!("run pelias --base {base} --name atp-200 --label pelias-v2 --rows 20"));
    ab(
        &data,
        &format!("speed pelias --base {base} --name atp-200 --label pelias-v2 --rates 50 --duration 1 --warmup 0"),
    );
    let v2 = d.run("atp-200", "pelias-v2");
    let meta: toml::Value = toml::from_str(&std::fs::read_to_string(v2.join("run.toml")).unwrap()).unwrap();
    assert_eq!((meta["system"].as_str(), meta["adapter"].as_str()), (Some("pelias-v2"), Some("builtin:pelias")));
    let commands = meta["commands"].as_array().unwrap();
    assert!(commands.len() == 2 && commands.iter().all(|c| c.as_str().unwrap().contains(" --label pelias-v2 ")));
    assert!(v2.join("speed.json").is_file());
    ab(&data, "compare pelias pelias-v2 --name atp-200");
    ab(&data, "report --name atp-200 --system pelias,pelias-v2");
    // A label with no run names the runs that are there, and leaves nothing behind.
    let missing = ab_err(&data, "compare pelias nope --name atp-200");
    assert!(missing.contains("no run labelled nope") && missing.contains("nominatim, pelias, pelias-v2"), "{missing}");
    assert!(!out.join("compare-pelias-line-vs-nope-line").exists());
    assert!(ab_err(&data, "report --name atp-200 --system nope").contains("no run labelled nope"));
    // The same run again resumes; another geocoder under its label is refused.
    ab(&data, &format!("run pelias --base {base} --name atp-200 --label pelias-v2 --rows 20"));
    let other = ab_err(&data, &format!("run nominatim --base {base} --name atp-200 --label pelias-v2"));
    assert!(other.contains("--label <label> to keep both"), "{other}");

    // export: a label that is an adapter file's run on any batch is private on every batch.
    ab(
        &data,
        &format!(
            "sample atp --from {fixture} --snapshot 2000-01-01-00-00-00 --size 50 --max-source-share 0.5 \
             --max-country-share 1 --name atp-b"
        ),
    );
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/adapters/pelias/adapter.toml");
    ab(&data, &format!("run {file} --base {base} --name atp-b"));
    let mixed = data.join("export-mixed");
    ab(&data, &format!("export --name atp-200,atp-b --out {}", mixed.display()));
    assert!(mixed.join("nominatim").is_dir() && mixed.join("pelias-v2").is_dir() && !mixed.join("pelias").exists());
    let _ = std::fs::remove_dir_all(&data);
}

/// The privacy property of `export`: a fetch-only batch (the synthetic ULS fixture) leaves no
/// street, label or coordinate in the exported tree, compressed files included.
#[test]
fn export_keeps_fetch_only_rows_home() {
    use std::io::{Read, Write};
    let data = std::env::temp_dir().join(format!("addrbench-e2e-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let zip_path = data.join("l_amat.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sources/uls/fixture");
    for name in ["counts", "EN.dat", "HD.dat"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&std::fs::read(fixture.join(name)).unwrap()).unwrap();
    }
    zip.finish().unwrap();

    ab(&data, &format!("sample uls --from {} --size 30 --name uls-x", zip_path.display()));
    let d = addrbench::paths::Data::new(Some(&data));
    let (_, rows) = addrbench::batch::load(&d, "uls-x").unwrap();
    let nominatim = addrbench::mock::start(MockMode::Nominatim, rows.clone(), 0.0, 0.0).unwrap();
    let pelias = addrbench::mock::start(MockMode::Pelias, rows.clone(), 0.0, 0.0).unwrap();
    ab(&data, &format!("run nominatim --base {} --name uls-x", nominatim.base()));
    ab(&data, &format!("run pelias --base {} --name uls-x", pelias.base()));
    let out = data.join("export");
    ab(&data, &format!("export --name uls-x --out {}", out.display()));

    let mut needles: Vec<String> = rows.iter().map(|r| r.street.clone()).collect();
    for sys in ["nominatim", "pelias"] {
        let answers: Vec<addrbench::answer::Answer> =
            addrbench::util::read_jsonl(&d.run("uls-x", sys).join("answers.jsonl")).unwrap();
        needles.extend(answers.iter().filter_map(|a| a.label.clone()));
        needles.extend(answers.iter().filter_map(|a| a.lat.map(|l| format!("{l:.5}"))));
    }
    let mut stack = vec![out.clone()];
    let mut overlays = 0;
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            stack.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        let bytes = std::fs::read(&p).unwrap();
        let mut text = String::new();
        if p.extension().is_some_and(|e| e == "gz") {
            flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut text).unwrap();
        } else {
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        overlays += usize::from(p.ends_with("overlay.jsonl.gz") && text.contains("\"dist_m\""));
        let leaked = needles.iter().filter(|n| !n.is_empty() && text.contains(n.as_str())).count();
        assert_eq!(leaked, 0, "{} holds {leaked} street, label or coordinate strings", p.display());
    }
    assert_eq!(overlays, 2, "an overlay with distances per system");
    let _ = std::fs::remove_dir_all(&data);
}
