# Architecture

High-level technical architecture and navigation hub for **chrominal** — a keyboard-first, Vim-style terminal web browser driven by an externally installed Chrome/Chromium instance and rendered via the Kitty graphics protocol.

---

## 1. Goals & Non-Goals

### Goals
* **External browser engine only:** Drive the system-installed Chrome or Chromium binary with a dedicated profile. Security patches come from the OS/package manager rather than an embedded Electron/Chromium runtime.
* **Pixel-accurate terminal rendering:** Render web pages using the Kitty graphics protocol with differential scroll/patch updates so interaction feels responsive both locally and over SSH.
* **Cross-platform Unix:** Support macOS (Apple Silicon and Intel) and Linux, including headless machines accessed over SSH (no X11/Wayland required).
* **Lean Rust binary:** Prefer well-established, actively maintained dependencies (`base64`, `clap`, `flate2` with `zlib-rs`, `libc`, `memchr`, `nucleo-matcher`, `png`, `pulldown-cmark`, `serde`/`serde_json`, `textwrap`, `toml`, `zune-jpeg`, plus `ratatui` core with `default-features = false` and no `crossterm`). Avoid unnecessary runtime/framework overhead (no async runtime, no WebSocket library, and no terminal abstraction layer that fights custom Kitty/VT protocol control).
* **First-class tabs:** Multi-tab browsing with popup support (`window.opener`) and single-tab UI focus.

### Non-Goals (v1)
* Embedding Chromium, Electron, or CEF.
* Terminal multiplexers (`tmux`, `screen`, `Zellij`) in the initial prototype.
* Multiple named profiles (`--profile` is deferred; v1 uses a single dedicated profile).
* Windows support.
* Anti-bot or CAPTCHA bypassing.

---

## 2. Data Flow & Threading Model

`chrominal` uses **five OS threads** and a single-owner event loop (no async runtime):

```text
                       keys, mouse, replies
┌──────────┐  raw fd   ┌──────────────┐
│ Terminal ├──────────►│ Input Thread ├──┐
│  (PTY)   │           └──────────────┘  │   mpsc::channel
│          │                             ▼
│          │   ANSI +  ┌──────────────┐  ┌─────────────┐  chrominal.sock  ┌────────────┐  fd 3/4  ┌────────┐
│          │◄──Kitty───┤ Writer Thread│◄─┤ Main Thread ├─────────────────►│Chrome Host ├─────────►│ Chrome │
└──────────┘   blocks  └──────────────┘  │ (all state) │   (NUL-JSON)     │ (per-prof) │◄─────────┤headless│
                                         └─────────────┘                  └────────────┘          │  =new  │
                                               ▲   mpsc::channel                │                 └────────┘
                                               │   ┌──────────────┐             │
                                               └───┤  CDP Reader  │◄────────────┘
                                                   └──────────────┘
```

* **Input thread:** Polls raw stdin (`libc::poll`) and decodes bytes incrementally into structured events (keys, SGR/pixel mouse, bracketed paste, focus, and terminal query replies).
* **CDP reader thread:** Blocks on the client's `chrominal.sock` Unix stream, reading NUL-terminated JSON frames from the shared per-profile Chrome host and forwarding parsed messages to the main channel.
* **Main thread:** Owns all mutable state (tabs, mode state machine, `Layers` compositor, `ratatui` buffer, pending CDP request map). Each iteration drains everything queued on the channel and coalesces bursts (latest screencast frame, last mouse move, summed wheel ticks).
* **Frame decoder thread:** Single-slot worker (`FrameDecoderThread`, latest-frame-wins) that runs `base64::decode` and PNG/JPEG decoding off the main thread so input remains responsive during video or heavy pages.
* **Background writer thread:** Owns stdout writes so a slow terminal or congested SSH link never stalls input dispatch to Chrome. Appends pending bytes without dropping (preserving `a=d` deletes and `ratatui` diffs), while the main thread gates new page-frame rendering on `writer.is_idle()`. On exit, waits at most **1 second**.

---

## 3. Subsystem Guides

Detailed architectural walkthroughs, algorithms, and invariants live in dedicated guides:

