//! landleft's own French texts, one file per area; those of the shared crates are in Casing.

use i18n::Entries;

mod actions;
mod command;
mod dictionary;
mod exports;
mod guide;
mod joining;
mod lore;
mod map;
mod objects;
mod rules;
mod server;
mod store;
mod styling;
mod window;
mod worlds;

pub use rules::rule_name;

pub const CATALOGS: &[Entries] = &[
    actions::ENTRIES,
    window::ENTRIES,
    store::ENTRIES,
    server::ENTRIES,
    command::ENTRIES,
    map::ENTRIES,
    styling::ENTRIES,
    worlds::ENTRIES,
    objects::ENTRIES,
    dictionary::ENTRIES,
    exports::ENTRIES,
    guide::ENTRIES,
    joining::ENTRIES,
    lore::ENTRIES,
];

#[cfg(test)]
mod tests {
    #[test]
    fn every_ui_string_has_a_french_translation() {
        let crates_directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        i18n::check::assert_translated(crates_directory, super::CATALOGS);
    }
}
