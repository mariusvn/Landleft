//! Places kept to look at, and their pictures.

use crate::host::{Change, Host, Question};
use crate::live::{News, Shared};
use crate::right::Refusal;
use crate::lock;
use i18n::tr;
use map::{Fonts, Image, Painter, Style, View};
use std::sync::Mutex;
use store::{Edit, Right, SavedView, Sights, User};

/// Width and height of the picture of a view, for a `scale` of 1.
pub const SAVED_VIEW_PICTURE: [u32; 2] = [216, 112];

/// Reading fonts takes time: one for all the worlds of the program. None: never used, or being used by a thread that panicked.
static PAINTER: Mutex<Option<Painter>> = Mutex::new(None);

/// None: nobody has kept, changed or removed any yet.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadSavedViews;

impl Question for ReadSavedViews {
    type Answer = Option<Vec<SavedView>>;

    fn answer(self, host: &Host) -> Result<Option<Vec<SavedView>>, Refusal> {
        Ok(host.world.read()?.saved_views()?)
    }
}

/// Places to suggest while nobody has kept any. A second for millions of nodes.
#[derive(Clone, PartialEq, Debug)]
pub struct FindSights;

impl Question for FindSights {
    type Answer = Sights;

    fn answer(self, host: &Host) -> Result<Sights, Refusal> {
        Ok(host.world.read()?.sights()?)
    }
}

/// The picture of a view, as the world is now.
#[derive(Clone, PartialEq, Debug)]
pub struct DrawSavedView {
    pub view: SavedView,
    /// The one the window shows: it may be a draft.
    pub style: Style,
    /// 2 for a fine screen.
    pub scale: u32,
}

impl Question for DrawSavedView {
    type Answer = Image;

    fn answer(self, host: &Host) -> Result<Image, Refusal> {
        let view = picture_view(&self.view, self.scale.clamp(1, 2));
        let mut shapes = Vec::new();
        host.world.read()?.shapes(view.frame(&self.style), view.zoom, None, &mut |shape| {
            shapes.push(shape);
            Ok(())
        })?;
        let icons = host.icons()?;
        let mut kept = lock(&PAINTER);
        let mut painter = kept.take().unwrap_or_else(|| Painter::new(&Fonts::usual(), &icons));
        painter.use_icons(&icons);
        let picture = painter.draw(&self.style, host.base, view, &shapes, 1);
        *kept = Some(painter);
        Ok(picture)
    }
}

/// One at a time: what others change in the list stays.
#[derive(Clone, PartialEq, Debug)]
pub struct ChangeSavedViews {
    /// Those the window shows while nobody has kept any: they are now kept too. Afterwards, nobody looks at them.
    pub suggested: Vec<SavedView>,
    pub change: SavedViewChange,
}

/// `view`: as it was read. It is known by its place, whatever its name is now.
#[derive(Clone, PartialEq, Debug)]
pub enum SavedViewChange {
    /// After the others.
    Add(SavedView),
    Rename { view: SavedView, name: String },
    Remove(SavedView),
}

impl Change for ChangeSavedViews {
    type Done = ();
    const RIGHT: Right = Right::Styles;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<(), Refusal> {
        if edit.saved_views()?.is_none() {
            edit.set_saved_views(&self.suggested)?;
        }
        match &self.change {
            SavedViewChange::Add(view) => edit.add_saved_view(view)?,
            SavedViewChange::Rename { view, name } => {
                if !edit.rename_saved_view(view, name)? {
                    return Err(Refusal::Failed(tr!("somebody else has just removed this view").into()));
                }
            }
            SavedViewChange::Remove(view) => edit.remove_saved_view(view)?,
        }
        Ok(())
    }

    fn committed(host: &Host, _: &()) {
        host.tell(News::ReadAgain(Shared::SavedViews));
    }
}

