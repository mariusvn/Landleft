//! The map of an address `https://…/{z}/{x}/{y}.png`. Its tiles are only written on the disk when it is given a folder.

use crate::view::MapView;
use egui::{Color32, ColorImage, Context, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use i18n::tr;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Tile servers that are lent to everyone ask for no more.
const CONNECTIONS: usize = 2;
const TIMEOUT: Duration = Duration::from_secs(20);
/// A tile is far smaller; what is not a tile stops there.
const LARGEST_TILE: u64 = 8 << 20;
const FAILURE_PAUSE: Duration = Duration::from_secs(30);
const KEPT: usize = 400;
/// How long a tile of the disk is used without asking again: the least openstreetmap.org asks for.
const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
/// What shows until a tile comes is looked for this many levels above.
const LEVELS_ABOVE: u8 = 6;

type Tile = (u8, u32, u32);

/// Why it cannot be the address of tiles.
pub fn check(address: &str) -> Result<(), &'static str> {
    if !(address.starts_with("https://") || address.starts_with("http://")) {
        Err(tr!("The address starts with https://"))
    } else if ["{z}", "{x}", "{y}"].iter().any(|part| !address.contains(part)) {
        Err(tr!("The address holds {z}, {x} and {y}"))
    } else {
        Ok(())
    }
}

fn address_of(address: &str, (zoom, x, y): Tile) -> String {
    address.replace("{z}", &zoom.to_string()).replace("{x}", &x.to_string()).replace("{y}", &y.to_string())
}

/// None: the server has nothing there.
type Fetched = (Tile, Result<Option<ColorImage>, String>);

enum Slot {
    Asked,
    Absent,
    /// Asked for again after a pause.
    Failed(Instant),
    Ready { texture: TextureHandle, last_shown: u64 },
}

pub struct Layer {
    tiles: HashMap<Tile, Slot>,
    /// To be fetched, the most urgent last. The threads end when it is gone.
    queue: Arc<Mutex<Vec<Tile>>>,
    wake: Sender<()>,
    fetched: Receiver<Fetched>,
    frame: u64,
    /// The server may have fewer levels than we do.
    pub last_zoom: u8,
    pub failure: Option<String>,
}

fn download(agent: &ureq::Agent, address: &str) -> Result<Option<Vec<u8>>, String> {
    let mut response = agent.get(address).call().map_err(|e| e.to_string())?;
    match response.status().as_u16() {
        200 => {}
        // some servers refuse what is past their last zoom instead of not finding it
        204 | 400 | 404 => return Ok(None),
        status => return Err(format!("HTTP {status}")),
    }
    response.body_mut().with_config().limit(LARGEST_TILE).read_to_vec().map(Some).map_err(|e| e.to_string())
}

fn picture(bytes: &[u8]) -> Result<ColorImage, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()))
}

/// `file`: where the tile is kept.
fn fetch(agent: &ureq::Agent, address: &str, file: Option<&Path>) -> Result<Option<ColorImage>, String> {
    let kept = || picture(&std::fs::read(file?).ok()?).ok();
    let age = file.and_then(|file| std::fs::metadata(file).ok()?.modified().ok()?.elapsed().ok());
    if age.is_some_and(|age| age < FRESH) && let Some(picture) = kept() {
        return Ok(Some(picture));
    }
    let bytes = match download(agent, address) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        // an old tile is better than none
        Err(e) => return kept().map(Some).ok_or(e),
    };
    let picture = picture(&bytes)?;
    if let Some(file) = file {
        // without it, the tile is only asked for again
        let _ = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(file, &bytes));
    }
    Ok(Some(picture))
}

