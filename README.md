# <img src="assets/landleft-128.png" alt="" width="40" align="top"> landleft

**Your own OpenStreetMap, in one program. You launch it, and everything is there:** the server your editor talks to, the database,
the map that redraws itself, the styles, the history. Made for geofiction.

No Docker, no PostgreSQL, no web server, no scheduled jobs, nothing to configure. One file to run, one file per world.

You map with [rosm](https://github.com/mariusvn/ROSM) or JOSM; landleft stores the world and shows it. What you upload appears on
the map by itself.

![The Style layout: rules on the left, the map, the selected rule on the right](docs/window.png)

> [!WARNING]
> **Early days.** It has mostly been used on Windows, by its author, and the real JOSM has not been tried.
> The format of the worlds may still change without a way to convert them: keep your data elsewhere too.

## Not a stack, a program
Running your own OpenStreetMap usually means putting together, and keeping alive, PostgreSQL with PostGIS, the OpenStreetMap
website, an import tool, a tile renderer, a web server, and the scripts between them. Here it is one program:

| | |
|---|---|
| **To install** | an 18 MB download, fonts and map symbols included |
| **To start** | the window is there with its map in about a second; the server alone answers in half a second |
| **Memory** | about 30 MB for the server alone at rest; about 360 MB with the window, the map and the server together |
| **To back up** | one file holds the world, its history, styles, tags and users: World → Duplicate World, or copy it once closed |
| **On the disk** | the worlds, and up to 2 GB of map pictures kept to go faster, which can be deleted at any time |

*Measured on Windows with a small town, on a recent computer. A server that draws a whole region can go up to about 1.4 GB.*

## What it does
- **Any world.** Start from an ocean, from land, or from an `.osm` or `.osm.pbf` extract. All of Languedoc-Roussillon
  (4 million nodes) is imported in about 80 seconds.
- **A real OpenStreetMap server.** The editing API 0.6, with changesets, conflicts and history. rosm connects in one button; other
  editors get an address to paste.
- **The map in your style.** Three styles to start from (Atlas, Old chart, Night). Click anything on the map to change how it is
  drawn, with widths by zoom and a shared palette. Changes stay a draft until you publish them.
- **Your own tags.** Invent `highway=skyway`, say that it is similar to `highway=primary`: the map draws it, and editors offer it.
- **A time machine.** The map and every object at any date, restore points, and undoing a changeset without losing what came after.
- **Friends.** Owners, editors and viewers; open to your network when you decide, with HTTPS if you have a certificate.
- **A way out.** Tiles and vector tiles (folder, MBTiles, PMTiles), OSM data (PBF or XML, with its history), or a picture to print.
- **Checks.** Broken coastlines and areas, unknown tags, errors in a style, each with the way to it.

The window is in English and French.

![Compare: the same town in two styles, on the sides of a line](docs/compare.png)

*Map data in the pictures © OpenStreetMap contributors.*

## Installing it
The first release is on its way. Until it is out, [build it](#building). It will be in the
[releases](https://github.com/mariusvn/Landleft/releases):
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

### Without a window
```
landleft import town.landleft town.osm.pbf
landleft serve town.landleft
landleft export town.landleft town.pmtiles --zoom 0-14
```

`landleft help` lists the other commands. `serve` only answers this computer unless `--network` is given; set a password first with
`landleft password`.

## Documents
| File | Holds |
|---|---|
| [PLAN.md](PLAN.md) | why it is built this way, and the measurements behind each choice |
| [UI.md](UI.md) | what every tool of the window does |
| [ROADMAP.md](ROADMAP.md) | the order of work and the critical path |
| [docs/mockups](docs/mockups) | the drawings the window was made from |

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
| `server` | the OpenStreetMap API, logins, tiles and the page for browsers |
| `app` | the `landleft` program: window and command line |

The look, the dialogs, the translations and the reading of OSM files come from [Casing](https://github.com/mariusvn/Casing), shared with
rosm. `trials/` holds the experiments quoted in PLAN.md; it is not part of the program.

## AI-assisted development
Most of the code, tests and documentation in this repository are written by an AI (Claude, by Anthropic, through Claude
Code), following the author's instructions; the author tests and approves the results.

## Contributing
Bug reports, suggestions and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence
[MIT](LICENSE), except the pictures, map symbols and fonts listed in [NOTICE](NOTICE). The licences of the Rust dependencies are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
