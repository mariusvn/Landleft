# landleft

Private OSM server and map renderer for geofiction, in Rust (egui/wgpu). Sibling of [rosm](https://github.com/mariusvn/ROSM).

- `PLAN.md`: reasons, engine, measurements. `UI.md`: behaviour of every tool. `ROADMAP.md`: blocks, dependencies, order.
- `docs/mockups/`: the look. When a mock-up and `UI.md` disagree, ask.

**Watchwords: performance, fluidity, ease of use, professional.** When two solutions compete, they decide.

## Language: everything is in English
Code, comments, identifiers, commit messages, docs and the interface are written in English; French is a translation.

- Every visible string is a literal inside `i18n::tr!("…")`; dynamic values go through named placeholders, never `format!`
  around `tr!`. Labels stored in tables are translated where displayed, with `i18n::translate(label)`.
- Its French goes in `crates/app/src/french/<area>.rs`; `cargo test` fails if one is missing.
- Use rosm's wording when rosm has the same thing. Not translated: logs, command line errors, OSM keys and values.

## Naming and comments
Names say what a value is or does (`visible_bbox`, not `vb`). Comments explain why, never what the code already says.

## Shared crates: Casing
Theme, icons, dialogs, docked panels, shortcuts and translations' engine are in
[Casing](https://github.com/mariusvn/Casing), pinned to one commit in the root `Cargo.toml`. To change them: work in the clone
beside this repository (`../Casing`) with this in `.cargo/config.toml` (not committed), push Casing, wait for its CI, then set the
new commit here.

```toml
[patch."https://github.com/mariusvn/Casing"]
i18n = { path = "../Casing/crates/i18n" }
osm = { path = "../Casing/crates/osm" }
ui = { path = "../Casing/crates/ui" }
```

Never turn on `osm`'s `josm-rules` feature here: it would put the program under the GPL.

## Checking the window
`landleft --screenshot out.png --size 1600x960` draws the window, saves a picture and quits; `--script "click 10 10; key F11"` plays
input first. Compare with the mock-up of the same size.

## Dependencies
When `Cargo.lock` changes: `cargo about generate -m crates/app/Cargo.toml about.hbs -o THIRD-PARTY-LICENSES.txt`.

## Publishing a release
1. The same number in `VERSION` and in `version` of every `crates/*/Cargo.toml`, then `cargo build`; commit it alone: `Version X.Y.Z`.
2. Once on `main`: `git tag -a vX.Y.Z -m "landleft X.Y.Z"`, push it, and wait for its CI: all three systems must pass.
3. `gh run download <id>`, then `gh release create vX.Y.Z --verify-tag --title "landleft X.Y.Z" --notes-file notes.md` with the
   `.msi`, `.dmg`, `.deb` and `.AppImage`. Notes as rosm's: one sentence, the warning, New, Fixed, Installers.

## Branches
`main` only receives work the user has validated. One branch per block (`feature/s1-world-file`), merged as a fast-forward once the
user has tried it and `cargo test --workspace` and `cargo build --release -p landleft` pass here, then deleted.

**An agent in a cloud environment never writes to `main`**: no commit, push or merge there, unless the user asks for it in so many
words. It works on the branch it was given.

Merges do not wait for CI: it runs on every push to keep track, and a failure seen there is fixed next. Only a tag needs it green
before its release. A push runs the tests on Windows and Linux. A tag, or a request, also makes the installers; macOS, whose runners
are often missing, only runs then: `gh workflow run ci.yml --ref <branch> [-f os=ubuntu-24.04]`. Ask for it when a change touches what
differs there, not by habit. The repository variable `MAC_RUNNER` set to `self-hosted` sends it to the owner's own Mac.
