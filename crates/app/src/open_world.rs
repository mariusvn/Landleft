//! The world shown in the window, and where each world was left.

use crate::map_style::MapStyle;
use crate::textures::Textures;
use crate::view::{self, MapView, Spot, LAST_ZOOM};
use egui::Color32;
use map::{Block, Fonts, Icons, Style, TileLimits, Tiles};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use store::{Area, Base, ChangesetFilter, Millis, Revision, World};

/// What its changesets say of a world.
#[derive(Clone, PartialEq, Debug)]
pub struct Content {
    pub is_empty: bool,
    /// Around everything that was ever changed, but for a few far places.
    pub area: Option<[Spot; 2]>,
    /// Filled from a file, which most often comes from OpenStreetMap: it must be credited.
    /// shortcut: known by the comment `World::import` writes; until the world file says where its data come from.
    pub is_imported: bool,
    /// The oldest first.
    pub uploads: Vec<(Revision, Millis)>,
}

impl Content {
    pub fn of(world: &World) -> store::Result<Content> {
        let snapshot = world.read()?;
        let changesets = snapshot.changesets(&ChangesetFilter::default(), i64::MAX as usize)?;
        let mut places = [vec![], vec![]];
        snapshot.shapes(store::Frame { min: [0; 2], max: [u32::MAX; 2] }, ZOOM_OF_LARGE_WORLDS, None, &mut |shape| {
            for place in shape.parts.iter().flatten() {
                (0..2).for_each(|axis| places[axis].push(place[axis]));
            }
            Ok(())
        })?;
        let whole = changesets.iter().filter_map(|changeset| changeset.area).reduce(Area::union).map(view::corners);
        Ok(Content {
            uploads: snapshot.revisions()?,
            is_empty: snapshot.counts()?.nodes == 0,
            area: whole.map(|whole| without_far_places(whole, places)),
            is_imported: changesets.iter().any(|changeset| changeset.tags.iter().any(|(key, value)| key == "comment" && value.starts_with("Import of "))),
        })
    }
}

/// A world with this much to show from so far is large, and may have a ferry line that leaves it by a thousand kilometres.
const ZOOM_OF_LARGE_WORLDS: u8 = 5;
const PLACES_OF_LARGE_WORLDS: usize = 1000;

/// The part of `whole` that holds 98 % of the columns and of the rows of the places, and a margin; all of it if they are few.
fn without_far_places(whole: [Spot; 2], places: [Vec<u32>; 2]) -> [Spot; 2] {
    let mut area = whole;
    for (axis, mut places) in places.into_iter().enumerate() {
        if places.len() < PLACES_OF_LARGE_WORLDS {
            continue;
        }
        let last = places.len() - 1;
        let mut at = |rank: usize| view::from_place(*places.select_nth_unstable(rank).1);
        let (first, last) = (at(last / 100), at(last - last / 100));
        let margin = (last - first) * 0.05;
        area[0][axis] = area[0][axis].max(first - margin);
        area[1][axis] = area[1][axis].min(last + margin);
    }
    area
}

pub struct OpenWorld {
    // first to go: it holds the file too
    pub tiles: Arc<Tiles>,
    pub world: Arc<World>,
    pub name: String,
    pub base: Base,
    pub content: Content,
    /// What an upload made of it, until the window takes it.
    new_content: Arc<Mutex<Option<Content>>>,
    /// The upload after which the map is shown; None: as it is now.
    pub past: Option<Revision>,
    /// Under the pictures, where nothing is drawn yet.
    pub background: Color32,
    pub textures: Textures,
    /// The last blocks asked for, and their scale.
    pub wanted: (Vec<Block>, u32),
    /// Blocks of the window whose picture is missing or old.
    pub drawing: usize,
    /// Pictures are ready that the graphics card does not have.
    pub is_sending: bool,
    /// None until the size of the map is known.
    pub view: Option<MapView>,
}

fn background(style: &Style, base: Base) -> Color32 {
    let [r, g, b, _] = style.rgba(style.background(base));
    Color32::from_rgb(r, g, b)
}

