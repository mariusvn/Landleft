# landleft: a private OSM server for geofiction, in one desktop app

Goal: **open the app, create a world, map it with rosm or JOSM, see it rendered.** No Docker, no database to
install, no scheduled jobs, no configuration file. landleft is rosm's sibling: same look, same toolkit, same
languages (English and French), and each one knows about the other.

rosm edits, landleft holds the world and draws it. landleft is **not** an editor of OSM data; styles, tags and lore are
edited here, by several people at once (3.9).

The name is the OSM coastline rule: *land on the left*.

Status: plan, revised on 2026-12-22 after the stage 0 trials (`trials/`). No product code yet.

---

## 1. Decisions

| Topic | Decision | From |
|---|---|---|
| Users | The owner plus a small group. Accounts are created by the owner; no public sign-up | user |
| Scale | Designed as if a world could be a whole planet, even if none will be | user |
| Shared code | A third repository holds the crates common to rosm and landleft, used as git dependencies | user |
| Geofiction | Several worlds, time machine, simplified land and sea | user |
| Interface | GUI first; the same program runs from the command line | user |
| Tags | A world can add its own tags and diverge from OSM's | user |
| Tiles | Raster and vector, configurable style, XYZ and PBF export | user |
| Several people | The server holds the only truth; every window is its client, also that of someone alone. No local copy. What landleft edits is live for everybody | user, 2026-12-23 |
| Lore | Notes on the map, with properties for each type and documents in Markdown, and documents for the whole world; kept in the world file, apart from OSM data | user, 2026-12-23 |
| Storage | One SQLite file per world | confirmed by trials, 3.1 |
| Rendering | Our own, straight from the data; vector tiles are an output, not the base | confirmed by trials, 3.4 |
| Drawing library | `vello_cpu`; graphics card as an option for the window | confirmed by trials, 3.4 |

Out of scope on purpose: map editing, public sign-up and moderation, GPS traces, user diaries, routing, CartoCSS and
Mapnik styles, other projections than Web Mercator, replication diffs. Fictional terrain was offered and not
picked: nothing prevents adding it later.

---

## 2. What the user sees

