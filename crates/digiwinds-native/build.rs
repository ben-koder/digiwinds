//! With the `web` feature, the built web app is compiled into the program.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn files(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if path.is_dir() {
            files(&path, &format!("{name}/"), out);
        } else {
            out.push((name, path));
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_WEB").is_none() {
        return;
    }
    let dist = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../apps/web/dist/web");
    println!("cargo:rerun-if-changed={}", dist.display());
    let mut found = Vec::new();
    files(&dist.join("browser"), "", &mut found);
    assert!(
        found.iter().any(|f| f.0 == "index.html") && found.iter().any(|f| f.0 == "digiwinds.wasm"),
        "the `web` feature needs the built web app: run scripts/build-web.sh first"
    );
    // The licences of the JavaScript libraries travel with the app.
    found.push(("3rdpartylicenses.txt".into(), dist.join("3rdpartylicenses.txt")));
    found.sort();
    let mut code = String::from("&[\n");
    for (name, path) in found {
        let path = path.canonicalize().unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        println!("cargo:rerun-if-changed={}", path.display());
        writeln!(code, "    ({name:?}, include_bytes!({:?}) as &[u8]),", path.display().to_string()).unwrap();
    }
    code.push(']');
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("web.rs");
    std::fs::write(out, code).unwrap();
}
