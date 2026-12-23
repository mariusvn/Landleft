# landleft: the window and its tools

What the window holds and what each tool does. The look is in the
[mock-ups](https://claude.ai/artifact/EXXSjLsiDsfH4MWmTGx382). The reasons
behind the engine, the dictionary and the time machine are in [PLAN.md](PLAN.md).

*(new)* marks what is not in PLAN.md yet and needs an approval.

---

## 1. What this window is for

The mapping happens in rosm or JOSM. landleft is open beside them, often on a second screen, or not looked at for hours.
People come to it for four reasons, in this order of frequency:

| Reason | Typical visit | What it asks of the window |
|---|---|---|
| **Look** | "Did my upload arrive? What does the town look like?" | the map takes the space, follows the edits, needs no click |
| **Style** | an hour spent on colours, widths, names | a real tool: precise, live, undoable |
| **Look after** | a broken coastline, a friend's bad changeset, a new account | problems and history one click away, silent otherwise |
| **Take out** | tiles, a PBF, an image to show | one dialog, honest about size and time |

Style is the only one of the four where landleft is *the* tool. It gets most of the design effort.

### Rules
- **The map is the only colourful thing.** Everything around it stays in rosm's dark neutrals, so that a style's colours are
  judged correctly.
- **Colour means a state.** Blue: selected. Amber: not the normal state (past date, unpublished style, open to the
  network). Red: something failed. Nothing is coloured to decorate.
- **Text first, icons from Casing.** No illustration, no emoji, no gauges, no large "cards", no congratulation messages.
  Numbers are written out and aligned: `4,418 tiles`, not a progress ring.
- **Plain words.** "Open to my network", not "bind 0.0.0.0". The technical value is in the tooltip.
- **Silent when all is well.** No pop-up for a success: the status bar says it.
- **Never a dead end.** What cannot be fixed here offers "Edit in rosm" at the right place.
- rosm's behaviours are kept: docking, `Ctrl+K`, tooltips with shortcuts, zoom by steps on the pointer, right-drag to pan,
  no animation, about 0 % CPU when idle.

---

## 2. The parts of the window

Same frame as rosm: menu bar, toolbar, vertical mode palette on the left, map in the centre, docked panels, status bar.
Panels dock right, left or at the bottom, float, or leave for another screen.

### 2.1 Layouts *(new)*
Styling and looking after a world need different panels. Three layouts, switched at the right end of the toolbar or with
`Ctrl+1`, `Ctrl+2`, `Ctrl+3`:

| Layout | Panels open | For |
|---|---|---|
| **Watch** (at start) | World, Changesets, Problems | a second screen beside rosm |
| **Style** | Style, Rule, Palette, Saved views | working on the look |
| **History** | Changesets, Object, Timeline at the bottom | understanding and undoing |

A layout is only a set of open panels and their sizes: any panel can be opened in any of them, and each layout remembers
its changes. `F11` hides every panel, leaving the map and the status bar.

### 2.2 Menus

| Menu | Content |
|---|---|
| **File** | New World… · Open World… · Open Recent · Duplicate World… · Import… · Export… · Save Map as Image… · Close World · Exit |
| **Edit** | Undo · Redo · Copy Coordinates · Search… · Command Palette… · Preferences… |
| **View** | Zoom In / Out · Zoom to World · Go to Coordinates… · Follow Edits · Overlays ▸ · Layouts ▸ · Windows ▸ |
| **World** | World Properties… · Tag Dictionary… · Check for Problems · Restore Points… · New Restore Point… |
| **Style** | active style ▸ · New from This One… · Import… · Export… · Publish · Discard Changes · Open the Text File |
| **Server** | Start / Stop · Open to My Network · Connect an Editor… · Users… · Activity Log |
| **Help** | Keyboard Shortcuts · Performance Measurements · About |

Undo and Redo act on the **style and the dictionary**, the only things edited here. Map data are undone by changeset, in
History; the menu says "Undo: road width", never just "Undo".

**Help → Guide** says how to do the usual things, a page each, with the buttons that do them. It stays open beside the work.

### 2.3 Toolbar
Short, in this order: open world · server on/off · connect an editor ‖ undo · redo ‖ zoom to world · follow edits ‖ search ·
problems (with their number when there are any) ‖ export ‖ at the far right, active style and layouts.

### 2.4 Status bar
Fixed cells, like rosm's, so nothing jumps:

`lat` · `lon` · `zoom 14` · name under the pointer · **server** (`Running · 2 connected`) · **tiles** (`Up to date`,
`Drawing 12…`) · messages and running tasks.

Clicking the server cell opens the Server dialog; clicking a task shows its progress, time left and Cancel.

---

## 3. The map

It shows the very tiles others receive, drawn by the same engine (PLAN 3.3). While a tile is being redrawn the previous
one stays: no blank, no flicker.

### 3.1 Modes (left palette)

| Mode | Key | What it does |
|---|---|---|
| **Inspect** | `S` | Default. Click an object: its outline is highlighted and the Object panel describes it. `Alt`+click goes through the objects under the pointer, as in rosm. Dragging pans, since nothing here can be moved by accident. |
| **Style picker** | `I` | Click anything on the map: the Rule panel opens on the rule that draws it. The way into styling: nobody has to know that a canal is `waterway=canal`. |
| **Compare** *(new)* | `C` | A vertical line to drag across the map; each side shows something else (3.3). |
| **Zoom** | `Z` | Drag a rectangle to zoom into it. |
| **Measure** | `M` | Distances and areas in real metres, as in rosm. |
| **Area** | `A` | Draw a rectangle, then: Export this area, or Save it as an image. |

No drawing mode, on purpose. The palette ends with **Edit in rosm** (`E`): opens the visible area, or the selected
object, in the editor chosen in the preferences.

### 3.2 Follow edits *(new)*
When on, the map goes to each upload as it arrives and outlines what changed for a few seconds. With rosm on one screen and
landleft on the other, the result shows up by itself. Touching the map pauses it; a small "Resume" stays in the corner.

### 3.3 Compare *(new)*
One tool, one gesture, four uses:

| Left | Right | Answers |
|---|---|---|
| published style | my unpublished changes | "Is it really better?" |
| this style | another style | "Which one for this world?" |
| a past date | now | "What did we do this month?" |
| landleft's map | an XYZ source | "How far from the openstreetmap.org look?" |

### 3.4 Overlays
Drawn over the map, never in the tiles: scale bar (on by default) · tile grid with `z/x/y` · recent edits, tinted by
age · problems · bounds of the export area. All off except the first.

### 3.5 Search (`Ctrl+F`)
One field: names in the world, coordinates, `way 123`, `key=value`. Results list on the left, the map goes to the selected
one with the arrow keys, `Esc` comes back to the starting view.

---

## 4. Style tools

### 4.1 Working safely: draft and published *(new)*
Friends receive the tiles of this server, so a half-finished style must not reach them.
- Every change is a **draft**, visible at once in this window only.
- **Publish** makes it the served style; the tiles are redrawn as they are asked for.
- An amber "Unpublished changes" sits beside the style's name, with Compare, Publish and Discard.
- Each publication is kept: an older one can be looked at and taken back.

On a private world used alone, a preference publishes every change directly.

### 4.2 Style panel: the list of rules
What rosm's Layers panel is to data. Rules are grouped by subject (Water, Land, Buildings, Roads, Rail, Boundaries, Places,
Points of interest, Invented tags), in drawing order.

