//! The world shown in the window, and where each world was left.

use crate::afar_map::{AfarMap, Shown};
use crate::claim::{self, Claim};
use crate::map_ui::{Near, Pictures, Wanted};
use crate::textures::Part;
use crate::view::{self, MapView, Spot, LAST_ZOOM};
use crate::world_styles::WorldStyles;
use egui::{Color32, Painter};
use map::{Fonts, Icons, Style, TileLimits, Tiles};
use session::{
    read_content, About, Address, Asked, Guests, Host, Identity, News, ReadChangesets, ReadContent, Remote, Session, Styles, WorldContent, MOST_CHANGESETS, MOST_PLACES_FROM_AFAR,
};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use store::{Base, Changeset, Counts, Millis, Revision, RevisionInfo, World};

/// What the window knows of a world, whatever it shows. Read again each time the world changes.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Content {
    pub is_empty: bool,
    /// Around everything that was ever changed, but for a few far places.
    pub area: Option<[Spot; 2]>,
    /// To be written on the map; see `store::Db::credit`.
    pub credit: String,
    /// The oldest first.
    pub uploads: Vec<(Revision, Millis)>,
    pub last_upload: Option<RevisionInfo>,
    pub changesets: Changesets,
    pub counts: Counts,
    /// Bytes.
    pub file_size: u64,
}

impl Content {
    fn take(&mut self, read: WorldContent) {
        let known = self.revision();
        self.uploads.extend(read.uploads.into_iter().filter(|upload| upload.0 > known));
        self.changesets.count = read.changeset_count;
        self.changesets.keep(read.changesets);
        (self.is_empty, self.area, self.credit, self.last_upload) = (read.is_empty, read.area, read.credit, read.last_upload);
        (self.counts, self.file_size) = (read.counts, read.file_size);
    }

    /// The last upload; 0 in a new world.
    pub fn revision(&self) -> Revision {
        self.uploads.last().map_or(0, |upload| upload.0)
    }
}

/// The changesets of a world, by their rank: 0 for the oldest one. Only the latest ones are there at first, then those that were looked at.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Changesets {
    pub count: u32,
    read: BTreeMap<u32, Changeset>,
}

impl Changesets {
    pub fn keep(&mut self, changesets: impl IntoIterator<Item = (u32, Changeset)>) {
        for (rank, changeset) in changesets {
            // two answers may come in another order than their questions
            if self.read.get(&rank).is_none_or(|known| known.last_change <= changeset.last_change) {
                self.read.insert(rank, changeset);
            }
        }
    }

    /// `place`: 0 for the latest one. None: not read yet.
    pub fn latest(&self, place: u32) -> Option<&Changeset> {
        self.read.get(&self.count.checked_sub(place + 1)?)
    }

    pub fn find(&self, id: i64) -> Option<&Changeset> {
        self.read.values().find(|changeset| changeset.id == id)
    }

    /// What to ask for when some of these places, or some close to them, were not read yet.
    pub fn to_read(&self, places: Range<u32>) -> Option<ReadChangesets> {
        let around = |margin: u32| places.start.saturating_sub(margin)..places.end.saturating_add(margin).min(self.count);
        let is_missing = |place: &u32| self.latest(*place).is_none();
        around(CLOSE_PLACES).find(is_missing)?;
        let (newest, oldest) = (around(PLACES_AHEAD).find(is_missing)?, around(PLACES_AHEAD).rev().find(is_missing)?);
        let count = (oldest - newest + 1).min(MOST_CHANGESETS);
        Some(ReadChangesets { first: self.count - newest - count, count })
    }
}

/// Changesets are read before they show: as soon as one is missing this close to those that do, and this far around them.
const CLOSE_PLACES: u32 = 10;
const PLACES_AHEAD: u32 = 50;

pub struct OpenWorld {
    /// Only while the world closes: its server stops before the rest, so that guests hear of it first.
    pub server: Option<server::Server>,
    // before the file, which it holds too
    /// What the window asks and changes: it speaks for whoever is in front of this computer.
    pub session: Session,
    pub styles: WorldStyles,
    /// The file and all that reads it by itself. None: it is on another computer.
    pub here: Option<Here>,
    /// Where it is, when it is not here.
    pub afar: Option<Afar>,
    /// `World::id`.
    pub id: String,
    pub name: String,
    pub base: Base,
    /// Where it opens the first time.
    pub first_view: Option<(Spot, f64)>,
    pub content: Content,
    /// The world changed since it was asked for.
    is_content_old: bool,
    reading_content: Asked<WorldContent>,
    /// The upload after which the map is shown; None: as it is now.
    pub past: Option<Revision>,
    pub pictures: Pictures,
    /// None until the size of the map is known.
    pub view: Option<MapView>,
}

/// What only the computer that has a world can use. A tool that takes something from here is not for guests.
pub struct Here {
    /// Those who have joined the world.
    pub guests: Arc<Guests>,
    pub tiles: Arc<Tiles>,
    pub world: Arc<World>,
    /// The last blocks asked of `tiles`.
    wanted: Wanted,
    /// `WorldStyles::version` of the style that `tiles` shows.
    shown_style: Option<u64>,
    _claim: Claim,
}

