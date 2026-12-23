//! Icons that a world has of its own: from SVG files chosen in the Rule panel, or dropped on the window while a rule is open.

use super::effects::choose_icon;
use crate::app::App;
use crate::panels::Layout;
use crate::reading::Reading;
use egui::Context;
use i18n::tr;
use map::style::Icon;
use map::{Rule, LARGEST_SVG};
use session::{AddIcon, Asked, RemoveIcon};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};

/// What draws an icon in a rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drawer {
    Pattern,
    Symbols,
    Icon,
}

/// Chosen in the list of icons.
pub enum Wish {
    FromFile(Drawer),
    Remove(String),
}

#[derive(Default)]
pub struct State {
    /// The name of each file, and what is in it.
    reading: Reading<Vec<(String, std::io::Result<Vec<u8>>)>>,
    adding: VecDeque<(String, Asked<String>)>,
    /// The rule that takes the first one.
    place: Option<(String, Option<Drawer>)>,
    removing: Asked<()>,
}

impl State {
    pub fn is_busy(&self) -> bool {
        self.reading.is_running() || !self.adding.is_empty() || self.removing.is_running()
    }
}

pub fn is_svg(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
}

/// Not more than what tells that it is too large.
fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut svg = Vec::new();
    std::fs::File::open(path)?.take(LARGEST_SVG as u64 + 1).read_to_end(&mut svg)?;
    Ok(svg)
}

/// None: its icon, or what draws one already.
fn give(rule: &mut Rule, drawer: Option<Drawer>, name: String) {
    match (drawer, &mut rule.icon, &mut rule.pattern, &mut rule.symbols) {
        (None | Some(Drawer::Icon), Some(icon), _, _) => choose_icon(icon, name),
        (None | Some(Drawer::Pattern), _, Some(pattern), _) => pattern.icon = name,
        (None | Some(Drawer::Symbols), _, _, Some(symbols)) => symbols.icon = name,
        (None | Some(Drawer::Icon), icon, _, _) => *icon = Some(Icon { name, ..Default::default() }),
        // it was taken away meanwhile
        _ => {}
    }
}

impl App {
    /// Whether files dropped on the window are for the rule that is open.
    pub fn takes_icons(&self) -> bool {
        self.layout == Layout::Style && self.selected_rule().is_some()
    }

    pub(super) fn grant(&mut self, ctx: &Context, wish: Wish) {
        match wish {
            Wish::FromFile(drawer) => {
                if let Some(paths) = rfd::FileDialog::new().add_filter("SVG", &["svg"]).pick_files() {
                    self.add_icons(ctx, paths, Some(drawer));
                }
            }
            Wish::Remove(name) => {
                if let Some(world) = &self.world {
                    self.tools.rule_panel.own_icons.removing = world.session.change(RemoveIcon { name });
                }
            }
        }
    }

    /// The first one is chosen as soon as it is there. `drawer`: None: whatever draws an icon in the rule.
    pub fn add_icons(&mut self, ctx: &Context, paths: Vec<PathBuf>, drawer: Option<Drawer>) {
        if let Some(refusal) = self.style_refusal() {
            self.status = Some((refusal.into(), true));
            return;
        }
        let Some(rule) = self.selected_rule() else { return };
        let place = Some((rule.id.clone(), drawer));
        let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let read = move || paths.iter().map(|path| (name(path), read(path))).collect();
        let state = &mut self.tools.rule_panel.own_icons;
        (state.place, state.reading) = (place, Reading::start(ctx, read).left_alone());
    }

    pub(super) fn follow_own_icons(&mut self) {
        let Some(world) = &self.world else { return };
        let state = &mut self.tools.rule_panel.own_icons;
        for (file_name, read) in state.reading.finished().into_iter().flatten() {
            match read {
                Ok(svg) => state.adding.push_back((file_name.clone(), world.session.change(AddIcon { file_name, svg }))),
                Err(e) => self.status = Some((format!("{file_name}: {e}"), true)),
            }
        }
        if let Some(Err(refusal)) = state.removing.finished() {
            self.status = Some((refusal.to_string(), true));
        }
        loop {
            let state = &mut self.tools.rule_panel.own_icons;
            let Some(added) = state.adding.front_mut().and_then(|adding| adding.1.finished()) else { return };
            let file_name = state.adding.pop_front().map(|adding| adding.0).unwrap_or_default();
            match added {
                Ok(name) => {
                    if let Some((rule_id, drawer)) = state.place.take() {
                        self.edit_style("Rule", |style| {
                            if let Some(rule) = style.rules_mut().iter_mut().find(|rule| rule.id == rule_id) {
                                give(rule, drawer, name);
                            }
                        });
                    }
                }
                Err(refusal) => self.status = Some((tr!("{file} was not added: {reason}", file = file_name, reason = refusal), true)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use map::Group;
    use store::Geometry;

    #[test]
    fn a_dropped_icon_goes_where_the_rule_draws_one() {
        let mut rule = Rule::new("a", "A", Group::Water, Geometry::Area, vec![]);
        rule.pattern = Some(map::style::Pattern::default());
        give(&mut rule, None, "my/reed".into());
        assert!(rule.icon.is_none() && rule.pattern.as_ref().unwrap().icon == "my/reed");
        give(&mut rule, Some(Drawer::Icon), "my/mill".into());
        rule.icon.as_mut().unwrap().colour = Some(map::style::Colour::exact([0; 3]));
        give(&mut rule, None, "my/tower".into());
        assert!(rule.icon.as_ref().unwrap().colour.is_none(), "it has its own");
        give(&mut rule, Some(Drawer::Symbols), "my/none".into());
        assert_eq!(rule.own_icons().collect::<Vec<_>>(), ["my/reed", "my/tower"]);
    }
}
