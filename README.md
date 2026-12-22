# <img src="assets/landleft-128.png" alt="" width="40" align="top"> landleft

Your own OpenStreetMap server for geofiction, in one desktop program: it holds the world, draws the map, and keeps the
whole history of its edits. No Docker, no database to install, no scheduled jobs.

You map with [rosm](https://github.com/mariusvn/ROSM) or JOSM; landleft stores the world and shows it. What you upload appears on
the map by itself.

![The Style layout: rules on the left, the map, the selected rule on the right](docs/window.png)

> [!WARNING]
> **Early days.** There is no installer yet. It has only been used on Windows, by its author, and the real JOSM has not been tried.
> The format of the worlds may still change without a way to convert them: keep your data elsewhere too.

## What it does
- **One world, one file.** Start from an ocean, from land, or from an `.osm` or `.osm.pbf` extract. All of Languedoc-Roussillon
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

## Trying it
Build it (below), then:

1. File → New World, or File → Import.
2. Server → Start the Server, then Server → Connect an Editor. rosm must be running, with the remote control on in its preferences.
3. Draw something in the editor and upload it.

A browser also shows the map, at the address of the server.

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

`cargo test --workspace` runs the tests. `trials/` holds the experiments quoted in PLAN.md; it is not part of the program.

## AI-assisted development
Most of the code, tests and documentation in this repository are written by an AI (Claude, by Anthropic, through Claude
Code), following the author's instructions; the author tests and approves the results.

## Licence
[MIT](LICENSE), except the pictures listed in [NOTICE](NOTICE).