/// The computer that has a world this window has joined.
pub struct Afar {
    pub address: Address,
    /// The name of who is there.
    pub host: String,
    map: AfarMap,
}

/// `store::Settings::first_view`, chosen in the properties of a world.
pub fn chosen_view(first_view: Option<[f64; 3]>) -> Option<(Spot, f64)> {
    first_view.map(|[zoom, lat, lon]| (view::spot_of(lat, lon), zoom.clamp(0.0, LAST_ZOOM)))
}

impl OpenWorld {
    /// Takes a moment: not for the window's thread.
    pub fn open(path: &Path, ctx: &egui::Context) -> Result<OpenWorld, String> {
        // SQLite only says that it cannot
        std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let claim = claim::claim(path)?;
        let open = || -> store::Result<OpenWorld> {
            let world = Arc::new(World::open(path)?);
            let (id, settings, mut styles) = {
                let db = world.read()?;
                (world.id().to_string(), db.settings()?, WorldStyles::new(session::styles_of(&db)?))
            };
            let content = read_content(&world, 0)?;
            let host = Host::open(world.clone())?;
            let session = host.join(Identity::Here, {
                let ctx = ctx.clone();
                move || ctx.request_repaint()
            });
            // tests leave the user's own alone
            let limits = TileLimits { file: if cfg!(test) { None } else { crate::command::tile_file() }, ..Default::default() };
            let tiles = Arc::new(Tiles::with(world.clone(), None, Fonts::usual(), Icons::default(), limits)?);
            host.follow(&tiles);
            styles.icons = tiles.icons().clone();
            tiles.on_picture({
                let ctx = ctx.clone();
                move || ctx.request_repaint()
            });
            let here = Here { guests: Guests::new(host), tiles, world, wanted: Wanted::default(), shown_style: None, _claim: claim };
            let about = About { id, name: settings.name, base: settings.base, first_view: settings.first_view, host: String::new() };
            Ok(OpenWorld::new(Session::Here(session), about, styles, content, Some(here), None))
        };
        open().map_err(|e| in_words(e, path))
    }

    /// The world of a host, once its session has let this window in.
    pub fn joined(session: Remote, address: Address, about: About, styles: Styles, content: WorldContent, ctx: &egui::Context) -> OpenWorld {
        let host: String = if about.host.is_empty() { i18n::tr!("the host").into() } else { about.host.clone() };
        OpenWorld::new(Session::Afar(session), about, WorldStyles::new(styles), content, None, Some(Afar { address, host, map: AfarMap::new(0, ctx) }))
    }

    fn new(session: Session, about: About, styles: WorldStyles, read: WorldContent, here: Option<Here>, afar: Option<Afar>) -> OpenWorld {
        let mut content = Content::default();
        content.take(read);
        OpenWorld {
            server: None,
            session,
            styles,
            here,
            afar,
            id: about.id,
            name: about.name,
            base: about.base,
            first_view: chosen_view(about.first_view),
            content,
            is_content_old: false,
            reading_content: Asked::default(),
            past: None,
            pictures: Pictures::default(),
            view: None,
        }
    }

    /// Its map in the window, drawn in the style on screen.
    pub fn draw(&mut self, painter: &Painter, view: &MapView) {
        let background = self.background();
        if let Some(here) = &mut self.here {
            if here.shown_style != Some(self.styles.version) {
                here.tiles.show_style(Some(self.styles.style().clone()));
                here.shown_style = Some(self.styles.version);
            }
            self.pictures.draw(&mut Near::new(&here.tiles, &mut here.wanted), painter, view, background);
        } else if let (Some(afar), Some(remote)) = (&mut self.afar, self.session.afar()) {
            let look = self.styles.shown().look(self.past);
            self.pictures.draw(&mut Shown { map: &mut afar.map, remote, look }, painter, view, background);
        }
    }

    /// Of the map there. None: it is not drawn yet.
    pub fn colour_at(&self, view: &MapView, scale: u32, spot: Spot) -> Option<[u8; 3]> {
        match (&self.here, &self.afar) {
            (Some(here), _) => {
                let (part, place) = Part::at(view, scale, spot)?;
                here.tiles.picture(part.block(), scale).map(|picture| part.colour_of(&picture.image, place))
            }
            (None, Some(afar)) => afar.map.colour_at(view, scale, spot),
            (None, None) => None,
        }
    }

    /// Whether some of the map cannot be drawn. Why is in the log of the computer that has the world.
    pub fn has_map_failed(&self) -> bool {
        match (&self.here, self.session.afar()) {
            (Some(here), _) => here.tiles.failure().is_some(),
            (None, remote) => remote.is_some_and(|remote| remote.has_map_failed(0)),
        }
    }