Each row: a sample **drawn by the real engine**, not an icon · name · zooms where it shows · an eye to hide it.

- Filter field, and **"Only what is on screen"**: the rules in use here, at this zoom. A long
  list becomes a short one.
- Drag to change the drawing order within a group. Duplicate, delete, reset to the original.
- Several rules selected: their common properties are edited together ("all roads 10 % thinner").
- Hovering a row outlines on the map what it draws.

### 4.3 Rule panel: one rule
Sections that fold, in the order they are drawn; absent effects take one line, "Add…".

| Section | Contains |
|---|---|
| **Applies to** | tag conditions, line / area / point, first and last zoom |
| **Fill** | colour, opacity, hatching, pattern |
| **Line** | colour, **width by zoom**, dashes, caps |
| **Outline** | colour, width, shadow |
| **Along the line** | repeated symbols, arrows, ticks, centre line |
| **Shore** | depth lines, their number and spacing |
| **Name** | which tag, font, size by zoom, colour, halo, spacing, capitals, along the line or in the middle |
| **Icon** | SVG from the library or a file, size, colour |

Three controls need care, because they are used all the time:
- **Width by zoom**: a small curve, zoom across, width up, with points to drag and a table to type in. Each point is in
  pixels or in **real metres**. The current zoom is marked on it.
