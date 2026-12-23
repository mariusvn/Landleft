//! Small pictures of what one rule draws, by the real engine, on a thread of their own.

use crate::app::App;
use egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions, Vec2};
use map::style::Size;
use map::{Fonts, Icons, Image, Painter, Rule, Style, View};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use store::{Base, Geometry, Kind, Place, Shape};

/// A row of the Style panel and the zooms of the Rule panel, several times over.
const KEPT: usize = 400;

/// What a rule draws on a line, an area or a point made for it, around a place of the world. `size`: width and height in
/// pixels of the map, for each of which the picture has `scale` pixels. Its name is only written if it draws nothing else.
pub fn draw_sample(painter: &mut Painter, style: &Style, rule: &Rule, zoom: u8, center: Place, size: [u32; 2], scale: u32) -> Image {
    let mut rule = Rule { hidden: false, ..rule.clone() };
    let has_icon = rule.icon.as_ref().is_some_and(|icon| icon.zooms.contains(zoom));
    if has_icon || rule.effects().iter().any(|(effect, _)| !["label", "shield", "icon"].contains(effect)) {
        (rule.label, rule.shield) = (None, None);
    } else {
        // a name has room there, whatever the size of the sample
        rule.geometry = Geometry::Point;
        if let Some(label) = &mut rule.label {
            let metre = map::pixels_per_metre(zoom, center[1]);
            label.size = Size::pixels(label.size.at(zoom, metre).min(size[1] as f64 * 0.6));
        }
    }
    let mut tags: Vec<(String, String)> = rule.any_of.first().into_iter().flatten().map(|condition| (condition.key.clone(), condition.values.first().filter(|value| *value != "*").cloned().unwrap_or("yes".into()))).collect();
    tags.extend([("name", "Aa"), ("ref", "7"), ("oneway", "yes"), ("sample", "yes")].map(|(key, value)| (key.to_string(), value.to_string())));

    let units = store::units_per_pixel(zoom);
    let [width, height] = size;
    let start = |axis: usize| ((center[axis] as f64 / units) as u32).saturating_sub(size[axis] / 2);
    let view = View { zoom, left: start(0), top: start(1), width, height, scale };
    // parts of the picture, which the shape leaves on the sides
    let place = |(x, y): (f64, f64)| [view.left as f64 + x * width as f64, view.top as f64 + y * height as f64].map(|pixels| (pixels * units).clamp(0.0, u32::MAX as f64) as u32);
    let part: &[(f64, f64)] = match rule.geometry {
        Geometry::Point => &[(0.5, 0.5)],
        Geometry::Line => &[(-0.2, 0.75), (0.15, 0.68), (0.4, 0.55), (0.6, 0.45), (0.85, 0.32), (1.2, 0.25)],
        Geometry::Area => &[(0.25, -0.5), (0.3, 0.1), (0.42, 0.4), (0.38, 0.7), (0.5, 1.0), (0.55, 1.5), (1.5, 1.5), (1.5, -0.5), (0.25, -0.5)],
    };
    let shape = Shape { kind: Kind::Way, id: 1, geometry: rule.geometry, tags, models: Vec::new(), parts: vec![part.iter().copied().map(place).collect()] };
    let base = if shape.tag("natural") == Some("land") { Base::Ocean } else { Base::Land };
    let mut alone = style.clone();
    *alone.rules_mut() = vec![rule];
    painter.draw(&alone, base, view, &[shape], 1)
}

/// What a sample was asked for with: all that decides what it looks like, but its key.
type Look = String;

