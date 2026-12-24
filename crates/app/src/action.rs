//! What menus, buttons, shortcuts and the command palette can do.

use crate::tool::Tool;
use egui::{Event, ImageSource, Key, KeyboardShortcut};
use ui::icons::icon;
use ui::keymap::parse_shortcut;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    NewWorld,
    OpenWorld,
    JoinWorld,
    DuplicateWorld,
    Import,
    Export,
    SaveImage,
    CloseWorld,
    Exit,
    Undo,
    Redo,
    CopyCoordinates,
    Search,
    CommandPalette,
    Preferences,
    ZoomIn,
    ZoomOut,
    ZoomWorld,
    GoToCoordinates,
    FollowEdits,
    HidePanels,
    LayoutWatch,
    LayoutStyle,
    LayoutHistory,
    LayoutLore,
    ModeInspect,
    ModeStylePicker,
    ModeCompare,
    ModeScale,
    ModeZoom,
    ModeMeasure,
    ModeArea,
    ModeNewNote,
    EditInRosm,
    WorldProperties,
    TagDictionary,
    CheckProblems,
    ObjectHistory,
    RestorePoints,
    NewRestorePoint,
    NewStyle,
    ImportStyle,
    ExportStyle,
    PublishStyle,
    DiscardStyle,
    OpenStyleFile,
    CopyDraftAddress,
    ServerSettings,
    ToggleServer,
    OpenToNetwork,
    ConnectEditor,
    Users,
    ActivityLog,
    ChangePassword,
    Guide,
    Shortcuts,
    About,
}

use Action::*;

impl Action {
    /// False for what is described in UI.md but not built yet (ROADMAP.md): shown, greyed out.
    pub fn is_built(self) -> bool {
        matches!(
            self,
            OpenWorld
                | Import
                | CloseWorld
                | ZoomIn
                | ZoomOut
                | ZoomWorld
                | Exit
                | CommandPalette
                | Preferences
                | HidePanels
                | LayoutWatch
                | LayoutStyle
                | LayoutHistory
                | LayoutLore
                | ModeInspect
                | ModeStylePicker
                | ModeCompare
                | ModeScale
                | ModeZoom
                | ModeMeasure
                | ModeArea
                | Shortcuts
                | About
        ) || Tool::of(self).is_some()
    }

    /// It only makes sense on the computer that has the world: a guest does not see it.
    pub fn is_for_host(self) -> bool {
        matches!(self, DuplicateWorld | Export | ServerSettings | ToggleServer | OpenToNetwork | Users | ActivityLog)
    }

    pub fn icon(self) -> Option<ImageSource<'static>> {
        Some(match self {
            NewWorld => icon!("add"),
            OpenWorld => icon!("open"),
            DuplicateWorld => icon!("duplicate"),
            Import | ImportStyle => icon!("import"),
            Export | ExportStyle => icon!("export"),
            SaveImage => icon!("imagery"),
            Undo => icon!("undo"),
            Redo => icon!("redo"),
            CopyCoordinates => icon!("copy"),
            Search => icon!("search"),
            Preferences => icon!("preferences"),
            ZoomIn | ModeZoom => icon!("zoom-in"),
            ZoomOut => icon!("zoom-out"),
            ZoomWorld => icon!("zoom-fit"),
            FollowEdits => icon!("locate"),
            HidePanels => icon!("fullscreen"),
            ModeInspect => icon!("select"),
            ModeStylePicker => icon!("paint-style"),
            ModeCompare => icon!("mirror"),
            ModeScale => icon!("scale"),
            ModeMeasure => icon!("measure"),
            ModeArea => icon!("draw-area"),
            EditInRosm => icon!("edit"),
            TagDictionary => icon!("tag-table"),
            CheckProblems => icon!("warning"),
            ObjectHistory => icon!("history"),
            ToggleServer => icon!("cloud-sync"),
            ConnectEditor => icon!("plugin"),
            JoinWorld => icon!("plugin"),
            ChangePassword => icon!("lock"),
            ModeNewNote => icon!("pin"),
            Users => icon!("user"),
            Guide => icon!("help"),
            Shortcuts => icon!("keyboard"),
            About => icon!("info"),
            _ => return None,
        })
    }
}

