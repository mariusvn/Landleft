//! What becomes of the server when the window is closed: it stops, or goes on from the notification area.

use crate::app::App;
use crate::serving::Leaving;
use crate::tray::{self, Choice, Tray};
use egui::{Context, Ui, ViewportCommand};
use i18n::tr;
use ui::dialog;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WhenClosed {
    #[default]
    Ask,
    Stop,
    Keep,
}

impl WhenClosed {
    const ALL: [WhenClosed; 3] = [WhenClosed::Ask, WhenClosed::Stop, WhenClosed::Keep];

    fn label(self) -> &'static str {
        match self {
            WhenClosed::Ask => tr!("Ask"),
            WhenClosed::Stop => tr!("Stop the server"),
            WhenClosed::Keep => tr!("Keep serving in the notification area"),
        }
    }

    pub fn to_setting(self) -> String {
        format!("{self:?}")
    }

    pub fn from_setting(setting: &str) -> WhenClosed {
        WhenClosed::ALL.into_iter().find(|choice| choice.to_setting() == setting).unwrap_or_default()
    }
}

#[derive(PartialEq, Debug)]
enum Closing {
    Close,
    Ask,
    Hide,
}

/// `may_hide`: there is a notification area. `is_exit`: the program was told to end, not only its window.
fn closing(preference: WhenClosed, may_hide: bool, is_exit: bool, is_serving: bool, is_someone_connected: bool) -> Closing {
    match preference {
        _ if !is_serving => Closing::Close,
        WhenClosed::Stop => Closing::Close,
        WhenClosed::Keep if may_hide && !is_exit => Closing::Hide,
        WhenClosed::Ask if may_hide && !is_exit => Closing::Ask,
        // the only other answer is to stop: asked when it matters to someone
        _ if is_someone_connected => Closing::Ask,
        _ => Closing::Close,
    }
}

#[derive(Default)]
pub struct State {
    pub when_closed: WhenClosed,
    /// "Remember my choice" of the question.
    pub is_remembered: bool,
    pub is_exit: bool,
    tray: Option<Tray>,
    /// It could not be made.
    has_no_tray: bool,
    is_hidden: bool,
}

impl State {
    pub fn may_hide(&self) -> bool {
        tray::IS_AVAILABLE && !self.has_no_tray
    }
}

impl App {
    pub fn closing_preference(&mut self, ui: &mut Ui) {
        if !tray::IS_AVAILABLE {
            return;
        }
        let chosen = &mut self.tools.serving.closing.when_closed;
        dialog::label(ui, tr!("When the window closes"));
        egui::ComboBox::from_id_salt("when_closed").width(220.0).selected_text(chosen.label()).show_ui(ui, |ui| {
            for choice in WhenClosed::ALL {
                ui.selectable_value(chosen, choice, choice.label());
            }
        });
        ui.end_row();
    }

    /// To be called at each frame: holds the window back when its server matters.
    pub fn follow_closing(&mut self, ctx: &Context) {
        if !ctx.input(|input| input.viewport().close_requested()) || self.is_automated() {
            return;
        }
        let is_someone_connected = self.is_someone_connected();
        let serving = &mut self.tools.serving;
        let is_exit = std::mem::take(&mut serving.closing.is_exit);
        let choice = closing(serving.closing.when_closed, serving.closing.may_hide(), is_exit, serving.is_on(), is_someone_connected);
        if choice == Closing::Close {
            if self.wait_for_words(Leaving::CloseWindow).is_err() {
                self.tools.serving.closing.is_exit = is_exit;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        if choice == Closing::Ask || !self.hide_window(ctx) {
            self.tools.serving.leaving = Some(Leaving::CloseWindow);
        }
    }

    /// False if the notification area cannot be used: the window stays.
    pub fn hide_window(&mut self, ctx: &Context) -> bool {
        let world = self.world.as_ref().map_or("landleft", |world| &world.name).to_string();
        let state = &mut self.tools.serving.closing;
        if state.tray.is_none() {
            match Tray::new(ctx) {
                Ok(tray) => state.tray = Some(tray),
                Err(e) => {
                    log::error!("notification area: {e}");
                    state.has_no_tray = true;
                    self.status = Some((tr!("The notification area cannot be used: {error}", error = e), true));
                    return false;
                }
            }
        }
        if let Some(tray) = &state.tray {
            tray.show(Some(&tr!("landleft serves {world}", world = world)));
        }
        state.is_hidden = true;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        true
    }

    /// Quit in the menu of macOS, which is also there while the window is not.
    #[cfg(target_os = "macos")]
    pub fn quit(&mut self, ctx: &Context) {
        let is_out_of_sight = self.tools.serving.closing.is_hidden || ctx.input(|input| input.viewport().visible()) == Some(false);
        // what must be asked is asked in the window
        if is_out_of_sight && (self.is_someone_connected() || self.live.unsafe_changes() > 0) {
            self.bring_window_back(ctx);
        }
        self.tools.serving.closing.is_exit = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Hidden in the notification area, minimised in the Dock or behind other windows.
    #[cfg(target_os = "macos")]
    pub fn bring_window_back(&mut self, ctx: &Context) {
        let state = &mut self.tools.serving.closing;
        if std::mem::take(&mut state.is_hidden) {
            if let Some(tray) = &state.tray {
                tray.show(None);
            }
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Also called while the window is hidden, when the icon wakes it up.
    pub fn follow_tray(&mut self, ctx: &Context) {
        let state = &mut self.tools.serving.closing;
        let Some(choice) = state.tray.as_ref().and_then(Tray::choice).filter(|_| state.is_hidden) else { return };
        state.is_hidden = false;
        if let Some(tray) = &state.tray {
            tray.show(None);
        }
        match choice {
            Choice::Open => {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            Choice::Stop => {
                self.tools.serving.stop();
                // what is not saved is asked about in the window
                if self.live.unsafe_changes() > 0 {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                }
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_closes_when_nobody_loses_anything() {
        use WhenClosed::*;
        // preference, notification area, exit, serving, someone connected
        let table = [
            (Ask, true, false, false, false, Closing::Close),
            (Ask, true, false, true, false, Closing::Ask),
            (Ask, false, false, true, false, Closing::Close),
            (Ask, false, false, true, true, Closing::Ask),
            (Keep, true, false, true, true, Closing::Hide),
            (Keep, true, false, false, false, Closing::Close),
            (Keep, false, false, true, true, Closing::Ask),
            // "Exit" ends the program
            (Keep, true, true, true, false, Closing::Close),
            (Keep, true, true, true, true, Closing::Ask),
            (Ask, true, true, true, false, Closing::Close),
            (Stop, true, false, true, true, Closing::Close),
        ];
        for (preference, may_hide, is_exit, is_serving, is_someone, expected) in table {
            assert_eq!(closing(preference, may_hide, is_exit, is_serving, is_someone), expected, "{preference:?} {may_hide} {is_exit} {is_serving} {is_someone}");
        }
        assert_eq!(WhenClosed::ALL.map(|choice| WhenClosed::from_setting(&choice.to_setting())), WhenClosed::ALL);
        assert_eq!(WhenClosed::from_setting("?"), Ask);
    }
}