fn look(style: &Style, icons: &Icons, rule: &Rule) -> Look {
    // one that is on its way draws nothing yet
    let missing: Vec<&str> = rule.own_icons().filter(|name| !icons.has(name)).collect();
    format!("{missing:?}{:?}{:?}{:?}{:?}{:?}{:?}", rule.effects(), rule.any_of, rule.zooms, style.palette, style.fonts, (&style.land, &style.ocean))
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Key {
    rule: String,
    zoom: u8,
    /// In pixels of the map.
    size: [u32; 2],
    scale: u32,
}

struct Asked {
    key: Key,
    style: Style,
    rule: Rule,
    center: Place,
}

#[derive(Default)]
struct Held {
    texture: Option<TextureHandle>,
    look: Look,
    /// `WorldStyles::version` when `look` was last compared.
    version: u64,
    last_shown: u64,
}

#[derive(Default)]
pub struct Samples {
    held: HashMap<Key, Held>,
    thread: Option<(Sender<Asked>, Receiver<(Key, Option<Image>)>)>,
    waiting: usize,
    /// Counts what was shown.
    shown: u64,
}

impl Samples {
    fn receive(&mut self, ctx: &Context) {
        let Some((_, drawn)) = &self.thread else { return };
        while let Ok((key, image)) = drawn.try_recv() {
            self.waiting -= 1;
            if let (Some(held), Some(image)) = (self.held.get_mut(&key), image) {
                let image = ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.rgba);
                match &mut held.texture {
                    Some(texture) => texture.set(image, TextureOptions::LINEAR),
                    None => held.texture = Some(ctx.load_texture("sample", image, TextureOptions::LINEAR)),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show(&mut self, ctx: &Context, key: Key, style: &Style, icons: &Icons, version: u64, rule: &Rule, center: Place) -> Option<TextureId> {
        self.shown += 1;
        if self.held.len() > KEPT {
            let oldest = self.shown.saturating_sub(KEPT as u64 / 2);
            self.held.retain(|_, held| held.last_shown > oldest);
        }
        let is_new = !self.held.contains_key(&key);
        let held = self.held.entry(key.clone()).or_default();
        held.last_shown = self.shown;
        if is_new || held.version != version {
            held.version = version;
            let look = look(style, icons, rule);
            if held.look != look {
                held.look = look;
                let (sender, _) = self.thread.get_or_insert_with(|| start(ctx.clone(), icons.clone()));
                if sender.send(Asked { key: key.clone(), style: style.clone(), rule: rule.clone(), center }).is_ok() {
                    self.waiting += 1;
                }
            }
        }
        self.held[&key].texture.as_ref().map(TextureHandle::id)
    }

    pub fn is_busy(&self) -> bool {
        self.waiting > 0
    }
}

/// The thread ends with the sender.
fn start(ctx: Context, icons: Icons) -> (Sender<Asked>, Receiver<(Key, Option<Image>)>) {
    let (ask, asked) = channel::<Asked>();
    let (tell, drawn) = channel();
    std::thread::spawn(move || {
        let mut painter = Painter::new(&Fonts::usual(), &icons);
        while let Ok(first) = asked.recv() {
            let mut all: Vec<Asked> = std::iter::once(first).chain(asked.try_iter()).collect();
            while !all.is_empty() {
                let Asked { key, style, rule, center } = all.remove(0);
                // while a point is dragged, only the last of what it asked for matters
                let is_old = all.iter().any(|later| later.key == key);
                let image = (!is_old).then(|| draw_sample(&mut painter, &style, &rule, key.zoom, center, key.size, key.scale));
                if tell.send((key, image)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
    (ask, drawn)
}

impl App {
    /// The picture of a rule of the style on screen at a zoom, `size` points large; the last one while a new one is drawn, None
    /// while there is none. To be called at each frame where it shows.
    pub fn sample(&mut self, ctx: &Context, rule: &str, zoom: u8, size: Vec2) -> Option<TextureId> {
        let world = self.world.as_ref()?;
        let (style, version) = (world.styles.style(), world.styles.version);
        let rule = style.rules().iter().find(|known| known.id == rule)?;
        let key = Key { rule: rule.id.clone(), zoom, size: [size.x, size.y].map(|side| side.round().max(1.0) as u32), scale: crate::map_ui::picture_scale(ctx) };
        // metres are those of this world
        let center = world.content.area.map_or([1 << 31; 2], |[min, max]| [0, 1].map(|axis| ((min[axis] + max[axis]) / 2.0 * u32::MAX as f64) as u32));
        self.tools.samples.receive(ctx);
        self.tools.samples.show(ctx, key, style, &world.styles.icons, version, rule, center)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_has_a_sample() {
        let mut painter = Painter::new(&Fonts::usual(), &Icons::default());
        let center = store::project(454_000_000, 36_000_000);
        for (_, style) in map::built_in_styles() {
            for rule in style.rules().iter().filter(|rule| !rule.effects().is_empty()) {
                // names are not written at every zoom
                let zooms = rule.label.as_ref().map_or(rule.zooms, |label| label.zooms);
                let zoom = 18.min(rule.zooms.last).min(zooms.last);
                let image = draw_sample(&mut painter, &style, rule, zoom, center, [44, 18], 2);
                assert_eq!((image.width, image.height), (88, 36));
                let nothing = Rule::new(&rule.id, &rule.name, rule.group, rule.geometry, rule.any_of.clone());
                let ground = draw_sample(&mut painter, &style, &nothing, zoom, center, [44, 18], 2);
                assert!(image != ground, "{}: {} at {zoom}", style.name, rule.id);
            }
        }
        // wider at the closer zoom, absent where the rule does not draw
        let style = Style::parse("background land #ffffff\ngroup Roads\nrule a A\n  for line highway=*\n  zooms 9-20\n  line #ff0000, width 9:2 18:20").0;
        let mut red = |zoom| draw_sample(&mut painter, &style, &style.rules()[0], zoom, center, [24, 34], 1).rgba.chunks_exact(4).filter(|pixel| pixel[1] == 0).count();
        assert!(red(8) == 0 && red(10) > 0 && red(18) > 3 * red(10));
    }
}
