# <img src="assets/landleft-128.png" alt="" width="40" align="top"> landleft

Your own OpenStreetMap server for geofiction, in one desktop program: it holds the world, draws the map, and keeps the
whole history of its edits. No Docker, no database to install, no scheduled jobs.

You map with [rosm](https://github.com/mariusvn/ROSM) or JOSM; landleft stores the world and shows it.

> [!WARNING]
> **Early days.** Everything in the window works, but it is new, it has only been tried on Windows and the format of their files may still change
> without a way to convert them: keep your data elsewhere too. See [ROADMAP.md](ROADMAP.md) for what exists and what comes next.

![The Style layout: rules on the left, the map, the selected rule on the right](docs/window.png)

*Map data © OpenStreetMap contributors.*

## Trying it
1. Make a world, or import an `.osm` or `.osm.pbf` file, from the File menu.
2. Server → Start the Server, then Server → Connect an Editor: rosm in one button, JOSM with an address to paste.
3. Draw something in the editor and upload it: it shows on the map by itself.

A server without a window is run from a terminal: `landleft serve town.landleft`; `landleft help` lists the other commands.

## Documents
| File | Holds |
|---|---|
| [PLAN.md](PLAN.md) | why it is built this way, and the measurements behind each choice |
| [UI.md](UI.md) | what every tool of the window does |
| [ROADMAP.md](ROADMAP.md) | the order of work and the critical path |
| [docs/mockups](docs/mockups) | what the window must look like |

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
