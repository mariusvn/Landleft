//! What macOS needs beyond winit and egui: the Quit menu, the Option key and the double tap with two fingers.

use crate::navigation::TWO_FINGER_DOUBLE_TAP;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use winit::platform::macos::{OptionAsAlt, WindowExtMacOS};

/// Quit was chosen in the menu, and the program has not seen it yet.
static QUIT_ASKED: AtomicBool = AtomicBool::new(false);

/// To be called from the first frame on: does its work once.
pub fn set_up(ctx: &egui::Context) {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        if let Some(main_thread) = MainThreadMarker::new() {
            quit_as_exit(ctx.clone(), main_thread);
        }
        watch_double_taps(ctx.clone());
    });
}

/// True once for each time Quit is chosen.
pub fn take_quit() -> bool {
    QUIT_ASKED.swap(false, Ordering::Relaxed)
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class has no Drop
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = egui::Context]
    struct QuitTarget;

    impl QuitTarget {
        #[unsafe(method(askToQuit:))]
        fn ask_to_quit(&self, _sender: Option<&AnyObject>) {
            QUIT_ASKED.store(true, Ordering::Relaxed);
            self.ivars().request_repaint();
        }
    }
);

/// winit's menu ends the process at once on Quit and Cmd+Q, whoever is connected to the server. Its item does what Exit does
/// instead, which asks first.
fn quit_as_exit(ctx: egui::Context, main_thread: MainThreadMarker) {
    let Some(menu_bar) = NSApplication::sharedApplication(main_thread).mainMenu() else { return };
    let target = QuitTarget::alloc(main_thread).set_ivars(ctx);
    // SAFETY: NSObject's init, on an object just allocated
    let target: Retained<QuitTarget> = unsafe { msg_send![super(target), init] };
    for app_menu in menu_bar.itemArray().iter().filter_map(|item| item.submenu()) {
        for item in app_menu.itemArray().iter().filter(|item| item.action() == Some(sel!(terminate:))) {
            // SAFETY: the target has this method, which takes the sender
            unsafe {
                item.setTarget(Some(&target));
                item.setAction(Some(sel!(askToQuit:)));
            }
        }
    }
    // a menu item does not keep its target alive, and the menu lasts as long as the program
    std::mem::forget(target);
}

/// winit receives the double tap with two fingers ("smart zoom"), but egui drops it.
fn watch_double_taps(ctx: egui::Context) {
    let on_event = RcBlock::new(move |event: NonNull<NSEvent>| {
        TWO_FINGER_DOUBLE_TAP.store(true, Ordering::Relaxed);
        ctx.request_repaint();
        event.as_ptr()
    });
    // SAFETY: the block returns the event it was given
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::SmartMagnify, &on_event) };
    // it watches as long as the program runs
    std::mem::forget(monitor);
}

/// While no text is typed, Option is a plain modifier: Option+Z is Z whatever the keyboard layout, not the "Â" it writes, so that
/// keymap.txt may use it. In a text field it keeps writing the characters that are only there with it ("[", "|", "~" in French).
pub fn use_option_as_modifier(window: &winit::window::Window, is_typing: bool) {
    let wanted = if is_typing { OptionAsAlt::None } else { OptionAsAlt::Both };
    if window.option_as_alt() != wanted {
        window.set_option_as_alt(wanted);
    }
}
