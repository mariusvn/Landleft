//! The Problems panel: open coastlines, broken areas, tags nobody knows, style errors.

use crate::action::Action;
use crate::app::App;
use crate::measure::{distance, distance_text};
use crate::object::name_of;
use crate::object_panel::section;
use crate::panels::Panel;
use crate::reading::Reading;
use crate::tool::Tool;
use crate::view::{from_place, MapView, Spot};
use egui::{pos2, vec2, Context, Pos2, Sense, Shape, Stroke, Ui};
use i18n::tr;
use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use store::{Data, Db, Frame, Geometry, Kind, Revision, World};
use ui::dialog::{self, ButtonKind};
use ui::panels::{body_font, fit_text, message};
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::CheckProblems],
    run: |app, _, _| {
        app.tools.problems.found = Found::default();
        app.tools.problems.has_checked = None;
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
    is_busy: |app| app.tools.problems.reading.is_running(),
    restore: |app, storage| {
        let saved = storage.get_string("ignored_problems").unwrap_or_default();
        app.tools.problems.ignored = Group::ALL.into_iter().filter(|group| saved.split(',').any(|name| name == format!("{group:?}"))).collect();
    },
    save: |app, storage| storage.set_string("ignored_problems", app.tools.problems.ignored.iter().map(|group| format!("{group:?}")).collect::<Vec<_>>().join(",")),
    ..Tool::NONE
};

/// Lines shown for one group: an extract of a country may have thousands of cut areas.
const MOST_LINES: usize = 200;
/// Open coastlines whose nearest place is looked for.
const MOST_NAMED: usize = 50;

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

/// Those of the world, as they are after an upload.
#[derive(Clone, Default)]
struct Found {
    revision: Revision,
    coastlines: Vec<Problem>,
    /// In relations, by number.
    areas: Vec<(i64, Problem)>,
    /// `key=value`.
    tags: Vec<Problem>,
}

struct Selected {
    group: Group,
    problem: Problem,
}

#[derive(Default)]
pub struct State {
    found: Found,
    /// The last upload that was looked at, or is being; None: all is to be checked.
    has_checked: Option<Revision>,
    /// The dictionary changed, which no upload tells.
    has_new_dictionary: bool,
    reading: Reading<store::Result<Found>>,
    /// Tells the thread to stop once nobody waits for it.
    is_cancelled: Arc<AtomicBool>,
    selected: Option<Selected>,
    ignored: HashSet<Group>,
}

/// Before `reading` is dropped, which waits.
impl Drop for State {
    fn drop(&mut self) {
        self.is_cancelled.store(true, Ordering::Relaxed);
    }
}

// ---------------- checking ----------------

/// Everything the first time, then only what uploads touched.
fn check(world: &World, mut found: Found, is_whole: bool, is_cancelled: &AtomicBool) -> store::Result<Found> {
    let db = world.read()?;
    let mut touched = BTreeSet::new();
    let mut is_whole = is_whole;
    if !is_whole {
        for revision in found.revision + 1..=db.revision {
            let changes = db.changes_in(revision)?;
            // an import does not say what it brought
            is_whole |= changes.is_empty();
            for (kind, id, _) in changes {
                match kind {
                    // a ring is cut by its ways, wherever its nodes are
                    Kind::Node => {}
                    Kind::Way => touched.extend(db.relations_of(Kind::Way, id)?),
                    Kind::Relation => _ = touched.insert(id),
                }
            }
        }
    }
    if is_whole {
        let all = Mutex::new(BTreeSet::new());
        for assembled in ["multipolygon", "boundary"] {
            world.tagged("type", Some(assembled), &|kind, id, _| {
                if kind == Kind::Relation {
                    all.lock().unwrap_or_else(PoisonError::into_inner).insert(id);
                }
                // relations come first: the rest has nothing to say
                kind == Kind::Relation && !is_cancelled.load(Ordering::Relaxed)
            })?;
        }
        touched = all.into_inner().unwrap_or_else(PoisonError::into_inner);
        found.areas.clear();
    }
    found.areas.retain(|area| !touched.contains(&area.0));
    for id in touched {
        if is_cancelled.load(Ordering::Relaxed) {
            return Err(store::Error::Cancelled);
        }
        for ring in db.open_rings(Some(id))? {
            let Some(relation) = db.object(Kind::Relation, id)? else { continue };
            let ends = spots(&db, ring.ends)?;
            let text = match ends {
                Some([a, b]) if a != b => tr!("{name}, open over {distance}", name = name_of(&relation), distance = distance_text(distance(a, b))),
                _ => name_of(&relation),
            };
            found.areas.push((id, Problem { text, note: String::new(), ends, object: Some((Kind::Relation, id)) }));
        }
    }
    found.areas.sort_by_key(|area| area.0);
    found.coastlines.clear();
    for coast in db.open_coasts()? {
        let ends = spots(&db, coast.ends)?;
        let mut text = tr!("Loose ends {distance} apart", distance = distance_text(coast.distance));
        if found.coastlines.len() < MOST_NAMED && let Some([spot, _]) = ends && let Some(place) = place_near(&db, spot)? {
            text = format!("{text}, {place}");
        }
        found.coastlines.push(Problem { text, note: String::new(), ends, object: Some((Kind::Node, coast.ends[0])) });
    }
    let tag = |((key, value), uses): ((String, String), u64)| {
        let count = i18n::group_digits(uses as i64);
        let note = if i18n::is_plural(uses as usize) { tr!("{count} uses", count = count) } else { tr!("{count} use", count = count) };
        Problem { text: format!("{key}={value}"), note, ends: None, object: None }
    };
    found.tags = db.unknown_tags()?.into_iter().map(tag).collect();
    found.revision = db.revision;
    Ok(found)
}

