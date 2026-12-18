//! Snapshots pinned file by file (`fsq`, `lei`, `openalex`, `uspto`): each file's bytes and sha256 are committed in
//! `sources/<corpus>/manifest.toml`. A file is downloaded into the data directory, or, with
//! `--from`, a local copy is checked against the pin and recorded where it is, by a symlink, so
//! a large set is never copied. Either way `download.toml` lists every file with its sha256,
//! and every later use re-hashes them.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::Snapshot;
use super::uls::{self, DownloadRecord, FileRecord};
use crate::paths::Data;
use crate::util;

/// One file of a snapshot as the manifest pins it. A snapshot that is not pinned (`lei
/// --snapshot latest`) has neither bytes nor sha256: they are recorded at the first fetch.
#[derive(Clone, Debug)]
pub struct Pin {
    /// Path inside the snapshot directory, e.g. `places/12.parquet`.
    pub name: String,
    pub url: String,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
}

/// Where `--from` holds `name`: `<from>/<name>`, `<from>/<file name>`, or `from` itself.
pub fn locate(from: &Path, name: &str) -> Option<PathBuf> {
    let base = Path::new(name).file_name()?;
    if from.is_file() {
        return (from.file_name() == Some(base)).then(|| from.to_path_buf());
    }
    [from.join(name), from.join(base)].into_iter().find(|p| p.is_file())
}

/// Bring every pinned file into `dir`, checked: linked from `from` when it holds the file,
/// else downloaded. Fails, keeping nothing unchecked, on any size or sha256 that differs from
/// the pin.
pub(super) fn assemble(label: &str, dir: &Path, pins: &[Pin], from: Option<&Path>) -> Result<Vec<FileRecord>> {
    if let Some(f) = from
        && !f.exists()
    {
        bail!("--from {}: no such file or directory", f.display());
    }
    let local: Vec<Option<PathBuf>> = pins.iter().map(|p| from.and_then(|f| locate(f, &p.name))).collect();
    if let Some(f) = from {
        let found = local.iter().flatten().count();
        if found == 0 {
            bail!("--from {}: holds none of {label}'s files (e.g. {})", f.display(), pins[0].name);
        }
        let rest =
            if found < pins.len() { format!("; downloading the other {}", pins.len() - found) } else { String::new() };
        eprintln!("{label}: checking {found} of {} files in {} against the pin{rest} ...", pins.len(), f.display());
    } else {
        let total: u64 = pins.iter().filter_map(|p| p.bytes).sum();
        let size = if total > 0 { format!(", {}", uls::mb(total)) } else { String::new() };
        eprintln!("{label} is not here yet: downloading {} files{size} ...", pins.len());
    }
    let done = AtomicUsize::new(0);
    let items: Vec<(&Pin, &Option<PathBuf>)> = pins.iter().zip(&local).collect();
    let results = uls::parallel_map(&items, |(pin, src)| -> Result<FileRecord> {
        let dest = dir.join(&pin.name);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let (sha256, bytes) = match src {
            Some(src) => link_in(src, &dest, pin)?,
            None => download(&pin.url, &dest, pin)?,
        };
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        if pins.len() >= 10 && n.is_multiple_of(pins.len() / 10) && n < pins.len() {
            eprintln!("  {n} of {} files checked", pins.len());
        }
        Ok(FileRecord { name: pin.name.clone(), url: pin.url.clone(), sha256, bytes })
    });
    results.into_iter().collect()
}

