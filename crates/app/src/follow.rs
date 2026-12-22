//! Follow Edits: the map goes to each upload as it arrives, and outlines what it changed.

use crate::action::Action;
use crate::app::App;
use crate::map_ui::overlay_box;
use crate::outline::Outline;
use crate::reading::Reading;
use crate::tool::Tool;
use crate::view::{self, MapView, Spot};
use egui::{pos2, vec2, Color32, Context, FontId, Rect, Ui};
use i18n::tr;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use store::{Db, Kind, Revision};
use ui::dialog::{self, ButtonKind};
use ui::theme;

pub const TOOL: Tool = Tool {
    actions: &[Action::FollowEdits],
    run: |app, _, _| {
        let known = app.last_upload();
        let state = &mut app.tools.follow;
        *state = State { is_on: !state.is_on, followed: known, ..State::default() };
    },
    frame,
    on_map: |app, ui, _, view| on_map(app, ui, view),
    on_world: |app, _| app.tools.follow = State { is_on: app.tools.follow.is_on, followed: app.last_upload(), ..State::default() },
    ..Tool::NONE
};

/// How long the outlines stay.
const SHOWN_FOR: Duration = Duration::from_secs(6);
/// A larger upload is only shown by its rectangle.
const MOST_OBJECTS: usize = 1000;

#[derive(Default)]
pub struct State {
    pub is_on: bool,
    /// The user moved the map.
    is_paused: bool,
    /// The last upload shown.
    followed: Revision,
    /// Where it left the map: elsewhere, somebody moved it.
    left_at: Option<(Spot, f64)>,
    reading: Reading<store::Result<Upload>>,
    shown: Option<(Upload, Instant)>,
}

/// What an upload did to objects, in the colours of the Changesets panel.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Deed {
    Created,
    Modified,
    Deleted,
}

impl Deed {
    pub fn colour(self) -> Color32 {
        match self {
            Deed::Created => Color32::from_rgb(0x2e, 0x8b, 0x3d),
            Deed::Modified => Color32::from_rgb(0x2b, 0x66, 0xc4),
            Deed::Deleted => Color32::from_rgb(0xc9, 0x3a, 0x36),
        }
    }
}

struct Upload {
    corners: Option<[Spot; 2]>,
    outlines: Vec<(Deed, Outline)>,
    title: String,
    details: String,
}

fn read(db: &Db, revision: Revision) -> store::Result<Upload> {
    let made = db.revision_info(revision)?;
    let changes = db.changes_in(revision)?;
    let mut counts = [0usize; 3];
    let mut objects: BTreeMap<(Kind, i64), Deed> = BTreeMap::new();
    for &(kind, id, version) in &changes {
        let object = db.version(kind, id, version)?;
        let deed = if version == 1 { Deed::Created } else if object.as_ref().is_some_and(|object| !object.visible) { Deed::Deleted } else { Deed::Modified };
        counts[deed as usize] += 1;
        if objects.len() > MOST_OBJECTS {
            continue;
        }
        // a node without tags is not seen: the ways it bends are
        let ways = if kind == Kind::Node && object.is_some_and(|object| object.tags.is_empty()) { db.ways_of(id)? } else { vec![] };
        if ways.is_empty() {
            objects.insert((kind, id), deed);
        } else if deed == Deed::Modified {
            ways.into_iter().for_each(|way| {
                objects.entry((Kind::Way, way)).or_insert(deed);
            });
        }
    }
    let mut outlines = Vec::new();
    if objects.len() <= MOST_OBJECTS {
        for ((kind, id), deed) in objects {
            outlines.push((deed, Outline::of_object(db, kind, id, Some(revision))?));
        }
    }
    let changeset = db.changeset(made.changeset)?;
    if let Some(changeset) = changeset.as_ref().filter(|_| changes.is_empty()) {
        // an import: its objects are not listed
        counts = [changeset.created, changeset.modified, changeset.deleted].map(|count| count as usize);
    }
    let around = |a: [Spot; 2], b: [Spot; 2]| [[a[0][0].min(b[0][0]), a[0][1].min(b[0][1])], [a[1][0].max(b[1][0]), a[1][1].max(b[1][1])]];
    let corners = outlines.iter().filter_map(|(_, outline)| outline.corners()).reduce(around);
    let comment = changeset.as_ref().and_then(|changeset| changeset.tags.iter().find(|tag| tag.0 == "comment")).map(|tag| tag.1.clone());
    Ok(Upload {
        corners: corners.or(changeset.and_then(|changeset| changeset.area).map(view::corners)),
        outlines,
        title: comment.filter(|comment| !comment.is_empty()).unwrap_or_else(|| tr!("Changeset {id}", id = made.changeset)),
        details: tr!("{user}: {created} created, {modified} modified, {deleted} deleted", user = made.user_name, created = counts[0], modified = counts[1], deleted = counts[2]),
    })
}

impl App {
    fn last_upload(&self) -> Revision {
        self.world.as_ref().and_then(|world| world.content.uploads.last()).map_or(0, |upload| upload.0)
    }