impl Layer {
    /// `folder`: where its tiles are kept.
    pub fn new(address: String, folder: Option<PathBuf>, ctx: &Context) -> Layer {
        let queue: Arc<Mutex<Vec<Tile>>> = Arc::default();
        let (tell, fetched) = channel();
        let (wake, woken) = channel::<()>();
        let woken = Arc::new(Mutex::new(woken));
        for _ in 0..CONNECTIONS {
            let (queue, tell, woken, address, folder, ctx) = (Arc::downgrade(&queue), tell.clone(), woken.clone(), address.clone(), folder.clone(), ctx.clone());
            std::thread::spawn(move || {
                let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).user_agent(osm::program().user_agent()).http_status_as_error(false).build().into();
                // one word for each tile that was asked for, some of which were given up since
                while woken.lock().unwrap_or_else(PoisonError::into_inner).recv().is_ok() {
                    let Some(queue) = queue.upgrade() else { return };
                    let next = queue.lock().unwrap_or_else(PoisonError::into_inner).pop();
                    drop(queue);
                    let Some(tile) = next else { continue };
                    let file = folder.as_ref().map(|folder| folder.join(format!("{}/{}/{}", tile.0, tile.1, tile.2)));
                    if tell.send((tile, fetch(&agent, &address_of(&address, tile), file.as_deref()))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Layer { tiles: HashMap::new(), queue, wake, fetched, frame: 0, last_zoom: store::LAST_ZOOM, failure: None }
    }

    pub fn is_busy(&self) -> bool {
        self.tiles.values().any(|slot| matches!(slot, Slot::Asked))
    }

    pub fn draw(&mut self, ctx: &Context, painter: &Painter, view: &MapView) {
        self.frame += 1;
        while let Ok((tile, result)) = self.fetched.try_recv() {
            let slot = match result {
                Ok(Some(image)) => {
                    self.failure = None;
                    Slot::Ready { texture: ctx.load_texture("xyz", image, TextureOptions::LINEAR), last_shown: self.frame }
                }
                Ok(None) => {
                    // the level above is enlarged from now on, unless it is only a hole in the sea
                    let has_level = self.tiles.iter().any(|(other, slot)| other.0 == tile.0 && matches!(slot, Slot::Ready { .. }));
                    if !has_level && tile.0 > 0 {
                        self.last_zoom = self.last_zoom.min(tile.0 - 1);
                    }
                    Slot::Absent
                }
                Err(e) => {
                    self.failure = Some(e);
                    Slot::Failed(Instant::now())
                }
            };
            self.tiles.insert(tile, slot);
        }
        self.tiles.retain(|_, slot| !matches!(slot, Slot::Failed(at) if at.elapsed() > FAILURE_PAUSE));
        let zoom = view.level().min(self.last_zoom);
        let visible: Vec<Tile> = view.squares(1 << zoom, 0.0).into_iter().map(|[x, y]| (zoom, x, y)).collect();
        // what left the window before its turn is not fetched
        {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            for given_up in queue.extract_if(.., |tile| !visible.contains(tile)) {
                self.tiles.remove(&given_up);
            }
            for tile in visible.iter().rev() {
                if !self.tiles.contains_key(tile) {
                    self.tiles.insert(*tile, Slot::Asked);
                    queue.push(*tile);
                    let _ = self.wake.send(());
                }
            }
        }
        let pixels_per_point = ctx.pixels_per_point();
        for (zoom, x, y) in visible {
            let side = (zoom as f64).exp2();
            let rect = view.place([[x as f64 / side, y as f64 / side], [(x + 1) as f64 / side, (y + 1) as f64 / side]], pixels_per_point);
            for above in 0..=LEVELS_ABOVE.min(zoom) {
                let Some(Slot::Ready { texture, last_shown }) = self.tiles.get_mut(&(zoom - above, x >> above, y >> above)) else { continue };
                *last_shown = self.frame;
                let part = 1.0 / (1u32 << above) as f32;
                let within = |axis: u32| (axis & ((1 << above) - 1)) as f32 * part;
                painter.image(texture.id(), rect, Rect::from_min_size(Pos2::new(within(x), within(y)), Vec2::splat(part)), Color32::WHITE);
                break;
            }
        }
        if self.tiles.len() > KEPT {
            let oldest = self.frame.saturating_sub(100);
            self.tiles.retain(|_, slot| !matches!(slot, Slot::Ready { last_shown, .. } if *last_shown < oldest));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn addresses_are_checked() {
        assert!(check("https://a.org/{z}/{x}/{y}.png").is_ok());
        assert!(["", "file:///{z}/{x}/{y}", "https://a.org/{z}/{x}.png"].iter().all(|address| check(address).is_err()));
        assert_eq!(address_of("https://a.org/{z}/{x}/{y}.png?k={z}", (3, 7, 1)), "https://a.org/3/7/1.png?k=3");
    }

    #[test]
    fn tiles_are_fetched_by_a_client_that_says_its_name() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/{{z}}/{{x}}/{{y}}.png", listener.local_addr().unwrap());
        let (tell, asked) = channel();
        std::thread::spawn(move || {
            let png = map::Image { width: 2, height: 2, rgba: vec![255; 16] }.png(map::Compression::Fast);
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                tell.send(String::from_utf8(head).unwrap()).unwrap();
                stream.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", png.len()).as_bytes()).unwrap();
                stream.write_all(&png).unwrap();
            }
        });
        let ctx = Context::default();
        let mut layer = Layer::new(address, None, &ctx);
        let view = MapView { zoom: 0.0, ..MapView::whole_world(Rect::from_min_size(Pos2::ZERO, Vec2::splat(256.0))) };
        let painter = Painter::new(ctx.clone(), egui::LayerId::background(), view.rect);
        layer.draw(&ctx, &painter, &view);
        let head = asked.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(head.starts_with("GET /0/0/0.png ") && head.to_lowercase().contains(&format!("user-agent: {}", osm::program().user_agent().to_lowercase())), "{head}");
        while layer.is_busy() {
            layer.draw(&ctx, &painter, &view);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(layer.failure.is_none() && matches!(layer.tiles[&(0, 0, 0)], Slot::Ready { .. }));
        // once is enough
        layer.draw(&ctx, &painter, &view);
        assert!(!layer.is_busy() && asked.try_recv().is_err());
    }

    #[test]
    fn tiles_of_the_disk_are_asked_for_again_after_a_week() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("3/7/1");
        let png = map::Image { width: 2, height: 2, rgba: vec![255; 16] }.png(map::Compression::Fast);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/3/7/1.png", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            // twice, then nobody answers any more
            for _ in 0..2 {
                let mut stream = listener.accept().unwrap().0;
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                stream.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", png.len()).as_bytes()).unwrap();
                stream.write_all(&png).unwrap();
            }
        });
        let agent = ureq::Agent::new_with_defaults();
        let is_there = || matches!(fetch(&agent, &address, Some(&file)), Ok(Some(_)));
        let make_old = || std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::SystemTime::now() - FRESH * 2).unwrap();
        assert!(is_there() && file.is_file());
        assert!(is_there() && !served.is_finished(), "read from the disk");
        make_old();
        assert!(is_there());
        served.join().unwrap();
        make_old();
        assert!(is_there(), "an old tile, without a server");
        assert!(fetch(&agent, &address, None).is_err());
    }
}
