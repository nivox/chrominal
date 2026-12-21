# Architecture

Technical architecture of **chrominal** — a keyboard-first, Vim-style terminal web browser driven by an externally installed Chrome/Chromium instance and rendered via the Kitty graphics protocol.

---

## 1. Goals & Non-Goals

### Goals
* **External browser engine only:** Drive the system-installed Chrome or Chromium binary with a dedicated profile. Security patches come from the OS/package manager rather than an embedded Electron/Chromium runtime.
* **Pixel-accurate terminal rendering:** Render web pages using the Kitty graphics protocol with differential scroll/patch updates so interaction feels responsive both locally and over SSH.
* **Cross-platform Unix:** Support macOS (Apple Silicon and Intel) and Linux, including headless machines accessed over SSH (no X11/Wayland required).
* **Lean Rust binary:** Prefer well-established, actively maintained dependencies when they meaningfully reduce complexity, improve correctness, or improve performance (`base64`, `clap`, `flate2` with `zlib-rs`, `libc`, `memchr`, `nucleo-matcher`, `png`, `serde`/`serde_json`, `textwrap`, `zune-jpeg`, plus `ratatui` core with `default-features = false` and no `crossterm`). Avoid unnecessary runtime/framework overhead (no async runtime, no WebSocket library, and no terminal abstraction layer that fights custom Kitty/VT protocol control).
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
* **Main thread:** Owns all mutable state (tabs, mode state machine, `Layers` compositor, `ratatui` buffer, pending CDP request map). Each iteration drains everything queued on the channel and coalesces bursts:
  * Multiple pending screencast frames → keep only the newest.
  * Burst of mouse moves → keep only the last.
  * Burst of wheel ticks → sum into one scroll event.
* **Frame decoder thread:** Single-slot worker (`FrameDecoderThread`, latest-frame-wins) that runs `base64::decode` and PNG/JPEG decoding off the main thread so keyboard and mouse input remain responsive during video or heavy pages. Each request carries a `frame_gen` generation counter so stale frames from a previous tab/resize/zoom are discarded.
* **Background writer thread:** Owns stdout writes so a slow terminal or congested SSH link never stalls input dispatch to Chrome. `WriterThread::submit` appends pending bytes without dropping (so `a=d` deletes and `ratatui` UI diffs are never lost), while the main thread gates new page-frame rendering on `writer.is_idle()` and wakes on `WriterIdle`. On exit, the main thread waits at most **1 second** for the writer so a wedged terminal cannot hang shutdown.

---

## 3. Browser Engine & CDP Transport (`src/engine/`)

### Binary Discovery & Rosetta
* Checks `--chrome` / `CHROMINAL_CHROME` first, then standard macOS `.app` bundles (`/Applications/Google Chrome.app/...`, `Chromium.app`, `Brave Browser.app`, `Microsoft Edge.app`), then `PATH` (`google-chrome`, `google-chrome-stable`, `chromium`, `chromium-browser`, `brave-browser`, `microsoft-edge`).
* On macOS, checks `sysctl.proc_translated`: if an Intel build runs under Rosetta on Apple Silicon, Chrome is launched via `/usr/bin/arch -arm64 -x86_64 <binary>` so V8 runs natively.

### Pipe Transport (`cdp.rs`)
* Launches Chrome with `--remote-debugging-pipe` instead of `--remote-debugging-port`.
* Creates two Unix pipes, lifts their fds above 10 with `F_DUPFD_CLOEXEC`, and in `CommandExt::pre_exec` duplicates them onto **fd 3** (Chrome reads) and **fd 4** (Chrome writes).
* Messages are JSON objects terminated by a single NUL byte (`0x00`). No TCP port is opened and no WebSocket library is required.

### Launch Flags & Lifecycle (`chrome.rs`)
* Core flags:
  * `--headless=new`
  * `--remote-debugging-pipe`
  * `--user-data-dir=<profile>`
  * `--force-device-scale-factor=<scale>`
  * `--hide-scrollbars`, `--no-first-run`, `--no-default-browser-check`
  * `--disable-extensions`
  * `--disable-features=PasswordManagerOnboarding,AutofillServerCommunication`
  * Optional `--autoplay-policy=user-gesture-required` when `--no-autoplay` is passed.
