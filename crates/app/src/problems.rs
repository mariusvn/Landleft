//! The Problems panel: open coastlines, broken areas, tags nobody knows, style errors.

use crate::action::Action;
use crate::app::App;
use crate::measure::{distance, distance_text};
use crate::object::title;
use crate::object_panel::section;
use crate::panels::Panel;
use crate::tool::Tool;
use crate::view::{MapView, Spot};
use egui::{pos2, vec2, Context, Pos2, Sense, Shape, Stroke, Ui};
use i18n::tr;
use session::{tag_text, Asked, CutArea, LooseCoast, News, Problems, ReadProblems, Shared, MOST_PROBLEMS};
use std::collections::HashSet;
use store::{Kind, Revision, Tag};
use ui::dialog::{self, ButtonKind};
use ui::panels::{body_font, fit_text, message};
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::CheckProblems],
    run: |app, _, _| {
        let state = &mut app.tools.problems;
        (state.found, state.is_old, state.is_whole) = (Found::default(), true, true);
        app.layouts[app.layout as usize].show(Panel::Problems as usize);
    },
    panels: &[Panel::Problems],
    panel: |app, ui, _| panel(app, ui),
    note: |app, _| Some(app.problem_count()).filter(|&count| count > 0).map(|count| count.to_string()).unwrap_or_default(),
    footers: &[Panel::Problems],
    footer: |app, ui, _| footer(app, ui),
    frame,
    on_map: |app, ui, _, view| {
        if let Some(ends) = app.tools.problems.selected.as_ref().and_then(|selected| selected.problem.ends) {
            draw_gap(ui, view, ends);
        }
    },
    on_world: |app, _| {
        let ignored = std::mem::take(&mut app.tools.problems.ignored);
        app.tools.problems = State::default();
        app.tools.problems.ignored = ignored;
    },
    // no upload tells of the dictionary
    on_news: |app, news| app.tools.problems.is_old |= matches!(news, News::ReadAgain(Shared::Dictionary) | News::StartAgain),
    is_busy: |app| app.tools.problems.reading.is_running(),
    restore: |app, storage| {
        let saved = storage.get_string("ignored_problems").unwrap_or_default();
        app.tools.problems.ignored = Group::ALL.into_iter().filter(|group| saved.split(',').any(|name| name == format!("{group:?}"))).collect();
    },
    save: |app, storage| storage.set_string("ignored_problems", app.tools.problems.ignored.iter().map(|group| format!("{group:?}")).collect::<Vec<_>>().join(",")),
    ..Tool::NONE
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Group {
    Coastline,
    Area,
    Tags,
    Style,
}

impl Group {
    const ALL: [Group; 4] = [Group::Coastline, Group::Area, Group::Tags, Group::Style];