impl OpenWorld {
    /// Takes a moment: not for the window's thread.
    pub fn open(path: &Path, style: MapStyle, ctx: &egui::Context) -> Result<OpenWorld, String> {
        // SQLite only says that it cannot
        std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let open = || -> store::Result<OpenWorld> {
            let world = Arc::new(World::open(path)?);
            let settings = world.read()?.settings()?;
            let content = Content::of(&world)?;
            let style = style.style();
            let background = background(&style, settings.base);
            // tests leave the user's own alone
            let limits = TileLimits { file: if cfg!(test) { None } else { crate::command::tile_file() }, ..Default::default() };
            let tiles = Arc::new(Tiles::with(world.clone(), style, Fonts::usual(), Icons::default(), limits)?);
            let new_content: Arc<Mutex<Option<Content>>> = Arc::default();
            tiles.on_change({
                let (world, new_content, ctx) = (world.clone(), new_content.clone(), ctx.clone());
                move |_| {
                    match Content::of(&world) {
                        Ok(content) => *new_content.lock().unwrap_or_else(PoisonError::into_inner) = Some(content),
                        Err(e) => log::error!("reading what the world contains: {e}"),
                    }
                    ctx.request_repaint();
                    true
                }
            });
            let ctx = ctx.clone();
            tiles.on_picture(move || ctx.request_repaint());
            let (name, base) = (settings.name, settings.base);
            Ok(OpenWorld { tiles, world, name, base, content, new_content, past: None, background, textures: Textures::default(), wanted: (vec![], 0), drawing: 0, is_sending: true, view: None })
        };
        open().map_err(|e| in_words(e, path))
    }

    pub fn show_past(&mut self, revision: Option<Revision>) -> store::Result<()> {
        self.tiles.show_at(revision)?;
        self.past = revision;
        Ok(())
    }

    /// To be called at each frame.
    pub fn follow_changes(&mut self) {
        if let Some(content) = self.new_content.lock().unwrap_or_else(PoisonError::into_inner).take() {
            self.content = content;
        }
    }

    pub fn set_style(&mut self, style: MapStyle) {
        let style = style.style();
        self.background = background(&style, self.base);
        self.tiles.set_style(style);
    }

    /// Around its content, or all of it while it is empty.
    pub fn show_all(&mut self) {
        if let Some(view) = &mut self.view {
            *view = first_view(view.rect, None, self.content.area);
        }
    }

    /// Everything the window shows is there and up to date.
    pub fn is_settled(&self) -> bool {
        self.view.is_some() && self.drawing == 0 && !self.is_sending
    }
}

/// Where the world was left, else around its content, else the whole of it.
pub fn first_view(rect: egui::Rect, left_at: Option<(Spot, f64)>, area: Option<[Spot; 2]>) -> MapView {
    let mut view = MapView::whole_world(rect);
    match (left_at, area) {
        (Some((center, zoom)), _) => (view.center, view.zoom) = (center, zoom),
        (None, Some(area)) => view.fit(area),
        (None, None) => {}
    }
    view
}

/// SQLite's own words for a file that someone else holds help nobody.
pub fn in_words(e: store::Error, path: &Path) -> String {
    match &e {
        store::Error::Sqlite(cause) if matches!(cause.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)) => {
            i18n::tr!("{path} is being used by another program", path = path.display())
        }
        _ => e.to_string(),
    }
}

/// Where each world was left, by its `World::id`; the last one first.
#[derive(Default)]
pub struct LeftViews(Vec<(String, Spot, f64)>);

impl LeftViews {
    const KEPT: usize = 50;

    pub fn remember(&mut self, world: &OpenWorld) {
        if let Some(view) = &world.view {
            self.set(world.world.id(), view.center, view.zoom);
        }
    }

    fn set(&mut self, world_id: &str, center: Spot, zoom: f64) {
        self.0.retain(|left| left.0 != world_id);
        self.0.insert(0, (world_id.into(), center, zoom));
        self.0.truncate(LeftViews::KEPT);
    }

    pub fn of(&self, world_id: &str) -> Option<(Spot, f64)> {
        self.0.iter().find(|left| left.0 == world_id).map(|left| (left.1, left.2))
    }

    /// One line per world.
    pub fn to_setting(&self) -> String {
        self.0.iter().map(|(id, center, zoom)| format!("{id} {} {} {zoom}", center[0], center[1])).collect::<Vec<_>>().join("\n")
    }