    fn view_place(&self) -> Option<(Spot, f64)> {
        self.world.as_ref().and_then(|world| world.view).map(|view| (view.center, view.zoom))
    }
}

fn frame(app: &mut App, ctx: &Context) {
    let (last, place) = (app.last_upload(), app.view_place());
    let state = &mut app.tools.follow;
    if !state.is_on {
        return;
    }
    // the first look, or somebody moved it
    if state.left_at.get_or_insert(place.unwrap_or_default()) != &place.unwrap_or_default() {
        state.is_paused = true;
    }
    match state.reading.finished() {
        Some(Ok(upload)) if !state.is_paused => {
            // a new dictionary is an upload that changes no object
            if let Some(corners) = upload.corners {
                state.shown = Some((upload, Instant::now()));
                app.go_to(corners);
                app.tools.follow.left_at = app.view_place();
            }
        }
        Some(Err(e)) => app.status = Some((e.to_string(), true)),
        _ => {}
    }
    let Some(world) = &app.world else { return };
    let state = &mut app.tools.follow;
    if last > state.followed && !state.is_paused && world.past.is_none() && !state.reading.is_running() {
        state.followed = last;
        let file = world.world.clone();
        state.reading = Reading::start(ctx, move || read(&*file.read()?, last));
    }
    if let Some((_, since)) = &state.shown {
        match SHOWN_FOR.checked_sub(since.elapsed()) {
            Some(left) => ctx.request_repaint_after(left),
            None => state.shown = None,
        }
    }
}

fn on_map(app: &mut App, ui: &mut Ui, view: &MapView) {
    let state = &mut app.tools.follow;
    if let Some((upload, _)) = &state.shown {
        let painter = ui.painter_at(view.rect);
        upload.outlines.iter().for_each(|(deed, outline)| outline.draw(&painter, view, deed.colour()));
        let title = painter.layout(upload.title.clone(), FontId::proportional(12.0), theme::TEXT, 270.0);
        let details = painter.layout(upload.details.clone(), FontId::proportional(12.0), theme::WEAK, 270.0);
        let size = vec2(title.size().x.max(details.size().x), title.size().y + details.size().y + 3.0) + vec2(20.0, 14.0);
        let changed = upload.corners.map_or(Rect::NOTHING, |corners| view.place(corners, ui.ctx().pixels_per_point()));
        // beside it, but whole
        let free = view.rect.shrink(10.0);
        let corner = pos2((changed.right() + 14.0).min(free.right() - size.x), changed.center().y.min(free.bottom() - size.y - 40.0));
        let card = Rect::from_min_size(corner.max(free.min), size);
        overlay_box(&painter, card);
        let below = title.size().y + 3.0;
        painter.galley(card.min + vec2(10.0, 7.0), title, theme::TEXT);
        painter.galley(card.min + vec2(10.0, 7.0 + below), details, theme::WEAK);
    }
    if state.is_on && state.is_paused {
        let corner = Rect::from_min_size(view.rect.right_top() + vec2(-250.0, 10.0), vec2(240.0, 24.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(corner).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            if dialog::button(ui, tr!("Resume"), ButtonKind::Plain, true).on_hover_text(tr!("Follow edits again: the map was moved")).clicked() {
                state.is_paused = false;
                state.left_at = None;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Action, Change, Data, World};

    #[test]
    fn an_upload_is_told_by_what_shows() {
        let directory = tempfile::tempdir().unwrap();
        let world = World::create(&directory.path().join("w.landleft"), &store::NewWorld { name: "w", base: store::Base::Ocean, owner: "mvan" }).unwrap();
        let send = |changes: &[Change]| {
            let mut edit = world.write().unwrap();
            let changeset = edit.open_changeset(1, &vec![("comment".into(), "The quay".into())]).unwrap();
            edit.upload(changeset, changes).unwrap();
            edit.commit().unwrap();
            let db = world.read().unwrap();
            read(&db, db.revision).unwrap()
        };
        let change = |action, id, version, data| Change { action, id, version, tags: vec![], data };
        let node = |lon| Data::Node { lat: 0, lon };
        let made = send(&[change(Action::Create, -1, 0, node(0)), change(Action::Create, -2, 0, node(900_000_000)), change(Action::Create, -1, 0, Data::Way(vec![-1, -2]))]);
        assert_eq!(made.outlines.iter().map(|(deed, outline)| (*deed, outline.lines.len(), outline.points.len())).collect::<Vec<_>>(), [(Deed::Created, 1, 0)], "not the nodes of the way");
        assert_eq!((made.corners, made.title.as_str(), made.details.as_str()), (Some([[0.5, 0.5], [0.75, 0.5]]), "The quay", "mvan: 3 created, 0 modified, 0 deleted"));
        let bent = send(&[change(Action::Modify, 2, 1, node(450_000_000))]);
        assert_eq!((bent.outlines[0].0, bent.corners), (Deed::Modified, Some([[0.5, 0.5], [0.625, 0.5]])));
        let gone = send(&[change(Action::Delete { if_unused: false }, 1, 1, Data::Way(vec![]))]);
        assert_eq!((gone.outlines[0].0, gone.corners), (Deed::Deleted, bent.corners));
    }
}
