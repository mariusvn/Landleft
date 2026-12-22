# <img src="assets/landleft-128.png" alt="" width="40" align="top"> landleft

Your own OpenStreetMap server for geofiction, in one desktop program: it holds the world, draws the map, and keeps the
whole history of its edits. No Docker, no database to install, no scheduled jobs.

You map with [rosm](https://github.com/mariusvn/ROSM) or JOSM; landleft stores the world and shows it.

> [!WARNING]
> **Not usable yet.** The window opens, with its panels, layouts and shortcuts, but there is no world to put in it: see
> [ROADMAP.md](ROADMAP.md) for what exists and what comes next.

![Mock-up of the Style layout: rules on the left, the map, the selected rule on the right](docs/mockups/style.png)

*A mock-up of the planned window, not a screenshot. Map data © OpenStreetMap contributors.*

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
