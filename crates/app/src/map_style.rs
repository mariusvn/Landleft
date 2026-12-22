//! The styles shipped with the program.
//!
//! shortcut: the choice is the window's; with block Y1 styles are in the world file.

use i18n::tr;
use map::Style;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MapStyle {
    #[default]
    Atlas,
    Chart,
    Night,
}

impl MapStyle {
    pub const ALL: [MapStyle; 3] = [MapStyle::Atlas, MapStyle::Chart, MapStyle::Night];

    pub fn label(self) -> &'static str {
        match self {
            MapStyle::Atlas => tr!("Atlas"),
            MapStyle::Chart => tr!("Old chart"),
            MapStyle::Night => tr!("Night"),
        }
    }

    pub fn style(self) -> Style {
        match self {
            MapStyle::Atlas => Style::atlas(),
            MapStyle::Chart => Style::chart(),
            MapStyle::Night => Style::night(),
        }
    }
}
