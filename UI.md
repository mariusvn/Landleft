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
Styling and looking after a world need different panels. Four layouts, switched at the right end of the toolbar or with
`Ctrl+1` to `Ctrl+4`:

| Layout | Panels open | For |
|---|---|---|
| **Watch** (at start) | World, Changesets, Problems | a second screen beside rosm |
| **Style** | Style, Rule, Palette, Saved views | working on the look |
| **History** | Changesets, Object, Timeline at the bottom | understanding and undoing |
| **Lore** | Lore, Note, Chronicle at the bottom | writing what the map cannot say (section 15) |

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

Undo and Redo act on the **style, the dictionary and the lore**, the only things edited here. Map data are undone by changeset, in
History; the menu says "Undo: road width", never just "Undo".

A world also opens when its file is double-clicked, dropped on the window or, on macOS, dropped on the icon of the Dock. The window comes
back if it was hidden or minimised, and asks the same questions before leaving the world it shows.

**Help → Guide** says how to do the usual things, a page each, with the buttons that do them. It stays open beside the work.

### 2.3 Toolbar
Short, in this order: open world · server on/off · connect an editor ‖ undo · redo ‖ zoom to world · follow edits ‖ search ·
problems (with their number when there are any) ‖ export ‖ at the far right, the connection light when others may be there
(16.3), active style and layouts.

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
| **Scale Helper** | `R` | The real map beside the world, at the same scale (3.6). |
| **Zoom** | `Z` | Drag a rectangle to zoom into it. |
| **Measure** | `M` | Distances and areas in real metres, as in rosm. |
| **Area** | `A` | Draw a rectangle, then: Export this area, or Save it as an image. |
| **New Note** *(new)* | `L` | Click where a note of the lore goes, then give its name and its type (15.1). |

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

### 3.6 Scale Helper
To know how large to draw: the world on the left, openstreetmap.org on the right, at the same scale in real metres.
- Each side is dragged on its own; zooming either one zooms both.
- The web map enlarges what is far from the equator. The real map makes up for it, so its zoom changes a little when a side goes north
  or south. The scale is exact at the centre of each side.
- The real map starts on Paris, and stays where it was left until the program closes. `Esc` leaves.
- Nothing is asked of openstreetmap.org before the mode is chosen. Its tiles are kept a week on the disk, as it asks.

---

## 4. Style tools

### 4.1 Working safely: draft and published *(new)*
Friends receive the tiles of this server, so a half-finished style must not reach them.
- Every change is a **draft**, which the friends who receive the tiles do not see (16.5: whoever works on this world with you does).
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

**Icons from a file.** *From a File…*, above the list of icons, takes SVG files, several at once; dropping them on the window while a rule is
open does the same. The first one is chosen as soon as it is there.
- They belong to the world: all its styles can use them, everybody who has it open finds them, first in the list. They are named after their
  file, `my/old-mill`.
- What a name draws never changes. The same drawing again gives the same icon; another one from a file of the same name is `my/old-mill-2`.
- A world keeps what the map draws of a file: outlines and plain colours. A gradient becomes one colour in between; texts,
  photographs, masks and filters are left out. A file is refused, with the reason, if nothing is left to draw, if it is over 256 KB or too
  detailed.
- In the effect Icon, one of the world is drawn with its own colours. One of the program has none: it is grey until another colour is chosen,
  which stays from one to the next. As a pattern or along a line, both take the colour of the rule.
- One that no draft and no publication uses can be removed from the list. Otherwise the message names a style that uses it.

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

The icons of the world that a style uses are at the end of its file, each as an SVG text between `drawing my/old-mill` and `end drawing`.
Importing it brings them along, under another name if this world has a different drawing of that name. A drawing changed in the text editor
becomes a new icon, and the text gets its name.

---

## 5. The world's own tags

**Tag Dictionary** is a wide window, not a side panel: it is a table, opened now and then.
- Left, the tags by group, with the number of uses in the world. Filters: invented, changed from OSM, hidden, unused.
- Right, the entry: tag, name in each language, line / area / point, fields to fill in, **similar to**, first zoom, look
  (opens the Rule panel), description.
