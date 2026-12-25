//! Small offline fixtures for observable CLI contracts.
use addrbench::{
    batch::{self, Manifest},
    cli::Cli,
    paths::Data,
    row::Row,
};
use clap::Parser;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

struct Case {
    dir: PathBuf,
    data: Data,
}
impl Case {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "addrbench-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let data = Data::new(Some(&dir));
        let case = Self { dir, data };
        case.batch("Main");
        case
    }
    fn batch(&self, street: &str) {
        let rows:Vec<Row>=(0..25).map(|i|serde_json::from_value(json!({"id":format!("r{i}"),"corpus":"atp","source":"test","source_id":i.to_string(),
            "street":if i==0{String::new()}else{format!("{i} {street} St")},"full":if i==0{Some("42 Broad St")}else{None},
            "postcode":"98101","country":"US","lat":40.,"lon":-71.})).unwrap()).collect();
        let manifest = Manifest {
            id: "fixture".into(),
            corpus: "atp".into(),
            class: "open".into(),
            rows: rows.len(),
            reference: "publisher".into(),
            ..Default::default()
        };
        batch::write(&self.data, &manifest, &rows).unwrap();
    }
    fn run(&self, cmd: &str) -> anyhow::Result<()> {
        let mut cli = Cli::try_parse_from(std::iter::once("addrbench").chain(cmd.split_whitespace()))?;
        cli.data = Some(self.dir.clone());
        addrbench::dispatch(cli)
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn paired_gains_losses_and_eligibility() {
    let c = Case::new("compare");
    for sys in ["a", "b"] {
        let dir = c.data.run("fixture", sys);
        fs::create_dir_all(&dir).unwrap();
        let mut answers = Vec::new();
        for i in 0..25 {
            if i == 24 && sys == "b" {
                continue;
            }
            // r8: far on both sides, b at house level: gaining a far house is a regression.
            let far = (i == 1 && sys == "a") || (i == 2 && sys == "b") || i == 8;
            let mut line = json!({"id":format!("r{i}"),"form":"line","outcome":"match","level":"interpolated","lat":if far{41.}else{40.},"lon":-71.,"country":"usa"});
            if far && i != 8 {
                line["country"] = json!("ca");
            }
            if i == 3 {
                line["country"] = Value::Null;
            }
            if i == 4 || (i == 8 && sys == "a") {
                line["level"] = json!("street");
            }
            if i == 5 && sys == "a" {
                line = json!({"id":"r5","form":"line","outcome":"no_match"});
            }
            answers.push(line.clone());
            if i != 0 && i != 6 {
                line["form"] = json!("fielded");
                if i == 7 {
                    line["outcome"] = json!("no_match");
                }
                answers.push(line);
            }
        }
        answers.reverse();
        addrbench::util::write_jsonl(&dir.join("answers.jsonl"), &answers).unwrap();
    }
    c.run("compare a b --batch fixture").unwrap();
    let root = c.data.report(&["fixture".into()]);
    let out = root.join("compare-a-line-vs-b-line");
    let summary: Value = serde_json::from_slice(&fs::read(out.join("compare.json")).unwrap()).unwrap();
    let x = &summary["batches"][0];
    assert_eq!(x["paired"], 24);
    assert_eq!(x["candidate_missing"], 1);
    let m = &x["metrics"];
    assert_eq!(m["within_100m"]["gained"], 2);
    assert_eq!(m["within_100m"]["lost"], 1);
    assert_eq!(m["house_over_10km"]["gained"], 2);
    assert_eq!(m["wrong_country"]["rows"], 22);
    for (file, count) in [("improved", 2), ("regressed", 2)] {
        assert_eq!(fs::read_to_string(out.join(format!("{file}.jsonl"))).unwrap().lines().count(), count);
    }
    c.run("report --batch fixture").unwrap();
    let report: Value = serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    let a = report["accuracy"].as_array().unwrap().iter().find(|r| r["form"] == "line" && r["system"] == "a").unwrap();
    assert_eq!(a["consistency_rows"], 22);
    assert_eq!(a["same_all_forms"], 21. / 22.);
    assert_eq!(a["country_checked"], 23);
    assert_eq!(a["wrong_country"], 1. / 23.);
    assert_eq!(a["house_within_100m"], 21. / 25.);
    assert_eq!(a["house_over_10km"], 1. / 25.);
}

/// Another number's house is no gain over the street, and no match to keep.
#[test]
fn a_house_with_another_number_is_not_an_improvement() {
    let c = Case::new("number");
    // every answer is at the reference point; r1 to r3 differ: (level, number) in a, then in b
    let changed = |i: usize| match i {
        1 => [("address", "1"), ("address", "3")], // loses the number asked for
        2 => [("street", ""), ("address", "9")],   // the street, then a neighbour
        3 => [("address", "5"), ("address", "3")], // finds the number asked for
        _ => [("address", "same"), ("address", "same")],
    };
    for (k, sys) in ["a", "b"].into_iter().enumerate() {
        let dir = c.data.run("fixture", sys);
        fs::create_dir_all(&dir).unwrap();
        let answers: Vec<Value> = (0..25)
            .map(|i| {
                let (level, number) = changed(i)[k];
                let number = if number == "same" { i.to_string() } else { number.to_string() };
                json!({"id":format!("r{i}"),"form":"line","outcome":"match","level":level,"lat":40.,"lon":-71.,"country":"us",
                    "number":(!number.is_empty()).then_some(number)})
            })
            .collect();
        addrbench::util::write_jsonl(&dir.join("answers.jsonl"), &answers).unwrap();
    }
    c.run("compare a b --batch fixture").unwrap();
    let out = c.data.report(&["fixture".into()]).join("compare-a-line-vs-b-line");
    let ids = |file: &str| -> Vec<String> {
        let text = fs::read_to_string(out.join(file)).unwrap();
        text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!((ids("improved.jsonl"), ids("regressed.jsonl")), (vec!["r3".to_string()], vec!["r1".to_string()]));
    assert_eq!(ids("changes.jsonl").len(), 3);
    let summary: Value = serde_json::from_slice(&fs::read(out.join("compare.json")).unwrap()).unwrap();
    let m = &summary["batches"][0]["metrics"];
    assert_eq!((&m["house"]["gained"], &m["house"]["lost"]), (&json!(1), &json!(0)));
    assert_eq!((&m["house_match"]["gained"], &m["house_match"]["lost"]), (&json!(1), &json!(1)));
}

#[test]
fn resume_tracks_contents_and_version_before_appending() {
    let c = Case::new("resume");
    let adapter = c.dir.join("local.toml");
    fs::write(
        &adapter,
        r#"name="local"
[command]
argv=["sh","-c","while read line; do echo '{\"outcome\":\"no_match\"}'; done"]
"#,
    )
    .unwrap();
    let run = |version: &str, rows: usize| {
        c.run(&format!(
            "run geo --adapter {} --forms line,made-up-number --batch fixture --rows {rows} --system-version {version}",
            adapter.display()
        ))
    };
    run("v1", 2).unwrap();
    let dir = c.data.run("fixture", "geo");
    let file = dir.join("answers.jsonl");
    let before = fs::read(&file).unwrap();
    assert!(run("v2", 3).is_err());
    c.batch("Changed");
    assert!(run("v1", 3).is_err());
    assert!(c.run("report --batch fixture").is_err());
    assert_eq!(fs::read(&file).unwrap(), before);
    c.batch("Main");
    run("v1", 3).unwrap();
    // Three line answers; of r0..r2 only r2 is chosen for a made-up number (r0 has no street).
    let answers: Vec<Value> = addrbench::util::read_jsonl(&file).unwrap();
    assert_eq!(answers.len(), 4);
    assert!(answers.iter().any(|r| r["id"] == "r2" && r["mutation"]["sent"] == "100002"));
    c.run("report --batch fixture").unwrap();
    let corrupted = fs::read_to_string(&file).unwrap().replace("100002", "100099");
    fs::write(&file, corrupted).unwrap();
    assert!(c.run("report --batch fixture").is_err());
}
