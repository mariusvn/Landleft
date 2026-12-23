//! The world's own tags for editors, in the format of JOSM's tagging presets, which rosm reads too:
//! `/presets.xml`, or `/presets.xml?lang=fr`. Names are in the language asked for, and in all of them as JOSM writes them.

use crate::access::{self, Action};
use crate::document::{content_type, Output};
use crate::request::{Answer, Call, Format, Refusal};
use crate::Shared;
use axum::http::header;
use i18n::Language;
use std::fmt::Write;
use store::xml::escaped;
use store::{all_fields, DictionaryEntry, FieldKind, Geometry};

pub fn presets(shared: &Shared, call: &Call) -> Result<Answer, Refusal> {
    let db = shared.world.read()?;
    let user = access::identify(shared, call, &db)?;
    access::check(shared, call, user.as_ref(), Action::Read)?;
    let mut output = Output::new(call);
    output.text = document(&db.settings()?.name, &db.dictionary()?, language(call));
    Ok(output.answer(content_type(Format::Xml)))
}

/// The one of the address, else the first known one the program prefers, else that of landleft.
fn language(call: &Call) -> &'static str {
    let accepted = call.header(header::ACCEPT_LANGUAGE).unwrap_or_default().split(',').map(|language| language.trim().get(..2).unwrap_or_default());
    call.parameter("lang").into_iter().chain(accepted).find_map(Language::from_code).unwrap_or(i18n::language()).code()
}

fn document(world: &str, entries: &[DictionaryEntry], language: &str) -> String {
    let world = escaped(world);
    let mut text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<presets xmlns=\"http://josm.openstreetmap.de/tagging-preset-1.0\" author=\"landleft\" version=\"{}\" shortdescription=\"{world}\">\n<group name=\"{world}\">\n",
        crate::VERSION
    );
    for entry in entries.iter().filter(|entry| !entry.is_hidden) {
        let types = match entry.geometry {
            Geometry::Point => "node",
            Geometry::Line => "way,closedway",
            Geometry::Area => "closedway,multipolygon",
        };
        let _ = write!(text, "<item name=\"{}\" type=\"{types}\"", escaped(&entry.name(language)));
        for (code, name) in entry.names.iter().filter(|name| !name.1.is_empty() && Language::from_code(&name.0).is_some()) {
            let _ = write!(text, " {code}.name=\"{}\"", escaped(name));
        }
        text.push_str(">\n");
        if !entry.description.is_empty() {
            let _ = writeln!(text, "<label text=\"{}\"/>", escaped(&entry.description));
        }
        let _ = writeln!(text, "<key key=\"{}\" value=\"{}\"/>", escaped(&entry.tag.0), escaped(&entry.tag.1));
        for field in all_fields(entry, entries) {
            let key = escaped(&field.key);
            let _ = match field.kind() {
                FieldKind::Text | FieldKind::Number | FieldKind::Metres => writeln!(text, "<text key=\"{key}\" text=\"{key}\"/>"),
                FieldKind::YesNo => writeln!(text, "<check key=\"{key}\" text=\"{key}\"/>"),
                FieldKind::Choice(values) => writeln!(text, "<combo key=\"{key}\" text=\"{key}\" values=\"{}\" delimiter=\";\" editable=\"true\"/>", escaped(values)),
            };
        }
        text.push_str("</item>\n");
    }
    if entries.iter().all(|entry| entry.is_hidden) {
        // JOSM refuses an empty group, and an empty file
        text.push_str("<separator/>\n");
    }
    text.push_str("</group>\n</presets>\n");
    text
}