    fn label(self) -> &'static str {
        match self {
            Group::Coastline => tr!("Open coastline"),
            Group::Area => tr!("Broken area"),
            Group::Tags => tr!("Tags not in the dictionary"),
            Group::Style => tr!("Style error"),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Problem {
    text: String,
    note: String,
    /// What to join.
    ends: Option<[Spot; 2]>,
    /// What an editor is to select.
    object: Option<(Kind, i64)>,
}

/// Those of the world, as they are after an upload: the first ones of each group, and how many there are.
#[derive(Default)]
struct Found {
    coastlines: Vec<Problem>,
    coastline_count: usize,
    areas: Vec<Problem>,
    area_count: usize,
    /// `key=value`.
    tags: Vec<Problem>,
    tag_count: usize,
}

struct Selected {
    group: Group,
    problem: Problem,
}

#[derive(Default)]
pub struct State {
    found: Found,
    /// The last upload that was looked at, or is being.
    checked_for: Option<Revision>,
    /// Something else than an upload changed.
    is_old: bool,
    /// Everything is to be checked again, not only what uploads touched.
    is_whole: bool,
    reading: Asked<Problems>,
    selected: Option<Selected>,
    ignored: HashSet<Group>,
}

/// What the host found, in words.
fn said(problems: Problems) -> Found {
    let coastline = |coast: LooseCoast| {
        let text = tr!("Loose ends {distance} apart", distance = distance_text(coast.metres));
        let text = coast.near.map_or(text.clone(), |place| format!("{text}, {place}"));
        Problem { text, note: String::new(), ends: coast.ends, object: Some((Kind::Node, coast.node)) }
    };
    let area = |area: CutArea| {
        let name = area.name.unwrap_or_else(|| title(Kind::Relation, area.relation));
        let text = match area.ends {
            Some([a, b]) if a != b => tr!("{name}, open over {distance}", name = name, distance = distance_text(distance(a, b))),
            _ => name,
        };
        Problem { text, note: String::new(), ends: area.ends, object: Some((Kind::Relation, area.relation)) }
    };
    let tag = |(tag, uses): (Tag, u64)| {
        let count = i18n::group_digits(uses as i64);
        let note = if i18n::is_plural(uses as usize) { tr!("{count} uses", count = count) } else { tr!("{count} use", count = count) };
        Problem { text: tag_text(&tag), note, ends: None, object: None }
    };
    Found {
        coastlines: problems.coastlines.into_iter().map(coastline).collect(),
        coastline_count: problems.coastline_count as usize,
        areas: problems.areas.into_iter().map(area).collect(),
        area_count: problems.area_count as usize,
        tags: problems.tags.into_iter().map(tag).collect(),
        tag_count: problems.tag_count as usize,
    }
}

fn frame(app: &mut App, _: &Context) {
    let state = &mut app.tools.problems;
    match state.reading.finished() {
        Some(Ok(problems)) => {
            state.found = said(problems);
            // what was joined is not shown any more
            let Found { coastlines, areas, tags, .. } = &state.found;
            let is_there = |selected: &Selected| selected.group == Group::Style || [coastlines, areas, tags].into_iter().flatten().any(|problem| *problem == selected.problem);
            state.selected.take_if(|selected| !is_there(selected));
        }
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        None => {}
    }
    let Some(world) = &app.world else { return };
    let last = world.content.uploads.last().map_or(0, |upload| upload.0);
    if (state.checked_for != Some(last) || state.is_old) && !state.reading.is_running() {
        (state.checked_for, state.is_old) = (Some(last), false);
        state.reading = world.session.ask(ReadProblems { is_whole: std::mem::take(&mut state.is_whole) });
    }
}

// ---------------- the panel ----------------

impl App {
    fn problems_of(&self, group: Group) -> Vec<Problem> {
        let found = &self.tools.problems.found;
        match group {
            Group::Coastline => found.coastlines.clone(),
            Group::Area => found.areas.clone(),
            Group::Tags => found.tags.clone(),
            Group::Style => self.style_errors().iter().map(|error| Problem { text: error.to_string(), note: String::new(), ends: None, object: None }).collect(),
        }
    }

    /// Also of those that are not listed.
    fn count_of(&self, group: Group) -> usize {
        let found = &self.tools.problems.found;
        match group {
            Group::Coastline => found.coastline_count,
            Group::Area => found.area_count,
            Group::Tags => found.tag_count,
            Group::Style => self.style_errors().len(),
        }
    }

    /// But those of the groups that are ignored.
    pub fn problem_count(&self) -> usize {
        Group::ALL.into_iter().filter(|group| !self.tools.problems.ignored.contains(group)).map(|group| self.count_of(group)).sum()
    }

    fn show_problem(&mut self, problem: &Problem) {
        if let Some([a, b]) = problem.ends {
            self.go_to([[a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]]);
        }
    }
}

fn panel(app: &mut App, ui: &mut Ui) {
    let (mut clicked, mut noticed) = (None, None);
    let mut is_empty = true;
    for group in Group::ALL {
        let problems = app.problems_of(group);
        if problems.is_empty() {
            continue;
        }
        is_empty = false;
        let State { selected, ignored, .. } = &app.tools.problems;
        if ignored.contains(&group) {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
            fit_text(ui, pos2(rect.left() + 21.0, rect.center().y), &tr!("{group}: ignored", group = group.label()), body_font(), theme::DISABLED, rect.width() - 30.0);
            if response.on_hover_text(tr!("Show this group again")).clicked() {
                noticed = Some(group);
            }
            continue;
        }
        let count = app.count_of(group);
        section(ui, group.label(), &count.to_string(), |ui| {
            for problem in problems.iter().take(MOST_PROBLEMS) {
                let is_selected = selected.as_ref().is_some_and(|selected| selected.group == group && selected.problem == *problem);
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                let fill = if is_selected { theme::SEL_BG } else if response.hovered() { theme::HOVER } else { egui::Color32::TRANSPARENT };
                ui.painter().rect_filled(rect, 0.0, fill);
                let colour = if is_selected { theme::SEL_TEXT } else { theme::STATUS_TEXT };
                let note = ui.painter().text(pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, &problem.note, body_font(), colour);
                let font = if group == Group::Tags { egui::FontId::monospace(11.5) } else { body_font() };
                fit_text(ui, pos2(rect.left() + 26.0, rect.center().y), &problem.text, font, colour, note.left() - rect.left() - 34.0);
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_selected, &problem.text));
                if response.on_hover_text(&problem.text).clicked() {
                    clicked = Some(Selected { group, problem: problem.clone() });
                }
            }
            if count > MOST_PROBLEMS {
                message(ui, &tr!("Only the first {count} are shown", count = MOST_PROBLEMS));
            }
        });
    }
    if is_empty {
        message(ui, if app.tools.problems.is_old || app.tools.problems.reading.is_running() { tr!("Checking…") } else { tr!("No problem") });
    }
    if let Some(group) = noticed {
        app.tools.problems.ignored.remove(&group);
    }
    if let Some(selected) = clicked {
        if selected.group == Group::Tags {
            app.pending.push(Action::TagDictionary);
        }
        app.show_problem(&selected.problem);
        app.tools.problems.selected = Some(selected);
    }
}