- **New tag** asks for three things only: the tag, its name, what it is similar to. The rest is optional.
- "Not in the dictionary" lists the tags found in the data and unknown here, each with *Add* and *It is a mistake for…*.
- **What is typed is kept at once, but nothing follows it** until **Apply**: the map, the editors and Problems still have the dictionary
  that was applied last. The window says in amber that something is left to apply, also after the world was closed and opened again.
- **Apply** makes it the world's in one change. In a large world the map may be prepared again for half a minute, during which uploads wait:
  the window goes on working and says how far it is. **Cancel**, beside it, leaves the map, the history and the editors as they were, and what
  is typed is still to be applied; so does closing the world. **Discard Changes** goes back to what is applied; `Ctrl+Z` takes it back.
- *It is a mistake for…* does not wait for Apply: it is a changeset like any other, and needs the right Map.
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
the router does not, it says why. Editors log in with OAuth 2.0 only; personal addresses do not work over the internet. Changing who can reach the server says that the address has changed, there and in Connect an Editor.

### 7.2 Connect an Editor
A dialog with one page per program, each a short list of steps with values to copy and a **Test** that waits for the first
request and confirms it:
- **rosm**: one button;
- **JOSM**: address, login by OAuth 2.0, where the expert-mode option is, presets, background map;
- **other programs**: addresses of the tiles, of the usual style for MapLibre, of the vector tiles (with all the tags, or in the
  Shortbread schema) and of the presets.

### 7.3 Users
A window with a table: name, role (owner or member), a column for each of the four rights (16.2), last visit. The rights of a member are
ticked there; those of an owner are all ticked, and cannot be changed. Under it: Add, then for the chosen account its role, a new password,
disable. An account is disabled rather than deleted, so that history keeps its author.

---

## 8. Taking things out

### 8.1 Export
One dialog, three questions: what (tiles, vector tiles with all the tags or in the Shortbread schema, OSM data) · where (world, visible area, drawn area) · for what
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
| World open in another landleft | is not opened a second time, and says so; joining it comes with 16.1 |
| Disk full | uploads are refused with a clear message to the editor; nothing is half written |
| Closing with people connected | says who, asks once |
| Leaving with words that cannot be written in the world file | they are written at once; if that fails, a dialog gives them back: try again, copy, save as a file, close anyway |
| World file that nobody may write | opens to be looked at; what one writes all the same cannot be saved, and the window says why |

---

## 11. Shortcuts
Same keys as rosm where the action is the same.

| Key | Action | Key | Action |
|---|---|---|---|
| `Ctrl+K` | command palette | `S` | Inspect |
| `Ctrl+F` | search | `I` | Style picker |
| `Ctrl+N` / `Ctrl+O` | new / open world | `C` | Compare |
| `Ctrl+Z` / `Ctrl+Y` | undo / redo (style, dictionary, lore) | `Z` | Zoom |
| `Ctrl+1`, `2`, `3`, `4` | layouts | `M` | Measure |
| `Ctrl+H` | history of the object | `A` | Area |
| `F11` | map alone | `E` | Edit in rosm |
| `+` / `-` / `1` | zoom in / out / to the world | `F` | Follow edits |
| `F1` | shortcuts | `L` | New Note |
| `F12` | performance measurements | `R` | Scale Helper |

On a Mac, `Ctrl` is `Cmd`, and what macOS keeps or hides behind `fn` has other keys: `Cmd+Shift+H` for the history of the object
(`Cmd+H` hides the program), `Cmd+B` for the map alone, `Cmd+?` for the shortcuts, and `Cmd+,` for the preferences. Quit, in the
menu or with `Cmd+Q`, asks what Exit asks. `Ctrl+1` to `Ctrl+4` are the same keys on a French keyboard, without Shift.

**Trackpad**, as in rosm: two fingers move the map, a pinch or `Cmd` with two fingers zooms continuously (a mouse wheel keeps its
steps), and on macOS a double tap with two fingers shows one level closer. On the axis of the Timeline and of the Chronicle, two
fingers sideways move along and a pinch looks closer.