* **Sandbox stays ON:** Never passes `--no-sandbox`.
* **Startup watchdog (20 s):** A watchdog thread kills Chrome if it does not answer initial CDP handshakes within 20 seconds (catches macOS Keychain or Linux keyring hangs over SSH) and reports actionable guidance. On headless SSH environments where keychain prompts block startup, `--use-mock-keychain` (macOS) or `--password-store=basic` (Linux) can be used, with the documented tradeoff that cookies are stored unencrypted inside the `0700` profile directory.
* **Clean shutdown & orphan prevention:** Handles `SIGINT`, `SIGTERM`, and `SIGHUP` (dropped SSH sessions). Sends `Browser.close` so cookies/storage flush to disk, waits up to **2 seconds**, then escalates to `SIGTERM` → `SIGKILL`. On Linux, sets `PR_SET_PDEATHSIG(SIGKILL)` in `pre_exec` so an abrupt crash of `chrominal` does not leave orphaned headless Chrome processes.

### Shared Per-Profile Host (`host.rs`)
* Multiple `chrominal` instances share a single headless Chrome process per profile, behaving like multiple windows of the same browser (shared cookies, storage, and sessions; independent viewports, tabs, and UI state).
* On startup, `ChromeClient::connect_or_spawn` connects to `<profile>/chrominal.sock` (`0600` inside the `0700` profile directory). If no host is running, it serializes startup election with `chrominal.start.lock` and spawns a detached `--internal-chrome-host` process (`setsid()`, null stdio) that holds `chrominal.lock`, binds `chrominal.sock`, and owns the `ChromeProcess` pipes.
* **`HostMux` CDP multiplexer:** Rewrites client JSON-RPC request IDs onto Chrome's single pipe, injects `"newWindow": true` on the first `Target.createTarget` for each additional window, isolates `Target.getTargets`, `Target.targetCreated`, `openerId`, and `sessionId` events per client, and intercepts `Browser.close` so one window cannot terminate Chrome for others. `Page.screencastFrame` events bypass JSON parsing/re-serialization in the host by extracting the top-level `sessionId` from the raw frame head/tail and forwarding the exact NUL-terminated bytes straight to the owning client.
* When a client disconnects, the host closes only that client's targets; when the last client disconnects, the host serializes teardown with `chrominal.start.lock`, unlinks `chrominal.sock`, cleanly shuts down Chrome, and exits.

### `TabManager` & CDP Session Multiplexing (`src/tabs.rs`)
* Enables `Target.setDiscoverTargets(true)` and attaches to each page target with `Target.attachToTarget(..., flatten: true)` so every tab has its own `sessionId` over the single pipe.
* Page-opened windows/popups (`Target.targetCreated` with `type == "page"`) are attached automatically and linked to their `opener` tab, preserving `window.opener` for OAuth/sign-in flows.
* **Single active screencast:** Only the currently visible tab runs `Page.startScreencast`. Background tabs stop screencasting to save CPU and retain their last decoded frame plus a downscaled thumbnail for instant switching and tab-picker previews.