fn footer(app: &mut App, ui: &mut Ui) {
    let selected = app.tools.problems.selected.as_ref().map(|selected| (selected.group, selected.problem.clone()));
    let has_place = selected.as_ref().is_some_and(|selected| selected.1.ends.is_some());
    let is_tag = selected.as_ref().is_some_and(|selected| selected.0 == Group::Tags);
    if dialog::button(ui, tr!("Go There"), ButtonKind::Plain, has_place || is_tag).clicked() && let Some((_, problem)) = &selected {
        if is_tag {
            // it is in several places: they are listed
            app.search_for(problem.text.clone());
        }
        app.show_problem(problem);
    }
    if dialog::button(ui, tr!("Edit in rosm"), ButtonKind::Plain, has_place).clicked() && let Some((_, problem)) = &selected {
        // the editor opens what the window shows
        app.show_problem(problem);
        app.edit_in(&ui.ctx().clone(), app.tools.editor.preferred, problem.object);
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if dialog::button(ui, tr!("Ignore Group"), ButtonKind::Plain, selected.is_some()).clicked() && let Some((group, _)) = selected {
            app.tools.problems.ignored.insert(group);
            app.tools.problems.selected = None;
        }
    });
}

/// Both loose ends, and what is missing between them.
fn draw_gap(ui: &Ui, view: &MapView, ends: [Spot; 2]) {
    let painter = ui.painter_at(view.rect);
    let points = ends.map(|spot| {
        let [x, y] = view.to_points(spot, ui.ctx().pixels_per_point());
        Pos2::new(x as f32, y as f32)
    });
    let line = Stroke::new(2.0_f32, theme::ERROR);
    painter.extend(Shape::dashed_line(&points, line, 6.0, 4.0));
    for point in points {
        painter.circle_stroke(point, 7.0, Stroke::new(5.0_f32, egui::Color32::from_white_alpha(200)));
        painter.circle_stroke(point, 7.0, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_are_said_in_words() {
        let ends = Some([[0.5, 0.5], [0.5, 0.500_01]]);
        let area = |name: Option<&str>, ends| CutArea { relation: 7, name: name.map(str::to_string), ends };
        let found = said(Problems {
            coastlines: vec![LooseCoast { node: 1, ends, metres: 157.3, near: Some("Bourg".into()) }],
            coastline_count: 1,
            areas: vec![area(Some("Bois"), ends), area(None, None)],
            area_count: 900,
            tags: vec![(("highway".into(), "canal_steet".into()), 1)],
            tag_count: 1,
        });
        assert_eq!(found.coastlines[0].text, "Loose ends 157.3 m apart, Bourg");
        assert_eq!((found.areas[0].text.as_str(), found.areas[1].text.as_str(), found.area_count), ("Bois, open over 400.8 m", "relation 7", 900));
        assert_eq!((found.tags[0].text.as_str(), found.tags[0].note.as_str()), ("highway=canal_steet", "1 use"));
    }
}
