//! A picture of the map to show or to print, for whoever does not have the world.

use crate::host::{Host, Question};
use crate::right::Refusal;
use crate::scram::new_secret;
use i18n::tr;
use map::{Image, MapPicture, Style, TileLimits, MOST_PIXELS};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;
use store::{Frame, Revision, World};

/// Bytes. What waits for a guest has its limit too, see `line`.
const LARGEST: u64 = 24 << 20;
/// Pixels in all, more than three pages of A3 at 300 dpi. Beyond, the file would hardly ever be small enough.
const MOST_IN_ALL: u64 = 64_000_000;
/// Pixels of a side of a preview.
pub(crate) const LARGEST_PREVIEW: u32 = 2_000;

/// Held by the only one that is being drawn: each takes half of the cores for many seconds.
static DRAWING: Mutex<()> = Mutex::new(());

/// As a PNG file. The fields are those of `MapPicture`.
#[derive(Clone, PartialEq, Debug)]
pub struct DrawMapPicture {
    pub style: Style,
    pub at: Option<Revision>,
    pub area: Frame,
    pub size: [u32; 2],
    pub resolution: Option<f64>,
    pub zoom: u8,
    pub title: Option<String>,
    pub credit: Option<String>,
    pub has_scale_bar: bool,
}

/// The same, small enough for a box of this size.
#[derive(Clone, PartialEq, Debug)]
pub struct DrawMapPreview {
    pub picture: DrawMapPicture,
    pub room: [u32; 2],
}

impl DrawMapPicture {
    pub fn of(self, world: Arc<World>) -> MapPicture {
        let DrawMapPicture { style, at, area, size, resolution, zoom, title, credit, has_scale_bar } = self;
        MapPicture { world, style: Arc::new(style), at, area, size, resolution, zoom, title, credit, has_scale_bar }
    }

    fn check(&self) -> Result<(), Refusal> {
        if self.size.iter().all(|side| (1..=MOST_PIXELS).contains(side)) { Ok(()) } else { Err(Refusal::Failed(tr!("this picture is too large").into())) }
    }
}

fn too_large() -> Refusal {
    Refusal::Failed(tr!("this picture is too large to be sent: choose a smaller size, or less detail").into())
}

/// Waits for the one before.
fn draw_alone(is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<MutexGuard<'static, ()>, Refusal> {
    loop {
        match DRAWING.try_lock() {
            Ok(alone) => return Ok(alone),
            Err(TryLockError::Poisoned(alone)) => return Ok(alone.into_inner()),
            Err(TryLockError::WouldBlock) if is_wanted() => std::thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::WouldBlock) => return Err(store::Error::Cancelled.into()),
        }
    }
}

/// Gone with whoever holds it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Question for DrawMapPicture {
    type Answer = Vec<u8>;

    fn answer(self, host: &Host) -> Result<Vec<u8>, Refusal> {
        self.answer_while(host, &|| true)
    }

    fn answer_while(self, host: &Host, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Vec<u8>, Refusal> {
        self.check()?;
        // before anything is drawn: nobody waits a minute for this answer
        if self.size[0] as u64 * self.size[1] as u64 > MOST_IN_ALL {
            return Err(too_large());
        }
        let _alone = draw_alone(is_wanted)?;
        // it is made in bands, on the disk: its pixels would not all fit in the memory
        let file = Scratch(std::env::temp_dir().join(format!("landleft-{}.png", new_secret())));
        let is_too_large = || std::fs::metadata(&file.0).is_ok_and(|file| file.len() > LARGEST);
        let written = self.of(host.world.clone()).write(&file.0, TileLimits::default().cores, &mut |_| is_wanted() && !is_too_large());
        if is_too_large() {
            return Err(too_large());
        }
        written?;
        Ok(std::fs::read(&file.0).map_err(store::Error::from)?)
    }
}

impl Question for DrawMapPreview {
    type Answer = Image;

    fn answer(self, host: &Host) -> Result<Image, Refusal> {
        self.answer_while(host, &|| true)
    }

    fn answer_while(self, host: &Host, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Image, Refusal> {
        self.picture.check()?;
        let room = self.room.map(|side| side.clamp(1, LARGEST_PREVIEW));
        Ok(self.picture.of(host.world.clone()).preview(room, TileLimits::default().cores, &mut || is_wanted())?)
    }
}