impl ui::keymap::Action for Action {
    const ALL: &'static [Action] = &[
        NewWorld, OpenWorld, JoinWorld, DuplicateWorld, Import, Export, SaveImage, CloseWorld, Exit, Undo, Redo, CopyCoordinates, Search, CommandPalette, Preferences, ZoomIn, ZoomOut,
        ZoomWorld, GoToCoordinates, FollowEdits, HidePanels, LayoutWatch, LayoutStyle, LayoutHistory, LayoutLore, ModeInspect, ModeStylePicker, ModeCompare, ModeScale, ModeZoom, ModeMeasure, ModeArea,
        ModeNewNote, EditInRosm, WorldProperties, TagDictionary, CheckProblems, ObjectHistory, RestorePoints, NewRestorePoint, NewStyle, ImportStyle, ExportStyle, PublishStyle, DiscardStyle,
        OpenStyleFile, CopyDraftAddress, ServerSettings, ToggleServer, OpenToNetwork, ConnectEditor, Users, ActivityLog, ChangePassword, Guide, Shortcuts, About,
    ];

    fn label(self) -> &'static str {
        i18n::translate(match self {
            NewWorld => "New World…",
            OpenWorld => "Open World…",
            JoinWorld => "Join a World…",
            DuplicateWorld => "Duplicate World…",
            Import => "Import…",
            Export => "Export…",
            SaveImage => "Save Map as Image…",
            CloseWorld => "Close World",
            Exit => "Exit",
            Undo => "Undo",
            Redo => "Redo",
            CopyCoordinates => "Copy Coordinates",
            Search => "Search…",
            CommandPalette => "Command Palette…",
            Preferences => "Preferences…",
            ZoomIn => "Zoom In",
            ZoomOut => "Zoom Out",
            ZoomWorld => "Zoom to World",
            GoToCoordinates => "Go to Coordinates…",
            FollowEdits => "Follow Edits",
            HidePanels => "Hide Panels",
            LayoutWatch => "Watch Layout",
            LayoutStyle => "Style Layout",
            LayoutHistory => "History Layout",
            LayoutLore => "Lore Layout",
            ModeInspect => "Inspect",
            ModeStylePicker => "Style Picker",
            ModeCompare => "Compare",
            ModeScale => "Scale Helper",
            ModeZoom => "Zoom",
            ModeMeasure => "Measure",
            ModeArea => "Area",
            ModeNewNote => "New Note",
            EditInRosm => "Edit in rosm",
            WorldProperties => "World Properties…",
            TagDictionary => "Tag Dictionary…",
            CheckProblems => "Check for Problems",
            ObjectHistory => "Object History",
            RestorePoints => "Restore Points…",
            NewRestorePoint => "New Restore Point…",
            NewStyle => "New from This One…",
            ImportStyle => "Import Style…",
            ExportStyle => "Export Style…",
            PublishStyle => "Publish",
            DiscardStyle => "Discard Changes",
            OpenStyleFile => "Open the Text File",
            CopyDraftAddress => "Copy Draft Address",
            ServerSettings => "Server…",
            ToggleServer => "Start or Stop the Server",
            OpenToNetwork => "Open to My Network",
            ConnectEditor => "Connect an Editor…",
            Users => "Users…",
            ActivityLog => "Activity Log",
            ChangePassword => "Change My Password…",
            Guide => "Guide",
            Shortcuts => "Keyboard Shortcuts",
            About => "About landleft",
        })
    }

    fn default_shortcuts() -> Vec<(KeyboardShortcut, Action)> {
        let mut shortcuts = shared_shortcuts();
        if cfg!(target_os = "macos") {
            adapt_to_mac(&mut shortcuts);
        }
        shortcuts
    }
}

/// `keys` as in keymap.txt.
fn shortcut((keys, action): (&str, Action)) -> (KeyboardShortcut, Action) {
    (parse_shortcut(keys).expect("a key egui knows"), action)
}

/// What the other systems lack on a Mac: its F keys need fn, F11 shows the desktop, and macOS keeps Cmd+H to hide the program. As
/// in rosm. Added ones come first: menus show the first keys of an action.
fn adapt_to_mac(shortcuts: &mut Vec<(KeyboardShortcut, Action)>) {
    shortcuts.retain(|(_, action)| *action != ObjectHistory);
    let mac_shortcuts = [("Ctrl+Shift+H", ObjectHistory), ("Ctrl+B", HidePanels), ("Ctrl+Comma", Preferences), ("Ctrl+Questionmark", Shortcuts)];
    shortcuts.splice(0..0, mac_shortcuts.map(shortcut));
}

/// French keyboards write their digits with Shift: without it the 4 is a quote, which egui knows as a key of its own, and Ctrl+4 is
/// never seen. With Ctrl or Cmd, the keys of the digits are digits.
pub fn read_digits_by_place(events: &mut [Event]) {
    for event in events {
        if let Event::Key { key, physical_key: Some(place), modifiers, .. } = event
            && modifiers.command
            && !modifiers.shift
            && !modifiers.alt
            && (Key::Num0..=Key::Num9).contains(place)
            // egui enlarges the window with them
            && !matches!(key, Key::Minus | Key::Plus | Key::Equals)
        {
            *key = *place;
        }
    }
}