    pub fn on_news(&mut self, news: &News) {
        self.is_content_old |= matches!(news, News::WorldChanged(_) | News::StartAgain);
        if let (News::StartAgain, Some(afar)) = (news, &mut self.afar) {
            afar.map.start_again();
        }
    }

    /// To be called at each frame.
    pub fn follow_changes(&mut self) {
        match self.reading_content.finished() {
            Some(Ok(read)) => self.content.take(read),
            Some(Err(e)) => log::error!("reading what the world contains: {e}"),
            None => {}
        }
        if self.is_content_old && !self.reading_content.is_running() {
            self.is_content_old = false;
            self.reading_content = self.session.ask(ReadContent { known: self.content.revision() });
        }
    }

    /// To ask of an outline.
    pub fn most_places(&self) -> u32 {
        if self.session.here().is_some() { u32::MAX } else { MOST_PLACES_FROM_AFAR }
    }

    /// Under the pictures, where nothing is drawn yet.
    pub fn background(&self) -> Color32 {
        self.background_of(self.styles.style())
    }

    pub fn background_of(&self, style: &Style) -> Color32 {
        let [r, g, b, _] = style.rgba(style.background(self.base));
        Color32::from_rgb(r, g, b)
    }

    /// Around its content, or all of it while it is empty.
    pub fn show_all(&mut self) {
        if let Some(view) = &mut self.view {
            *view = first_view(view.rect, None, self.content.area);
        }
    }

    /// Everything the window shows is there and up to date.
    pub fn is_settled(&self) -> bool {
        self.view.is_some() && !self.pictures.is_busy() && !self.is_content_old && !self.reading_content.is_running()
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
            self.set(&world.id, view.center, view.zoom);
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
    use store::Area;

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
    fn changesets_are_read_where_they_are_looked_at() {
        let changeset = |id: i64, last_change| Changeset { id, user: 1, user_name: String::new(), opened: 0, closed: None, last_change, tags: vec![], created: 0, modified: 0, deleted: 0, area: None };
        let mut changesets = Changesets { count: 1000, ..Default::default() };
        changesets.keep((970..1000).map(|rank| (rank, changeset(rank as i64 + 1, 5))));
        assert_eq!((changesets.latest(0).unwrap().id, changesets.latest(29).unwrap().id, changesets.latest(30).is_none()), (1000, 971, true));
        assert_eq!(changesets.to_read(0..15), None, "none is close");
        // places 30 to 74
        assert_eq!(changesets.to_read(5..25), Some(ReadChangesets { first: 925, count: 45 }));
        changesets.keep((925..970).map(|rank| (rank, changeset(rank as i64 + 1, 5))));
        assert_eq!(changesets.to_read(5..25), None);
        assert_eq!(changesets.to_read(990..1000), Some(ReadChangesets { first: 0, count: 60 }));
        assert_eq!(Changesets::default().to_read(0..15), None);
        // an answer that comes late
        changesets.keep([(999, changeset(1000, 4))]);
        assert_eq!(changesets.latest(0).unwrap().last_change, 5);
    }

    #[test]
    fn opens_closes_and_says_what_is_wrong() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Bréval.landleft");
        let ctx = egui::Context::default();
        let open = |path: &Path| OpenWorld::open(path, &ctx);
        assert!(open(&path).err().unwrap().contains("Bréval.landleft"));
        std::fs::write(&path, "a text that is long enough to be read as the head of a database, but is not one at all, see: 0123456789").unwrap();
        assert!(open(&path).err().unwrap().contains("is not a landleft world"));
        std::fs::remove_file(&path).unwrap();
        drop(World::create(&path, &store::NewWorld { name: "Bréval", base: Base::Ocean, owner: "o" }).unwrap());
        let file = directory.path().join("two.osm");
        std::fs::write(&file, "<osm version='0.6'><node id='1' version='1' lat='1' lon='1'/><node id='2' version='1' lat='2' lon='3'/></osm>").unwrap();

        let mut world = open(&path).unwrap();
        assert_eq!((world.name.as_str(), &world.content), ("Bréval", &Content { is_empty: true, area: None, credit: String::new(), file_size: world.content.file_size, ..Default::default() }));
        world.view = Some(MapView::whole_world(Rect::from_min_size(Pos2::ZERO, Vec2::new(1224.0, 846.0))));
        let here = world.here.as_ref().unwrap();
        here.world.import(&file, 1, &mut |_, _| true).unwrap();
        here.tiles.world_changed().unwrap();
        world.session.news().iter().for_each(|news| world.on_news(news));
        assert!(!world.is_settled());
        while world.content.uploads.is_empty() {
            world.follow_changes();
            std::thread::yield_now();
        }
        world.show_all();
        let area = Area { min_lat: 10_000_000, min_lon: 10_000_000, max_lat: 20_000_000, max_lon: 30_000_000 };
        let content = &world.content;
        assert_eq!((content.is_empty, content.area, content.uploads.len(), content.changesets.latest(0).is_some(), content.counts.nodes), (false, Some(view::corners(area)), 1, true, 2));
        assert!(content.credit.contains("OpenStreetMap"));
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
