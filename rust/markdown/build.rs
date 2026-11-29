//! Embeds grammars/ (shiki's TextMate grammars, written by tools/grammars.mjs) and assets/ (fonts, icons): writes
//! `$OUT_DIR/grammars.rs` and `$OUT_DIR/assets.rs`, lists of `(name, bytes)`. The web build has no files to read.

use std::{env, fs, path::Path};

fn main() {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).to_path_buf();
    let out = Path::new(&env::var("OUT_DIR").unwrap()).to_path_buf();
    table(&root.join("grammars"), &out.join("grammars.rs"), |name| {
        name.ends_with(".json") && !matches!(name, "list.json" | "names.json" | "theme.json")
    });
    table(&root.join("assets"), &out.join("assets.rs"), |name| {
        name.ends_with(".ttf") || name.ends_with(".svg")
    });
}

/// `(path relative to dir, include_bytes!)` for every file in `dir` (and below) that `keep` keeps, sorted.
fn table(dir: &Path, out: &Path, keep: impl Fn(&str) -> bool) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files = Vec::new();
    collect(dir, dir, &keep, &mut files);
    files.sort();
    let mut code = String::from("&[\n");
    for rel in files {
        let abs = dir.join(&rel);
        println!("cargo:rerun-if-changed={}", abs.display());
        code += &format!(
            "    ({rel:?}, include_bytes!({:?}) as &[u8]),\n",
            abs.display().to_string()
        );
    }
    code += "]\n";
    fs::write(out, code).unwrap();
}

fn collect(root: &Path, dir: &Path, keep: &impl Fn(&str) -> bool, files: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, keep, files);
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if keep(&rel) {
            files.push(rel);
        }
    }
}
