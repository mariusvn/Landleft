//! Documents as `.md` files, in and out. An export never writes over a file.

use super::Chosen;
use crate::app::App;
use crate::reading::Reading;
use egui::Context;
use i18n::tr;
use session::{Asked, DocumentKey, LoreText, LoreToExport, ReadLoreTexts};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const EXTENSIONS: [&str; 2] = ["md", "markdown"];

#[derive(Default)]
pub struct State {
    /// The titles and the texts of the files, or why one cannot be read.
    reading: Reading<Result<Vec<(String, String)>, String>>,
    /// What is exported, and where it goes.
    asked: Asked<Vec<LoreText>>,
    target: Option<Target>,
    /// One for each note.
    has_folders: bool,
    writing: Reading<Result<String, String>>,
}

enum Target {
    /// Chosen by the user, who was asked whether to replace it.
    File(PathBuf),
    /// Made for this export.
    Folder(PathBuf),
}

pub fn is_document(path: &Path) -> bool {
    path.extension().is_some_and(|extension| EXTENSIONS.iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

/// A name that every system takes for a file.
fn file_name(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).take(100).collect();
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() { tr!("Untitled").into() } else { name.into() }
}

/// Where each text goes, under the folder of the export: those of the notes in a folder of their own when there are several.
fn places(texts: &[LoreText], has_folders: bool) -> Vec<PathBuf> {
    // some systems see no difference between small and capital letters
    let mut taken: HashSet<String> = HashSet::new();
    let place = |text: &LoreText| {
        let folder = if has_folders { PathBuf::from(file_name(text.note.as_deref().unwrap_or(tr!("The World")))) } else { PathBuf::new() };
        let title = file_name(&text.title);
        (1..).map(|number| folder.join(if number == 1 { format!("{title}.md") } else { format!("{title} ({number}).md") })).find(|path| taken.insert(path.to_string_lossy().to_lowercase()))
    };
    texts.iter().filter_map(place).collect()
}

/// The first folder of this name, or with a number after it, that does not exist.
fn free_folder(parent: &Path, name: &str) -> PathBuf {
    let name = file_name(name);
    let mut folder = parent.join(&name);
    let mut number = 2;
    while folder.exists() {
        folder = parent.join(format!("{name} ({number})"));
        number += 1;
    }
    folder
}

fn write(texts: &[LoreText], target: &Target, has_folders: bool) -> Result<String, String> {
    let failed = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    match target {
        Target::File(path) => {
            let text = texts.first().map_or("", |text| &text.text);
            std::fs::write(path, text).map_err(|e| failed(path, e))?;
            Ok(tr!("{path} was created", path = path.display()))
        }
        Target::Folder(folder) => {
            for (text, place) in texts.iter().zip(places(texts, has_folders)) {
                let path = folder.join(place);
                let parent = path.parent().unwrap_or(folder);
                std::fs::create_dir_all(parent).map_err(|e| failed(parent, e))?;
                std::fs::write(&path, &text.text).map_err(|e| failed(&path, e))?;
            }
            let (count, path) = (texts.len(), folder.display());
            Ok(if i18n::is_plural(count) { tr!("{count} documents were written in {path}", count = count, path = path) } else { tr!("{count} document was written in {path}", count = count, path = path) })
        }
    }
}

fn read(paths: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let read_one = |path: &PathBuf| -> Result<(String, String), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = String::from_utf8(bytes).map_err(|_| tr!("{path} is not a text in UTF-8", path = path.display()))?;
        let title = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        Ok((title, text.trim_start_matches('\u{feff}').replace("\r\n", "\n")))
    };
    paths.iter().map(read_one).collect()
}

impl App {
    pub(super) fn ask_lore_files(&mut self, ctx: &Context) {
        if let Some(paths) = rfd::FileDialog::new().add_filter(tr!("Markdown documents"), &EXTENSIONS).pick_files() {
            self.import_lore(ctx, paths);
        }
    }

    /// Each file becomes a document of the chosen note, or of The World.
    pub fn import_lore(&mut self, ctx: &Context, paths: Vec<PathBuf>) {
        if let Some(reason) = self.lore_refusal() {
            self.status = Some((reason.into(), false));
            return;
        }
        self.tools.lore.files.reading = Reading::start(ctx, move || read(&paths)).left_alone();
    }