| Document | Scope |
| :--- | :--- |
| [`cdp-integration.md`](cdp-integration.md) | Pipe-only CDP (`fd 3/4`), shared per-profile host & `HostMux`, macOS `WindowTracker`, bootstrap hooks & watchdogs |
| [`adaptive-streaming.md`](adaptive-streaming.md) | Backpressure pipeline, FIFO ACK queue, duty-cycle pacing, `PNG ↔ JPEG` hysteresis, render-DPR tiers & `everyNthFrame` |
| [`kitty-layers.md`](kitty-layers.md) | Z-index layering (`z < -2³⁰`, `-2`, `-1`), capability probing, `t=s`/`t=t`/`t=d` transfer, scroll-band splitting, mixed-quality diffing & budgets |
| [`jump-and-hints.md`](jump-and-hints.md) | Incremental word-start Jump (`resolve_prefix_jump`), Semantic Hints (`hints_query.js`), `PxAllocator` & 5×7 RGBA sprite badges |
| [`reader-mode.md`](reader-mode.md) | Article extraction heuristics, native `ratatui` Text Reader vs. HTML Reader overlay, text-anchor viewport sync, `$EDITOR` handoff |
| [`pointer-and-caret.md`](pointer-and-caret.md) | Coordinate space unification, `z = -1` Pointer/Caret sprites, Blink `Selection.modify` & `V-LINE`, SGR multi-click/wheel forwarding |
| [`input-and-commands.md`](input-and-commands.md) | Incremental VT/Kitty/SGR `InputParser`, 7-mode + `Overlay` state machine, specificity-aware `Keymap` & `CommandSpec` registry |
| [`pickers-and-tabs.md`](pickers-and-tabs.md) | Generic 2-pane Telescope `PickerState<T>`, `nucleo-matcher` ranking, cached `z = -1` thumbnails, `TabManager` MRU & opener-aware closing |
| [`usage.md`](usage.md) | CLI flags, environment variables, screen layout, and default keymap reference |
| [`TESTING.md`](TESTING.md) | Test layers, `chrominal-harness` E2E runner & interactive JSONL agent driver, terminal profiles, `assert_hints` |
| [`PERFORMANCE.md`](PERFORMANCE.md) | Built-in JSONL tracer (`--trace`), benchmark scenarios, and `chrominal-harness analyze` |

---

## 4. Security Model

* **External browser boundary:** Zero embedded Chromium/Electron code; security updates come directly from the user's system browser.
* **No debugging TCP port:** CDP runs strictly over inherited anonymous Unix pipes (`--remote-debugging-pipe`), inaccessible to other local users or processes.
* **Chrome sandbox preserved:** `--no-sandbox` is never enabled; extensions are disabled (`--disable-extensions`).
* **Isolated profile (`0700`) & shared Chrome host:** Stored under `~/.local/share/chrominal/profile` (or `$XDG_DATA_HOME/chrominal/profile`), with non-symlink & UID ownership verification, password manager/autofill pre-disabled in `Default/Preferences`, and a `0600` Unix socket (`chrominal.sock`) owned by the host daemon (`chrominal.lock`).
* **Private local frames (`0700`/`0600`):** POSIX shared memory (`0600`) and local `t=t` temp frames (`mkdtemp` `0700`, `O_NOFOLLOW`, `0600`) prevent other local users from reading rendered pages.
* **Terminal escape sanitization:** Untrusted page-sourced strings (titles, URLs, dialog messages, link labels) have control characters (`C0`, `C1`, `ESC`, `DEL`) stripped or replaced before being written to the terminal.

---

## 5. Module Layout

