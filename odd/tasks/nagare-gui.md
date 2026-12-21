Objective: add a desktop graphical interface to Nagare for Windows and Linux, and publish it as a download for both systems.
Branch: `feat/gui` · Delivery strategy: ask-on-risk · Test runner: `cargo test --locked` (+ `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`)

## Specs

- **S1** — Graphical interface. User request (verbatim): "le cree una interfas grafiaca para windows y linux a mi app de descargargas". A new desktop binary `nagare-gui` built with eframe/egui (parent decision: pure Rust, single binary per OS, no embedded web view). It reuses `nagare::engine` (`Engine`, `JobSpec`, `Event`, `Tally`), `nagare::config` and `nagare::import`; it never re-implements download, naming, archive or import logic. Minimum features, mirroring what the CLI/TUI already offer:
  - paste one or more URLs (video, playlist, channel) and add them to the queue;
  - choose video or audio; video quality (`best`, `1080p`, `720p`…) and audio format (`mp3`, `m4a`, `opus`) from the existing domain types;
  - choose the output folder with a native folder picker; default from the existing config;
  - import an `.m3u`/`.txt` list through the existing `import` module;
  - queue list with per-item status, progress, speed and ETA (same states the TUI shows: queued, resolving, downloading, converting, skipped, done, failed, retrying);
  - cancel all; open the output folder;
  - when `yt-dlp` or `ffmpeg` is missing, show a clear message explaining what is missing and how to get it (reuse `update` for the engine update if it already supports it).
- **S2** — Look and feel: Tokyo Night palette (reuse the colors in `src/tui/theme.rs`), Nagare logo (`assets/logo.svg`) as window icon. On Windows the GUI binary must not open a console window (`windows_subsystem = "windows"`).
- **S3** — Existing behavior is unchanged: the `nagare` CLI/TUI binary keeps its commands, options, output and exit codes; its dependency footprint does not grow (GUI dependencies are only pulled in by the GUI binary, e.g. behind a `gui` cargo feature required by that binary). All existing tests pass.
- **S4** — Downloads for both systems. User request (verbatim): "crea al opciond e descartgarlas en lso 2 sistmes opretivos". The release workflow (`.github/workflows/release.yml`, on `v*` tags) also builds and publishes `nagare-gui` (Linux x86_64) and `nagare-gui.exe` (Windows x86_64), included in `SHA256SUMS`. CI (`ci.yml`) builds/lints the GUI on Linux and Windows. Version bumps to 0.2.0.
- **S5** — Docs: README documents the GUI (install/download links for both OS, Linux runtime requirements, how to launch) and the release assets. Help text stays accurate.

## Tasks

| ID | Specs | Route | Status | Evidence |
|----|-------|-------|--------|----------|
| T1 | S1, S2, S3 | delegated (user asked for an agent) | done | 9b74908 (RED: tests/gui_state.rs failed to compile before src/gui/state.rs; GREEN 14/14) |
| T2 | S4, S5 | delegated (same agent, after T1) | done | d1d0067 (ci/release), 90a8138 (README); release/CI YAML parsed OK locally, real run pending T4 |
| T3 | S1–S5 | delegated verifier (Risk: item 5, CI/release + dependencies) | done | S1–S5 PASS, no blockers (see L4) |
| T4 | S4 | parent: push, CI on both OS, tag + release (with user approval) | done | PR #3 → b025954, tag v0.2.0, release assets verified |

## Log

- **L1** (2026-12-20, user, verbatim): "lanza un agent ele le cree una interfas grafiaca para windows y linux a mi app de descargargas y crea al opciond e descartgarlas en lso 2 sistmes opretivos"
- **L2** (2026-12-20, parent): framework decision eframe/egui over Tauri (needs WebView2/webkit2gtk) and iced (heavier API for the same scope). Existing `Engine` event stream already drives the TUI, so the GUI consumes the same events.
- **L3** (2026-12-20, writer): T1+T2 done. Local checks on Linux: fmt, clippy (default and `--features gui`, `-D warnings`), `cargo test --locked` and `--features gui` all green (80 unit + 14 gui_state + 2 import_paths); `cargo build --release --locked --features gui --bin nagare-gui` OK (13 MB, links only libc; GL/X11/Wayland loaded at run time). `cargo tree -e normal` on the default build contains no eframe/rfd/egui (S3). Smoke: binary ran 7-8 s on the live Wayland session without errors; screenshot in scratchpad. Windows not built locally (only x86_64-unknown-linux-gnu installed). Known: egui default fonts have no CJK glyphs, so the kanji was dropped from the window title; the GUI state model reimplements no engine logic but `Queue` mirrors `tui::app::App` because that module is private.
- **L4** (2026-12-21, verifier): S1–S5 PASS, no blockers. Default `cargo tree -e normal` identical to main except root version; differential check of `--help`, `get/import/tui --help`, `--version` against main: identical except version 0.1.1 → 0.2.0. Workflows reviewed by reading (no actionlint): matrix, `--features gui --bin nagare-gui`, artifact paths, `chmod +x`, SHA256SUMS and release asset list cover all four binaries. fmt/clippy(gui)/test(gui) green. Non-blocking: `open_in_file_manager` does not wait the child (zombie `xdg-open` until exit); release runs tests twice. Windows MSVC build still unverified until CI (T4).
- **L5** (2026-12-21, parent): user approved publishing. PR #3 CI first failed on both OS: newer stable clippy lint `float_literal_f32_fallback` on three `Stroke::new(1.0, …)` calls (local rustc 1.91 does not have it); fixed with `1.0_f32` (fff687c), CI green on ubuntu-latest and windows-latest. Squash-merged as b025954, tagged v0.2.0; release workflow green; assets nagare, nagare.exe, nagare-gui (12.9 MB), nagare-gui.exe (7.9 MB), SHA256SUMS; checksums verified after download.
