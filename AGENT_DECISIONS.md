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
