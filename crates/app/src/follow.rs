//! Follow Edits: the map goes to each upload as it arrives, and outlines what it changed.

use crate::action::Action;
use crate::app::App;
use crate::map_ui::overlay_box;
use crate::outline::Outline;
use crate::tool::Tool;
use crate::view::{MapView, Spot};
use egui::{pos2, vec2, Color32, Context, FontId, Rect, Ui};
use i18n::tr;
use session::{Asked, Deed, ReadUpload, UploadDone};
use std::time::{Duration, Instant};
use store::Revision;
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

#[derive(Default)]
pub struct State {
    pub is_on: bool,
    /// The user moved the map.
    is_paused: bool,
    /// The last upload shown.
    followed: Revision,
    /// Where it left the map: elsewhere, somebody moved it.
    left_at: Option<(Spot, f64)>,
    reading: Asked<UploadDone>,
    shown: Option<(Upload, Instant)>,
}

struct Upload {
    corners: Option<[Spot; 2]>,
    outlines: Vec<(Color32, Outline)>,
    title: String,
    details: String,
}

/// As in the Changesets panel.
fn colour(deed: Deed) -> Color32 {
    match deed {
        Deed::Created => Color32::from_rgb(0x2e, 0x8b, 0x3d),
        Deed::Modified => Color32::from_rgb(0x2b, 0x66, 0xc4),
        Deed::Deleted => Color32::from_rgb(0xc9, 0x3a, 0x36),
    }
}

impl From<UploadDone> for Upload {
    fn from(done: UploadDone) -> Upload {
        let [created, modified, deleted] = done.counts;
        Upload {
            corners: done.corners,
            outlines: done.objects.into_iter().map(|(deed, outline)| (colour(deed), outline.into())).collect(),
            title: done.comment.unwrap_or_else(|| tr!("Changeset {id}", id = done.changeset)),
            details: tr!("{user}: {created} created, {modified} modified, {deleted} deleted", user = done.user_name, created = created, modified = modified, deleted = deleted),
        }
    }
}

impl App {
    fn last_upload(&self) -> Revision {
        self.world.as_ref().map_or(0, |world| world.content.revision())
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
                state.shown = Some((upload.into(), Instant::now()));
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
        state.reading = world.session.ask(ReadUpload { revision: last, most_places: world.most_places() });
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
        upload.outlines.iter().for_each(|(colour, outline)| outline.draw(&painter, view, *colour));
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
