# Agent Decisions

This file records non-trivial judgement calls made during implementation that were inferred from `PLAN.md`, `docs/ARCHITECTURE.md`, and `docs/DESIGN.md`.

## Milestone 1

1. **Rust Edition (`2021`):** Selected `edition = "2021"` in `Cargo.toml` for straightforward Unix FFI (`pre_exec`, signal handlers) and compatibility with standard tooling.
2. **`PLAN.md` location and links:** Left untracked `PLAN.md` at the repository root as referenced by the user; note that its line 3 links (`ARCHITECTURE.md`, `DESIGN.md`) omit the `docs/` prefix (`docs/ARCHITECTURE.md`, `docs/DESIGN.md`).
3. **Default CLI URL:** When no `[URL]` argument is provided, `chrominal` opens `about:blank`.
4. **Default Search Engine:** Plain search terms entered in `o`/`O` normalize to `https://duckduckgo.com/?q=<percent-encoded>`.
5. **Quit Key Evolution:** `q` exits cleanly in Milestones 1–2 (matching `PLAN.md` Milestone 1). Starting in Milestone 3, Normal mode follows `docs/DESIGN.md` §4 (`:q`, `Ctrl-C`, or closing the last tab with `x`).
6. **Clipboard Open (`p`/`P`):** Emits an OSC 52 read query (`\x1b]52;c;?\x1b\\`) and waits briefly for a reply; if the terminal denies or ignores OSC 52 reads, falls back to the last in-process yanked text (`yy`/`yf`/`y`), otherwise displays a status notice.
7. **Keychain Flags:** `--use-mock-keychain` (macOS) and `--password-store=basic` (Linux) are not passed by default; they are surfaced in the 20 s startup watchdog error message per `docs/ARCHITECTURE.md` §3.
8. **Autonomous Smoke-Test Harness:** Implemented as a pure-Rust PTY + virtual Kitty terminal emulator in `tests/harness/` with a fake-CDP Chrome shim (`examples/fake_chrome.rs`) and local HTTP fixture server (`tests/harness/http.rs`), requiring zero extra `Cargo.toml` dependencies. It renders both text snapshots and composited PNG screenshots (respecting the z-index contract) to `SMOKE_DUMP_DIR` for automated assertions and visual inspection, and runs against both the fake-CDP shim (sandboxed) and real Chromium (`CHROMINAL_SMOKE=1`).
9. **Binary-Only Crate Layout:** Kept `src/` as a binary crate (`src/main.rs`) with inline unit tests; integration/smoke tests exercise the compiled `chrominal` binary black-box over a real PTY.

## Milestones 4–6

10. **PTY Writer Coalescing (`src/term/tty.rs`):** `WriterThread::submit` appends pending frames while the queued buffer is under 512 KB (only dropping/overwriting when truly backed up) so incremental `ratatui` UI diffs are never silently lost while a large page frame is flushing.
11. **Reserved Kitty Image IDs:** Page layers allocate IDs starting at `10`, Telescope picker thumbnails use `900_000+`, and the Visual cursor sprite uses `950_000`; `Layers::reset` / `emit_whole` delete only their own tracked image IDs rather than `a=d,d=A` so page repaints never disturb `z = -1` overlays.
12. **Zoom Levels (`src/app.rs`):** Discrete zoom levels `[50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200]` divide CSS viewport dimensions by `scale * (zoom_pct / 100.0)` and set `deviceScaleFactor` to the same effective scale so Chrome renders crisp 1:1 native pixels through `Layers` without terminal upscaling.

## Performance & Qlty Refinements

13. **Optimized Dev Dependencies (`Cargo.toml`):** Added `[profile.dev.package."*"] opt-level = 2` so `png`, `miniz_oxide`, `flate2`, `fdeflate`, and `serde_json` run at near-release speed during `cargo run` while keeping `chrominal`'s own incremental compile fast.
14. **Lazy Thumbnails & SSH PNG Pass-Through:** Tab thumbnails are generated lazily from `Layers::prev_frame()` only when opening the Telescope picker or switching tabs, and whole-frame emissions over SSH pass through Chrome's already-compressed PNG (`f=100`) instead of re-compressing raw RGB with `miniz_oxide`.
15. **Rejected `Page.captureScreenshot` (`clip` + `optimizeForSpeed`) for Crisp-Strip Upgrades:** Benchmarked across HN, Reddit, `docs.commercetools.com`, and YouTube at `2000×1060`. Chrome's `Page.captureScreenshot` round-trip (`59–94 ms`) proved 2–3× slower than `Page.startScreencast(png)` (`22–34 ms`), stacked scroll strips expanded the clipped union box to near full-viewport, and subtle background animations caused repeated capture ping-pong. Kept native-resolution `Page.startScreencast` + `Layers` mixed-quality strip preservation instead.