    /// `name`: of the document, the note or the world.
    pub(super) fn export_lore(&mut self, ctx: &Context, what: LoreToExport, name: &str) {
        let Some(world) = &self.world else { return };
        let target = if let LoreToExport::Document(_) = what {
            rfd::FileDialog::new().add_filter(tr!("Markdown documents"), &EXTENSIONS).set_file_name(format!("{}.md", file_name(name))).save_file().map(Target::File)
        } else {
            rfd::FileDialog::new().set_title(tr!("Where to make the folder of the documents")).pick_folder().map(|parent| Target::Folder(free_folder(&parent, name)))
        };
        if let Some(target) = target {
            let files = &mut self.tools.lore.files;
            // an open document is ahead of the file, above all when it cannot be saved
            if let LoreToExport::Document(document) = what
                && let Some(copy) = self.live.open(&DocumentKey::Text(document))
            {
                let text = LoreText { note: None, title: name.into(), text: copy.text().into() };
                files.writing = Reading::start(ctx, move || write(&[text], &target, false)).left_alone();
                return;
            }
            (files.target, files.asked) = (Some(target), world.session.ask(ReadLoreTexts { what }));
            files.has_folders = what == LoreToExport::All;
        }
    }

    pub(super) fn follow_lore_files(&mut self, ctx: &Context) {
        let files = &mut self.tools.lore.files;
        let mut imported = None;
        match files.reading.finished() {
            Some(Ok(documents)) => imported = Some(documents),
            Some(Err(e)) => self.status = Some((e, true)),
            None => {}
        }
        match files.asked.finished() {
            Some(Ok(texts)) if texts.is_empty() => self.status = Some((tr!("There is no document to export").into(), false)),
            Some(Ok(texts)) => {
                if let Some(target) = files.target.take() {
                    let has_folders = files.has_folders;
                    files.writing = Reading::start(ctx, move || write(&texts, &target, has_folders)).left_alone();
                }
            }
            Some(Err(e)) => self.status = Some((e.to_string(), true)),
            None => {}
        }
        match files.writing.finished() {
            Some(Ok(told)) => self.status = Some((told, false)),
            Some(Err(e)) => self.status = Some((e, true)),
            None => {}
        }
        if let Some(documents) = imported {
            let count = documents.len();
            self.add_lore_documents(documents, false);
            self.tools.lore.document = None;
            self.layouts[self.layout as usize].show(crate::panels::Panel::Note as usize);
            let of = match self.tools.lore.chosen {
                Chosen::Note(note) => self.tools.lore.notes.as_ref().and_then(|notes| notes.name_of(note)).unwrap_or_default().to_string(),
                _ => tr!("The World").into(),
            };
            let told = if i18n::is_plural(count) { tr!("{count} documents were added to {name}", count = count, name = of) } else { tr!("{count} document was added to {name}", count = count, name = of) };
            self.status = Some((told, false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(note: Option<&str>, title: &str) -> LoreText {
        LoreText { note: note.map(str::to_string), title: title.into(), text: format!("of {title}") }
    }

    #[test]
    fn documents_go_out_and_come_back() {
        let texts = [text(None, "Peoples"), text(Some("Salvenac"), "What? / Who"), text(Some("Salvenac"), "what- - who"), text(Some("..."), "")];
        let paths = places(&texts, true);
        let expected = [["The World", "Peoples.md"], ["Salvenac", "What- - Who.md"], ["Salvenac", "what- - who (2).md"], ["Untitled", "Untitled.md"]];
        assert_eq!(paths, expected.map(|path| path.iter().collect::<PathBuf>()));

        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("w")).unwrap();
        let folder = free_folder(directory.path(), "w");
        assert_eq!(folder, directory.path().join("w (2)"));
        write(&texts, &Target::Folder(folder.clone()), true).unwrap();
        std::fs::write(folder.join("Windows.md"), "\u{feff}a\r\nb").unwrap();
        let read = read(&[folder.join(&paths[1]), folder.join("Windows.md")]).unwrap();
        assert_eq!(read, [("What- - Who".to_string(), "of What? / Who".to_string()), ("Windows".into(), "a\nb".into())]);
        assert!(super::read(&[folder.join("none.md")]).is_err());
        assert!(is_document(Path::new("a/B.MD")) && !is_document(Path::new("a.osm")));
    }
}
