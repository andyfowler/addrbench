//! The operator's disclosure file: what addrbench cannot measure about a system (its version,
//! data and dates, index size, memory, build and start-up time, how it was started, tuning).
//! `--disclosure FILE` on `run` or `speed` checks it and copies it, comments and all, into each
//! run directory as `disclosure.toml`; the scorer reads it into `systems[].declared`. The
//! template is `docs/disclosure.toml`.

use std::path::Path;

use anyhow::{Context, Result};

use crate::paths::files;
use crate::report::schema::Declared;

/// Read and check a disclosure file.
pub fn read(path: &Path) -> Result<Declared> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let what = || format!("{}: not a disclosure file (see docs/disclosure.toml)", path.display());
    let table: toml::Table = toml::from_str(&text).with_context(what)?;
    for key in table.keys().filter(|k| !KEYS.contains(&k.as_str())) {
        eprintln!("note: {}: key {key:?} is not one addrbench reads (see docs/disclosure.toml)", path.display());
    }
    toml::from_str(&text).with_context(what)
}

/// The keys of [`Declared`].
const KEYS: [&str; 8] = ["version", "data", "index_gb", "resident_gb", "build_hours", "startup_s", "started", "tuning"];

/// Copy a checked disclosure file into a run directory.
pub fn copy_into(src: &Path, run_dir: &Path) -> Result<()> {
    read(src)?;
    let bytes = std::fs::read(src)?;
    crate::util::write_atomic(&run_dir.join(files::DISCLOSURE), &bytes)
}

/// The disclosure in a run directory, if there is one.
pub fn load(run_dir: &Path) -> Result<Option<Declared>> {
    let path = run_dir.join(files::DISCLOSURE);
    if !path.is_file() {
        return Ok(None);
    }
    read(&path).map(Some)
}
