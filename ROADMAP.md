# landleft: order of work and critical path

What to build, in which order, and what holds up everything else. The reasons are in [PLAN.md](PLAN.md), the tools in
[UI.md](UI.md), the look in the
[mock-ups](https://claude.ai/artifact/EXXSjLsiDsfH4MWmTGx382) (Watch, Style, History, Compare, Tag Dictionary, Welcome, World
still empty, Dialogs).

**Sizes** compare blocks with each other: 1 small, 2 medium, 3 large. They are estimates, not days.
**Slack** is how much a block can slip, in the same unit, before it delays the first release.

---

## 1. The critical path

```mermaid
flowchart LR
  F1[F1 repository] --> S1[S1 world file] --> S2[S2 import] --> D1[D1 shapes] --> D3[D3 tiles] --> D6[D6 live updates] --> H1[H1 map at a date] --> H2[H2 timeline] --> L1[L1 release]
```

Nine blocks, 21 of the 82 units of work. Any delay there delays the release; anywhere else there is some room.

**What it says:**
1. **The spine is the data: world file → shapes → tiles.** Almost two thirds of the path are done when the map updates by itself.
2. **The window is not what holds us up.** Its frame has 7 units of slack. It is tempting to start there because it shows; it
   must not take the place of S1.
3. **The style tools are right behind**: D4 → W2 → Y3 has 1 unit of slack, Y2 has 2. A small delay on the spine's
   neighbours moves the critical path onto them.
4. **Leaving the time machine out of the first release would gain almost nothing** (1 unit): the style tools would then be
   last. What must not wait is storing the dates (section 2).

The parts with the most risk were tried in stage 0: storage, drawing, low zooms. What is still unproven on the path is
D6, keeping the shapes right after each upload, and H1.

---

## 2. To settle before S1

The mock-ups show things the world file must hold from its first version. Added later, each means converting every existing
world.

| The mock-up shows | So the world file or the engine needs, from the start |
|---|---|
| Timeline, Compare with a past date, object versions | **dates on shapes** ("valid from, until"), not only on OSM objects |
| Dictionary: "Uses: 114,341", tags not in the dictionary | a **count per tag**, kept up to date by each upload; counting on demand would read the whole world |
| Changesets: `+3 ~2 -0`, outline on the map | the three counts and the **area** stored with each changeset |
| "Unpublished changes", Compare, Saved views | one drawing function taking **style revision + date + place**; the tile cache uses the same three as its key |
| Publish, take back an older style | style revisions and the dictionary **inside the world file** |
| Inspect, highlighted roads, "Drawn by: Buildings" | each shape keeps its **object's number**; the rule is found again by the same function as when drawing |

**How S1 settles it** (`crates/store`): each upload is a numbered **revision**, and everything that lasts is dated with these numbers,
never with the clock. Object versions, tag counts, changeset counts and areas are in the file from the first version. The tables
of shapes, styles and dictionary are added by their own blocks (D1, Y1, Y6), before any release: adding a table converts nothing.

Two decisions the mock-ups brought up:

- **Font.** Settled: landleft ships Noto Sans and Noto Serif, so that a map looks the same on every computer. Alphabets they
  lack (Arabic, Hebrew, Chinese...) still come from the system's fonts.
- **JOSM on a private world.** The dialog proposes a login by password, but JOSM then **downloads without identifying
  itself** (PLAN 3.2). The server takes a personal address containing a key, `http://…/k/<key>/api`, which Connect an Editor
  will give. To try with a real JOSM before drawing the dialog.

---

## 3. The blocks

### Foundations
| Id | Block | Size | Needs | Slack | Done when |
|---|---|---|---|---|---|
| **F1** | Repository: git, workspace, CI on three systems, licence, `VERSION`; reference pictures of the mock-ups | 1 | – | **0** | CI is green on an empty program |
| F2 | **Casing `ui`**: docked panels, toolbar button, status bar cells, shortcuts file, command palette | 3 | – | 7 | a demo window docks, detaches and reopens its panels |
| F3 | Frame: menus, toolbar, mode palette, three layouts, status bar, welcome card, French; `--screenshot` and `--script` as in rosm | 2 | F1 F2 | 7 | Welcome and the empty window match the mock-ups |

**Built on 2026-12-22**, and merged. What later blocks bring is greyed out, and its panels say so.

F2 existed in rosm, written for its own `App` type. It is rewritten in Casing for any program. **rosm moves onto it later**, in its
own time: nothing here waits for that.

### Data
| Id | Block | Size | Needs | Slack | Done when |
|---|---|---|---|---|---|
| **S1** | World file: create, open, current and old versions, everything in section 2 | 3 | F1 | **0** | section 2 is covered by tests |
| **S2** | Import `.osm` and `.pbf` | 2 | S1 | **0** | Languedoc in under 2 minutes, memory bounded |
| S3 | Upload in one transaction: placeholders, versions, conflicts, history | 3 | S1 | 4 | a refused upload leaves no trace |

**S1, S2 and S3 are built** (2026-12-22). Languedoc is imported in about 70 seconds with 500 MB of memory; 10,000 changes take 35 ms.

