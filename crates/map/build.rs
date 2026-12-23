//! Lists the icons of assets/icons, so that adding a file there is enough, and gives a number to this version of the drawing.

use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    number_the_drawing(&here);
    let folder = here.join("assets/icons");
    println!("cargo::rerun-if-changed={}", folder.display());
    let mut icons = Vec::new();
    for group in std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.is_dir()) {
        println!("cargo::rerun-if-changed={}", group.display());
        for file in std::fs::read_dir(&group).unwrap().map(|entry| entry.unwrap().path()) {
            icons.push((format!("{}/{}", group.file_name().unwrap().display(), file.file_stem().unwrap().display()), file));
        }
    }
    icons.sort();
    let entries: String = icons.iter().map(|(name, file)| format!("({name:?}, include_bytes!({:?})),\n", file.display().to_string())).collect();
    let made = Path::new(&std::env::var("OUT_DIR").unwrap()).join("icons.rs");
    std::fs::write(made, format!("&[\n{entries}]")).unwrap();
}

/// Tiles kept on the disk by another version of this code, or of the libraries it draws with, must not be shown.
fn number_the_drawing(here: &Path) {
    let mut files = vec![here.join("../../Cargo.lock")];
    for folder in ["src", "src/tiles", "assets/fonts"] {
        println!("cargo::rerun-if-changed={}", here.join(folder).display());
        files.extend(std::fs::read_dir(here.join(folder)).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.is_file()));
    }
    files.sort();
    let mut hasher = DefaultHasher::new();
    for file in &files {
        println!("cargo::rerun-if-changed={}", file.display());
        hasher.write(&std::fs::read(file).unwrap());
    }
    println!("cargo::rustc-env=DRAWING={:016x}", hasher.finish());
}
