//! Embeds every `adapters/<name>/` directory (adapter file and fixtures) in the binary, so a
//! built-in system runs from anywhere: `addrbench run nominatim` needs no checkout.

use std::fmt::Write;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=adapters");
    let mut out = String::from("pub static BUILTIN: &[(&str, &str, &[(&str, &str)])] = &[\n");
    let mut adapters: Vec<_> =
        std::fs::read_dir("adapters").map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    adapters.sort();
    for dir in adapters {
        let adapter = dir.join("adapter.toml");
        if !adapter.is_file() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let mut files: Vec<_> =
            std::fs::read_dir(dir.join("fixture")).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        files.sort();
        let _ = write!(out, "    ({name:?}, include_str!({:?}), &[", abs(&adapter));
        for f in files.iter().filter(|f| f.is_file()) {
            let fname = f.file_name().unwrap().to_string_lossy().into_owned();
            let _ = write!(out, "({fname:?}, include_str!({:?})), ", abs(f));
        }
        out.push_str("]),\n");
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("builtin.rs");
    std::fs::write(dest, out).unwrap();
}

fn abs(p: &Path) -> String {
    std::fs::canonicalize(p).unwrap().to_string_lossy().into_owned()
}