---

## 12. Left out on purpose
- **Editing the map**: rosm does it. Even "just moving a point" would need selection, undo and conflicts again. Notes of the lore
  (section 15) are not map data.
- **A dashboard** with charts and counters: nobody opens this program to read statistics.
- **3D view**: rosm has it.
- **Comments, chat, likes**: the group already talks elsewhere.
- **A web version of this window**: the web gets a page to look at the map and the one to log in, no more. Friends join with
  landleft itself (section 16).

## 13. When each tool arrives
See [ROADMAP.md](ROADMAP.md): each block names its tools and the mock-up it must match.

## 14. To decide
1. **Closing the window**: stop the server, or stay in the notification area? Proposed: ask the first time, then remember.
2. **Draft and publish**: worth it for a small group? Proposed: yes, with the direct mode for a world used alone.
3. **Layouts**: three fixed ones, or also the user's own? Proposed: three, until someone asks.
4. **Light theme** for the window: rosm has none. Proposed: none either, both together the day one is made.

---

## 15. Lore *(new)*

What the map cannot say: why the town is there, who built the bridge, what burnt in 1640. It is written beside the map, by
everybody who may.

### 15.1 The Lore tab
A fourth tab at the top right, after Watch, Style and History (`Ctrl+4`). It is a layout like the others:

| Where | What |
|---|---|
| Left | the list: **The World** first, then the notes by type, with a field to filter them |
| Centre | the map, with the notes on it |
| Right | what is chosen: a note, or The World |
| Bottom | the Chronicle (15.5) |

- On the map, a note is a small plate with the icon of its type, centred on its spot, and its name to the right from close enough. Where two
  names would cover each other, one stays an icon; the chosen note always has its name. A click opens it.
- **New Note** (`L`) is the last mode of the left palette, and a button under the list. A click on the map then asks for its name and its type.
  Dragging a note moves it; `Ctrl+Z` puts it back.
- In the other tabs notes are hidden, unless the overlay **Lore** is on (3.4). They are never in the tiles, nor in rosm.
- Types differ by their icon, not by their colour: colour keeps meaning a state (section 1).

### 15.2 A note
A type, a name, a spot on the map, then two parts: its **properties** and its **documents**.

The type decides which properties are offered. All may stay empty; an empty one is a grey line, never a warning.

| Type | Properties |
|---|---|
| **Country or region** | capital · government · languages · currency · population · founded · name of its people |
| **Town** | status (capital, county town, port…) · population · founded · part of · name of its people · **why it is there** |
| **Village** | population · founded · part of · lives from · **why it is there** |
| **District** | town · built from, to · character |
| **Building or monument** | use · built · architect · state (standing, ruined, gone) |
| **Road or railway** | from · to · opened · closed · run by |
| **Nature** (river, mountain, forest…) | kind · height or length · origin of its name |
| **Event** | from · to · **effect on the map** |
| **Other** | none |

- A property is a text, a number, a year, a choice or a **link** to another note: "part of: *Vallmoure*" goes there with a click, and that
  note lists what is linked to it, under **Linked here**, with the property that does it.
- **Add a Property** puts one more on this note, with a name and a text.
- Changing the type keeps what was typed: what the new type does not have stays below, as added properties.

### 15.3 Documents
Under its properties, a note holds as many documents as wanted: "History", "Economy", "To draw"… **Add**, rename, reorder by dragging,
remove. A new note has none.

- A document opens in the place of the note, in the same panel, with an arrow to go back. In the list, each says who wrote in it last, and its date.
- A document is Markdown. **Read** shows its titles, lists, tables and bold; **Write** is the plain text, its signs in grey,
  its titles and links standing out. Without the right Lore, there is only Read.
- **Open Large** gives it the place of the map, to write at length. `Esc` brings the map back.
- It may have a **date**, written as one likes ("around 1280", "Year 3 of the Bridge"), with a year beside it to sort by.
- `[[Old Bridge]]` leads to the note, or the document of The World, of that name. Links to the web ask before they open; pictures from the
  web are not fetched.
