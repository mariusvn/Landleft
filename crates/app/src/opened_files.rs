//! A double click on a world, or a file dropped on the icon of the Dock. macOS never gives its name on the command line: it sends
//! `application:openURLs:` to the delegate of the application, whether the program is starting or already runs.
//!
//! winit 0.30 sets a delegate of its own, whatever its documentation says, and panics at the next event if it finds another one. So
//! its delegate stays, and learns this message: its class is replaced by a subclass that only adds it.

use block2::RcBlock;
use objc2::runtime::{AnyObject, ClassBuilder, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification};
use objc2_foundation::{ns_string, NSArray, NSDictionary, NSNotification, NSNotificationCenter, NSUserDefaults, NSURL};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

/// Asked for, and not yet seen by the window.
static ASKED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// To wake the window up, once there is one.
static WINDOW: OnceLock<egui::Context> = OnceLock::new();

/// To be called before the window is made. The file of a first launch comes between "will finish launching" and "did finish
/// launching". eframe makes winit's delegate just before the first, and only calls us back during the second: too late.
pub fn listen() {
    // else AppKit also takes the world of the command line for a file to open, and it would be opened twice
    let settings = NSDictionary::from_slices(&[ns_string!("NSTreatUnknownArgumentsAsOpen")], &[ns_string!("NO") as &AnyObject]);
    // SAFETY: the values are strings, which settings may be
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&settings) };
    let learn = RcBlock::new(|_: NonNull<NSNotification>| teach_delegate());
    // SAFETY: no object and no queue are given; the block holds nothing, and AppKit posts this notification on the main thread
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSApplicationWillFinishLaunchingNotification), None, None, &learn);
    }
}

fn teach_delegate() {
    let Some(delegate) = MainThreadMarker::new().and_then(|main_thread| NSApplication::sharedApplication(main_thread).delegate()) else { return };
    let delegate: &AnyObject = delegate.as_ref();
    let Some(mut class) = ClassBuilder::new(c"LandleftApplicationDelegate", delegate.class()) else { return };
    // SAFETY: these are the types of `application:openURLs:` in NSApplicationDelegate, which returns nothing
    unsafe { class.add_method(sel!(application:openURLs:), open_urls as extern "C-unwind" fn(_, _, _, _)) };
    // SAFETY: the new class is a subclass of the object's own, without a field more, and overrides nothing. Only the main thread,
    // this one, uses the delegate.
    unsafe { AnyObject::set_class(delegate, class.register()) };
}

extern "C-unwind" fn open_urls(_delegate: &AnyObject, _message: Sel, _application: &NSApplication, urls: &NSArray<NSURL>) {
    let paths: Vec<PathBuf> = urls.iter().filter_map(|url| url.to_file_path()).collect();
    let is_world = |path: &&PathBuf| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("landleft"));
    let Some(path) = paths.iter().find(is_world).or(paths.first()) else { return };
    log::info!("macOS asks to open {}", path.display());
    if let Ok(mut asked) = ASKED.lock() {
        asked.get_or_insert_with(|| path.clone());
    }
    if let Some(ctx) = WINDOW.get() {
        ctx.request_repaint();
    }
}

/// To be called at each frame, also while the window is hidden. `can_open`: else it waits for the next ones.
pub fn take(ctx: &egui::Context, can_open: bool) -> Option<PathBuf> {
    WINDOW.get_or_init(|| ctx.clone());
    if can_open { ASKED.lock().ok()?.take() } else { None }
}
