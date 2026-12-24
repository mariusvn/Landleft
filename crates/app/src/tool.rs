//! What a part of the window plugs into the rest. Each lives in its own file, which holds its `TOOL` and its `State`.

use crate::action::Action;
use crate::app::App;
use crate::panels::Panel;
use crate::view::MapView;
use egui::{Context, Response, Ui};
use i18n::tr;
use session::News;

pub struct Tool {
    /// What it can do: an action no tool runs is shown greyed out.
    pub actions: &'static [Action],
    pub run: fn(&mut App, &Context, Action),
    /// Why an action of `actions` cannot be run now.
    pub unavailable: fn(&App, Action) -> Option<&'static str>,
    pub panels: &'static [Panel],
    /// One of `panels`; only called while a world is open.
    pub panel: fn(&mut App, &mut Ui, Panel),
    /// What follows the title of a panel: a count, a name.
    pub note: fn(&App, Panel) -> String,
    /// Those of `panels` with a bar of buttons under them.
    pub footers: &'static [Panel],
    /// Fills it; only called while a world is open.
    pub footer: fn(&mut App, &mut Ui, Panel),
    /// At each frame, after the map: dialogs, and what threads have finished.
    pub frame: fn(&mut App, &Context),
    /// At each frame, over the map of the open world, with what the mouse does there. `App::mode` tells the mode.
    pub on_map: fn(&mut App, &mut Ui, &Response, &MapView),
    /// A world was opened (`App::world` holds it) or is about to be closed (None).
    pub on_world: fn(&mut App, &Context),
    /// Something changed that this window did not ask about. Also when this window changed it.
    pub on_news: fn(&mut App, &News),
    /// A screenshot waits for it.
    pub is_busy: fn(&App) -> bool,
    /// Its rows in the Preferences, a grid of two columns.
    pub preferences: fn(&mut App, &mut Ui),
    pub restore: fn(&mut App, &dyn eframe::Storage),
    pub save: fn(&App, &mut dyn eframe::Storage),
}

impl Tool {
    pub const NONE: Tool = Tool {
        actions: &[],
        run: |_, _, _| (),
        unavailable: |app, _| app.world.is_none().then(|| tr!("Open a world first")),
        panels: &[],
        panel: |_, _, _| (),
        note: |_, _| String::new(),
        footers: &[],
        footer: |_, _, _| (),
        frame: |_, _| (),
        on_map: |_, _, _, _| (),
        on_world: |_, _| (),
        on_news: |_, _| (),
        is_busy: |_| false,
        preferences: |_, _| (),
        restore: |_, _| (),
        save: |_, _| (),
    };

    pub fn of_panel(panel: Panel) -> Option<&'static Tool> {
        ALL.iter().find(|tool| tool.panels.contains(&panel))
    }

    pub fn of(action: Action) -> Option<&'static Tool> {
        ALL.iter().find(|tool| tool.actions.contains(&action))
    }
}

/// In the order in which they draw over the map.
pub static ALL: [Tool; 30] = [
    crate::timeline::TOOL,
    crate::tile_grid::TOOL,
    crate::styling::TOOL,
    crate::rule_panel::TOOL,
    crate::compare::TOOL,
    crate::scale_helper::TOOL,
    crate::card::TOOL,
    crate::world_panels::TOOL,
    crate::new_world::TOOL,
    crate::serving::TOOL,
    crate::restore::TOOL,
    crate::style_panel::TOOL,
    crate::saved_views::TOOL,
    crate::object_panel::TOOL,
    crate::lore::TOOL,
    crate::search::TOOL,
    crate::follow::TOOL,
    crate::editor::TOOL,
    crate::measure::TOOL,
    crate::palette_panel::TOOL,
    crate::problems::TOOL,
    crate::dictionary::TOOL,
    crate::map_image::TOOL,
    crate::export::TOOL,
    crate::users::TOOL,
    crate::my_password::TOOL,
    crate::guide::TOOL,
    crate::unsent::TOOL,
    crate::join::TOOL,
    // over all the others: nothing can be changed any more
    crate::connection::TOOL,
];

#[derive(Default)]
#[allow(dead_code)] // until every tool is built
pub struct States {
    pub timeline: crate::timeline::State,
    /// Shared by the Style and the Rule panels.
    pub samples: crate::samples::Samples,
    pub tile_grid: crate::tile_grid::State,
    pub styling: crate::styling::State,
    pub rule_panel: crate::rule_panel::State,
    pub compare: crate::compare::State,
    pub scale_helper: crate::scale_helper::State,
    pub card: crate::card::State,
    pub world_panels: crate::world_panels::State,
    pub new_world: crate::new_world::State,
    pub serving: crate::serving::State,
    pub restore: crate::restore::State,
    pub style_panel: crate::style_panel::State,
    pub saved_views: crate::saved_views::State,
    pub object_panel: crate::object_panel::State,
    pub lore: crate::lore::State,
    pub search: crate::search::State,
    pub follow: crate::follow::State,
    pub editor: crate::editor::State,
    pub measure: crate::measure::State,
    pub palette_panel: crate::palette_panel::State,
    pub problems: crate::problems::State,
    pub dictionary: crate::dictionary::State,
    pub map_image: crate::map_image::State,
    pub export: crate::export::State,
    pub users: crate::users::State,
    pub my_password: crate::my_password::State,
    pub guide: crate::guide::State,
    pub unsent: crate::unsent::State,
    pub join: crate::join::State,
    pub connection: crate::connection::State,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::keymap::Action as _;

    #[test]
    fn each_action_and_panel_has_one_tool() {
        for &action in Action::ALL {
            assert!(ALL.iter().filter(|tool| tool.actions.contains(&action)).count() <= 1, "{action:?}");
        }
        for panel in crate::panels::ALL {
            assert!(ALL.iter().filter(|tool| tool.panels.contains(&panel)).count() <= 1, "{panel:?}");
        }
    }
}
