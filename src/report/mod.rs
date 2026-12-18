//! `addrbench report`: score, then write report.txt, report.json and report.html.

pub mod html;
pub mod schema;
pub mod text;

use std::path::Path;

use anyhow::{Context, Result};

use crate::paths::{Data, files};
use schema::Report;

pub fn cmd(data: &Data, args: &crate::cli::ReportArgs) -> Result<()> {
    let timer = crate::perf::phase("report: load and score");
    let mut report = crate::score::build(data, &args.batch, &args.system, &args.canonical())?;
    timer.end();
    let _timer = crate::perf::phase("report: render and write");
    let out = args.out.clone().unwrap_or_else(|| data.report(&args.batch));
    std::fs::create_dir_all(&out)?;
    place_misses(data, &mut report, &out)?;
    let txt = text::render(&report);
    crate::util::write_atomic(&out.join("report.txt"), txt.as_bytes())?;
    crate::util::write_atomic(&out.join("report.json"), serde_json::to_string_pretty(&report)?.as_bytes())?;
    crate::util::write_atomic(&out.join("report.html"), html::render(&report).as_bytes())?;
    print!("{txt}");
    eprintln!();
    for f in ["report.txt", "report.json", "report.html"] {
        eprintln!("{}", out.join(f).display());
    }
    Ok(())
}

/// Put each full list of misses beside the page that links to it, as `misses/<batch>-<system>.jsonl`:
/// open batches only ([`Report::miss_files`]), with what the corpus's licence asks to go with its
/// rows. A hard link where the disk allows it: it takes no space, and since a later `report` renames
/// a new list into the run directory, this report keeps the one it counted.
fn place_misses(data: &Data, report: &mut Report, out: &Path) -> Result<()> {
    let dir = out.join("misses");
    for f in &mut report.miss_files {
        let from = data.run(&f.batch, &f.system).join(files::MISSES);
        if !from.is_file() {
            continue;
        }
        std::fs::create_dir_all(&dir)?;
        let name = format!("{}-{}.jsonl", f.batch, f.system);
        let to = dir.join(&name);
        if to.exists() {
            std::fs::remove_file(&to).with_context(|| format!("replacing {}", to.display()))?;
        }
        if std::fs::hard_link(&from, &to).is_err() {
            std::fs::copy(&from, &to).with_context(|| format!("writing {}", to.display()))?;
        }
        f.file = Some(format!("misses/{name}"));
    }
    for b in report.batches.iter().filter(|b| dir.is_dir() && b.class == "open") {
        for (name, text) in crate::corpus::source_by_name(&b.corpus).map(|s| s.notices()).unwrap_or(&[]) {
            crate::util::write_atomic(&dir.join(format!("{}-{name}", b.corpus)), text.as_bytes())?;
        }
    }
    Ok(())
}