    /// Lines that make no sense are left out.
    pub fn from_setting(setting: &str) -> LeftViews {
        let read = |line: &str| {
            let mut words = line.split(' ');
            let id = words.next()?.to_string();
            let mut number = |last: f64| words.next()?.parse().ok().filter(|number| (0.0..=last).contains(number));
            Some((id, [number(1.0)?, number(1.0)?], number(LAST_ZOOM)?))
        };
        LeftViews(setting.lines().filter_map(read).take(LeftViews::KEPT).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};

    #[test]
    fn worlds_are_found_where_they_were_left() {
        let mut views = LeftViews::default();
        views.set("a", [0.1, 0.2], 14.5);
        views.set("b", [0.5, 0.123456789012345], 3.0);
        views.set("a", [0.3, 0.4], 7.25);
        let mut read = LeftViews::from_setting(&(views.to_setting() + "\nc 0.5 7 3\nd NaN 0 1\ne 0.5\n\n"));
        assert_eq!(read.0, [("a".into(), [0.3, 0.4], 7.25), ("b".into(), [0.5, 0.123456789012345], 3.0)]);
        assert_eq!((read.of("b"), read.of("c")), (Some(([0.5, 0.123456789012345], 3.0)), None));
        (0..60).for_each(|i| read.set(&i.to_string(), [0.0; 2], 0.0));
        assert_eq!(read.0.len(), LeftViews::KEPT);
    }

    #[test]
    fn the_first_view_shows_something() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1224.0, 846.0));
        let area = [view::spot_of(44.0, 3.0), view::spot_of(43.0, 4.0)];
        assert_eq!(first_view(rect, None, None), MapView::whole_world(rect));
        let around = first_view(rect, None, Some(area));
        assert!((8.0..11.0).contains(&around.zoom), "{}", around.zoom);
        let left = first_view(rect, Some(([0.1, 0.2], 14.5)), Some(area));
        assert_eq!((left.center, left.zoom), ([0.1, 0.2], 14.5));
    }

    #[test]
    fn a_ferry_does_not_move_the_first_view() {
        let whole = [[0.4, 0.2], [0.9, 0.8]];
        let place = |spot: f64| (spot * 4_294_967_296.0) as u32;
        let places = |count: usize| vec![place(0.9); 5].into_iter().chain((0..count).map(|i| place(0.5 + 0.1 * i as f64 / count as f64))).collect::<Vec<u32>>();
        let area = without_far_places(whole, [places(2000), places(20)]);
        assert!((0.49..0.5).contains(&area[0][0]) && (0.6..0.61).contains(&area[1][0]), "{area:?}");
        assert_eq!((area[0][1], area[1][1]), (0.2, 0.8), "too few to tell");
    }

    #[test]
    fn opens_closes_and_says_what_is_wrong() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Bréval.landleft");
        let ctx = egui::Context::default();
        let open = |path: &Path| OpenWorld::open(path, MapStyle::Atlas, &ctx);
        assert!(open(&path).err().unwrap().contains("Bréval.landleft"));
        std::fs::write(&path, "a text that is long enough to be read as the head of a database, but is not one at all, see: 0123456789").unwrap();
        assert!(open(&path).err().unwrap().contains("is not a landleft world"));
        std::fs::remove_file(&path).unwrap();
        drop(World::create(&path, &store::NewWorld { name: "Bréval", base: Base::Ocean, owner: "o" }).unwrap());
        let file = directory.path().join("two.osm");
        std::fs::write(&file, "<osm version='0.6'><node id='1' version='1' lat='1' lon='1'/><node id='2' version='1' lat='2' lon='3'/></osm>").unwrap();

        let mut world = open(&path).unwrap();
        assert_eq!((world.name.as_str(), &world.content), ("Bréval", &Content { is_empty: true, area: None, is_imported: false, uploads: vec![] }));
        world.view = Some(MapView::whole_world(Rect::from_min_size(Pos2::ZERO, Vec2::new(1224.0, 846.0))));
        world.world.import(&file, 1, &mut |_, _| true).unwrap();
        world.tiles.world_changed().unwrap();
        world.follow_changes();
        world.show_all();
        let area = Area { min_lat: 10_000_000, min_lon: 10_000_000, max_lat: 20_000_000, max_lon: 30_000_000 };
        assert_eq!(world.content.uploads.len(), 1);
        assert_eq!(world.content, Content { is_empty: false, area: Some(view::corners(area)), is_imported: true, uploads: world.content.uploads.clone() });
        assert!(world.view.unwrap().zoom > 7.0);
        drop(world);
        let left: Vec<_> = std::fs::read_dir(directory.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "{left:?}");

        // another program is filling it
        let other = rusqlite::Connection::open(&path).unwrap();
        other.pragma_update(None, "journal_mode", "delete").unwrap();
        let busy = other.execute("INSERT INTO absent VALUES(1)", []).unwrap_err();
        assert!(!in_words(busy.into(), &path).contains("another program"));
        let busy = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None);
        assert!(in_words(busy.into(), &path).contains("is being used by another program"));
    }
}
