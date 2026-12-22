//! The icon in the notification area while the window is closed and its server goes on. Only on Windows and macOS: elsewhere it would
//! need libraries of the system.

pub const IS_AVAILABLE: bool = cfg!(any(windows, target_os = "macos"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Open,
    Stop,
}

#[cfg(any(windows, target_os = "macos"))]
mod icon {
    use super::Choice;
    use i18n::tr;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::Arc;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    /// Made once, on the window's thread, then shown and hidden: its library only remembers who listened first.
    pub struct Tray {
        icon: TrayIcon,
        choices: Receiver<Choice>,
    }

    impl Tray {
        pub fn new(ctx: &egui::Context) -> Result<Tray, String> {
            let picture = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/landleft-256.png")).map_err(|e| e.to_string())?;
            let picture = Icon::from_rgba(picture.rgba, picture.width, picture.height).map_err(|e| e.to_string())?;
            let (open, stop) = (MenuItem::new(tr!("Open landleft"), true, None), MenuItem::new(tr!("Stop the Server"), true, None));
            let menu = Menu::with_items(&[&open, &stop]).map_err(|e| e.to_string())?;
            let icon = TrayIconBuilder::new().with_menu(Box::new(menu)).with_menu_on_left_click(false).with_icon(picture).with_tooltip("landleft").build().map_err(|e| e.to_string())?;
            let (tell, choices) = channel();
            // a hidden window sleeps until it is woken up
            let choose = {
                let ctx = ctx.clone();
                move |choice| {
                    let _ = tell.send(choice);
                    ctx.request_repaint();
                }
            };
            TrayIconEvent::set_event_handler(Some({
                let choose = choose.clone();
                move |event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        choose(Choice::Open);
                    }
                }
            }));
            let open = open.id().clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| choose(if event.id == open { Choice::Open } else { Choice::Stop }))));
            Ok(Tray { icon, choices })
        }

        pub fn show(&self, tooltip: Option<&str>) {
            let shown = self.icon.set_visible(tooltip.is_some()).and_then(|_| self.icon.set_tooltip(tooltip));
            if let Err(e) = shown {
                log::warn!("notification area: {e}");
            }
        }

        pub fn choice(&self) -> Option<Choice> {
            self.choices.try_recv().ok()
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod icon {
    use super::Choice;

    pub struct Tray;

    impl Tray {
        pub fn new(_ctx: &egui::Context) -> Result<Tray, String> {
            Err("no notification area".into())
        }

        pub fn show(&self, _tooltip: Option<&str>) {}

        pub fn choice(&self) -> Option<Choice> {
            None
        }
    }
}

pub use icon::Tray;
