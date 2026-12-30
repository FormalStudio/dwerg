# CLAUDE.md

Dwerg is a Wayland desktop in Rust: a Smithay compositor, a GPUI shell, NativeDesktop apps.
`docs/VISION.md` is what it has to be. `docs/research/` holds the measurements and comparisons
decisions rest on. `docs/GAPS.md` is the plan and state of the mission that closes what was missing on
2026-12-29, and `docs/DISTRO.md` is the distribution Dwerg is built for and what is planned after it.

## Rules

- GNOME Shell, mutter, niri and the extensions Dwerg replaces are GPL. Dwerg is MIT. Read them for
  behaviour and measurements (sizes, durations, curves) and write those down as facts. Never copy or
  translate their code, stylesheets or shaders. MIT and Apache sources (Smithay, ShojiWM,
  FormalShell, NativeDesktop, GPUI) may be reused with their notice kept.
- Nothing is done until a test ran it. A claim about speed or memory names the command that
  measured it.
- Comments state a constraint the code cannot. No em dashes anywhere.
- Build output stays in `target/`, run artifacts in `artifacts/`. Neither is committed.
- `meshtop build` runs one build at a time on each builder (four on g815 while it is lent out, waiting builds in order of arrival; the MacBook takes none while its owner works at it) for the whole account, other
  projects' included, and each
  starts in a fresh directory. Put all the checks of a step in one invocation
  (`sh -c 'cargo test -p a && cargo clippy -p a'`), scope them to the crates you changed, and do not build after every
  edit.
- Never open a window or start a compositor on the owner's own session (the MacBook's or g815's).
  Test headless.
- The README is for people who come across Dwerg, so it shows what makes them curious and leaves out how it was built. When
  something lands that a visitor would want to see, film it (`just film`, scenes in `tests/film/films.rs`), give it its place
  and take out what it replaces. It is no list of all features and no report of progress.