- **Zoom strip**: under the rule, the same sample at zooms 6 to 18 side by side. Catches a road that becomes too thick at zoom 9
  without going there.
- **Colour**: the palette's colours first, then a picker with hex value and an eyedropper on the map. A line says when the
  text and its background are too close to be read.

### 4.4 Palette panel
The style's named colours (`sea`, `land`, `ink`, `road`…). Rules refer to them: changing `sea` changes the sea, lakes, rivers
and their names together. Shows how many rules use each; a colour typed in a rule can be turned into a named one.

It is the simple way to style: someone who opens only this panel can already give a world its own look.

### 4.5 Saved views panel *(new)*
A style is right when it holds in a dense town, on a coast, in the mountains and seen from far away. This panel keeps
places with their zoom, each with a small picture that follows the style. One look shows what a change broke elsewhere.
Four are suggested for a new world, found in its data: the densest place, a coast, a crossing of large roads, the whole
world. A click goes there.

### 4.6 Styles as files
A style is a readable text file, exchangeable without its world. "Open the Text File" uses the system's editor and the map
follows each save. An error keeps the last good style and gives the line in Problems.

---

## 5. The world's own tags

**Tag Dictionary** is a wide window, not a side panel: it is a table, opened now and then.
- Left, the tags by group, with the number of uses in the world. Filters: invented, changed from OSM, hidden, unused.
- Right, the entry: tag, name in each language, line / area / point, fields to fill in, **similar to**, first zoom, look
  (opens the Rule panel), description.
- **New tag** asks for three things only: the tag, its name, what it is similar to. The rest is optional.
- "Not in the dictionary" lists the tags found in the data and unknown here, each with *Add* and *It is a mistake for…*.
- A line recalls that editors see the changes when they reload the presets, with the address to copy.

---

## 6. Looking after the world

### 6.1 World panel
Name, starts as ocean / land, size of the file, number of objects, last change. **World Properties** adds the limits,
the licence and credit shown with the tiles, and the default view.

### 6.2 Problems panel
Same look and gestures as rosm's Validation. Groups with their number; a click goes there; "Edit in rosm" on each.

| Group | Offers |
|---|---|
| Open coastline | shows both loose ends and the distance between them |
| Broken area (multipolygon) | shows the gap |
| Tags not in the dictionary | opens the dictionary on them |
| Style error | the line in the file |

Checked after each upload, on what it touched. A group can be ignored.

### 6.3 Object panel
What was clicked in Inspect mode, **read only**: tags, number and version, last change (who, when, which changeset), length or
area, "Drawn by: *Residential road*" (opens the rule), its earlier versions with what changed in each.
Buttons: Edit in rosm · Edit in JOSM · Copy Link.

### 6.4 Changesets panel
One row per upload: time, author, comment, objects created / modified / deleted. Hovering outlines it on the map; a click goes there
and shows each object in the colour of what happened to it. **Undo This Changeset…** lists first what will change and which
objects were edited since.

### 6.5 Timeline panel
Docked at the bottom. A date axis with a mark for each changeset and a flag for each restore point. Dragging the cursor shows
the map as it was. While a past date is shown, the map has an amber edge and the status bar says
`Viewing 14 December 2026, 18:20`, with **Back to Now**. Editors keep receiving the present.

---

## 7. Server and people

### 7.1 Server
A dialog, as in the mock-ups, opened from the menu or the status bar: it is looked at now and then.

On or off · address with a copy button · **who can reach it**: this computer, my network, or the internet (amber when open) · editors
connected now, and what they last did. The Activity Log, for those who want it, lists the requests.