fn spots(db: &Db, nodes: [i64; 2]) -> store::Result<Option<[Spot; 2]>> {
    let mut spots = [[0.0; 2]; 2];
    for (node, spot) in nodes.into_iter().zip(&mut spots) {
        match db.object(Kind::Node, node)?.map(|node| node.data) {
            Some(Data::Node { lat, lon }) => *spot = store::project(lat, lon).map(from_place),
            _ => return Ok(None),
        }
    }
    Ok(Some(spots))
}

/// The name of the nearest town or village, not farther than about 10 km.
fn place_near(db: &Db, spot: Spot) -> store::Result<Option<String>> {
    /// Villages show from there.
    const ZOOM: u8 = 11;
    let around = |side: f64| spot.map(|axis| ((axis + side * 0.0003).clamp(0.0, 1.0) * u32::MAX as f64) as u32);
    let mut nearest: Option<(f64, String)> = None;
    db.shapes(Frame { min: around(-1.0), max: around(1.0) }, ZOOM, None, &mut |shape| {
        if shape.geometry == Geometry::Point && shape.tag("place").is_some() && let Some(name) = shape.tag("name") {
            let far = distance(shape.parts[0][0].map(from_place), spot);
            if nearest.as_ref().is_none_or(|nearest| far < nearest.0) {
                nearest = Some((far, name.to_string()));
            }
        }
        Ok(())
    })?;
    Ok(nearest.map(|nearest| nearest.1))
}

fn frame(app: &mut App, ctx: &Context) {
    let state = &mut app.tools.problems;
    match state.reading.finished() {
        Some(Ok(found)) => {
            // what was joined is not shown any more
            let is_there = |selected: &mut Selected| selected.group == Group::Style || found.coastlines.iter().chain(&found.tags).chain(found.areas.iter().map(|area| &area.1)).any(|problem| *problem == selected.problem);
            state.selected.take_if(|selected| !is_there(selected));
            state.found = found;
        }
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        None => {}
    }
    let Some(world) = &app.world else { return };
    let last = world.content.uploads.last().map_or(0, |upload| upload.0);
    if (state.has_checked != Some(last) || state.has_new_dictionary) && !state.reading.is_running() {
        let is_whole = state.has_checked.is_none();
        state.has_checked = Some(last);
        state.has_new_dictionary = false;
        let (file, found, is_cancelled) = (world.world.clone(), state.found.clone(), state.is_cancelled.clone());
        state.reading = Reading::start(ctx, move || {
            let start = std::time::Instant::now();
            let found = check(&file, found, is_whole, &is_cancelled);
            log::debug!("problems checked in {:.1?}", start.elapsed());
            found
        });
    }
}

// ---------------- the panel ----------------

impl App {
    fn problems_of(&self, group: Group) -> Vec<Problem> {
        let found = &self.tools.problems.found;
        match group {
            Group::Coastline => found.coastlines.clone(),
            Group::Area => found.areas.iter().map(|area| area.1.clone()).collect(),
            Group::Tags => found.tags.clone(),
            Group::Style => self.style_errors().iter().map(|error| Problem { text: error.to_string(), note: String::new(), ends: None, object: None }).collect(),
        }
    }