- **Import** takes `.md` files, also dropped on the panel; **Export** gives them back: one, those of a note, or all of the world in folders.
- **Versions** lists who wrote and when, one line for a sitting; an older one can be looked at and taken back.
- Removing a document or a note asks nothing: the status bar says it, with Undo. **Removed**, at the end of the list, holds them all.

### 15.4 The World
The first line of the list. It has no spot and no type, only documents: the general lore of the map, such as peoples, languages, religions,
the great dates, the rules the group gives itself to draw. They work like those of a note.

### 15.5 Chronicle
Docked at the bottom, like the Timeline: Event notes and dated documents, those of The World included, on one axis of years, longer things as
bars. A click opens the thing and goes to its spot. What has no year is not on it.

- An event is a full mark, a document a hollow one. The document of a note says of which one: "Old Bridge: The building".
- The wheel or a pinch looks closer, the right button or two fingers move along, as in the Timeline. What finds no room for its name
  keeps its mark, and says it under the pointer.

The **Timeline** is about the real days on which the map was drawn, the **Chronicle** about the years of the world. They never share an axis.

### 15.6 Search
`Ctrl+F` also finds notes, their properties and the words of documents.

---

## 16. Several people on one world *(new)*

Whoever opens a world on their computer is its **host**; the others are **guests**. All have the same window. What is edited in
landleft shows in every window while it is being changed.

### 16.1 Inviting and joining
- **The host** opens the server to the network or the internet and gives its address, as today for rosm. Each guest has an account, made
  in Users.
- **File → Join a World…**: paste the address. The browser opens to log in, once; then the world opens. It comes back among the recent
  worlds, with the name of its host.
- A world already open in another landleft of the same computer is joined too, instead of being opened twice. The server of the
  first must be running; otherwise the second says so.

### 16.2 What each one may do

In **Users**, an account is an **owner**, who may do everything, or a **member** with four boxes to tick:

| | Allows |
|---|---|
| **Map** | uploading from rosm and JOSM |
| **Lore** | writing notes and documents |
| **Styles** | styles, dictionary, saved views |
| **History** | undoing a changeset, restore points |

Everybody may look at everything and change their own password. A new member has Map and Lore ticked; without any tick, one only looks.
A tick applies at once, also to somebody who is there. World Properties are for owners; Users and the server too, on the host's computer only.

What one may not do is greyed out and its tooltip says why ("Ask *owner* for the right Styles"). What only makes sense on the host's
computer (users, server, notification area, export of the whole world) is not shown to guests.

Without the right Styles, the Style, Rule and Palette panels still show everything, greyed out where it would be changed, and the style picker
works. Which style a window shows is its own choice, and needs no right.

**Server → Change My Password…**: the old one, the new one twice. Every other program of this person, rosm and JOSM included, asks to log
in again; the dialog says so before. Whoever forgot theirs asks the owner, who gives a new one in Users.

### 16.3 The connection, and who is there
A **connection light** in the toolbar, at the far right, before the active style. It is there for a guest, and for a host whose world is open
to others; someone alone does not have it.

| It shows | When |
|---|---|
| the icon and how many others are there, in the grey of the others | all is well |
| amber, `Slow` | answers take more than 300 ms, or a change waits to be sent for more than a second |
| amber, `Reconnecting…` | an interruption (16.6), landleft tries again by itself |
| red, `Disconnected` | it gave up, or was refused: the click says why and what to do |

A click opens: the host, the delay in milliseconds, changes that wait to be sent, **who is there** with their names, **Reconnect Now** when
something is wrong, **Leave**. A host sees each guest with their delay instead, and buttons to Server and Users.

The cursors of others show in one place only: **the text of a document being written**, with their name. Not on the map, nor in the lists or
the styles. No chat, no sound. They are all of the same light grey, since the name tells who it is; it goes away three seconds after the last
letter, for it covers the line above, and comes back under the pointer.