The address shown is the one to give: 127.0.0.1, that of this computer on its network, or that of the router on the internet, with the
nearer ones below. For the internet, landleft asks the router to open the port (UPnP), renews it, and closes it with the server; when
the router does not, it says why. Over the internet, only OAuth 2.0 logs in: neither plain passwords nor personal addresses. Changing who can reach the server says that the address has changed, there and in Connect an Editor.

### 7.2 Connect an Editor
A dialog with one page per program, each a short list of steps with values to copy and a **Test** that waits for the first
request and confirms it:
- **rosm**: one button;
- **JOSM**: address, login by OAuth 2.0, where the expert-mode option is, presets, background map;
- **other programs**: addresses of the tiles, style and presets.

### 7.3 Users
A window with a table: name, role (owner, editor, viewer), last visit. Add, change the role, new password, disable. An
account is disabled rather than deleted, so that history keeps its author.

---

## 8. Taking things out

### 8.1 Export
One dialog, three questions: what (tiles, vector tiles, OSM data) · where (world, visible area, drawn area) · for what
(folder, MBTiles, PMTiles, PBF). Before starting, it gives the number of tiles and an estimate of size and time, updated as the
zooms change. It then runs as a task; the window stays usable.
For PBF: keep invented tags or translate them, orient coastlines, with or without history.

### 8.2 Save Map as Image *(new)*
Most geofiction is shown as a picture. Visible or drawn area, size in pixels or for print (A4 at 300 dpi), zoom of the
detail, optional scale bar, title and credit. Drawn by the engine at full size, not a screenshot.

---

## 9. Preferences
Language · editor to open (rosm or JOSM) · start the server with the world · when the window closes: stop, or **keep serving in
the notification area** *(new)* · publish style changes directly · map drawing: processor / graphics card · tile cache size and
place · shortcuts.

## 10. Moments that need an answer

| Situation | What the window does |
|---|---|
| No world open | rosm's welcome card: new, open, import, recent worlds |
| World still empty | the map shows the sea or the land; one line, "Nothing here yet", and Connect an Editor |
| Import running | a task in the status bar, the map fills as it goes; the server waits for the end |
| Port already used | proposes the next free one, explains that editors must follow |
| World open in another landleft | opens read only and says so |
| Disk full | uploads are refused with a clear message to the editor; nothing is half written |
| Closing with people connected | says who, asks once |

---

## 11. Shortcuts
Same keys as rosm where the action is the same.

| Key | Action | Key | Action |
|---|---|---|---|
| `Ctrl+K` | command palette | `S` | Inspect |
| `Ctrl+F` | search | `I` | Style picker |
| `Ctrl+N` / `Ctrl+O` | new / open world | `C` | Compare |
| `Ctrl+Z` / `Ctrl+Y` | undo / redo (style, dictionary) | `Z` | Zoom |
| `Ctrl+1`, `2`, `3` | layouts | `M` | Measure |
| `Ctrl+H` | history of the object | `A` | Area |
| `F11` | map alone | `E` | Edit in rosm |
| `+` / `-` / `1` | zoom in / out / to the world | `F` | Follow edits |
| `F1` | shortcuts | `F12` | performance measurements |

---

## 12. Left out on purpose
- **Editing the map**: rosm does it. Even "just moving a point" would need selection, undo and conflicts again.
- **A dashboard** with charts and counters: nobody opens this program to read statistics.
- **3D view**: rosm has it.
- **Comments, chat, likes**: the group already talks elsewhere.
- **A web version of this window**: the web gets a page to look at the map, no more.

## 13. When each tool arrives
See [ROADMAP.md](ROADMAP.md): each block names its tools and the mock-up it must match.

## 14. To decide
1. **Closing the window**: stop the server, or stay in the notification area? Proposed: ask the first time, then remember.
2. **Draft and publish**: worth it for a small group? Proposed: yes, with the direct mode for a world used alone.
3. **Layouts**: three fixed ones, or also the user's own? Proposed: three, until someone asks.
4. **Light theme** for the window: rosm has none. Proposed: none either, both together the day one is made.