/// The keys of every system; Ctrl is Cmd on a Mac.
fn shared_shortcuts() -> Vec<(KeyboardShortcut, Action)> {
    [
        ("Ctrl+N", NewWorld),
        ("Ctrl+O", OpenWorld),
        ("Ctrl+Q", Exit),
        ("Ctrl+Z", Undo),
        ("Ctrl+Y", Redo),
        ("Ctrl+Shift+Z", Redo),
        ("Ctrl+F", Search),
        ("Ctrl+K", CommandPalette),
        ("Ctrl+H", ObjectHistory),
        ("Plus", ZoomIn),
        ("Equals", ZoomIn),
        ("Minus", ZoomOut),
        ("1", ZoomWorld),
        ("F", FollowEdits),
        ("F11", HidePanels),
        ("Ctrl+1", LayoutWatch),
        ("Ctrl+2", LayoutStyle),
        ("Ctrl+3", LayoutHistory),
        ("Ctrl+4", LayoutLore),
        ("S", ModeInspect),
        ("I", ModeStylePicker),
        ("C", ModeCompare),
        ("R", ModeScale),
        ("Z", ModeZoom),
        ("M", ModeMeasure),
        ("A", ModeArea),
        ("L", ModeNewNote),
        ("E", EditInRosm),
        ("F1", Shortcuts),
    ]
    .map(shortcut)
    .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;
    use ui::keymap::Action as _;

    #[test]
    fn every_action_is_listed_once_and_translated() {
        let labels: std::collections::HashSet<&str> = Action::ALL.iter().map(|action| action.label()).collect();
        assert_eq!(labels.len(), Action::ALL.len(), "two actions with the same name");
        // `About` is the last of the enum: a new action that is not in ALL changes the count
        assert_eq!(Action::ALL.len(), Action::About as usize + 1);
        let french: std::collections::HashSet<&str> = crate::french::CATALOGS.iter().flat_map(|entries| entries.iter()).map(|entry| entry.0).collect();
        let missing: Vec<&&str> = labels.iter().filter(|label| !french.contains(**label)).collect();
        assert!(missing.is_empty(), "no French for {missing:?}");
    }

    #[test]
    fn no_two_actions_share_keys() {
        let mut of_a_mac = shared_shortcuts();
        adapt_to_mac(&mut of_a_mac);
        for shortcuts in [shared_shortcuts(), of_a_mac] {
            for (i, (keys, action)) in shortcuts.iter().enumerate() {
                assert!(!shortcuts[..i].iter().any(|other| other.0 == *keys), "{action:?} takes keys already used");
            }
        }
    }

    #[test]
    fn every_shortcut_can_be_typed_on_a_mac() {
        let mut shortcuts = shared_shortcuts();
        adapt_to_mac(&mut shortcuts);
        // kept by macOS: hide, hide the others, minimise, next window, log out, pictures of the screen
        for keys in ["Cmd+H", "Cmd+Alt+H", "Cmd+M", "Cmd+Backtick", "Cmd+Shift+Q", "Cmd+Shift+3", "Cmd+Shift+4", "Cmd+Shift+5"] {
            assert!(!shortcuts.iter().any(|shortcut| shortcut.0 == parse_shortcut(keys).unwrap()), "{keys} never reaches landleft");
        }
        // nothing is lost, and menus show keys that do without fn
        for (_, action) in shared_shortcuts() {
            let (shown, _) = shortcuts.iter().find(|shortcut| shortcut.1 == action).unwrap_or_else(|| panic!("{action:?} has no keys"));
            let name = shown.logical_key.name();
            assert!(!(name.len() > 1 && name.starts_with('F')), "{action:?}: {name}");
        }
    }

    #[test]
    fn layouts_change_on_a_french_keyboard() {
        let key_after = |key, place, modifiers| {
            let mut events = [Event::Key { key, physical_key: Some(place), pressed: true, repeat: false, modifiers }];
            read_digits_by_place(&mut events);
            let [Event::Key { key, .. }] = events else { panic!() };
            key
        };
        assert_eq!(key_after(Key::Quote, Key::Num4, Modifiers::COMMAND), Key::Num4);
        assert_eq!(key_after(Key::Quote, Key::Num4, Modifiers::NONE), Key::Quote);
        assert_eq!(key_after(Key::Minus, Key::Num6, Modifiers::COMMAND), Key::Minus);
        assert_eq!(key_after(Key::A, Key::Q, Modifiers::COMMAND), Key::A);
    }
}
