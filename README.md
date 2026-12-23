# <img src="assets/landleft-128.png" alt="" width="40" align="top"> landleft

**Invent a world, and give it a real map.** landleft is your own private OpenStreetMap, made for imaginary places. You draw it
with [rosm](https://github.com/mariusvn/ROSM), its sister editor, or JOSM, alone or with friends: the map redraws itself, and nothing
anyone ever drew is lost.

It is one program. You launch it, and you have the server, the map, the styles and the history. No Docker, no database to set up.

![A click on a street opens its rule; it gets wider, then every street of the town turns into a canal](docs/style.webp)

## Build it together
One of you opens the world, the others join from their own computer, with landleft, an editor or a browser, all at the same time.
One lays out the railway while another builds the old town, and everybody's map follows.

- **Over the internet too**: landleft asks your router to let your friends in, and shows the address to send them.
- **The same window for everybody**: a friend who joins with landleft sees the map, the lore and the styles change while you work on them.
- **An account each**: you tick what every friend may do, and each change carries the name of its author.
- **A bad line does not lose your work**: landleft comes back by itself and sends what was waiting.
- **Passwords are never sent**: you log in on a page of your browser, which proves that you know yours without giving it away.
- **Nobody erases anybody**: if a friend changed the same building while you were working on it, your upload is held back and your editor
  shows you both versions, so you choose what to keep.
- **The editor they like**: rosm connects with one button, JOSM gets an address to paste. So does any other desktop editor that lets you
  choose its server and logs in with OAuth 2.0 (with PKCE).

## Make the map look like yours
Click a street. landleft shows you every street drawn the same way and opens the rule behind them. Drag its width, pick another
colour, and the map follows your mouse. In the picture above, a few clicks turn the streets of a town into canals.

- **Widths that follow the zoom**, in pixels or in real metres, on a curve you pull with the mouse.
- **One palette for the whole map.** Change `sea` once: the sea, the lakes and the rivers change together.
- **Your own symbols**: open a rule, drop an SVG drawing on it, and it is on the map.
- **Saved views** redraw your favourite places while you work, so you see at once what a change breaks elsewhere.
- **Work in a draft**, alone or with friends in landleft: browsers and editors only see it once you publish it, and you can always go back to an
  older version.

Start from Atlas, Old chart or Night. Compare puts any two of them side by side, or this month next to last summer.

![The same town in two styles, on the sides of a line](docs/compare.webp)

## Go back to any day
Every change stays, for good. Drag the cursor and watch your town grow, from its first gardens to its last bench.

![The cursor moves along the timeline, and the town builds itself from March to December](docs/history.webp)

Undo a mistake from last month and keep what was built since. Give a name to a moment to come back to it. Click any building to see
who changed it, when, and what it was before.

## Invent your own tags
A city with canal streets? Write `highway=canal_street`, say that it is similar to a canal, and click Apply: the map draws it as
water. landleft also publishes your tags as presets, with their fields, in the format JOSM loads.

![The Tag Dictionary: a canal street, similar to a canal, with its fields and its look](docs/tags.webp)

The tags nobody has described are listed too, which is how you find the spelling mistakes.

## Tell its story
Why is the town there? Who built the bridge, and what burnt in 1640? The Lore tab keeps it beside the map.

![An old chart covered with notes, the history of a town on the right, and its events along the years below](docs/lore.webp)

Pin a note on a town, a building or a battle, link them together, and write their history, all of you in the same page if you like. The
chronicle puts it in order, from the first salt pans to last summer.

## Draw, and watch it appear
What you upload shows on the map a moment later, without a button to press. See something wrong on the map? Click it, press `E`, and it
opens in the editor, already selected.

## Take it with you
- **In a browser**: the server gives a map to look at, and tiles for any other program.
- **On your own site**: your style also works in [MapLibre](https://maplibre.org), and those made for
  [Shortbread](https://shortbread-tiles.org) work on your world.
- **As files**: tiles and vector tiles (folder, MBTiles, PMTiles), OSM data with its history, or a picture ready to print.

## Not a stack, a program
Running your own OpenStreetMap usually means putting together, and keeping alive, PostgreSQL with PostGIS, the OpenStreetMap
website, an import tool, a tile renderer, a web server, and the scripts between them. Here it is one program:

| | |
|---|---|
| **To install** | a download of about 20 MB, fonts and map symbols included |
| **To start** | the window is there with its map in about a second; the server alone answers in half a second |
| **Memory** | about 30 MB for the server alone at rest; about 360 MB with the window, the map and the server together |
| **To back up** | one file holds the world, its history, styles, tags, lore and users: File → Duplicate World, or copy it once closed |
| **On the disk** | the worlds, and up to 2 GB of map pictures kept to go faster, which can be deleted at any time |

*Measured on Windows with a small town, on a recent computer. A server that draws a whole region can go up to about 1.4 GB.*

*Map data in the pictures © OpenStreetMap contributors.*

## Installing it
Take it from the [latest release](https://github.com/mariusvn/Landleft/releases/latest), or [build it](#building):
- **Windows**: the `.msi`.
- **macOS (Apple Silicon)**: the `.dmg`. It is not notarised: the first time, open it from System Settings → Privacy & Security →
  Open Anyway.
- **Linux (x86-64)**: the `.deb` (Debian 13, Ubuntu 24.04 or later), or the `.AppImage` elsewhere (make it
  executable, then run it).

## Trying it
1. File → New World, or File → Import.
2. Server → Start the Server, then Server → Connect an Editor. rosm must be running, with the remote control on in its preferences.
3. Draw something in the editor and upload it.

A browser also shows the map, at the address of the server. Help → Guide explains the rest, a page at a time.

To join a friend's world: File → Join a World, with the address they give you.

### Known limits
- A world is only there for the others while the computer that has it is on, with the world open.
- To join with landleft, both sides need the same version of it.
- Some internet providers share one address between several homes: nobody can come in that way, and landleft says so.
- Without a certificate, what travels is not encrypted. Passwords are never sent. See [SECURITY.md](SECURITY.md).
- It is made for a group of friends, and has not been tried with a crowd.
- In the lore, `[[links]]` go by name: they do not follow a note that is renamed. Pictures in documents are not shown.

### Without a window
```
landleft import town.landleft town.osm.pbf
landleft serve town.landleft
landleft export town.landleft town.pmtiles --zoom 0-14
```

`landleft help` lists the other commands. `serve` only answers this computer unless `--network` is given; set a password first with
`landleft password`.

## Building
It needs a recent stable Rust toolchain (edition 2024) and a C compiler.

```
cargo run --release -p landleft
```

`cargo test --workspace` runs the tests.

| Crate | Role |
|---|---|
| `store` | the world file: objects, history, shapes, import and export |
| `map` | styles, drawing, tiles |
| `session` | several people on one world: rights, texts written together, the line between two landleft |
| `server` | the OpenStreetMap API, logins, tiles and the page for browsers |
| `app` | the `landleft` program: window and command line |

The look, the dialogs, the translations and the reading of OSM files come from [Casing](https://github.com/mariusvn/Casing), shared with
rosm. `trials/` holds the experiments quoted in PLAN.md; it is not part of the program.

## How it is made
landleft is a personal project. AI was used to help me make it.

## Contributing
Bug reports, suggestions and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the
[code of conduct](CODE_OF_CONDUCT.md). Security problems have [their own way in](SECURITY.md).

## Licence
[MIT](LICENSE), except the pictures, map symbols and fonts listed in [NOTICE](NOTICE). The licences of the Rust dependencies are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