### 16.4 Live
- **A document**: letters appear as they are typed, for everybody. **A note**: its properties and its spot too.
- **A style**: a slider, a colour, a rule that moves: the others see it move, and the map follows, drawn by the host,
  for those who look at that draft.
- **The dictionary**: what is typed shows to the others, and **Apply** makes it the world's, since the map may be drawn again for long. It
  applies what the window shows, whoever typed it; the others see who applies and how far it is. Two people who write in two places of the
  same entry both keep what they wrote.
- **What makes uploads wait** for more than a second (applying the dictionary, correcting a tag everywhere, undoing) is told in everybody's
  status bar, with the name of whoever does it. They can cancel it there, and so can the host's window; a guest cannot cancel what somebody
  else does. A line that is cut cancels nothing; closing the world or the window does.
- **World Properties** only writes what was changed in the dialog.
- **Saved views**: each one added, renamed or removed is a change of its own. Two people who add one at the same moment both find it.
- **Undo** takes back one's own changes, never those of somebody else.
- On the same setting at the same instant, the last one wins, in every window.

### 16.5 One draft for each style
A style has one draft, which everybody works on. **Publish** gives all of it to the friends who look at the map, as today; if somebody else
has changed it since the last publication, the button says who first. So do **Discard** and **Take Back a Publication**, which take their changes
away too. Changes that are published without being asked (4.1) wait for a click as long as somebody else's are among them.
To try things alone: **New from This One…**.

**The text file** (4.6) follows what its own window changes, not the others: an editor would write over it. A save only changes what it says
anew, so that nobody loses anything.

**Copy Draft Address**, in the Style menu, gives the tiles of the draft (`/tiles/atlas/draft/{z}/{x}/{y}.png`), to have it as a
background in rosm or JOSM. They ask who one is, like the rest of a private world.

### 16.6 When the connection is bad
Two cases, never mixed up: a **slow** line, on which one goes on working, and an **interruption**, which stops the work at once. Nobody works
on something that could be lost.

**Slow.** Nothing stops. What one types still shows at once; texts and changes go first, pictures after: the map keeps what it has, enlarged if
need be, and sharpens from the centre outwards. Of a slider moved by somebody else, one sees fewer steps. The light turns amber, and after 10 s
the status bar says "The connection to *host* is slow. Changes may take a moment to reach the others."

**Interruption**: the line is closed and does not come back at the first try, or nothing came from the host for 5 s. A **dialog** opens over
the window, and nothing can be changed any more:

> **Connection to *host* lost**
> landleft is trying again… Nothing you wrote is lost: 2 changes will be sent as soon as the line is back.
> **Reconnect Now** · **Read Only** · **Leave…**

- **Back**: the dialog closes by itself, at the same place, with the same things open. What waited is sent and merged with what the others did;
  the status bar says "Connected again, everything was sent."
- **Read Only** closes the dialog to look at the map and read. Everything that changes something is greyed out, and an amber band over the
  map says why, until the line is back.
- **Leave…** with changes that were not sent shows them first, to be copied or saved as a file.
- **It will not come back by itself**: the dialog says why and what to do. The host closed the world, the account was disabled, the versions differ.
- landleft behind other windows: its button in the taskbar asks for attention, once.

**The host** goes on working when the network is gone, since the world is on their computer: no dialog, but an amber band, "Nobody can reach this
world any more", with the reason (no network, port closed by the router). A guest who comes or goes is only a line in the status bar.

If the host was restarted meanwhile and what waited cannot be merged, it is shown, to be copied or saved. That dialog has no ×: its last button
is **Discard**, then **Close** once everything was copied or saved.

If host and guest have different versions of landleft, Join says which one must be updated.

### 16.7 To decide
1. **The four ticks**: enough, or too many? Proposed: these four.
2. **Who sees drafts**: everybody who is logged in, or only those with Styles? Proposed: everybody.
3. **Types of notes**: the list of 15.2, or also the world's own? Proposed: the list; a property can be added to any note.
4. **Uploading from rosm with a landleft guest**: through the address, as today, without going through the guest's window. Proposed: yes.