/// A release pinned file by file in a manifest's `[[snapshot]]` (`fsq`, `openalex`, `uspto`).
/// One release may be pinned more than once, one entry per copy holding it.
#[derive(Deserialize, Clone, Debug)]
pub struct Release {
    pub id: String,
    /// `{file}` is replaced by each file's name.
    pub url: String,
    /// Records in the release: a tripwire against a truncated or changed copy.
    #[serde(default)]
    pub records: Option<u64>,
    pub files: Vec<PinnedFile>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct PinnedFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

/// Fetch release `id` of `corpus` (pinned in `releases`): reuse the download record when it
/// is here (re-hashing every file), else link the files from `from` or download them, checked
/// against the pins. `label` names the corpus in messages.
pub fn fetch_release(
    data: &Data,
    corpus: &str,
    label: &str,
    releases: &[Release],
    id: &str,
    from: Option<&Path>,
) -> Result<Snapshot> {
    // A release may be pinned more than once, one entry per copy holding it (the first is
    // downloaded); a download or `--from` copy is accepted if it matches any of them.
    let copies: Vec<&Release> = releases.iter().filter(|s| s.id == id).collect();
    let Some(&first) = copies.first() else {
        let mut known: Vec<&str> = releases.iter().map(|s| s.id.as_str()).collect();
        known.dedup();
        bail!(
            "{label} {id} is not pinned in sources/{corpus}/manifest.toml (pinned: {}). \
             A release is added there, file by file, before it is fetched.",
            known.join(", ")
        );
    };
    let dir = data.downloads(corpus, id);
    if let Some(rec) = uls::load_record(&dir)? {
        eprintln!("{label} {id} is here: checking the sha256 of its {} files ...", rec.files.len());
        uls::verify_files(&dir, &rec)?;
        if !copies.iter().any(|rel| matches_pins(rel, &rec)) {
            bail!("the download record of {label} {id} does not match its pins: fetch it again");
        }
        if from.is_some() {
            eprintln!("{label} {id} is already here; --from left unused");
        }
        return Ok(rec.into_snapshot(&dir));
    }
    std::fs::create_dir_all(&dir)?;
    let rel = from
        .and_then(|f| copies.iter().copied().find(|c| c.files.iter().any(|p| locate(f, &p.name).is_some())))
        .unwrap_or(first);
    let pins: Vec<Pin> = rel
        .files
        .iter()
        .map(|f| Pin {
            name: f.name.clone(),
            url: rel.url.replace("{file}", &f.name),
            bytes: Some(f.bytes),
            sha256: Some(f.sha256.clone()),
        })
        .collect();
    let files = assemble(&format!("{label} {id}"), &dir, &pins, from)?;
    let rec = DownloadRecord {
        snapshot: Snapshot {
            corpus: corpus.into(),
            id: id.into(),
            path: PathBuf::from("."),
            url: rel.url.clone(),
            sha256: uls::combined_sha256(&files),
            bytes: files.iter().map(|f| f.bytes).sum(),
            fetched: util::now_utc(),
        },
        last_modified: None,
        copied_from: from.map(|p| p.display().to_string()),
        files,
    };
    uls::save_record(&dir, &rec)?;
    let how = if from.is_some() { "recorded in place" } else { "downloaded" };
    eprintln!("{label} {id}: {} files, {}, sha256 ok, {how}", rec.files.len(), uls::mb(rec.snapshot.bytes));
    Ok(rec.into_snapshot(&dir))
}

/// The record names exactly the copy's pinned files, with the pinned sha256s.
fn matches_pins(rel: &Release, rec: &DownloadRecord) -> bool {
    let want: HashMap<&str, &str> = rel.files.iter().map(|f| (f.name.as_str(), f.sha256.as_str())).collect();
    rec.files.len() == want.len() && rec.files.iter().all(|f| want.get(f.name.as_str()) == Some(&&*f.sha256))
}

/// The files of a fetched release, from its download record, and the pinned record count.
pub fn release_files(corpus: &str, releases: &[Release], snap: &Snapshot) -> Result<(Vec<PathBuf>, Option<u64>)> {
    let rec = uls::load_record(&snap.path)?
        .with_context(|| format!("{} has no download record: fetch {corpus} again", snap.path.display()))?;
    let files = rec.files.iter().map(|f| snap.path.join(&f.name)).collect();
    let pinned = releases.iter().find(|s| s.id == snap.id).and_then(|s| s.records);
    Ok((files, pinned))
}

/// Check a local copy against the pin, then record it where it is (a symlink at `dest`).
fn link_in(src: &Path, dest: &Path, pin: &Pin) -> Result<(String, u64)> {
    let src = std::fs::canonicalize(src).with_context(|| format!("reading {}", src.display()))?;
    let bytes = std::fs::metadata(&src)?.len();
    if let Some(want) = pin.bytes
        && want != bytes
    {
        bail!("{}: {bytes} bytes, the pin says {want}: not the pinned file", src.display());
    }
    let sha = util::sha256_file(&src)?;
    if let Some(want) = &pin.sha256
        && *want != sha
    {
        bail!("{}: sha256 {sha} does not match the pinned {want}", src.display());
    }
    if dest.symlink_metadata().is_ok() {
        std::fs::remove_file(dest)?;
    }
    link(&src, dest)?;
    Ok((sha, bytes))
}

#[cfg(unix)]
fn link(src: &Path, dest: &Path) -> Result<()> {
    std::os::unix::fs::symlink(src, dest).with_context(|| format!("linking {} to {}", dest.display(), src.display()))
}

#[cfg(not(unix))]
fn link(src: &Path, dest: &Path) -> Result<()> {
    std::fs::copy(src, dest).with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
    Ok(())
}

/// Download to `<dest>.part`, hashing on the way; checked against the pin, then renamed.
fn download(url: &str, dest: &Path, pin: &Pin) -> Result<(String, u64)> {
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let mut resp = uls::client()?.get(url).send().with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        bail!("GET {url}: HTTP {}", resp.status());
    }
    let mut out = BufWriter::new(File::create(&part).with_context(|| format!("creating {}", part.display()))?);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut bytes = 0u64;
    loop {
        let n = resp.read(&mut buf).with_context(|| format!("downloading {url}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        h.update(&buf[..n]);
        bytes += n as u64;
    }
    out.flush()?;
    drop(out);
    let sha = util::hex(&h.finalize());
    let wrong = match (pin.bytes, &pin.sha256) {
        (Some(want), _) if want != bytes => Some(format!("{bytes} bytes arrived, {want} pinned")),
        (_, Some(want)) if *want != sha => Some(format!("sha256 {sha} does not match the pinned {want}")),
        _ => None,
    };
    if let Some(why) = wrong {
        let _ = std::fs::remove_file(&part);
        bail!("{url}: {why}. Deleted.");
    }
    std::fs::rename(&part, dest)?;
    Ok((sha, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_links_checked_files_and_refuses_others() {
        let root = std::env::temp_dir().join(format!("addrbench-pin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("copy/places");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("0.parquet"), b"zero").unwrap();
        std::fs::write(src.join("1.parquet"), b"one").unwrap();
        let pin = |name: &str, body: &[u8]| Pin {
            name: name.into(),
            url: "http://127.0.0.1:0/never".into(),
            bytes: Some(body.len() as u64),
            sha256: Some(util::sha256_hex(body)),
        };
        let pins = vec![pin("places/0.parquet", b"zero"), pin("places/1.parquet", b"one")];
        // The release folder or the places folder itself both do.
        for from in [root.join("copy"), src.clone()] {
            let dir = root.join("snap");
            let files = assemble("test", &dir, &pins, Some(&from)).unwrap();
            assert_eq!(files.len(), 2);
            assert_eq!(files[1].sha256, util::sha256_hex(b"one"));
            assert!(dir.join("places/1.parquet").symlink_metadata().unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read(dir.join("places/0.parquet")).unwrap(), b"zero");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        // A file that differs from its pin is refused, and nothing is linked for it.
        std::fs::write(src.join("1.parquet"), b"One").unwrap();
        let err = assemble("test", &root.join("bad"), &pins, Some(&src)).unwrap_err();
        assert!(format!("{err:#}").contains("does not match the pinned"), "{err:#}");
        assert!(root.join("bad/places/1.parquet").symlink_metadata().is_err());
        std::fs::write(src.join("1.parquet"), b"one!").unwrap();
        let err = assemble("test", &root.join("bad2"), &pins, Some(&src)).unwrap_err();
        assert!(format!("{err:#}").contains("bytes, the pin says"), "{err:#}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
