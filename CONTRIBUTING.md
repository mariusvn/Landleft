# Contributing to landleft

Thanks for your interest in landleft. It is a young, personal project: contributions are welcome but reviewed with care, because
a bug here can damage a world someone spent years drawing.

## Reporting a bug or suggesting a feature
Search the existing issues first, then use the templates:

- **Bug report**: what you did, what you expected, what happened, your system and landleft's version. If a world was damaged, say so
  first, and keep a copy of it as it is.
- **Suggestion**: the problem you want solved, then the solution you have in mind.

A world file also holds its users and their (hashed) passwords. Do not attach one: export the data as `.osm` instead.

Report security problems privately to the maintainer, not in a public issue.

## Before you write code
For anything bigger than a small fix, open an issue first so that we agree on the approach. [PLAN.md](PLAN.md) holds the reasons and
the measurements, [UI.md](UI.md) what every tool does, and what is left out on purpose (section 12).

Three things do not change: one program and no other service to install, one file per world, and no edit ever lost.

## Building and testing
```
cargo run --release -p landleft
cargo test --workspace
```

- Every change keeps the tests green and builds without warnings.
- New logic (a parser, anything that writes in a world) comes with a test.
- Check changes of the window in the real program: `--script "…" --screenshot out.png` plays input and saves a picture.
- Tests never listen on the network: only on 127.0.0.1, on port 0.
- **Never test against openstreetmap.org.** landleft is its own server.

## Code
- **English everywhere**: code, comments, commit messages, documents and the interface.
- **Texts of the interface** are written in English inside `i18n::tr!("…")`, with named placeholders for what varies. Each one gets its
  French in `crates/app/src/french/<area>.rs`; a test fails if one is missing.
- **Names say what a value is or does** (`visible_bbox`, not `vb`). **Comments explain why**, not what the code already says.
- Keep the structure that exists: `store` holds the world, `map` draws it, `server` answers editors and browsers, `app` is the window and
  the command line. Theme, icons, dialogs and translations' engine are in [Casing](https://github.com/mariusvn/Casing), shared with rosm.
- Each tool of the window is one file, plugged in by its `TOOL` (`crates/app/src/tool.rs`).
- No new dependency for a few lines of code. It must have a permissive licence: nothing under the GPL. When `Cargo.lock` changes:
  `cargo about generate -m crates/app/Cargo.toml about.hbs -o THIRD-PARTY-LICENSES.txt`.

## Pull requests
- One topic each, saying what changes for the user and how you checked it.
- The checks only start once the maintainer has read the change, so it can take a while.
- Update `README.md`, `UI.md` or `PLAN.md` when your change affects what they say.
- By contributing, you agree that your code is released under the [MIT licence](LICENSE).

## AI-assisted contributions
Most of landleft was written with an AI (see the README). AI-assisted pull requests are accepted on the same terms as any other: you
have read and tested every line, and you can explain it. `CLAUDE.md` holds the rules above for agents.