### Screencast Capture & Pacing
* **Adaptive `PNG ↔ JPEG` & render-DPR screencast:** Defaults to `--format auto` (overridable via `--format png|jpeg` and `--quality 1-100`, default `85`) and `--render-scale auto` (overridable via `--render-scale <f64>`). Starts in full-resolution lossless `PNG`, switches to `JPEG` on 3 consecutive heavy frames (`≥ 500 KB`, `≥ 20 ms` decode, or `≥ 35 ms` client pipeline time, even for small continuous animations) or heavy bursts (`≥ 4` substantial frames with `≥ 250 KB` or `≥ 15 ms` decode in 500 ms), and upgrades back to lossless `PNG` after 500 ms with no non-noop visual changes or scroll input (with a 1.5 s cooldown). When `--render-scale auto` is active and client frame time (`b64 + decode + layers`) remains `≥ 30 ms` or CDP command RTT `≥ 80 ms` for 3 consecutive frames, `ScreencastController` steps down through render tiers (`1.0× → 0.75× → 0.5× [everyNthFrame=2] → 0.375× [everyNthFrame=3]`, floored at `1.0` DPR so 1× displays stay sharp), updating `Emulation.setDeviceMetricsOverride` and `Page.startScreencast` (`maxWidth`/`maxHeight`/`everyNthFrame`); it steps back up after 5 consecutive fast frames (`≤ 12 ms` and RTT `≤ 30 ms`). Format/tier switches flush pending acks and send `Page.stopScreencast` before `Page.startScreencast`.
* **Why `Page.startScreencast` over `Page.captureScreenshot`:** Benchmarked pull-based `Page.captureScreenshot` with `clip` (covering only `is_lossy` placements) and `optimizeForSpeed: true` against HN, Reddit, `docs.commercetools.com`, and YouTube (`2000×1060`). Chrome's `captureScreenshot` round-trip took `59–94 ms` (`28–53 ms` on YouTube idle) — 2–3× slower than `Page.startScreencast(png)` (`22–34 ms`) because it issues a separate compositor `CopyOutputRequest` rather than tapping the compositor frame sink. In addition, stacked scroll strips quickly expand the lossy bounding box to nearly full viewport, and small background animations re-dirty strips into repeated ping-pong captures. Native-resolution `Page.startScreencast` with `Layers` mixed-quality strip preservation is both faster and simpler.
* **Stall recovery:** A 1.5 s post-load watchdog restarts the screencast if a page finishes loading without emitting a frame.
* **Session-tagged FIFO ack queue:** Every `Page.screencastFrame` is acknowledged with `Page.screencastFrameAck` in order (dropping an ack stalls Chrome permanently). Pending acks are flushed before tab switches or screencast restarts.
* **Adaptive duty-cycle pacing:** Active acks are gated on `writer.is_idle() && !decoder.is_busy()`, acknowledge **one frame per interval**, respect `--max-fps` (default `30`), and enforce a post-frame cooldown proportional to client frame cost (`> 20 ms`) and CDP RTT (`> 60 ms`, capped at `300 ms`) so slow hardware always retains headroom for user input:
  * Active input/command within 500 ms: at most `1 / max_fps` (~33 ms at 30 fps).
  * Passive animation / substantial visual change `>= 16_000 px` within 1.5 s: at most once every 66 ms (~15 fps).
  * Post-input settle (500 ms – 2 s): at most once every 100 ms (~10 fps).
  * Idle static / subtle animation (> 2 s) or TUI overlay open (`:`, picker, reader, context menu): at most once every 400 ms (~2.5 fps).
  * Terminal unfocused (mode `1004` focus-out): at most once every 500 ms (~2 fps).

### macOS Headless Window Tracker
On macOS, `--headless=new` sizes screencast frames to the headless window minus a chrome frame margin (~143 px vertically), stops emitting frames after a window resize until the screencast restarts, and enforces a 500 px minimum window width:
* Track each tab's `Window` (`Browser.getWindowForTarget` / `Browser.setWindowBounds`).
* Size the window to `viewport + learned_margin` (initially `(0, 143)`), updating the margin dynamically when a non-stale frame disagrees.
* Remember recent viewports/window sizes to ignore in-flight stale frames.
* Restart `Page.startScreencast` once `Browser.setWindowBounds` replies.
* Crop frames whose width exceeds the requested viewport (when macOS clamps to 500 px).

### Bootstrap Hooks & Page Compatibility
Installed on every attached tab via `Page.addScriptToEvaluateOnNewDocument` and `Runtime.addBinding`:
* **Focus emulation:** `Emulation.setFocusEmulationEnabled(true)` so text carets and `:focus` styles render in headless mode.
* **Clipboard bridge:** Hooks `copy`/`cut` events and `navigator.clipboard.writeText`, forwarding text through a binding so `chrominal` emits **OSC 52** to the terminal (works locally and over SSH).
* **Passkey refusal:** Rejects non-conditional `navigator.credentials.get/create` (`publicKey`) with `NotAllowedError` and notifies the UI, preventing unshowable headless WebAuthn sheets from hanging mouse/key input and allowing sites to offer fallback sign-in.
* **Editable focus hook:** Reports `focusin`/`focusout` on `<input>`, `<textarea>`, and `contenteditable` elements to drive automatic Insert mode transitions.
* **Selection hook:** Listens for `selectionchange` and reports non-empty selection state transitions through `__chrominal_selection` so `y` in Normal mode copies selected text immediately while preserving `yy`/`yf` when nothing is selected.
* **Context menu hook:** Listens for `contextmenu` in the bubble phase and defers via `setTimeout(..., 0)` to check `!e.defaultPrevented`; unhandled right-clicks report element context (`x`, `y`, `href`, `src`, `selection`, `editable`) through `__chrominal_contextmenu` to open a TUI context menu without interfering with web apps that implement custom right-click menus.
* **File choosers & JS dialogs:** Enables `Page.setInterceptFileChooserDialog(true)` (surfaces a status notice in v1) and listens for `Page.javascriptDialogOpening` (presents an inline modal so an open dialog never freezes the page).
* **Stuck-page probe:** Before navigation commands that can block on an infinite JS loop, sends a lightweight `Runtime.evaluate(0)` probe; if unanswered for 5 s, terminates execution off-thread via `Runtime.terminateExecution`.
* **UA & client-hint consistency:** Replaces `HeadlessChrome` with `Chrome` in `Emulation.setUserAgentOverride` and supplies matching `userAgentMetadata` client hints for normal site compatibility (no CAPTCHA or anti-bot bypassing).

