//! Puts the sounds of the repository's `sounds` folder into the program: the standard set in the
//! order of `standard.txt`, then every file under `alternatives`.

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            files(&path, found);
        } else if path.extension().is_some_and(|x| x == "json") {
            found.push(path);
        }
    }
}

fn main() {
    let sounds = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run by cargo")).join("../../sounds");
    let order = sounds.join("standard.txt");
    println!("cargo:rerun-if-changed={}", order.display());
    let order = fs::read_to_string(&order).unwrap_or_else(|e| panic!("{}: {e}", order.display()));
    let mut paths: Vec<PathBuf> = order.lines().map(|line| sounds.join("standard").join(line)).collect();
    let mut alternatives = Vec::new();
    files(&sounds.join("alternatives"), &mut alternatives);
    alternatives.sort();
    paths.extend(alternatives);

    let mut out = String::from("&[\n");
    for path in paths {
        println!("cargo:rerun-if-changed={}", path.display());
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        // A JSON text has no line break inside a string: without its indents it is half as long.
        let text: String = text.lines().map(str::trim).collect();
        let name = path.strip_prefix(&sounds).unwrap_or(&path);
        writeln!(out, "({:?}, {text:?}),", name.to_string_lossy()).expect("a string takes it");
    }
    out.push(']');
    let target = Path::new(&std::env::var("OUT_DIR").expect("run by cargo")).join("sounds.rs");
    fs::write(&target, out).unwrap_or_else(|e| panic!("{}: {e}", target.display()));
}
