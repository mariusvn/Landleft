//! landleft's panels and the four layouts of the window.

use crate::app::App;
use crate::tool::Tool;
use egui::Ui;
use i18n::tr;
use ui::panels::{self, Dock, Fit, PanelHost, PanelId, PanelState, Panels};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    World,
    Changesets,
    Problems,
    Style,
    Palette,
    SavedViews,
    Rule,
    Object,
    Timeline,
    Lore,
    Note,
    Chronicle,
}

/// `panel as usize` is its `PanelId`, also in the saved settings: new panels go at the end.
pub const ALL: [Panel; 12] = [
    Panel::World, Panel::Changesets, Panel::Problems, Panel::Style, Panel::Palette, Panel::SavedViews, Panel::Rule, Panel::Object, Panel::Timeline, Panel::Lore, Panel::Note,
    Panel::Chronicle,
];

impl Panel {
    pub fn title(self) -> &'static str {
        match self {
            Panel::World => tr!("World"),
            Panel::Changesets => tr!("Changesets"),
            Panel::Problems => tr!("Problems"),
            Panel::Style => tr!("Style"),
            Panel::Palette => tr!("Palette"),
            Panel::SavedViews => tr!("Saved views"),
            Panel::Rule => tr!("Rule"),
            Panel::Object => tr!("Object"),
            Panel::Timeline => tr!("Timeline"),
            Panel::Lore => tr!("Lore"),
            Panel::Note => tr!("Note"),
            Panel::Chronicle => tr!("Chronicle"),
        }
    }

    /// Where it opens, and its height in a column.
    fn place(self) -> (Dock, f32) {
        match self {
            Panel::World => (Dock::Right, 110.0),
            Panel::Changesets => (Dock::Right, 200.0),
            Panel::Problems => (Dock::Right, 160.0),
            Panel::Style => (Dock::Left, 300.0),
            Panel::Palette => (Dock::Left, 150.0),
            Panel::SavedViews | Panel::Timeline | Panel::Chronicle => (Dock::Bottom, 170.0),
            Panel::Rule => (Dock::Right, 300.0),
            Panel::Object => (Dock::Right, 240.0),
            Panel::Lore => (Dock::Left, 300.0),
            Panel::Note => (Dock::Right, 300.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    Watch,
    Style,
    History,
    Lore,
}

impl Layout {
    pub const ALL: [Layout; 4] = [Layout::Watch, Layout::Style, Layout::History, Layout::Lore];

    pub fn label(self) -> &'static str {
        match self {
            Layout::Watch => tr!("Watch"),
            Layout::Style => tr!("Style"),
            Layout::History => tr!("History"),
            Layout::Lore => tr!("Lore"),
        }
    }

    /// The panels this layout opens the first time (UI.md, 2.1), with the sizes of the mock-ups.
    pub fn panels(self) -> Panels {
        let (open, first_sizes): (&[Panel], _) = match self {
            Layout::Watch => (&[Panel::World, Panel::Changesets, Panel::Problems], [340.0, 276.0, 186.0]),
            Layout::Style => (&[Panel::Style, Panel::Rule, Panel::Palette, Panel::SavedViews], [320.0, 276.0, 186.0]),
            Layout::History => (&[Panel::Changesets, Panel::Object, Panel::Timeline], [340.0, 276.0, 166.0]),
            Layout::Lore => (&[Panel::Lore, Panel::Note, Panel::Chronicle], [340.0, 276.0, 186.0]),
        };
        let state = |panel: Panel| PanelState::new(open.contains(&panel), panel.place().0, panel.place().1);
        Panels::new(ALL.into_iter().map(state).collect(), first_sizes)
    }
}

/// Those that ask the session, wherever the world is. The others still read the world file by themselves: a guest has to wait for them.
const FOR_GUESTS: [Panel; 4] = [Panel::SavedViews, Panel::Lore, Panel::Note, Panel::Chronicle];

impl App {
    /// What fills a panel. None: nothing can for now.
    fn tool_of(&self, panel: Panel) -> Option<&'static Tool> {
        let is_ready = self.world.is_some() && (!self.is_guest() || FOR_GUESTS.contains(&panel));
        Tool::of_panel(panel).filter(|_| is_ready)
    }
}

impl PanelHost for App {
    fn panels(&mut self) -> &mut Panels {
        &mut self.layouts[self.layout as usize]
    }

    fn panel_title(&self, panel: PanelId) -> &'static str {
        ALL[panel].title()
    }

    fn panel_note(&self, panel: PanelId) -> String {
        self.tool_of(ALL[panel]).map(|tool| (tool.note)(self, ALL[panel])).unwrap_or_default()
    }

    fn panel_footer(&mut self, ui: &mut Ui, panel: PanelId) {
        if self.panel_footer_height(panel) > 0.0 && let Some(tool) = self.tool_of(ALL[panel]) {
            panels::button_bar(ui, |ui| (tool.footer)(self, ui, ALL[panel]));
        }
    }

    fn panel_footer_height(&self, panel: PanelId) -> f32 {
        let has_footer = self.tool_of(ALL[panel]).is_some_and(|tool| tool.footers.contains(&ALL[panel]));
        if has_footer { panels::BAR_HEIGHT } else { 0.0 }
    }

    fn panel_body(&mut self, ui: &mut Ui, panel: PanelId) {
        if self.world.is_none() {
            return panels::message(ui, tr!("No world open"));
        }
        match self.tool_of(ALL[panel]) {
            Some(tool) => (tool.panel)(self, ui, ALL[panel]),
            None => panels::message(ui, tr!("Not available yet")),
        }
    }

    fn panel_fit(&self, panel: PanelId) -> Fit {
        if matches!(ALL[panel], Panel::Changesets | Panel::Problems | Panel::Style | Panel::Rule | Panel::Object | Panel::Lore | Panel::Note) { Fit::Stretch } else { Fit::Scroll }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_open_what_ui_md_says() {
        for (i, panel) in ALL.into_iter().enumerate() {
            assert_eq!(panel as usize, i);
            assert!(Layout::ALL.iter().any(|layout| layout.panels().state(i).open), "{panel:?} is in no layout");
        }
        assert!(Layout::Style.panels().any(Dock::Left) && Layout::Style.panels().any(Dock::Bottom));
        assert!(!Layout::Watch.panels().any(Dock::Left) && !Layout::Watch.panels().any(Dock::Bottom));
    }
}
