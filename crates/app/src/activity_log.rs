//! The Activity Log: the last requests the server answered.

use crate::app::App;
use crate::timeline::time_text;
use egui::{Context, RichText, Ui};
use i18n::tr;
use server::Logged;
use std::time::Duration;
use ui::dialog::{self, DialogHeader};
use ui::icons::icon;
use ui::theme;

const ROW_HEIGHT: f32 = 18.0;

fn line(request: &Logged) -> [String; 4] {
    let program = if request.program.is_empty() { request.address.to_string() } else { format!("{} ({})", request.program, request.address) };
    let what = if request.count > 1 { format!("{} × {}", request.path, i18n::group_digits(request.count as i64)) } else { request.path.clone() };
    [time_text(request.at), request.user.clone().map_or(program.clone(), |user| format!("{user}, {program}")), format!("{} {what}", request.method), request.status.to_string()]
}

impl App {
    pub fn activity_log(&mut self, ctx: &Context) {
        if !self.tools.users.is_log_open {
            return;
        }
        let requests = self.tools.serving.server.as_ref().map(|running| running.0.requests());
        // requests come without the window being told
        ctx.request_repaint_after(Duration::from_secs(1));
        let header = DialogHeader::new(tr!("Activity Log")).icon(icon!("list"), dialog::ICON_BLUE);
        let mut is_open = true;
        dialog::window(ctx, "activity_log", 720.0, header, &mut is_open, |ui| {
            dialog::body(ui, |ui| match &requests {
                None => drop(dialog::hint(ui, tr!("The server is stopped."))),
                Some(requests) if requests.is_empty() => drop(dialog::hint(ui, tr!("Nobody has used the server since it started."))),
                Some(requests) => {
                    list(ui, requests);
                    dialog::hint(ui, tr!("The last {count} requests at most, forgotten when the server stops.", count = i18n::group_digits(server::MOST_REQUESTS as i64)));
                }
            });
        });
        self.tools.users.is_log_open = is_open;
    }
}

fn list(ui: &mut Ui, requests: &[Logged]) {
    egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show_rows(ui, ROW_HEIGHT, requests.len(), |ui, rows| {
        for request in &requests[rows] {
            let [time, who, what, status] = line(request);
            let is_refused = request.status >= 400;
            ui.horizontal(|ui| {
                ui.set_height(ROW_HEIGHT);
                for (width, text, colour) in [(44.0, time, theme::STATUS_TEXT), (200.0, who, theme::TEXT), (386.0, what, theme::TEXT), (30.0, status, if is_refused { theme::ERROR } else { theme::STATUS_TEXT })] {
                    let label = egui::Label::new(RichText::new(text).size(11.5).color(colour)).truncate().halign(egui::Align::LEFT);
                    ui.allocate_ui_with_layout(egui::vec2(width, ROW_HEIGHT), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_width(width);
                        ui.add(label)
                    });
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_a_line() {
        let request = Logged { at: 0, user: Some("alice".into()), program: "JOSM".into(), address: [192, 168, 1, 7].into(), method: "GET".into(), path: "tiles".into(), status: 200, count: 1200 };
        assert_eq!(line(&request)[1..], ["alice, JOSM (192.168.1.7)", "GET tiles × 1,200", "200"]);
        let request = Logged { user: None, program: String::new(), count: 1, ..request };
        assert_eq!(line(&request)[1..3], ["192.168.1.7", "GET tiles"]);
    }
}