### Server
| Id | Block | Size | Needs | Slack | Done when |
|---|---|---|---|---|---|
| A1 | Reading: capabilities, `map`, objects, relations | 2 | S1 | 6 | rosm downloads a town |
| A2 | Changesets, upload, history, exact error sentences | 2 | A1 S3 | 5 | rosm uploads, conflicts included |
| A3 | Login: password, OAuth for rosm, personal address | 2 | A1 | 6 | JOSM reads and writes a private world |
| A4 | Compatibility tests with Casing's `api`, then a real JOSM session | 2 | A2 A3 | 5 | the traps listed in PLAN 3.2 each have a test |
| R1 | **rosm**: choose a private server, its limits, "Connect" from landleft | 1 | – | 17 | one click connects rosm |

**A1 to A4 are built** (2026-12-22), but for the real JOSM session. The real rosm window logged in, downloaded a town, uploaded a new way,
and a second one found it. To try it: `landleft import town.landleft extract.osm`, then `landleft serve town.landleft`.

**R1 is built** and merged (2026-12-22): Preferences → Connection → Private
server. Data stays tied to the world it came from (`Landleft-World`, sent with every answer), so two worlds served in turn at one
address are never mixed. The button of landleft that calls rosm is Server → Connect an Editor.

### Map
| Id | Block | Size | Needs | Slack | Done when |
|---|---|---|---|---|---|
| **D1** | Shapes by zoom, first zoom read from the dictionary's table, areas assembled | 3 | S2 | **0** | the trial's results, from the world file |
| D2 | Drawing: style file, drawing list, names, icons, blocks of 8×8 | 3 | F1 | 5 | Atlas and Old chart as in the trials, on three systems |
| **D3** | Tiles: cache, stale areas, `/tiles/….png` | 2 | D1 D2 | **0** | a browser shows the world |
| D4 | Map in the window: tiles kept until replaced, zoom, pan, scale | 2 | F3 D3 | 1 | Languedoc moves without a stutter |
| D5 | Land and sea, open coastlines | 2 | D1 | 6 | a broken coastline is reported and floods nothing |
| **D6** | Live: upload → shapes → stale tiles → new image, tag counts | 2 | S3 D3 | **0** | the change shows by itself; after 1,000 random uploads the shapes equal a full rebuild |

**D1 to D6 are built** (2026-12-22). `landleft serve town.landleft` shows the world at `http://127.0.0.1:8080/`, with
`--style chart`, `night` or a style file. After 1,000 random uploads over HTTP, coastlines and block edges included, every tile
served is the one that would be drawn from nothing (`crates/server/tests/live.rs`; twenty other worlds with `--ignored`). Still to
do for D2: look at the pictures on macOS and Linux.

D5 lists the open coastlines, and W3 shows them. An extract whose coast is cut at its edge starts as land: its sea is not filled.

Shapes live in `store`, not in `map`: they change in the same transaction as the objects, so the map can never be out of step
with the data. `map` only draws them.

### Window
| Id | Block | Size | Needs | Slack | Mock-up |
|---|---|---|---|---|---|
| W1 | World, Changesets, New World, Server, Connect an Editor | 2 | F3 A2 | 5 | Watch, Dialogs |
| W2 | Inspect, Object panel, outlines over the map | 2 | D4 | 1 | History |
| W3 | Problems | 1 | D4 D5 Y6 | 4 | Watch |
| W4 | Search, Follow edits, Measure, Edit in rosm | 2 | W2 D6 | 1 | Watch |

### Style and tags
| Id | Block | Size | Needs | Slack | Mock-up |
|---|---|---|---|---|---|
| Y1 | Editable style: rules, undo, draft, publish, text file | 3 | D2 | 8 | – |
| Y2 | Rule panel: width curve, colours, zoom strip, live drawing | 3 | Y1 D4 | 2 | Style |
| Y3 | Style panel: samples, "Only what is on screen", style picker | 2 | Y1 W2 | 1 | Style |
| Y4 | Palette | 1 | Y1 F3 | 10 | Style |
| Y5 | Saved views | 1 | Y1 D4 | 7 | Style |
| Y6 | Dictionary: window, "Similar to", `/presets.xml`, unknown tags | 3 | D1 F3 | 6 | Tag Dictionary |
| Y7 | Compare | 1 | Y1 D4 | 7 | Compare |
| Y8 | Graphics card option | 1 | Y2 | 4 | – |

### History, exports, group
| Id | Block | Size | Needs | Slack | Mock-up |
|---|---|---|---|---|---|
| **H1** | The map and objects at any date | 3 | D6 | **0** | History |
| **H2** | Timeline, versions, "Back to Now" | 2 | H1 W2 | **0** | History |
| H3 | Undo a changeset, restore points | 2 | A2 W1 | 5 | Dialogs |
| E1 | Export of tiles: folder, MBTiles, PMTiles, estimate, task | 2 | D3 F3 | 3 | Dialogs |
| E2 | Export PBF: translate tags, orient coastlines, history | 2 | S2 Y6 | 10 | Dialogs |
| E3 | Vector tiles | 2 | D3 Y6 | 7 | – |
| E4 | Save Map as Image | 1 | D4 | 7 | Dialogs |
| G1 | Users and roles | 2 | A3 F3 | 6 | Dialogs |
| G2 | Open to my network, activity log, keep serving when closed | 2 | G1 W1 | 5 | Dialogs |
| G3 | Command line, HTTPS | 2 | A4 E1 | 3 | – |
| **L1** | Installers, help, last corrections with real users | 3 | all but Y5 Y7 Y8 E3 E4 | **0** | all |

