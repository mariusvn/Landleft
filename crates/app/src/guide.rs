//! The Guide: how to do the usual things, a page each, with the buttons that do them.

use crate::action::Action;
use crate::app::App;
use crate::tool::Tool;
use egui::{pos2, vec2, Color32, Context, ImageSource, RichText, Sense, Stroke, Ui};
use i18n::tr;
use store::Right;
use ui::dialog::{self, DialogHeader};
use ui::icons::icon;
use ui::panels::body_font;
use ui::theme;

pub const TOOL: Tool = Tool { actions: &[Action::Guide], run: |app, _, _| app.tools.guide.is_open ^= true, unavailable: |_, _| None, frame: |app, ctx| app.guide(ctx), ..Tool::NONE };

#[derive(Default)]
pub struct State {
    is_open: bool,
    page: usize,
}

struct Page {
    title: &'static str,
    icon: ImageSource<'static>,
    parts: Vec<Part>,
    actions: &'static [Action],
}

enum Part {
    Text(&'static str),
    /// Words, their colour, and what they mean.
    Table(Vec<(&'static str, Color32, &'static str)>),
}
use Part::{Table, Text};

/// Width of the first column of a table.
const WORDS_WIDTH: f32 = 104.0;
const LINE_HEIGHT: f32 = 18.0;

fn pages() -> [Page; 10] {
    [
        Page {
            title: tr!("First steps"),
            icon: icon!("help"),
            parts: vec![
                Text(tr!("A world is one file on this computer. It holds the map, its whole history, its styles, its tags, its lore and its users.")),
                Text(tr!("Start from an ocean or from land, or import an .osm or .pbf file. Then connect an editor to draw.")),
            ],
            actions: &[Action::NewWorld, Action::Import],
        },
        Page {
            title: tr!("Drawing a world"),
            icon: icon!("edit"),
            parts: vec![
                Text(tr!("You draw in rosm or JOSM. landleft is the server they download from and upload to: start it, then connect the editor.")),
                Text(tr!("What you upload shows on the map by itself. Click something on the map, then Edit in rosm, to go straight to it.")),
                Text(tr!("rosm must be running, with Remote control on in its preferences.")),
            ],
            actions: &[Action::ToggleServer, Action::ConnectEditor],
        },
        Page {
            title: tr!("The look of the map"),
            icon: icon!("paint-style"),
            parts: vec![
                Text(tr!("In the Style layout, take the style picker and click anything on the map: the rule that draws it opens, and the map follows each change.")),
                Text(tr!("Your changes are a draft. Everybody who has this world open in landleft sees it and can work on it with you; browsers, editors and exports keep the last publication until you publish.")),
                Text(tr!("Copy Draft Address puts the draft behind your drawing, as a background in rosm or JOSM.")),
            ],
            actions: &[Action::LayoutStyle, Action::PublishStyle, Action::CopyDraftAddress],
        },
        Page {
            title: tr!("Your own tags"),
            icon: icon!("tag"),
            parts: vec![
                Text(tr!("Invent a tag, give it a name and say what it is similar to, then Apply: the map draws it the same way, and JOSM can load it as a preset.")),
                Text(tr!("The Problems panel lists the tags nobody has described: often a spelling mistake.")),
            ],
            actions: &[Action::TagDictionary],
        },
        Page {
            title: tr!("Writing the lore"),
            icon: icon!("note"),
            parts: vec![
                Text(tr!("The Lore layout keeps what the map cannot say: why the town is there, who built the bridge, what burnt in 1640.")),
                Text(tr!("Take New Note and click the map. Give the note a name and a type, fill in what you know, and add as many documents as you like. What is about no place goes in The World.")),
                Text(tr!("In a document, # starts a title, **two stars** make bold letters, and [[Old Bridge]] leads to the note of that name.")),
                Text(tr!("Give a year to an event or to a document: the Chronicle shows them along the years of your world.")),
            ],
            actions: &[Action::LayoutLore, Action::ModeNewNote],
        },
        Page {
            title: tr!("Going back in time"),
            icon: icon!("history"),
            parts: vec![
                Text(tr!("Nothing is ever lost. In the History layout, drag the cursor of the Timeline to see the map as it was.")),
                Text(tr!("Undo one changeset from the Changesets panel, or give a name to a moment to be able to come back to it.")),
            ],
            actions: &[Action::LayoutHistory, Action::NewRestorePoint],
        },
        Page {
            title: tr!("Inviting friends"),
            icon: icon!("user"),
            parts: vec![
                Text(tr!("Give each one an account and tick what they may do; without any tick, they only look. You need a password yourself first.")),
                Table(Right::TICKS.map(|right| (session::right_name(right), theme::SEL_TEXT, crate::users::what_it_allows(right))).to_vec()),
                Text(tr!("Then choose who can reach the server: your network, or the internet. landleft asks your router to let them in and shows the address to give.")),
                Text(tr!("With this address, they join your world in landleft, draw in it with rosm or JOSM, or look at it in a browser.")),
                Text(tr!("The server stops with the window, unless you keep it in the notification area.")),
            ],
            actions: &[Action::Users, Action::OpenToNetwork],
        },
        Page {
            title: tr!("Joining a world"),
            icon: icon!("plugin"),
            parts: vec![
                Text(tr!("Choose Join a World and paste the address your friend gave you. Your browser opens to log in, once.")),
                Text(tr!("You then have the same window as they do. What one of you writes in the lore or changes in a style shows to the others at once, and Undo only takes back what you did yourself.")),
                Text(tr!("The world stays on their computer: you can open it while they have it open. What you may not do is greyed out, and says whom to ask.")),
                Text(tr!("Choose a password of your own the first time.")),
            ],
            actions: &[Action::JoinWorld, Action::ChangePassword],
        },
        Page {
            title: tr!("When the connection is bad"),
            icon: icon!("cloud-sync"),
            parts: vec![
                Text(tr!("At the top right, a light says how the connection is. Click it to see who is there.")),
                Table(vec![
                    (tr!("Slow"), theme::WARN, tr!("Go on working. The others see what you do a little later, and the map takes longer to become sharp.")),
                    (tr!("Reconnecting…"), theme::WARN, tr!("The connection is cut and landleft tries again by itself. Until it is back, you can look and read, but change nothing.")),
                    (tr!("Disconnected"), theme::ERROR, tr!("It will not come back by itself. Click the light: it says why, and what to do.")),
                ]),
                Text(tr!("What you wrote is not lost: it is sent when the connection is back. If your friend's landleft can no longer take it, yours shows it to you, to copy or to save.")),
            ],
            actions: &[],
        },
        Page {
            title: tr!("Keeping and sharing"),
            icon: icon!("save"),
            parts: vec![
                Text(tr!("Duplicate the world now and then, on another disk: this copy is a complete backup.")),
                Text(tr!("Export tiles for a web site, OSM data for other programs, or save the map as a picture to print.")),
            ],
            actions: &[Action::DuplicateWorld, Action::Export, Action::SaveImage],
        },
    ]
}

fn table(ui: &mut Ui, rows: &[(&str, Color32, &str)]) {
    dialog::list_box(ui, |ui| {
        for (at, &(words, colour, meaning)) in rows.iter().enumerate() {
            let width = ui.available_width();
            let meaning = ui.painter().layout(meaning.into(), body_font(), theme::TEXT, width - WORDS_WIDTH - 16.0);
            let (rect, response) = ui.allocate_exact_size(vec2(width, meaning.size().y + 8.0), Sense::hover());
            if at > 0 {
                ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0_f32, theme::BORDER));
            }
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{words}: {}", meaning.text())));
            ui.painter().text(rect.min + vec2(8.0, 4.0), egui::Align2::LEFT_TOP, words, body_font(), colour);
            ui.painter().galley(pos2(rect.left() + 8.0 + WORDS_WIDTH, rect.top() + 4.0), meaning, theme::TEXT);
        }
    });
}

impl App {
    fn guide(&mut self, ctx: &Context) {
        if !self.tools.guide.is_open {
            return;
        }
        let (mut is_open, pages) = (true, pages());
        dialog::window(ctx, "guide", 690.0, DialogHeader::new(tr!("Guide")).icon(icon!("help"), dialog::ICON_BLUE), &mut is_open, |ui| {
            dialog::body(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(196.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (at, page) in pages.iter().enumerate() {
                            if ui::panels::list_row(ui, at == self.tools.guide.page, Some(page.icon.clone()), page.title, "").clicked() {
                                self.tools.guide.page = at;
                            }
                        }
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        // the longest page: the window keeps its size
                        ui.set_min_height(360.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let page = &pages[self.tools.guide.page];
                        ui.label(RichText::new(page.title).font(theme::semibold(14.0)).color(dialog::STRONG));
                        for part in &page.parts {
                            match part {
                                Text(text) => drop(ui.add(egui::Label::new(RichText::new(*text).line_height(Some(LINE_HEIGHT))).wrap())),
                                Table(rows) => table(ui, rows),
                            }
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| page.actions.iter().for_each(|&action| self.footer_button(ui, action)));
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