### 2.1 First run
1. Welcome card (rosm's): *New world*, *Open world*, *Import .osm / .pbf*, recent worlds.
2. New world: a name, and **"Starts as: ocean / land"**. Nothing else.
3. The map opens and the server is already running on this computer. A **Connect an editor** button shows what to do
   for rosm (one click) and JOSM (address and login, each with a copy button).
4. Upload from the editor: the map updates by itself.

### 2.2 Window: rosm's layout
Menu bar, toolbar, mode palette on the left, map in the centre, docked panels, status bar. Same theme, fonts, panel headers,
dialogs, icons and command palette (Ctrl+K) as rosm. Same rules too: nothing blocks the window, no decorative animation,
close to 0 % CPU when idle.

Every tool, panel, menu and shortcut is described in [UI.md](UI.md).

### 2.3 Logo
rosm's grid (64×64, three concentric round-capped 5-unit strokes, one cream square), so the two icons read as a pair.
The strokes become a **shoreline with its depth lines**, in blues and greens instead of red, orange and yellow; the
cream shape becomes the land, on the left. Check it at 16 px, like `rosm-16.svg`.

### 2.4 Command line
The same program, without a window:

```
landleft serve  world.landleft --network --certificate chain.pem --key key.pem
landleft import world.landleft country.osm.pbf
landleft export world.landleft tiles.pmtiles --zoom 0-14
landleft users  world.landleft add alice --role editor
landleft help
```

---

## 3. Architecture

```
 rosm / JOSM / iD ──API 0.6──►┌────────┐  one transaction per upload  ┌───────────────┐
                              │ server │─────────────────────────────►│ store (SQLite)│
 browsers, QGIS ◄──tiles──────│ (HTTP) │                              │ world.landleft│
                              └───▲────┘                              └──────┬────────┘
                                  │                  current state or date T │
                             ┌────┴──────┐          ┌───────────┐     ┌──────▼────────┐
 landleft window ◄───────────│ PNG tiles │◄─ style ─│ features  │◄────│ dictionary    │
                             ├───────────┤          │ (shape +  │     │ (what each    │
 MapLibre, other tools ◄─────│ MVT tiles │◄─────────│ all tags) │     │  tag means)   │
                             └───────────┘          └───────────┘     └───────────────┘
```

Everything lives in one process. Images and vector tiles are two outputs of the same **features**: assembled shapes
that keep every tag. Neither depends on the other, so the image is never limited by a vector tile format.

### 3.1 Storage: one SQLite file per world
`rusqlite` with SQLite bundled. A world is one `.landleft` file: copy it, back it up, send it to a friend, like a
saved game. The tile cache is a separate, disposable file.

**rosm's `osm::DataSet` is not reused here.** It keeps everything in memory, in Web Mercator `f64`, with no user,
date or history: right for an editor, wrong for a server. landleft stores coordinates as OSM does, integers ×10⁷.

| Table | Content |
|---|---|
| `node`, `way`, `relation` | current version of each object, tags and node lists packed in a blob |
| `way_node`, `relation_member` | reverse lookups ("which ways use this node") |
| `old_version` | every superseded version with its dates; only ever added to |
| `changeset`, `user`, `token`, `note` | as in OSM |
| `restore_point` | a name and a date |
| `shape`, `shape_box` | what is drawn: shapes already assembled and simplified for five bands of zooms, and an R*Tree on **position and zoom** (3.3) |
| `world` | settings: ocean or land, name, limits, style, format version |

What keeps it planet-proof:
- **No step loads the world in memory.** Nodes are found through an index on their map square (what openstreetmap.org
  does), not through an R*Tree of billions of points.
- **Zoom is a dimension of the spatial index.** Drawing zoom 4 reads motorways and countries, never the buildings.
- Imports sort first, then write in order.
- What remains proportional to the world: disk space, and the time of a first import.

For the time machine, an old shape stays in the index with its dates instead of being replaced: the same search serves
today and date T.

**Is SQLite the right choice?** Compared on this computer with `redb`, the best-placed pure Rust database: same tables,
20 million nodes, 2.5 million ways, 256 MB of cache (`trials/src/bin/store.rs`).

| | SQLite | redb |
|---|---|---|
| Import | 18 s | 40 s |
| File size | 1.5 GB | 2.2 GB |
| `map` call, about 13,800 objects (median / p95) | 8 / 9 ms | 11 / 18 ms |
| Upload of 10,000 moved nodes, kept in history (median / p95) | 21 / 39 ms | 33 / 40 ms |

SQLite wins on every median. (An earlier version of this table gave it 39 ms for the `map` call: the trial broke the rule
below.) It also brings a spatial index, a documented and stable file format, and files any tool can open; with redb
all of that is ours to write.

**On real data**: all of Languedoc-Roussillon, 30.6 million nodes and 3.9 million ways, makes a 2.5 GB file in 36 s.
Downloading 1 km around the centre of Montpellier (35,000 nodes, 5,000 ways), XML included, takes 67 ms; 4 km (272,000
nodes) takes 0.46 s.

**Rule: one read transaction per request.** Without it SQLite locks the file again for every small query, about 36 µs
each on Windows, and the same download takes 1.4 s instead of 67 ms. It is also what guarantees a consistent answer
while someone else is uploading.

The others: **PostgreSQL/PostGIS** is what OSM uses and is exactly the installation we want to remove; **everything in
memory** (like rosm) is the fastest and rules out a planet; **DuckDB** is made for analysis, not for many small edits.
SQLite's real limit is one writer at a time: uploads queue, about 20 ms each, which a small group will never notice.

Not measured: a world larger than the computer's memory, read from a cold disk.

### 3.2 OSM API 0.6
HTTP server: `axum`. Uploads go through a single writer, one transaction each: an upload is entirely in or entirely
out. Reads never wait for writes (SQLite WAL).

| Level | Calls |
|---|---|
| Must | `capabilities` (with and without `/0.6`), `map`, multi-fetch `nodes/ways/relations`, `full`, parent ways and relations, changeset create / update / upload / close, `user/details` |
| Should | history, single version, changeset list / details / download, single-object create / modify / delete, JSON answers |
| Later | notes, changeset comments, preferences |
| No | GPS traces (`trackpoints` answers an empty list, so editors do not complain) |

Traps found in the JOSM, iD and openstreetmap.org sources; each becomes a test:
- JOSM reads errors from the **`Error` header**, not the body, and matches exact sentences for 409, 410 and 412.
- JOSM only accepts status 200, and **retries on 5xx**: never answer 5xx once an upload is written.
- For missing nodes, JOSM understands cgimap's wording (`in 2,3`), not the website's (`in (2,3)`).
- Changeset ids, user ids and versions must fit in 32 bits.
- iD may send gzipped uploads.

**Login**, the real friction point:
- **JOSM**: OAuth 2.0, nothing to register. It shows the choice of the server only in expert mode: the "Connect an editor" page
  says so. Plain passwords were accepted at first, then removed: they travel in clear.
- **rosm**: OAuth 2.0 as today; landleft accepts rosm as a known application. One click, no typing.
- **iD** can be embedded (ISC licence) and signed in directly by landleft. Optional, after the first release.

Downloads work without login on this computer. Once the server is opened to others, a world is private by default.
JOSM never logs in for presets and background maps: in a private world, those need a personal address holding a key.

### 3.3 Tiles: always up to date, nothing to schedule
- **Shapes are prepared when data arrive, not when a tile is asked for.** Each object is assembled, then stored
  simplified for the zoom bands where it shows (0–5, 6–8, 9–11, 12–13, 14 and more). Zoom 6 reads 5,000 shapes for all of
  Languedoc instead of 4 million. Preparing the whole region takes 29 s and 0.9 GB; moving 10,000 shapes and saving
  them, 0.1 s.
- Neighbours on the map are neighbours in the file, so a tile reads few pages of the disk.
- The first zoom of each kind of object comes from the dictionary (3.5). Changing it prepares those shapes again;
  changing a colour or a width does not.
- Each upload knows which areas it touched, before and after. The world file records them in the same transaction, so
  the tile cache can always catch up, even after a crash.
- A stale tile is rebuilt **when someone looks at it**. What an upload changed gives, for each zoom, the few blocks whose
  frame it meets, the reach of the style included (half a motorway's width, a shore line): the others stay as they are.
- Tiles are kept in memory (512 MB of pictures) and in one file for all worlds (2 GB), which can be deleted at any time. That
  file knows the upload it stands for: a world restored from an older copy never shows the tiles of its other history.
- Half of the processor's cores draw, one block each; several on one block when it is the only one awaited.
- Tiles are drawn in blocks of 8×8. A label belongs to one block and is nudged to stay inside it: no name cut in half,
  no visible seam (`trials/chart-11.png` is two blocks side by side).

- **PNG** at `/tiles/{style}/{z}/{x}/{y}.png` (and `@2x`), the main output. rosm and JOSM can use it as a background.
  Zooms 0 to 20; map programs enlarge the last ones by themselves. A browser keeps tiles but asks each time whether they
  changed.
- **A page at `/`** shows the map to friends who have no editor, and follows the edits by itself.
- **The landleft window shows these same tiles**, with the code rosm already has for its imagery. What you see is
  exactly what the others get, and there is only one renderer to write.
- **Vector tiles** at `/tiles/{z}/{x}/{y}.mvt`, described by `/tiles.json`, for MapLibre, QGIS and other tools: one layer per
  subject, with all the tags. An invented tag keeps its own name, in the layer of the one it is similar to.
- **Shortbread 1.0** at `/tiles/shortbread/{z}/{x}/{y}.mvt`, described by `/tiles/shortbread.json`: the same tiles in the layers and
  the words of a common schema, so that a style made for it works on a world. An invented tag goes where the one it is similar to
  goes; similar to nothing, it is left out. Zooms 0 to 14, as the schema says.
- **A MapLibre style** at `/tiles/{style}/style.json`, made from any published landleft style, with its sprite. Filters repeat the choice
  of the rules, zooms, dictionary and hidden rules included. It has tiles of its own, `/tiles/shapes/{z}/{x}/{y}.mvt`, with all the tags:
  MapLibre draws a tile on 512 pixels, so they hold what shows one zoom later; an object that is several things is in one layer
  only, or its rules could not be told apart; land and sea are in the order to paint them. Names use the fonts of the browser
  (no `glyphs`: MapLibre GL JS 5.11 or later). Hatching becomes a tint, shore lines are left out, and metres are those of the middle of the world.

**Measured** (2026-12-22, `landleft serve`, all of Languedoc, 20 cores of which 10 draw, 35 tiles around the centre of a town,
nothing kept beforehand):

| | zoom 9 | zoom 12 | zoom 14 | zoom 16 |
|---|---|---|---|---|
| First view, one request at a time | 0.4 s | 0.6 s | 1.2 s | 0.7 s |
| First view, 8 at a time (another town) | (same block) | 0.4 s | 0.6 s | 0.3 s |
| After a restart, from the disk | 30 ms | 90 ms | 120 ms | 130 ms |
| A tile seen before | 0.4 ms | 0.7 ms | 1 ms | 1 ms |

A node moved in Montpellier: the upload takes 10 to 20 ms, its new tile at zoom 16 comes 0.2 to 0.3 s later. 800 blocks (51,200
tiles) of zoom 15 take 9 s and 760 MB on the disk. After that the program holds 1.4 GB of memory and no longer grows.

### 3.4 Rendering: our own, straight from the data
The first version of this plan relied on MapLibre (`mln-rs`). Dropped, for two reasons:
- **Freedom.** MapLibre accepts any tag, but only draws what its style format describes, and every drawing idea would
  have to fit in it. Here a new effect is a few lines of code.
- **Risk.** `mln-rs` is seven weeks old, calls itself experimental and changes every few days.

Trials replaced the guess. `trials/src/bin/draw.rs` draws **invented tags** (`highway=canal_street`,
`landuse=spice_market`, `natural=crystal_row`), hatching and symbols along a line: `trials/modern-17.png`,
`trials/parchment-17.png`. `trials/src/bin/map.rs` draws a whole region at every zoom from two style files (63 and 39 lines):

| Image | Shows |
|---|---|
| `trials/atlas-14.png`, `atlas-17.png` | clean modern style, bridges, curved names, icons |
| `trials/chart-11.png` | old engraved chart, depth lines along the shore |
| `trials/scripts.png` | Arabic, Hebrew, Japanese and Hindi names, straight and curved |

Time for a block of **64 tiles**, one core, from the database to the PNG files, in ten places of Languedoc (one to six
below zoom 12, where the region holds in fewer blocks):

| Zoom | Median | Worst |
|---|---|---|
| 5 to 8 | 37 to 159 ms | 159 ms |
| 9 to 11 | 125 to 418 ms | 467 ms |
| 12 to 14 | 109 to 234 ms | 547 ms |
| 15 to 18 | 25 to 30 ms | 427 ms |

On all cores, central Montpellier at zoom 16 comes out at about 4,400 tiles per second. Below zoom 10 the region does
not fill its block: a large country will take longer, probably one or two seconds at worst (estimate).

**Drawing library**, same drawing list, 64 tiles, one core:

| | zoom 8 | zoom 12 | zoom 14 | zoom 16 |
|---|---|---|---|---|
| `vello_cpu` | 42 ms | 195 ms | 328 ms | 166 ms |
| `tiny-skia` | 79 ms | 491 ms | 724 ms | 427 ms |

`vello_cpu` is about twice as fast. It runs on the processor, so a rented server without a graphics card draws the same
images; the window itself stays egui + wgpu, like rosm. It is young (Linebender, MIT/Apache), but we only use "fill,
outline, clip". `tiny-skia` already runs the same list in the trial: replacing one by the other touches one file.

**Why not the graphics card?** Measured with the same drawing lists on an RTX 4090, in ms for 64 tiles, image brought back:

| | zoom 8 | zoom 12 | zoom 14 | zoom 16 |
|---|---|---|---|---|
| Processor, 1 core | 41 | 196 | 334 | 166 |
| **Processor, 8 cores** (same library, one setting) | **16** | **51** | **68** | **38** |
| `vello_gpu`: card draws, processor prepares the shapes | 38 | 182 | 310 | 154 |
| `vello`: everything on the card | 16 | 37 | **wrong image** | 22 |

- Most of the work is preparing shapes, not filling pixels: with `vello_gpu`, the card itself takes 8 ms at most.
- `vello` is the fastest, but on the dense zoom 14 block it gave up **without any error** and returned the previous image
  (most likely its fixed-size buffers overflowed). A server would store that wrong tile. It calls itself alpha.
- Eight cores come close to one of the most powerful cards there is, give the same image everywhere, and work on a rented
  server. Without a card, the software replacement took 2.5 to 8 s per block.

So the **processor is the default**: one core per block when many are asked for, all cores on the block when only one is.
The window uses the card in any case, to show and move the tiles.

**The graphics card is an option** (Preferences → Map drawing: *Processor* / *Graphics card*), with `vello`. It is cheap to
offer: both read the same drawing list, so styles, labels and tiles do not change, and the trial needed about 30 lines for it.
Its rules:
- It draws what this window shows. Exports and the command line always use the processor.
- What the card draws is not stored in the tile cache served to others.
- A drawing too dense for the card goes to the processor. The limit is on the size of the drawing list, known before
  drawing; its value is to be measured (113,000 operations passed, 153,000 failed). A test keeps the zoom 14 block that
  failed.
- No usable card, or an error: back to the processor, with a line in the log.

**PNG with fast compression**: 22 ms for 64 tiles, against 259 ms for the balanced level, which only
saves 5 to 18 %. Exports use the balanced level. Lossless WebP is 13 to 28 % smaller than fast PNG for the same time: an
option for later, once editors are known to read it.

What it costs: labels, icons and simplification are our work. The trial shows about 500 lines do it. Known gaps to fill:
names of long rivers and seas, road numbers, motorway links as wide as the motorway.

**Styles** are a list of rules, "this tag, from this zoom, looks like this", as in the trial.
- *Style panel*: pick a rule or click an object on the map, then change colour, width, pattern, symbol, label, zoom.
- The style is also a readable text file; the map follows each save. It can be shared separately from the world.
- Shipped: one close to openstreetmap.org (colours rosm already extracted from openstreetmap-carto, CC0), a dark one, a
  parchment one.

### 3.5 Dictionary: the world's own tags
The database and the API do not care which tags are used: OSM tags are free text. What gives a tag its meaning is the
list of tags editors offer and the drawing rules. landleft gathers both in a **dictionary**, stored in the world.

An entry says:

| Field | Example |
|---|---|
| Tag | `highway=canal_street` |
| Name, in each language | Canal street / Rue-canal |
| Drawn on | line |
| Fields to fill in | name, width, `boats=yes/no` |
| **Similar to** | `highway=residential` |
| Look | optional; otherwise that of the similar tag |

- **Standard OSM tags are entries too**, shipped with the app. A world can therefore change or hide one, not only add.
- **"Similar to"** is what makes divergence painless. A style that does not know the tag still draws something sensible,
  vector tiles put it in the right standard layer, and the PBF export can translate invented tags into standard ones
  ("for OSM tools") or keep them as they are.
- **Editors learn the tags by themselves.** landleft publishes the dictionary as a JOSM preset file
  (`/presets.xml`). JOSM loads it from its address; rosm already reads this format and only needs to fetch it.
- A tag found in the data but missing from the dictionary shows up in **Problems**: typing mistake, or new tag to add
  in one click.
- A dictionary can be exported and reused in another world.

Limit: in JOSM's and rosm's own editing view, an invented tag has no special look (rosm can use "Similar to"; the
landleft map can also be shown as a background).

### 3.6 Land and sea, simplified
In OSM one broken coastline floods a continent, and the direction of every line matters. In landleft:
- the world has a base, ocean or land;
- a closed `natural=coastline` ring separates the two, **whatever its direction**; a ring inside a ring switches back
  (a lake in an island, an island in that lake);
- an unclosed coastline draws the line, fills nothing, and appears in **Problems** with its two loose ends and
  "Edit here in rosm";
- the last correct land shape stays on screen while a coastline is broken: a mistake never floods the map.

Data stay normal OSM data. The PBF export offers "orient coastlines for OSM tools".

### 3.7 Time machine
Every version is kept, so nothing here needs a backup system.
- **See the map at any date**: the Timeline panel; the viewer draws from the world as it was.
- **Undo a changeset**: writes a new changeset, as OSM does. Objects changed since are listed, and the user chooses.
- **Restore points**: a name on a date, made by hand and before each import. Going back also writes a new changeset, so
  going back can itself be undone. "Open as a new world" makes a separate copy instead.

### 3.8 Sharing with the group
- By default the server only answers this computer. **"Open to my network"** is an explicit switch.
- Accounts and rights: 3.9. Passwords kept as SCRAM-SHA-256 does (600,000 rounds), tokens revocable, attempts limited.
- **Over the internet, passwords must not travel in clear.** OAuth 2.0 only, and a login page that proves the password
  instead of sending it. No automatic certificate: it would publish the address of the house. For a rented server with a domain name:
  built-in HTTPS certificate.
- A rented server needs no graphics card (3.4).

### 3.9 Several people on one world
What the user sees is in UI.md, section 16.

```
 window ──questions, changes──► session ──► store (world.landleft)
        ◄──answers, news──────  │
 alone, or the host:  the window calls the session in memory
 a guest:             the same calls, in packets of our own over TCP; the map comes as pictures
 rosm, JOSM:          API 0.6, unchanged
```
- **The server holds the only truth**, and every window is its client, also that of someone alone. A guest keeps no copy to bring back in
  step later. The session (`crates/session`) is the only place that checks rights, and a tool does not know whether it is `Local` or `Remote`.
- **One world, one session.** A second landleft on the same file joins the first.
- **Rights**: an owner may do everything; a member has up to four ticks: Map, Lore, Styles, History. No groups, no rights by area: what goes
  wrong can be undone. In the file, `role` keeps the three words of 0.1.0, and the other ticks are in a table of their own.
- **Live documents** (notes, texts, drafts of styles, dictionary) are made of `yrs` while they are open: everybody ends with the same thing, and
  undo takes back one's own changes only. In the world file they stay texts, written at least every second: a change is safe, and said to be, once it is there.
- **Our packets** go through the port of HTTP: a `GET /session` with the token and `Upgrade: landleft/<version>`. Another version is refused with a sentence
  that says which one to update. Two lines for each guest, so that a picture never holds up a letter: with 5 MB of pictures on a line of 10 Mbit/s and 60 ms, a
  letter takes 2 s on a shared line, 62 ms on its own. No UDP: it would only help cursors, and cost a second port on the router.
- **Cuts**: the editing stops at once and says so. The guest tries again, the host sends what is missing, and words that cannot be placed any more are shown to be
  copied, never mixed in by themselves.
- **The host draws the map of its guests.** Sending shapes was tried: in a dense town they weigh as much (2 to 5 MB for a window, against 0.5 to 3.6 MB), and it would be
  a second way to draw. A draft is drawn once for all those who look from elsewhere, and once for the host's window, which then has two turns out of three.
- **Everyone changes their own password** from the window: it is hidden with the old one and with a secret agreed by X25519 for this change alone, and the proof of the
  old password covers all of it. Neither password travels. Tokens and the rest travel in clear without HTTPS, which is accepted: these are maps of places that do not exist.

### 3.10 Lore
What the user sees is in UI.md, section 15.
- Notes, properties, documents and their versions are tables of the world file, made with `IF NOT EXISTS`: 0.1.0 still opens the world. They are not OSM objects, which
  would reach rosm, the tiles and the exports, nor OSM's notes, which are threads of comments.
- The types of notes and their properties are a table in the program: a property added there converts nothing.
- Markdown is drawn by `egui_commonmark`. No picture or link of a text is fetched or opened by itself.

---

## 4. Shared repository: Casing

[github.com/mariusvn/Casing](https://github.com/mariusvn/Casing), public, MIT, created on 2026-12-22. It must stay a SHA-1
git repository: Cargo refuses SHA-256 ones like rosm's (`unknown object format 'sha256'`).

| Crate | Content | Used by landleft |
|---|---|---|
| `ui` | theme, icons, dialogs, splash, map view, tile display | yes |
| `i18n` | `tr!`, French of these crates; each program adds its own | yes |
| `osm` | rosm's data model and files, and the running program's identity | identity and map helpers |
| `api` | client of the OSM API | **in the tests: rosm's real client code talks to landleft's real server** |

Its tests pass, and a new program in another folder builds with it, theme and icons included. It builds alone on macOS
since `f88f8f7`.

**JOSM's tag rules are optional** (feature `josm-rules` of `osm`, off by default; branch `fix/optional-josm-rules`). They are
under the GPL and `ui` depends on `osm`, so landleft would have had to be distributed under the GPL for rules it never uses.

Left to do in rosm, on its `feature/casing` branch: pin the new Casing commit, and **turn the feature on**
(`osm = { …, features = ["josm-rules"] }`). Without it rosm compiles but its validator loses 452 rules, silently.

Both apps stay on the same egui version (0.34 today) and move together.

### Changes needed in rosm
- Preferences: a "landleft / private server" choice with its address. Today only openstreetmap.org and the test server
  are offered; another one takes the `ROSM_SERVER` variable.
- Download limit read from the server's capabilities instead of the constant 0.25 square degrees.
- Presets fetched from the server's dictionary, added to the built-in ones; invented tags drawn like their "Similar to" and
  not reported by the validator.
- A connection request landleft can send on rosm's remote control port, confirmed by the user in rosm.

---

## 5. Repository layout

```
landleft/
  crates/
    store/    world file: objects and their history, uploads, import and export, and the shapes made from them (land and
              sea included): what is drawn follows each upload in the same transaction
    map/      styles, drawing, labels, PNG and vector tiles, cache, stale areas
    server/   HTTP: API 0.6, login, tiles, presets
    session/  what a window may ask and change, in memory or from another computer, rights, live documents
    app/      the `landleft` program: window, panels, command line
  trials/     the stage 0 trials, kept until the real code replaces them
```

Conventions are rosm's: everything written in English and translated in French, explicit names, tests with each piece
of logic, one branch per change, `VERSION` file, Windows / Linux CI, with macOS for tags or on request.

### The stack
Chosen for ease, speed, looks and freedom to customise; every line marked "trial" was run here.

| Need | Choice | Why |
|---|---|---|
| Window | `eframe` / `egui` 0.34, `wgpu` | rosm's; the map is shown with rosm's tile code |
| World file | `rusqlite`, SQLite bundled | trial: fastest, one file, nothing to install |
| Drawing | `vello_cpu` by default, `vello` as a graphics card option | trial: twice as fast as `tiny-skia`, close to a graphics card on 8 cores, without its faults |
| Text | `cosmic-text` (shaping, fallback fonts), `skrifa` (letter shapes) | trial: all scripts, and works with the installed Rust; `parley` needs Rust 1.96 |
| Fonts | a few free ones shipped with the app, plus the user's | same map on every computer |
| Icons | SVG files, read with `usvg` | trial: openstreetmap-carto's set works; users add their own |
| Tiles | `png` | trial |
| Reading PBF | `osmpbf` | trial: 272 MB in 3 s |
| Writing PBF | `osm-io` or `pbf-craft` | to choose in block E2, after a round trip through osmium |
| Vector tiles, archives | `fast-mvt`, `pmtiles` | to try in blocks E1 and E3 |
| HTTP | `axum` | the usual choice; not tried |
| Several cores | `rayon` | rosm's |
| Live documents | `yrs` 0.26 | trial; later versions need a newer Rust |
| Markdown | `egui_commonmark` 0.23, without what fetches pictures | made for this egui |
| Passwords | `aws-lc-rs` | already there for HTTPS; what a page without HTTPS can compute too |

Everything is Rust except SQLite, compiled into the program.

---

## 6. Order of work
The blocks, their dependencies, the critical path and the five milestones (M1 Visible, M2 Alive, M3 Yours, M4 Safe, M5 Shared)
are in [ROADMAP.md](ROADMAP.md).

### Stage 0: results
Done: storage, drawing library, text, every zoom from 5 to 18, block edges, real API downloads, live edits, invented tags.

Left, checked along the way:
- **macOS**: same images as on Windows (block D2, on the CI, on request).
- **A full large country** at zooms 5 to 9, and a world larger than memory (not measured in D3: Languedoc only).

To run them again: `cargo run --release --bin world shapes <file.pbf>`, then `--bin map block atlas 14 43.6 3.9`, from `trials/`.

---

## 7. Risks

| Risk | Answer |
|---|---|
| Low zooms slower on a large country | shown from a later zoom, or drawn in the background while the old tile is served |
| Our renderer grows without end | fixed list of effects for the first release: fills, hatching, lines, outlines, dashes, symbols, labels, icons, shore lines |
| `vello_cpu` changes or stalls | pinned version, three functions used, `tiny-skia` already works in its place |
| SQLite slow beyond the computer's memory | to measure on a larger world; shapes are already stored by neighbourhood |
| Subtle incompatibility with JOSM | tests with rosm's client, exact error sentences, manual JOSM session in block A4 and before the release |
| Losing a world | one transaction per upload, automatic copy before a format change, restore point before an import |
| Moving rosm to shared crates breaks it | done alone, with no new feature, on a branch; the docked panels follow later (ROADMAP, F2) |
| Real OSM data imported in a fictional world | allowed, but the ODbL then applies to the result: say so at import |

---

## 8. Open questions

1. (settled) The shared repository is Casing, public.
2. Licence of landleft: MIT is possible, program included, since Casing's JOSM rules are optional (section 4).
3. Linux as a released platform, or only for the command line on a rented server?
