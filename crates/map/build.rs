//! Lists the icons of assets/icons, so that adding a file there is enough.

use std::path::Path;

fn main() {
    let folder = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/icons");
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