```text
src/
├── main.rs            # Entry point, signal handling, startup/teardown
├── cli.rs             # CLI flags (clap), env vars, config loading & precedence
├── config.rs          # TOML configuration schema, validation, XDG path & tilde expansion
├── tabs.rs            # TabManager, MRU, opener links, cached thumbnails
├── profile.rs         # 0700 profile dir, ownership check, locks, socket path, Preferences
├── trace.rs           # JSONL observability trace
├── js_tests.rs        # oxc_parser syntax checks for static & generated JS (#[cfg(test)])
├── app/
│   ├── mod.rs         # Main thread event loop, coalescing, orchestration
│   ├── state.rs       # AppState, EvalKind, JumpSession, PendingEditor
│   ├── screencast.rs  # Adaptive PNG/JPEG & render-DPR controller
│   ├── decoder.rs     # Off-thread base64 + PNG/JPEG decoder
│   ├── mouse.rs       # ClickTracker, coordinate mapping, wheel coalescing
│   ├── viewport.rs    # Zoom, resize, screencast start/stop, frame rendering
│   ├── ui.rs          # Bar/overlay rendering, pickers, active-input JS helpers
│   ├── cdp.rs         # CDP response & event dispatch (CdpCtx + typed serde structs)
│   ├── modes.rs       # Hints, Jump, Pointer, Caret/Visual mode handlers
│   ├── picker.rs      # Picker key handling & cookies command
│   ├── overlays.rs    # Reader, Prompt, ContextMenu, Dialog handlers
│   ├── commands.rs    # Command picker, Markdown preview adapter, unified execute_command
│   └── input.rs       # Input/CDP reader threads, handle_key
├── hints/
│   ├── mod.rs         # HintSession, HintTarget, JSON parsers
│   ├── layout.rs      # Prefix-free labels, PxAllocator, incremental jump hints
│   ├── sprite.rs      # 5×7 bitmap RGBA hint badges (z = -2) & image-ID cache
│   └── scripts.rs     # Dynamic JS builders & include_str! query scripts
├── js/                # Standalone DOM JS scripts (loaded via include_str!)
├── engine/
│   ├── mod.rs
│   ├── cdp.rs         # NUL-terminated JSON framing (memchr) & pipe setup (fds 3 & 4)
│   ├── chrome.rs      # Binary discovery, launch, watchdog
│   ├── client.rs      # ChromeClient RPC & bootstrap hooks
│   ├── mux.rs         # HostMux per-client CDP multiplexer
│   ├── window.rs      # macOS headless WindowTracker
│   └── host.rs        # Shared per-profile Chrome host daemon (clap HostArgs)
├── term/
│   ├── mod.rs
│   ├── tty.rs         # Raw termios, alternate screen, modes, writer thread
│   ├── input.rs       # Incremental VT/Kitty-keyboard/SGR-mouse/APC parser
│   ├── size.rs        # TIOCGWINSZ, CSI 16 t, resize polling
│   ├── cursor.rs      # Pointer/Caret RGBA cursor sprite (z = -1)
│   ├── graphics/      # Kitty probe, shmem/temp/flate2(zlib-rs) transfer, encode/decode
│   └── layers/        # Scroll-shift detection, diff rects, z-stacked patches, budget
├── input/
│   ├── mod.rs
│   ├── caret.rs       # Caret motion types & parser (CaretDir, CaretUnit, parse_caret_motion)
│   ├── commands.rs    # BindingScope, CommandId, CommandSpec, ArgSpec, AppContext, scope validation
│   ├── mode.rs        # Mode & transient overlay state machine
│   └── keymap.rs      # Unified 9-scope Keymap, [keys.<scope>] overrides, counts, sequences, reverse lookup
└── ui/
    ├── mod.rs
    ├── backend.rs     # Custom ratatui Backend -> &mut Vec<u8>
    ├── bars.rs        # Optional 1-row top bar & 1-row bottom status bar
    ├── context_menu.rs # Contextual right-click menu overlay
    ├── dialog.rs      # Inline JS dialog modal
    ├── prompt.rs      # Inline line editor (?)
    ├── picker.rs      # Generic Telescope-style floating 2-pane picker
    ├── fuzzy.rs       # Reusable fuzzy scorer (nucleo-matcher)
    └── reader/        # Dual Reader Mode (extract, markdown, render, caret, jump, viewport sync)
```

---

## 6. Deferred / Out of Scope for v1

* Named/ephemeral profiles (`--profile`, `--incognito`).
* `tmux` DCS passthrough (`\x1bPtmux;...\x1b\\`) and Kitty `a=f` animation frame edits.
* Local-browser + `--ssh <host>` SOCKS proxy mode.
* Cross-origin iframe (OOPIF) hint scanning via per-frame CDP targets.
* `CSS.highlights` in-page find with match counts (v1 uses `window.find`).
* Interactive `:upload` file-chooser prompt.
* History view (reusing `ui/picker.rs`).
* External CLI / MCP control socket.
