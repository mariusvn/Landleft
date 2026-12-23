//! A section for each effect of a rule, and what can be added.

use super::own_icons::{Drawer, Wish};
use super::size::editor as size_editor;
use super::{number, row, section, typed, Editor};
use crate::styling::allowed;
use egui::{vec2, Sense, Ui};
use i18n::tr;
use map::style::*;
use map::OWN_ICONS;
use session::ReadFontFamilies;
use store::Geometry::{self, Area, Line as Lines, Point};
use ui::dialog;
use ui::icons::{self, icon};

fn read_dashes(text: &str) -> Result<Vec<f64>, String> {
    let dashes: Option<Vec<f64>> = text.split_whitespace().map(|word| word.replace(',', ".").parse().ok().filter(|length| (0.0..=1000.0).contains(length))).collect();
    // nothing: a solid line
    dashes.filter(|dashes| dashes.is_empty() || dashes.iter().sum::<f64>() > 0.0).ok_or_else(|| tr!("Lengths drawn and not drawn, such as 6 2").to_string())
}

/// What a new effect starts with, readable on any ground.
fn first_colour() -> Colour {
    Colour::exact([0x50; 3])
}

/// Those of the program are white: without a colour, nobody would see them. One of the world comes with its own.
pub fn choose_icon(icon: &mut Icon, name: String) {
    if !name.starts_with(OWN_ICONS) {
        icon.colour.get_or_insert_with(first_colour);
    } else if icon.name != name {
        icon.colour = None;
    }
    icon.name = name;
}

