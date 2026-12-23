//! The Guide: how to do the usual things, a page each, with the buttons that do them.

use crate::action::Action;
use crate::app::App;
use crate::tool::Tool;
use egui::Context;
use i18n::tr;
use ui::dialog::{self, DialogHeader};
use ui::icons::icon;

pub const TOOL: Tool = Tool { actions: &[Action::Guide], run: |app, _, _| app.tools.guide.is_open ^= true, unavailable: |_, _| None, frame: |app, ctx| app.guide(ctx), ..Tool::NONE };

#[derive(Default)]
pub struct State {
    is_open: bool,
    page: usize,
}

struct Page {
    title: &'static str,
    paragraphs: Vec<&'static str>,
    actions: &'static [Action],
}

fn pages() -> [Page; 7] {
    [
        Page {
            title: tr!("First steps"),
            paragraphs: vec![
                tr!("A world is one file on this computer. It holds the map, its whole history, its styles, its tags and its users."),
                tr!("Start from an ocean or from land, or import an .osm or .pbf file. Then connect an editor to draw."),
            ],
            actions: &[Action::NewWorld, Action::Import],
        },
        Page {
            title: tr!("Drawing a world"),
            paragraphs: vec![
                tr!("You draw in rosm or JOSM. landleft is the server they download from and upload to: start it, then connect the editor."),
                tr!("What you upload shows on the map by itself. Click something on the map, then Edit in rosm, to go straight to it."),
                tr!("rosm must be running, with Remote control on in its preferences."),
            ],
            actions: &[Action::ToggleServer, Action::ConnectEditor],
        },
        Page {
            title: tr!("The look of the map"),
            paragraphs: vec![
                tr!("In the Style layout, take the style picker and click anything on the map: the rule that draws it opens, and the map follows each change."),
                tr!("Your changes are a draft that only this window shows. Publish them to give them to browsers, editors and exports."),
            ],
            actions: &[Action::LayoutStyle, Action::PublishStyle],
        },
        Page {
            title: tr!("Your own tags"),
            paragraphs: vec![
                tr!("Invent a tag, give it a name and say what it is similar to: the map draws it the same way, and JOSM can load it as a preset."),
                tr!("The Problems panel lists the tags nobody has described: often a spelling mistake."),
            ],
            actions: &[Action::TagDictionary],
        },
        Page {
            title: tr!("Going back in time"),
            paragraphs: vec![
                tr!("Nothing is ever lost. In the History layout, drag the cursor of the Timeline to see the map as it was."),
                tr!("Undo one changeset from the Changesets panel, or give a name to a moment to be able to come back to it."),
            ],
            actions: &[Action::LayoutHistory, Action::NewRestorePoint],
        },
        Page {
            title: tr!("With friends"),
            paragraphs: vec![
                tr!("Give each one an account and tick what they may do; without any tick, they only look. You need a password yourself first."),
                tr!("Then choose who can reach the server: your network, or the internet. landleft asks your router to let them in and shows the address to give."),
                tr!("The server stops with the window, unless you keep it in the notification area."),
            ],
            actions: &[Action::Users, Action::OpenToNetwork],
        },
        Page {
            title: tr!("Keeping and sharing"),
            paragraphs: vec![
                tr!("Duplicate the world now and then, on another disk: this copy is a complete backup."),
                tr!("Export tiles for a web site, OSM data for other programs, or save the map as a picture to print."),
            ],
            actions: &[Action::DuplicateWorld, Action::Export, Action::SaveImage],
        },
    ]
}

impl App {
    fn guide(&mut self, ctx: &Context) {
        if !self.tools.guide.is_open {
            return;
        }
        let (mut is_open, pages) = (true, pages());
        dialog::window(ctx, "guide", 620.0, DialogHeader::new(tr!("Guide")).icon(icon!("help"), dialog::ICON_BLUE), &mut is_open, |ui| {
            dialog::body(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(170.0);
                        for (at, page) in pages.iter().enumerate() {
                            if ui::panels::list_row(ui, at == self.tools.guide.page, None, page.title, "").clicked() {
                                self.tools.guide.page = at;
                            }
                        }
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        // the longest page: the window keeps its size
                        ui.set_min_height(190.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let page = &pages[self.tools.guide.page];
                        for paragraph in &page.paragraphs {
                            ui.add(egui::Label::new(*paragraph).wrap());
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| page.actions.iter().for_each(|&action| self.footer_button(ui, action)));
                    });
                });
            });
            dialog::footer(ui, |ui| {
                ui.hyperlink_to(tr!("Report a bug"), "https://github.com/mariusvn/Landleft/issues");
                ui.add_space(12.0);
                ui.hyperlink_to(tr!("Release notes"), "https://github.com/mariusvn/Landleft/releases");
            });
        });
        self.tools.guide.is_open = is_open;
    }
}