    /// But those of the groups that are ignored.
    pub fn problem_count(&self) -> usize {
        let State { found, ignored, .. } = &self.tools.problems;
        let count = |group: Group| match group {
            Group::Coastline => found.coastlines.len(),
            Group::Area => found.areas.len(),
            Group::Tags => found.tags.len(),
            Group::Style => self.style_errors().len(),
        };
        Group::ALL.into_iter().filter(|group| !ignored.contains(group)).map(count).sum()
    }

    /// To be called when the dictionary was read or written again.
    pub fn check_tags_again(&mut self) {
        self.tools.problems.has_new_dictionary = true;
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
        section(ui, group.label(), &problems.len().to_string(), |ui| {
            for problem in problems.iter().take(MOST_LINES) {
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
            if problems.len() > MOST_LINES {
                message(ui, &tr!("Only the first {count} are shown", count = MOST_LINES));
            }
        });
    }
    if is_empty {
        message(ui, if app.tools.problems.reading.is_running() { tr!("Checking…") } else { tr!("No problem") });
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
    use store::{Change, Member};

    #[test]
    fn only_what_uploads_touch_is_checked_again() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let send = |changes: &[Change]| {
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![]).unwrap();
            edit.upload(changeset, changes).unwrap();
            edit.commit().unwrap();
        };
        use store::Action::{Create, Modify};
        let tags = |text: &str| -> store::Tags { text.split_whitespace().map(|tag| tag.split_once('=').unwrap()).map(|(key, value)| (key.into(), value.into())).collect() };
        let change = |action, id, version, text: &str, data| Change { action, id, version, tags: tags(text), data };
        let node = |lat, lon| Data::Node { lat, lon };
        let areas = |ways: &[i64]| Data::Relation(ways.iter().map(|&id| Member { kind: Kind::Way, id, role: "outer".into() }).collect());
        // two woods and a coast of the same three nodes, none of them closed; a village
        send(&[
            change(Create, -1, 0, "", node(0, 0)),
            change(Create, -2, 0, "", node(0, 10_000)),
            change(Create, -3, 0, "", node(10_000, 10_000)),
            change(Create, -4, 0, "place=village name=Bourg", node(20_000, 0)),
            change(Create, -1, 0, "", Data::Way(vec![-1, -2, -3])),
            change(Create, -2, 0, "natural=coastline", Data::Way(vec![-1, -2, -3])),
            change(Create, -1, 0, "type=multipolygon natural=wood name=Bois", areas(&[-1])),
            change(Create, -2, 0, "type=multipolygon natural=wood", areas(&[-1])),
        ]);
        send(&[change(Create, -5, 0, "highway=canal_steet", node(1, 1)), change(Create, -6, 0, "highway=footway", node(2, 2))]);
        let cancelled = AtomicBool::new(false);
        let texts = |found: &Found| (found.coastlines.iter().map(|coast| coast.text.clone()).collect::<Vec<_>>(), found.areas.iter().map(|area| area.1.text.clone()).collect::<Vec<_>>());
        let first = check(&world, Found::default(), true, &cancelled).unwrap();
        assert_eq!(texts(&first), (vec!["Loose ends 157.3 m apart, Bourg".to_string()], vec!["Bois, open over 157.4 m".into(), "natural=wood, open over 157.4 m".into()]));
        assert_eq!(first.tags.iter().map(|tag| (tag.text.as_str(), tag.note.as_str())).collect::<Vec<_>>(), [("highway=canal_steet", "1 use")]);
        // the first wood gets its last side, then the coast
        send(&[change(Create, -1, 0, "", Data::Way(vec![3, 1])), change(Modify, 1, 1, "type=multipolygon natural=wood name=Bois", areas(&[1, -1]))]);
        let second = check(&world, first, false, &cancelled).unwrap();
        assert_eq!((second.revision, texts(&second).1), (3, vec!["natural=wood, open over 157.4 m".to_string()]));
        send(&[change(Modify, 2, 1, "natural=coastline", Data::Way(vec![1, 2, 3, 1])), change(Modify, 1, 1, "", Data::Way(vec![1, 2, 3, 1]))]);
        let third = check(&world, second, false, &cancelled).unwrap();
        // the way is closed now: its other side is one too many for the first wood
        assert_eq!((third.coastlines.len(), third.areas.iter().map(|area| area.0).collect::<Vec<_>>()), (0, vec![1]));
        let whole = check(&world, Found::default(), true, &cancelled).unwrap();
        assert_eq!(whole.areas, third.areas);
        cancelled.store(true, Ordering::Relaxed);
        assert!(check(&world, Found::default(), true, &cancelled).is_err());
    }
}