/// The rectangle of the world around a view that fits in its picture.
fn picture_view(view: &SavedView, scale: u32) -> View {
    let zoom = view.zoom.round().clamp(0.0, store::LAST_ZOOM as f64) as u8;
    let side = map::TILE << zoom;
    let center = store::project((view.lat * store::DEGREE) as i32, (view.lon * store::DEGREE) as i32).map(|axis| axis as f64 / 4_294_967_296.0 * side as f64);
    let [width, height] = SAVED_VIEW_PICTURE.map(|length| length.min(side));
    let start = |center: f64, length: u32| ((center - length as f64 / 2.0).max(0.0) as u32).min(side - length);
    View { zoom, left: start(center[0], width), top: start(center[1], height), width, height, scale }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;
    use std::sync::Arc;
    use store::{Base, NewUser, NewWorld, Rights, Role, World};

    #[test]
    fn two_people_change_the_list_at_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("w.landleft");
        let world = World::create(&path, &NewWorld { name: "w", base: Base::Land, owner: "mvan" }).unwrap();
        let mut edit = world.write().unwrap();
        let alice = edit.add_user(&NewUser { name: "alice", role: Role::Viewer, password: None }).unwrap();
        edit.set_rights(alice, Rights::NONE.with(Right::Styles, true)).unwrap();
        edit.commit().unwrap();
        let host = Host::open(Arc::new(world)).unwrap();
        let [owner, alice] = [Identity::Here, Identity::Account(alice)].map(|identity| host.join(identity, || ()));
        let view = |name: &str, zoom| SavedView { name: name.into(), zoom, lat: 43.412_345_678_9, lon: -3.7 };
        let [coast, town, bridge, quay] = [view("Coast", 12.0), view("Town", 14.5), view("Bridge", 16.0), view("Quay", 17.0)];
        let suggested = vec![coast.clone(), town.clone()];
        let change = |change| ChangeSavedViews { suggested: suggested.clone(), change };
        let names = || host.world.read().unwrap().saved_views().unwrap().unwrap().into_iter().map(|view| view.name).collect::<Vec<_>>();

        // neither has seen what the other one adds, and both still see the suggested ones
        assert_eq!(owner.change(change(SavedViewChange::Add(bridge.clone()))).wait(), Ok(()));
        assert_eq!(alice.change(change(SavedViewChange::Add(quay.clone()))).wait(), Ok(()));
        assert_eq!(names(), ["Coast", "Town", "Bridge", "Quay"]);
        assert!(alice.news().contains(&News::ReadAgain(Shared::SavedViews)));
        // one that was renamed meanwhile is still the same one
        assert_eq!(owner.change(change(SavedViewChange::Rename { view: town.clone(), name: "Old town".into() })).wait(), Ok(()));
        assert_eq!(alice.change(change(SavedViewChange::Remove(coast.clone()))).wait(), Ok(()));
        assert_eq!(alice.change(change(SavedViewChange::Rename { view: town.clone(), name: "Upper town".into() })).wait(), Ok(()));
        assert_eq!(names(), ["Upper town", "Bridge", "Quay"]);
        // removed twice; renamed once it is gone
        assert_eq!(owner.change(change(SavedViewChange::Remove(coast.clone()))).wait(), Ok(()));
        assert!(matches!(owner.change(change(SavedViewChange::Rename { view: coast, name: "Sea".into() })).wait(), Err(Refusal::Failed(_))));
        for view in [town, bridge, quay] {
            assert_eq!(owner.change(change(SavedViewChange::Remove(view))).wait(), Ok(()));
        }
        drop((owner, alice, host));
        // an empty list was chosen: nothing is suggested again
        assert_eq!(World::open(&path).unwrap().read().unwrap().saved_views().unwrap(), Some(vec![]));
    }

    #[test]
    fn pictures_stay_in_the_world() {
        let view = |zoom, lat, lon| picture_view(&SavedView { name: String::new(), zoom, lat, lon }, 1);
        let seen = view(16.0, 43.6, 3.87);
        assert_eq!((seen.zoom, seen.width, seen.height), (16, 216, 112));
        assert_eq!(seen.left + 108, ((3.87 / 360.0 + 0.5) * (256u32 << 16) as f64) as u32);
        // a corner, and closer than what is drawn
        let corner = view(22.0, 85.0, -180.0);
        assert_eq!((corner.zoom, corner.left), (store::LAST_ZOOM, 0));
        let corner = view(3.4, -89.0, 180.0);
        assert_eq!((corner.zoom, corner.left + corner.width, corner.top + corner.height), (3, 2048, 2048));
        assert_eq!(view(0.0, 0.0, 0.0).left + 216, 236);
    }
}