**H1 is built** (2026-12-22). On Languedoc, after 10,000 nodes moved: a past block takes 0.15 to 0.36 s at zooms 9 to 16, no more
than a present one, and coming back is immediate.

---

## 4. The order

Five milestones. Each gives something to use, and is approved before the next. In each, the spine goes first.

| | Milestone | Blocks, in order | What you can do |
|---|---|---|---|
| **M1** | **Visible** | F1 **S1 S2 D1** · D2 · **D3** · F2 F3 D4 | import Languedoc and look at it in landleft |
| **M2** | **Alive** | S3 · A1 A2 A3 A4 · **D6** · W1 · D5 W2 · R1 | map in rosm on one screen, see it appear on the other |
| **M3** | **Yours** | Y1 Y2 Y3 Y4 · Y6 · W3 W4 · Y5 Y7 | invent a tag, draw it your way, share it with rosm |
| **M4** | **Safe** | **H1 H2** · H3 · E1 E2 E4 | go back, undo, take everything out |
| **M5** | **Shared** | G1 G2 G3 · E3 Y8 · **L1** | friends join; a non-developer installs it |

M1 before M2, although storing uploads would be useful sooner: M1 carries five of the nine critical blocks, and D6 needs both.

**M2 is the turning point**: from there landleft replaces the Docker stack and can be used every day, bugs included. It should be
used for real mapping from that day, on a copy of the world.

### The five tracks
How everything but L1 was built, on 2026-12-22. The critical path is Y1 → Y2 → Y7 → Y8: Y7 and Y8 both change how the map is drawn.

| Track | Blocks, in order | Waits for |
|---|---|---|
| **Style** | Y1 Y2 Y7 Y8 | – |
| **Window** | W1 H3 Y3 Y5 | Y3: Y1 W2 · Y5: Y1 |
| **Objects** | W2 H2 W4 Y4 W3 | Y4: Y1 · W3: Y6 |
| **Data** | Y6 E2 E3 E4 | E2 E3: E1 (its dialog) |
| **Exports and group** | E1 G1 G2 G3 | G2: W1 |

How they stay out of each other's way:
- Each tool of the window is one file in `crates/app/src`, plugged in by its `TOOL` (`tool.rs`): actions, panels, dialogs, what it
  draws over the map, preferences. What it keeps goes in its `State`. The big files are only changed when there is no other way.
- New tables go in the block's own file of `store` (`styles`, `dictionary`, `saved_view`, `restore`), with `IF NOT EXISTS`: they are
  made when a world is opened, also in older ones.
- One file of French per track: `styling`, `worlds`, `objects`, `dictionary`, `exports`.
- Finished blocks are gathered on `next`, always as a fast-forward: rebase on `next`, check, `git push . HEAD:next`.

### If time runs short
Drop in this order: Y8, Y7, Y5, E4, E3, W4's Measure. None is on the path, and none breaks the others.
Never drop: D6's comparison with a full rebuild, A4, "a refused upload leaves no trace". They protect the maps people draw.

---

## 5. Rules for every block
- One branch per block, merged once tried and once tests and release build pass here. CI keeps track; only tags wait for it.
- Logic comes with its test. A window block comes with its picture, taken by `--screenshot` and compared with the mock-up at the same
  size (1600×960).
- Colours, sizes and spacing come from Casing's theme. If a mock-up differs from the theme, the theme wins, and the difference is
  noted.
- The mock-ups settle the look; UI.md settles the behaviour. When they disagree, ask.
- Speed is measured on Languedoc at D3, D6 and H1, against the figures in PLAN 3.1 and 3.4.

---

## 6. Next
**Every block is built** (L1 on 2026-12-23: installers, the Guide in the Help menu, limits of a server open to others). The real rosm
was connected from the window, and opened the object chosen on the map.

What comes next is what real use will ask for. Known to be missing or untried:
- a change of the dictionary that touches many objects makes uploads wait (13 to 28 s on Languedoc, before the objects were looked for
  ahead). It can be cancelled. What is left is mostly writing the boxes of the shapes and of their past: only another file format would help;
- the real JOSM; PMTiles and vector tiles in other programs than MapLibre GL JS; the window on macOS and Linux, and there a double click on a
  world, only compiled so far.

---

## 7. Lore and several people on one world
**Built** on 2026-12-23, in one branch by exception to section 5: the session, the lore, joining a world, and every tool for guests. The reasons are in
PLAN.md, 3.9 and 3.10, the behaviour in UI.md, sections 15 and 16. Tried and approved by the owner.

Known to be missing or untried: five people or more at once, and a host with a slow connection.