impl Editor<'_> {
    pub fn effects(&mut self, ui: &mut Ui, rule: &mut map::Rule) {
        type Add = fn(&mut map::Rule);
        let mut absent: Vec<(&'static str, Add)> = Vec::new();
        let (geometry, refusal) = (rule.geometry, self.refusal);
        // in the order in which they are drawn
        macro_rules! effect {
            ($field:ident, $title:expr, $on:expr, $first:expr) => {
                match &mut rule.$field {
                    Some(effect) => {
                        if section(ui, $title, true, refusal, |ui| self.$field(ui, effect, geometry)) {
                            rule.$field = None;
                        }
                    }
                    None if $on.contains(&geometry) => absent.push(($title, |rule| rule.$field = Some($first))),
                    None => {}
                }
            };
        }
        effect!(shadow, tr!("Shadow"), [Lines, Area], Shadow::default());
        effect!(outline, tr!("Outline"), [Lines, Area], Outline { colour: first_colour(), ..Default::default() });
        effect!(fill, tr!("Fill"), [Area], Fill::default());
        effect!(shore, tr!("Shore"), [Area], Shore { colour: first_colour(), ..Default::default() });
        effect!(hatch, tr!("Hatching"), [Area], Hatch { colour: first_colour(), ..Default::default() });
        effect!(pattern, tr!("Pattern"), [Area], Pattern { icon: "shape/tree".into(), colour: first_colour(), ..Default::default() });
        effect!(line, tr!("Line"), [Lines], Line { colour: first_colour(), ..Default::default() });
        effect!(centre, tr!("Centre line"), [Lines], Centre { colour: first_colour(), ..Default::default() });
        effect!(ticks, tr!("Ticks"), [Lines], Ticks { colour: first_colour(), ..Default::default() });
        effect!(symbols, tr!("Symbols"), [Lines], Symbols { icon: "shape/dot".into(), colour: first_colour(), ..Default::default() });
        effect!(arrows, tr!("One-way arrows"), [Lines], Arrows { colour: first_colour(), ..Default::default() });
        effect!(icon, tr!("Icon"), [Point, Lines, Area], Icon { colour: Some(first_colour()), ..Default::default() });
        effect!(label, tr!("Name"), [Point, Lines, Area], Label { halo: Some(Colour::exact([0xff; 3])), ..Default::default() });
        effect!(shield, tr!("Road number"), [Lines], Shield::default());
        if !absent.is_empty() {
            ui.add_space(6.0);
            allowed(ui, refusal, |ui| _ = ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.menu_button(tr!("Add…"), |ui| {
                    for (title, add) in absent {
                        if ui.button(title).clicked() {
                            add(rule);
                        }
                    }
                });
            }));
        }
    }

    fn colour_row(&mut self, ui: &mut Ui, salt: &'static str, colour: &mut Colour) {
        row(ui, tr!("Colour"), |ui| self.colour(ui, salt, colour));
    }

    fn dashes(&mut self, ui: &mut Ui, salt: &str, dashes: &mut Vec<f64>) {
        row(ui, tr!("Dashes"), |ui| {
            let shown = dashes.iter().map(f64::to_string).collect::<Vec<_>>().join(" ");
            if let Some(typed) = typed(ui, self.id(salt), &shown, 90.0, read_dashes) {
                *dashes = typed;
            }
            if dashes.is_empty() {
                dialog::hint(ui, tr!("solid"));
            }
        });
    }

    fn fill(&mut self, ui: &mut Ui, fill: &mut Fill, _: Geometry) {
        self.colour_row(ui, "fill", &mut fill.colour);
    }

    fn hatch(&mut self, ui: &mut Ui, hatch: &mut Hatch, _: Geometry) {
        let published = self.published.and_then(|rule| rule.hatch.as_ref());
        self.colour_row(ui, "hatch", &mut hatch.colour);
        size_editor(ui, tr!("Spacing"), &mut hatch.spacing, published.map(|hatch| &hatch.spacing), &self.around);
        size_editor(ui, tr!("Width"), &mut hatch.width, published.map(|hatch| &hatch.width), &self.around);
        row(ui, tr!("Angle"), |ui| {
            number(ui, &mut hatch.angle, 0.0..=180.0, 0.05);
            ui.checkbox(&mut hatch.crossed, tr!("Crossed"));
        });
    }

    fn pattern(&mut self, ui: &mut Ui, pattern: &mut Pattern, _: Geometry) {
        let published = self.published.and_then(|rule| rule.pattern.as_ref());
        self.symbol(ui, &mut pattern.icon, Drawer::Pattern);
        self.colour_row(ui, "pattern", &mut pattern.colour);
        size_editor(ui, tr!("Size"), &mut pattern.size, published.map(|pattern| &pattern.size), &self.around);
        size_editor(ui, tr!("Spacing"), &mut pattern.spacing, published.map(|pattern| &pattern.spacing), &self.around);
    }

    fn line(&mut self, ui: &mut Ui, line: &mut Line, _: Geometry) {
        let published = self.published.and_then(|rule| rule.line.as_ref());
        self.colour_row(ui, "line", &mut line.colour);
        size_editor(ui, tr!("Width"), &mut line.width, published.map(|line| &line.width), &self.around);
        self.dashes(ui, "line dashes", &mut line.dash);
        row(ui, tr!("Ends"), |ui| {
            let all = [None, Some(Caps::Round), Some(Caps::Flat), Some(Caps::Square)];
            let mut chosen = all.iter().position(|caps| *caps == line.caps).unwrap_or(0);
            if dialog::segmented(ui, &mut chosen, &[tr!("Auto"), tr!("Round"), tr!("Flat"), tr!("Square")]) {
                line.caps = all[chosen];
            }
        });
    }

    fn outline(&mut self, ui: &mut Ui, outline: &mut Outline, _: Geometry) {
        let published = self.published.and_then(|rule| rule.outline.as_ref());
        self.colour_row(ui, "outline", &mut outline.colour);
        size_editor(ui, tr!("Width"), &mut outline.width, published.map(|outline| &outline.width), &self.around);
        self.dashes(ui, "outline dashes", &mut outline.dash);
    }

    fn shadow(&mut self, ui: &mut Ui, shadow: &mut Shadow, _: Geometry) {
        let published = self.published.and_then(|rule| rule.shadow.as_ref());
        self.colour_row(ui, "shadow", &mut shadow.colour);
        size_editor(ui, tr!("Distance"), &mut shadow.offset, published.map(|shadow| &shadow.offset), &self.around);
    }

    fn centre(&mut self, ui: &mut Ui, centre: &mut Centre, _: Geometry) {
        let published = self.published.and_then(|rule| rule.centre.as_ref());
        self.colour_row(ui, "centre", &mut centre.colour);
        size_editor(ui, tr!("Width"), &mut centre.width, published.map(|centre| &centre.width), &self.around);
        self.dashes(ui, "centre dashes", &mut centre.dash);
    }

    fn ticks(&mut self, ui: &mut Ui, ticks: &mut Ticks, _: Geometry) {
        let published = self.published.and_then(|rule| rule.ticks.as_ref());
        self.colour_row(ui, "ticks", &mut ticks.colour);
        size_editor(ui, tr!("Length"), &mut ticks.length, published.map(|ticks| &ticks.length), &self.around);
        size_editor(ui, tr!("Width"), &mut ticks.width, published.map(|ticks| &ticks.width), &self.around);
        size_editor(ui, tr!("Spacing"), &mut ticks.spacing, published.map(|ticks| &ticks.spacing), &self.around);
    }

    fn symbols(&mut self, ui: &mut Ui, symbols: &mut Symbols, _: Geometry) {
        let published = self.published.and_then(|rule| rule.symbols.as_ref());
        self.symbol(ui, &mut symbols.icon, Drawer::Symbols);
        self.colour_row(ui, "symbols", &mut symbols.colour);
        size_editor(ui, tr!("Size"), &mut symbols.size, published.map(|symbols| &symbols.size), &self.around);
        size_editor(ui, tr!("Spacing"), &mut symbols.spacing, published.map(|symbols| &symbols.spacing), &self.around);
    }

    fn arrows(&mut self, ui: &mut Ui, arrows: &mut Arrows, _: Geometry) {
        let published = self.published.and_then(|rule| rule.arrows.as_ref());
        self.colour_row(ui, "arrows", &mut arrows.colour);
        size_editor(ui, tr!("Size"), &mut arrows.size, published.map(|arrows| &arrows.size), &self.around);
        size_editor(ui, tr!("Spacing"), &mut arrows.spacing, published.map(|arrows| &arrows.spacing), &self.around);
    }

    fn shore(&mut self, ui: &mut Ui, shore: &mut Shore, _: Geometry) {
        let published = self.published.and_then(|rule| rule.shore.as_ref());
        self.colour_row(ui, "shore", &mut shore.colour);
        row(ui, tr!("Depth lines"), |ui| {
            ui.add(egui::DragValue::new(&mut shore.lines).range(1..=12).speed(0.05).update_while_editing(false));
        });
        size_editor(ui, tr!("Spacing"), &mut shore.spacing, published.map(|shore| &shore.spacing), &self.around);
        size_editor(ui, tr!("Width"), &mut shore.width, published.map(|shore| &shore.width), &self.around);
    }

    fn label(&mut self, ui: &mut Ui, label: &mut Label, geometry: Geometry) {
        let published = self.published.and_then(|rule| rule.label.as_ref());
        self.tag(ui, tr!("Text"), "label tag", &mut label.tag);
        if geometry == Lines {
            row(ui, "", |ui| {
                let mut chosen = label.place as usize;
                if dialog::segmented(ui, &mut chosen, &[tr!("Along the line"), tr!("In the middle")]) {
                    label.place = [Place::Along, Place::Middle][chosen];
                }
            });
        }
        self.font(ui, &mut label.fonts);
        row(ui, "", |ui| {
            ui.checkbox(&mut label.bold, tr!("Bold"));
            ui.checkbox(&mut label.italic, tr!("Italic"));
            ui.checkbox(&mut label.capitals, tr!("Capitals"));
        });
        size_editor(ui, tr!("Size"), &mut label.size, published.map(|label| &label.size), &self.around);
        self.colour_row(ui, "label", &mut label.colour);
        row(ui, tr!("Halo"), |ui| self.optional_colour(ui, "halo", &mut label.halo, Colour::exact([0xff; 3])));
        if label.halo.is_some() {
            row(ui, tr!("Halo width"), |ui| {
                number(ui, &mut label.halo_width, 0.0..=20.0, 0.05);
            });
        }
        let under = self.style.rules().iter().find(|rule| rule.id == self.rule_id);
        let line = under.and_then(|rule| rule.line.as_ref()).map(|line| &line.colour);
        let fill = under.and_then(|rule| rule.fill.as_ref()).map(|fill| &fill.colour);
        self.check_contrast(ui, &label.colour, [label.halo.as_ref(), line, fill]);
        size_editor(ui, tr!("Letter gap"), &mut label.spacing, published.map(|label| &label.spacing), &self.around);
        if geometry == Lines && label.place == Place::Along {
            size_editor(ui, tr!("Repeated every"), &mut label.every, published.map(|label| &label.every), &self.around);
        } else {
            row(ui, tr!("Line length"), |ui| {
                number(ui, &mut label.wrap, 0.0..=100.0, 0.05).on_hover_text(tr!("In heights of its letters; 0: a single line"));
            });
        }
        self.zooms(ui, &mut label.zooms);
    }

    fn shield(&mut self, ui: &mut Ui, shield: &mut Shield, _: Geometry) {
        let published = self.published.and_then(|rule| rule.shield.as_ref());
        self.tag(ui, tr!("Text"), "shield tag", &mut shield.tag);
        size_editor(ui, tr!("Size"), &mut shield.size, published.map(|shield| &shield.size), &self.around);
        self.colour_row(ui, "shield", &mut shield.colour);
        row(ui, tr!("Background"), |ui| self.colour(ui, "shield fill", &mut shield.fill));
        self.check_contrast(ui, &shield.colour, [Some(&shield.fill), None, None]);
        row(ui, tr!("Outline"), |ui| self.optional_colour(ui, "shield outline", &mut shield.outline, first_colour()));
        size_editor(ui, tr!("Repeated every"), &mut shield.every, published.map(|shield| &shield.every), &self.around);
        self.zooms(ui, &mut shield.zooms);
    }

    fn icon(&mut self, ui: &mut Ui, icon: &mut Icon, _: Geometry) {
        let published = self.published.and_then(|rule| rule.icon.as_ref());
        let mut name = icon.name.clone();
        if self.symbol(ui, &mut name, Drawer::Icon) {
            choose_icon(icon, name);
        }
        size_editor(ui, tr!("Size"), &mut icon.size, published.map(|icon| &icon.size), &self.around);
        row(ui, tr!("One colour"), |ui| self.optional_colour(ui, "icon", &mut icon.colour, first_colour()));
        row(ui, tr!("Halo"), |ui| self.optional_colour(ui, "icon halo", &mut icon.halo, Colour::exact([0xff; 3])));
        self.zooms(ui, &mut icon.zooms);
    }

    fn tag(&mut self, ui: &mut Ui, label: &str, salt: &str, tag: &mut String) {
        row(ui, label, |ui| {
            let read = |text: &str| if text.trim().is_empty() { Err(tr!("The key of a tag, such as name").to_string()) } else { Ok(text.trim().to_string()) };
            if let Some(typed) = typed(ui, self.id(salt), tag, 110.0, read) {
                *tag = typed;
            }
        });
    }

    fn font(&mut self, ui: &mut Ui, fonts: &mut Vec<String>) {
        if let Some(families) = self.state.asked_fonts.finished() {
            self.state.fonts = Some(families.unwrap_or_default());
        } else if self.state.fonts.is_none() && !self.state.asked_fonts.is_running() {
            self.state.asked_fonts = self.session.ask(ReadFontFamilies);
        }
        let known = &self.state.fonts;
        row(ui, tr!("Font"), |ui| {
            let usual = tr!("That of the style");
            let shown = fonts.first().map_or(usual, String::as_str).to_string();
            egui::ComboBox::from_id_salt("font").width(ui.available_width() - 8.0).selected_text(shown).show_ui(ui, |ui| {
                if ui.selectable_label(fonts.is_empty(), usual).clicked() {
                    fonts.clear();
                }
                for family in known.iter().flatten() {
                    if ui.selectable_label(fonts.first() == Some(family), family).clicked() {
                        *fonts = vec![family.clone()];
                    }
                }
            });
        });
    }

    /// One of those of the world, which come first, or of the program. True: one was chosen, maybe the same again.
    fn symbol(&mut self, ui: &mut Ui, name: &mut String, drawer: Drawer) -> bool {
        let (filter, icons, offered) = (&mut self.state.icon_filter, self.icons, self.offered_icons);
        let (mut wish, mut is_chosen) = (None, false);
        row(ui, tr!("Drawing"), |ui| {
            let auto = tr!("After the tag");
            let shown = if name == "auto" { auto.to_string() } else { name.clone() };
            ui.menu_button(shown, |ui| {
                ui.set_width(210.0);
                ui.add(egui::TextEdit::singleline(filter).hint_text(tr!("Filter")).desired_width(f32::INFINITY));
                if ui.button(tr!("From a File…")).on_hover_text(tr!("SVG files. All the styles of this world can use them.")).clicked() {
                    wish = Some(Wish::FromFile(drawer));
                    ui.close();
                }
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    if drawer == Drawer::Icon && filter.is_empty() && ui.selectable_label(name == "auto", auto).clicked() {
                        (*name, is_chosen) = ("auto".into(), true);
                        ui.close();
                    }
                    let is_wanted = |known: &&str| known.contains(filter.trim());
                    let of_world = offered.iter().map(String::as_str).filter(is_wanted).map(|known| (known, true));
                    for (known, is_own) in of_world.chain(icons.names().filter(is_wanted).map(|known| (known, false))) {
                        ui.horizontal(|ui| {
                            let (square, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            // each is read the first time it shows
                            if ui.is_rect_visible(square) {
                                // the others are white, for the dark panel
                                if is_own || known.starts_with("shape/") {
                                    ui.painter().rect_filled(square, 0.0, egui::Color32::WHITE);
                                }
                                if let Some((word, svg)) = icons.picture(known) {
                                    egui::Image::from_bytes(format!("bytes://map/{word}.svg"), svg).paint_at(ui, square);
                                }
                            }
                            if ui.selectable_label(name == known, known).clicked() {
                                (*name, is_chosen) = (known.to_string(), true);
                                ui.close();
                            }
                            if is_own && icons::button(ui, 18.0, icon!("remove"), tr!("Remove from this world"), true, false).clicked() {
                                wish = Some(Wish::Remove(known.to_string()));
                            }
                        });
                    }
                });
            });
        });
        if wish.is_some() {
            self.wish = wish;
        }
        is_chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_are_read_and_icons_have_a_colour() {
        assert_eq!([read_dashes("6 2.5 1,5"), read_dashes(" ")], [Ok(vec![6.0, 2.5, 1.5]), Ok(vec![])]);
        assert!(["a", "0 0", "-1 2", "NaN"].iter().all(|text| read_dashes(text).is_err()));
        let mut icon = Icon::default();
        let mut colour_with = |name: &str, typed: Option<Colour>| {
            choose_icon(&mut icon, name.into());
            let given = icon.colour.clone();
            icon.colour = typed.or(given.clone());
            given
        };
        let sea = Colour::exact([1, 2, 3]);
        assert_eq!(colour_with("auto", None), Some(first_colour()));
        assert_eq!(colour_with("my/mill", None), None);
        assert_eq!(colour_with("shape/dot", Some(sea.clone())), Some(first_colour()));
        assert_eq!(colour_with("amenity/cafe", None), Some(sea.clone()));
        assert_eq!(colour_with("my/mill", Some(sea.clone())), None);
        assert_eq!(colour_with("my/mill", None), Some(sea), "the same again");
        assert!(["shape/tree", "shape/dot"].iter().all(|name| map::Icons::default().has(name)));
    }
}