---

## 4. Terminal Layer & Rendering Pipeline (`src/term/`)

### Startup Capability Probing
Before launching Chrome:
1. Check `TMUX`, `STY`, `ZELLIJ` — warn/exit clearly if the terminal does not answer Kitty graphics (multiplexers are out of scope for v1).
2. Send a 1-px Kitty graphics query (`a=q`) followed by Primary Device Attributes (`DA1`). Since terminals reply in order, receiving `DA1` without a Kitty reply means Kitty graphics are unsupported.
3. Send a 1-px POSIX shared-memory query (`a=q,t=s`) and a 1-px temp-file query (`a=q,t=t`, preferring `/tmp`) to detect whether the terminal shares local memory/filesystem (succeeds locally; fails over SSH).
4. Send a `DECRQM` query (`CSI ? 1016 $ p`) to confirm SGR pixel-mouse support, plus terminal identity (`XTVERSION` / `TERM_PROGRAM`) to detect known quirks (e.g., WezTerm's overlapping-placement bug → force whole-frame mode).

### Terminal Modes, Sizing & Input
* Raw `termios`, alternate screen, synchronized updates (`CSI ? 2026 h/l`), focus reporting (`1004`), bracketed paste (`2004`), SGR mouse (`1000;1003;1006`, plus pixel-mouse `1016` when confirmed by `DECRQM`). Mouse movement, clicks (with multi-click `clickCount` 1–3 tracking for double/triple-click), drags (with `buttons`/`modifiers`), and wheel events are mapped to CSS pixels (accounting for top bar offset, `scale`, and `zoom_pct`) and forwarded in Normal, Browser, and Insert modes (interactive with the context menu overlay when open; ignored over other overlays and in Pointer/Caret/Hints/Jump). The last mouse CSS position seeds direct Pointer (`M`) and Caret (`C`) entry. Keyboard scrolls (`j`/`k`/`h`/`l`/`d`/`u`) coalesce per batch into a single compositor-level `mouseWheel` event.
* **Kitty keyboard protocol (level 1, `CSI > 1 u`) & xterm `modifyOtherKeys` (`CSI > 4 ; 1 m`):** Disambiguates `Esc`, `Shift+Esc`, `Shift+Enter`, `Ctrl+I` vs `Tab`, and `Cmd` on macOS across both Kitty-protocol and legacy xterm/WezTerm terminals. In terminals without either extension, a ~15–25 ms timeout disambiguates a lone `Esc` from an escape sequence prefix.
* **Size & DPR:** Reads `TIOCGWINSZ` (falling back to `CSI 16 t` for cell pixel dimensions), refreshed via `SIGWINCH` and a 100 ms poll for late pane-layout updates. When `--scale` is omitted, CSS layout scale is inferred purely from terminal cell pixel dimensions (`2.0` when `cell_h >= 26 || cell_w >= 14`, else `1.0`) and updated on resize so remote clients and mixed-DPI monitors work automatically. CSS layout scale and Chrome render DPR (`--render-scale`) are decoupled: zoom divides the CSS viewport by `scale * (zoom_pct / 100)` while `deviceScaleFactor` uses the active render DPR (scaled by zoom), with Kitty/terminal `target_cells` upscaling when render DPR is below layout scale.

### Z-Index Layering Contract
```text
  Top    │ Terminal text layer (ratatui bars, prompts, Telescope borders/list, hint pills)
  ───────┼────────────────────────────────────────────────────────────────────────────────
  z = -1 │ Above cell backgrounds, below text: Pointer/Caret sprite & Telescope preview
  ───────┼────────────────────────────────────────────────────────────────────────────────
  z < -2³⁰│ Below text AND cell backgrounds (base -2_000_000_000): Page base & delta strips
```

### Differential `Layers` Compositor (`layers/`)
To keep SSH bandwidth and local latency minimal while preserving text sharpness, each decoded PNG/JPEG is compared against the exact frame currently on screen using single-pass 16-byte chunked diffing (exact `tol=0` for PNG; `tol=8` for JPEG→JPEG; `tol=18` when comparing incoming JPEG against existing crisp PNG placements so DCT ringing never overwrites static lossless text):
1. **Horizontal-band scroll detection:** When scroll/key input occurred recently, divide the frame into cell-wide columns (sampling up to 32 columns for hinted scroll verification). If a contiguous horizontal band covering ≥33% of viewport width shares a dominant non-zero vertical shift `[sx0, sx1]`, leave fixed sidebars outside `[sx0, sx1]` untouched, shift placements inside `[sx0, sx1]` via `a=p`, and horizontally split placements that span across `sx0`/`sx1` into clipped `a=p` placements referencing the same `image_id` and preserving their original `z` plane (zero pixel re-uploads and no z-order inversion over newer sidebar/overlay deltas).
2. **Re-placement, mixed-quality retention & screen-accurate `prev_rgb`:** Existing Kitty images are re-placed with shifted source rects (`x,y,w,h`) and sub-cell pixel offsets (`X,Y`), retaining scrolled-off images up to **2 pages** of height for instant scroll-back. `Layers` tracks per-placement `is_lossy` state and updates `prev_rgb` strictly for actually uploaded delta rects, so unchanged PNG regions keep their exact lossless reference pixels during JPEG bursts and only lossy strips are upgraded when PNG resumes.
3. **Cropped, coalesced delta rects & covered-strip eviction:** Remaining changed regions are cropped to their horizontal bounding box (splitting across exposed-band transitions and >2× width jumps, then coalescing vertical gaps ≤8 px with compatible widths to avoid micro-strip fragmentation), uploaded as raw RGB rects with ascending `z` (still `< -2³⁰`), and any prior placement fully covered by a new rect is immediately evicted and freed. Downscaled captures (if any) scale cleanly to the viewport via cell-snapped `c`/`r` placements.
4. **Compaction, reset & memory budget:** Past **96 placements** or **200 MB** of terminal image bytes, compact into a whole frame; flatten stacked patches when idle; emit `a=d,d=A` on `reset()` (tab switch, resize, zoom, `:topbar`) so no ghost placements can survive. Fall back to whole-frame PNG when >50% of the page changed or on WezTerm.

### Transfer Paths
* **Local shared memory (`t=s,f=24`, primary):** Write raw RGB pixels into a `0600` POSIX shared memory object (`/chr-<pid>-<n>`); the terminal opens, reads, and unlinks it. Unread objects are reaped after 64 draws and on exit.
* **Local temp file (`t=t,f=24`, fallback):** Write raw RGB pixels into a `0700` `mkdtemp` directory (preferring `/tmp`, then `$TMPDIR`, `0600` files); the terminal reads and unlinks each file. Unread files are reaped after 64 draws, and stale directories from crashed processes are cleaned at startup.
* **Remote / SSH (`t=d,f=24,o=z`):** Compress rects with zlib level 3 (`flate2` backed by `zlib-rs`) and transmit inline in 4096-byte base64 chunks (passing through Chrome's PNG `f=100` for whole PNG frames). *(Tip: on OpenSSH 10+, setting `ObscureKeystrokeTiming no` for trusted hosts removes the 20 ms small-packet pacing delay.)*

### `ratatui` Integration (`src/ui/backend.rs`)
* Uses `ratatui` core only (`default-features = false`, **no** `crossterm`) with a small custom `Backend` writing ANSI escapes into `&mut Vec<u8>`.
* **Atomic frames:** Kitty image commands (with `C=1` so the cursor does not move) are written first, followed by `ratatui`'s cell diff, followed by final cursor placement (when a prompt is active) — all wrapped in a single `CSI ? 2026 h ... CSI ? 2026 l` synchronized update flushed by the writer thread.
* **Transparency vs. masking:** Uncovered viewport cells remain `Color::Reset` (transparent, exposing the `z < -2³⁰` page). Floating modals (Telescope picker, JS dialogs) set an explicit `.bg(...)` to mask the page; when closed, `ratatui`'s diff resets those cells to `Color::Reset`, revealing the page without resending pixels.

---

## 5. Security Model

* **External browser boundary:** Zero embedded Chromium/Electron code; security updates come directly from the user's system browser.
* **No debugging TCP port:** CDP runs strictly over inherited anonymous Unix pipes (`--remote-debugging-pipe`), inaccessible to other local users or processes.
* **Chrome sandbox preserved:** `--no-sandbox` is never enabled by default.
* **Isolated profile (`0700`) & shared Chrome host:** Stored under `~/.local/share/chrominal/profile` (or `$XDG_DATA_HOME/chrominal/profile`), with directory ownership verification, extensions disabled, and password manager/autofill pre-disabled in `Default/Preferences`. Multiple `chrominal` instances share a single auto-spawned per-profile Chrome host process over a `0600` Unix domain socket (`chrominal.sock`) inside the `0700` profile directory, acting as independent Chrome windows (each with its own tabs and viewport). The host holds `chrominal.lock` and automatically shuts down Chrome and exits when the last window closes.
* **Private temp frames (`0700`/`0600`):** Local `t=t` frame directory is created with `mkdtemp` (`0700`, refusing symlinks in shared `$TMPDIR`) and per-file `0600` permissions so authenticated page frames cannot be read by other users.
* **Terminal escape sanitization:** All untrusted page-sourced strings (titles, URLs, dialog messages, link labels) have control characters (`C0`, `C1`, `ESC`, `DEL`) stripped or replaced before being written to the terminal.

---

## 6. Proposed Module Layout

```text
src/
├── main.rs            # Entry point, signal handling, startup/teardown
├── cli.rs             # CLI flags (clap) & environment variables
├── tabs.rs            # TabManager, MRU, opener links, cached frames/thumbnails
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
│   ├── mod.rs         # HintSession, HintTarget, render_hints, JSON parsers
│   ├── layout.rs      # Prefix-free labels, SlotAllocator, incremental jump hints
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
│   ├── caret.rs       # Shared Vim-style caret keymap
│   ├── commands.rs    # CommandId, CommandSpec, ArgSpec, AppContext registry
│   ├── mode.rs        # Mode & transient overlay state machine
│   └── keymap.rs      # Data-driven Keymap, counts, multi-key sequences, reverse shortcut lookup
└── ui/
    ├── mod.rs
    ├── backend.rs     # Custom ratatui Backend -> &mut Vec<u8>
    ├── bars.rs        # Optional 1-row top bar & 1-row bottom status bar
    ├── context_menu.rs # Contextual right-click menu overlay
    ├── dialog.rs      # Inline JS dialog modal
    ├── prompt.rs      # Inline line editor (?)
    ├── picker.rs      # Generic Telescope-style floating 2-pane scrollable picker (Tabs, Links, Outline, Bookmarks, Cookies, Live Search, Commands) with plain/Markdown/thumbnail preview
    ├── reader.rs      # Dual Reader Mode (HTML overlay + textwrap reader + viewport sync + $EDITOR handoff)
    └── fuzzy.rs       # Reusable fuzzy scorer (nucleo-matcher)
```

---

## 7. Deferred / Out of Scope for v1

* Named/ephemeral profiles (`--profile`, `--incognito`).
* `tmux` DCS passthrough (`\x1bPtmux;...\x1b\\`) and Kitty `a=f` animation frame edits.
* Local-browser + `--ssh <host>` SOCKS proxy mode.
* Cross-origin iframe (OOPIF) hint scanning via per-frame CDP targets.
* `CSS.highlights` in-page find with match counts (v1 uses `window.find`).
* Interactive `:upload` file-chooser prompt.
* History view (reusing `ui/picker.rs`) and user-configurable keymap files.
* External CLI / MCP control socket.
