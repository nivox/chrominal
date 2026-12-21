# CDP Integration & Shared Chrome Host

How **chrominal** launches, isolates, multiplexes, and recovers an externally installed Chrome/Chromium browser over the Chrome DevTools Protocol (CDP) without embedding a browser runtime or opening a debugging TCP port.

---

## 1. Overview & Value

A terminal browser that wants to render the modern web faces an architectural fork: either bundle Chromium/CEF (hundreds of megabytes, out-of-band security patching, heavy build) or drive the user's system-installed Chrome/Chromium. `chrominal` takes the external-engine path via Chrome's `--headless=new` mode and CDP.

Driving system Chrome reliably from a terminal introduces four non-trivial problems that naive CDP wrappers ignore:

1. **Local security boundary:** Opening `--remote-debugging-port=9222` exposes a localhost WebSocket that any process on the machine can attach to, read cookies from, or inject JavaScript into.
2. **Multi-window profile sharing:** Chrome enforces an exclusive lock on `--user-data-dir`. Without coordination, opening a second `chrominal` terminal window would either fail to start or require a separate cookie jar.
3. **Headless platform quirks:** Headless Chrome behaves differently from a desktop browser—on macOS it shrinks viewports by an invisible window-chrome margin and clamps widths to 500 px; everywhere, it lacks a clipboard, freezes on unrenderable WebAuthn passkey prompts, and has no native context menu.
4. **Throughput & failure isolation:** Screencast frames are megabytes of base64-encoded image data arriving up to 30 times per second, while web pages can run infinite JavaScript loops or hang Chrome startup on SSH keychain prompts.

`chrominal`'s CDP integration solves all four with a **pipe-only transport**, an **auto-spawned per-profile host daemon (`HostMux`)**, a **macOS `WindowTracker`**, and a set of **pre-document bootstrap hooks and watchdogs**.

---

## 2. Architectural Breakdown

`chrominal` separates the *terminal UI client* from the *Chrome-owning host*. Multiple `chrominal` windows talk over a private Unix domain socket (`chrominal.sock`) to a single background `--internal-chrome-host` process, which in turn speaks NUL-delimited CDP over two anonymous Unix pipes (`fd 3` and `fd 4`) to one headless Chrome process.

```text
┌─────────────────────────┐     ┌─────────────────────────┐
│   chrominal (Window A)  │     │   chrominal (Window B)  │
│  Main Loop + CDP Reader │     │  Main Loop + CDP Reader │
└────────────┬────────────┘     └────────────┬────────────┘
             │ NUL-JSON over Unix socket     │
             └──────────────┬────────────────┘
                            ▼  <profile>/chrominal.sock (0600)
          ┌──────────────────────────────────────────┐
          │   chrominal --internal-chrome-host       │
          │   • Accept thread + per-client readers   │
          │   • HostMux event loop (ID/target/sess)  │
          │   • Chrome reader (zero-parse fast path) │
          └─────────────────┬────────────────────────┘
                            │ fd 3 (write) / fd 4 (read)
                            │ anonymous Unix pipes (NUL-JSON)
                            ▼
          ┌──────────────────────────────────────────┐
          │  System Chrome / Chromium (--headless=new)│
          │  • Exclusive owner of <profile>/Default  │
          │  • Sandbox enabled, extensions disabled  │
          └──────────────────────────────────────────┘
```

### Component Responsibilities

| Component | Module | Responsibility |
| :--- | :--- | :--- |
| **Pipe & Framing** | `src/engine/cdp.rs` | Creates inherited pipes on fds 3 & 4, encodes/decodes NUL-delimited JSON frames |
| **Chrome Lifecycle** | `src/engine/chrome.rs` | Binary discovery, Rosetta detection, launch flags, 20 s startup watchdog, 3-stage shutdown |
| **Host Daemon** | `src/engine/host.rs` | Binds `chrominal.sock`, manages client threads, runs zero-parse screencast fast path, coordinates teardown |
| **CDP Multiplexer** | `src/engine/mux.rs` | Pure state machine (`HostMux`) that virtualizes one Chrome into isolated virtual browsers per client |
| **Client RPC** | `src/engine/client.rs` | Lock-coordinated host election (`connect_or_spawn`), request RTT tracking, ack queue, bootstrap hook installation |
| **Window Tracker** | `src/engine/window.rs` | Learns macOS headless chrome margins, rejects stale resize frames, crops 500 px-clamped frames |
| **Profile & Locks** | `src/profile.rs` | `0700` directory verification, `chrominal.lock` & `chrominal.start.lock`, pre-seeded `Default/Preferences` |

---

## 3. Pipe-Only CDP Transport & Framing

### Why `--remote-debugging-pipe` Instead of WebSockets

When Chrome is launched with `--remote-debugging-pipe`, it does not open a TCP port or speak HTTP/WebSocket. Instead, it expects the parent process to pass two open file descriptors:
* **fd 3:** Chrome reads CDP commands from here.
* **fd 4:** Chrome writes CDP responses and events here.

Because these are anonymous Unix pipes inherited across `fork`/`exec`, no other process on the system can discover or connect to Chrome's debugging interface, and `chrominal` avoids pulling in a WebSocket or async runtime stack.

### Safely Wiring File Descriptors 3 & 4

Wiring arbitrary pipes onto fixed fds `3` and `4` inside `pre_exec` has a classic Unix pitfall: if the OS happens to assign `child_read_fd = 4` and `child_write_fd = 3`, calling `dup2(child_read_fd, 3)` would silently close `child_write_fd` before it can be duplicated to `4`.

`chrominal` eliminates this collision upfront by lifting all four pipe endpoints to file descriptors `>= 10` with `F_DUPFD_CLOEXEC` right after `pipe()`:

```rust
// Conceptual flow of pipe creation + child pre_exec setup
let (child_read_fd, parent_write_fd) = make_pipe_high()?; // both fds >= 10, CLOEXEC set
let (parent_read_fd, child_write_fd) = make_pipe_high()?; // both fds >= 10, CLOEXEC set

// Inside CommandExt::pre_exec (async-signal-safe only):
dup2(child_read_fd, 3);
dup2(child_write_fd, 4);
clear_cloexec(3); // Chrome must inherit fds 3 and 4 across exec()
clear_cloexec(4);
close(child_read_fd);
close(child_write_fd);
// On Linux: prctl(PR_SET_PDEATHSIG, SIGKILL) prevents orphaned Chrome if host crashes
```

Two important invariants follow from this setup:
* **Parent endpoints stay `FD_CLOEXEC`:** Because `make_pipe_high` uses `F_DUPFD_CLOEXEC`, `parent_read_fd` and `parent_write_fd` automatically close in the child on `exec`, preventing Chrome from holding its own write end open (which would prevent EOF detection).
* **Parent closes child ends immediately after `spawn()`:** Otherwise, if Chrome crashes, the host's `read()` on `parent_read` would hang forever instead of receiving `Ok(0)` (EOF).

### NUL-Delimited JSON Framing (`FrameDecoder`)

On `--remote-debugging-pipe` (and identically on `chrominal.sock`), each CDP message is a UTF-8 JSON object terminated by a single NUL byte (`0x00`).

A subtle performance trap exists when reading large `Page.screencastFrame` messages: a single frame can be 500 KB–2 MB, arriving across dozens of 64 KB `read()` calls. Scanning from byte `0` of the accumulation buffer on every chunk would turn decoding into $O(n^2)$ work. `FrameDecoder` avoids this by remembering `scan_pos`—the exact offset already verified to contain no NUL byte—and searching only `&self.buf[self.scan_pos..]` with SIMD-accelerated `memchr::memchr(0, ...)`:

```rust
while let Some(rel) = memchr::memchr(0, &self.buf[self.scan_pos..]) {
    let pos = self.scan_pos + rel;
    if pos > 0 {
        // Split out complete frame [0..pos] without copying the remainder unnecessarily
        let mut rest = self.buf.split_off(pos + 1);
        std::mem::swap(&mut self.buf, &mut rest);
        rest.pop(); // drop trailing NUL
        out.push(rest);
    } else {
        self.buf.drain(..=pos); // skip stray leading NUL
    }
    self.scan_pos = 0; // remaining bytes haven't been scanned past the split
}
self.scan_pos = self.buf.len(); // next chunk only scans newly appended bytes
```

### Binary Discovery & the macOS Rosetta Trap

Before spawning, `discover_chrome` checks `--chrome` / `CHROMINAL_CHROME`, then standard macOS `.app` bundles (Chrome, Chromium, Brave, Edge), then `PATH`.

On Apple Silicon Macs, if an `x86_64` build of `chrominal` is running under Rosetta (`sysctl.proc_translated == 1`), spawning a universal Chrome binary normally would cause Chrome itself to launch under Rosetta, severely slowing V8 and compositing. `chrominal` checks `sysctl.proc_translated` and wraps the launch in `/usr/bin/arch -arm64 -x86_64 <chrome_bin>` so Chrome runs natively on `arm64`.

---

## 4. Shared Per-Profile Host & `HostMux`

### Why a Shared Host Daemon Exists

Chrome locks its profile directory (`--user-data-dir`). If two `chrominal` instances tried to launch Chrome against the same profile, the second would fail. Instead, `chrominal` uses a **two-lock election protocol** so the first window spawns a detached background host (`chrominal --internal-chrome-host ...`) and subsequent windows simply connect to `<profile>/chrominal.sock`:

```text
  Client A & Client B start concurrently
  ──────────────────────────────────────
  1. Fast path: try UnixStream::connect(chrominal.sock)
     └─ Succeeds immediately if host is already running.
  2. Slow path: acquire blocking flock(LOCK_EX) on chrominal.start.lock
     └─ Re-check UnixStream::connect(chrominal.sock) (double-checked locking)
        ├─ Client B succeeds here once Client A's host is up.
        └─ Client A spawns `--internal-chrome-host` in a new session (setsid())
           and polls connect() every 15 ms (up to 5 s).
```

Inside the host, `prepare_profile` acquires a **non-blocking** exclusive lock on `chrominal.lock` (guaranteeing at most one host process ever owns Chrome for a given profile), binds `chrominal.sock` with mode `0600` inside the `0700` profile directory, and pre-seeds `Default/Preferences` to disable Chrome's password manager and autofill prompts.

### Race-Free Teardown

When the last client disconnects (`mux.has_ever_had_client && writers.is_empty()`), a naive host might immediately unlink `chrominal.sock` and exit—creating a race where a brand-new `chrominal` window connects right as the host is shutting down.

To close this race, the host acquires the **same** `chrominal.start.lock` before tearing down, then drains `rx.try_recv()` for any client that connected just before the lock was acquired:
* If a new client arrived (`reconnected == true`), the host aborts shutdown and keeps serving.
* Otherwise, while still holding `chrominal.start.lock`, it shuts down Chrome, cleans up Chrome's SQLite `History*` files, and unlinks `chrominal.sock`. Any waiting client then wakes up, sees `connect()` fail, and cleanly elects a fresh host.

A separate 10-second orphan timeout also exits the host if no client ever connects after spawn.

### Virtualizing Chrome with `HostMux`

`HostMux` (`src/engine/mux.rs`) is a pure, deterministic state machine (no I/O, fully unit-testable) that makes a single Chrome process appear as an independent browser to each connected `chrominal` window.

#### 1. Request ID Rewriting
Every client starts its JSON-RPC `id` counter at `1`. `HostMux` assigns each outgoing request a unique host-wide `chrome_id`, stores `(client_id, client_req_id, ReqKind)` in `pending_reqs`, and restores `client_req_id` when Chrome replies.

#### 2. Intercepting Global Browser Commands
Two commands cannot be forwarded directly from an individual window:
* `Target.setDiscoverTargets`: The host enables target discovery once at startup; client requests receive an immediate synthetic `{ "id": req_id, "result": {} }`.
* `Browser.close`: A single window closing must not kill Chrome for other open windows. `HostMux` replies synthetically to the client; actual target cleanup happens when the client's socket closes (`on_client_disconnected` emits `Target.closeTarget` for only that client's targets).

#### 3. Target Ownership, `newWindow`, and Initial Tab Claiming
When Chrome starts, it already has one initial `page` target (the start page).
* **Window 1** calls `Target.getTargets`. Because Window 1 owns no targets yet (`can_claim_unowned == true`), `HostMux` assigns the unowned initial target to Window 1 and returns it.
* **Window 2** calls `Target.getTargets`. The initial target is already owned by Window 1, so `HostMux` filters it out and returns an empty `targetInfos` list.
* Seeing zero tabs, **Window 2** calls `Target.createTarget`. Because Window 2 owns no targets yet, `HostMux` injects `"newWindow": true` into `params`. That forces Chrome to create a separate top-level browser window for Window 2—critical so Window 2's `Browser.setWindowBounds` resizes don't resize Window 1!

#### 4. Solving the `Target.targetCreated` Ordering Race
Chrome emits `Target.targetCreated` events *before* sending the JSON-RPC response to `Target.createTarget`. When `Target.targetCreated` arrives for a brand-new `targetId`, `HostMux` does not yet know which client's `CreateTarget` request created it.

`HostMux` handles this with a small event buffer:

```text
  Client 2                     HostMux                       Chrome
     │                            │                             │
     ├─ Target.createTarget ─────►│ (pending_reqs has Create)   │
     │                            ├────── createTarget ────────►│
     │                            │                             │
     │                            │◄── Target.targetCreated(T2)─┤ (owner unknown yet!)
     │                            │    [buffer under T2]        │
     │                            │                             │
     │                            │◄── result: {targetId: T2} ──┤
     │◄─ result: {targetId: T2} ──┤    record target_owner[T2]=2│
     │◄─ Target.targetCreated(T2)─┤    flush buffered events    │
```

If Client 2 disconnected while `Target.createTarget` was in flight, `handle_create_target_response` drops the buffered events and immediately sends `Target.closeTarget(T2)` so no orphaned tab is leaked.

#### 5. Popups (`window.opener`) & Session Routing
* **Popups:** When a web page calls `window.open(...)` (e.g., an OAuth sign-in flow), Chrome emits `Target.targetCreated` with `"openerId": "T1"`. `HostMux` looks up `target_owner["T1"]`, automatically assigns the popup target to the same client, and routes the event exclusively to that window—preserving `window.opener` without leaking popups across windows.
* **Flattened sessions:** Clients attach to targets with `Target.attachToTarget(..., flatten: true)`. When Chrome replies with `sessionId`, `HostMux` records `session_owner[sid] = client_id` and `session_to_target[sid] = target_id`. All subsequent events carrying `"sessionId"` route straight to that client; when `Target.targetDestroyed` fires, all sessions bound to that target are evicted.

### Zero-Parse Screencast Fast Path

Parsing and re-serializing a 1 MB `Page.screencastFrame` JSON payload inside the host daemon would waste CPU and double memory allocations on every single frame. Instead, the host's Chrome reader thread (`spawn_chrome_reader` in `src/engine/host.rs`) inspects the raw NUL-stripped bytes before touching `serde_json`:

```rust
fn extract_screencast_session_id(raw: &[u8]) -> Option<String> {
    // 1. Check only the first 128 bytes for the screencast method name
    let head = &raw[..raw.len().min(128)];
    memchr::memmem::find(head, b"\"method\":\"Page.screencastFrame\"")?;

    // 2. Chrome places top-level "sessionId" near the end or start of the object.
    //    Scan the last 512 bytes first so we never touch megabytes of base64 data.
    let tail = &raw[raw.len().saturating_sub(512)..];
    [tail, head]
        .into_iter()
        .find_map(|slice| extract_quoted_field(slice, b"\"sessionId\":\""))
}
```

When this succeeds, the host re-appends the NUL byte and forwards the exact raw buffer straight to the owning client's `UnixStream`—**zero JSON parsing, zero base64 scanning, zero re-serialization**.

---

## 5. macOS Headless `WindowTracker`

On Linux, `Emulation.setDeviceMetricsOverride` cleanly controls the screencast frame size. On macOS, Chrome's `--headless=new` mode still backs each tab with a real Cocoa window geometry that introduces three quirks:

1. **Invisible chrome margin:** Chrome subtracts roughly **143 CSS pixels** vertically from the window bounds (for a hidden tab/toolbar strip) when sizing the viewport. Asking for a `800×600` window produces a `800×457` screencast frame.
2. **500 px minimum width:** macOS clamps window width to at least 500 px, even if the user's terminal pane is narrower (e.g., 400 CSS px).
3. **Post-resize screencast stall:** Resizing the headless window with `Browser.setWindowBounds` causes Chrome to stop emitting screencast frames until `Page.startScreencast` is restarted.

`WindowTracker` (`src/engine/window.rs`) encapsulates the workarounds:

* **Dynamic margin learning:** Starts with `learned_margin = (0, 143)` on macOS (`(0, 0)` on Linux) and requests `Browser.setWindowBounds` sized to `(max(vp_w + margin_w, 500), max(vp_h + margin_h, 100))`. Whenever a non-stale frame arrives whose `deviceHeight` disagrees with `window_bounds.height`, `observe_frame` updates `learned_margin.1 = window_bounds.1 - frame_css.1` (bounded to `<= 300` px) so Chrome version changes self-correct.
* **Stale-frame ring buffer:** Before changing `requested_viewport`, `WindowTracker` pushes the old viewport onto an 8-entry `recent_viewports` queue. In-flight frames from Chrome whose CSS dimensions match a recently vacated viewport are flagged as stale so they neither corrupt `learned_margin` nor flash old geometry.
* **Screencast restart trigger:** After `Browser.setWindowBounds` completes, the client marks `needs_screencast_restart` and restarts `Page.startScreencast`.
* **In-place RGB cropping:** When the terminal viewport is narrower than Chrome's 500 px floor, `crop_rgb_if_clamped` compacts each row in place (`rgb.copy_within`) to `target_w * 3` bytes per row and truncates the buffer, avoiding an extra allocation.

---

## 6. Headless Compatibility, Bootstrap Hooks & Resilience

Every time `chrominal` attaches to a tab (`install_page_hooks` in `src/engine/client.rs`), it configures the page session before navigation completes:

1. **`Emulation.setFocusEmulationEnabled(true)`** — Without this, headless tabs believe they are unfocused, hiding text carets and suppressing CSS `:focus` outlines.
2. **`Page.setInterceptFileChooserDialog(true)`** — Prevents `<input type="file">` clicks from opening an unreachable OS file dialog (surfaces a non-blocking status notice instead).
3. **`Emulation.setUserAgentOverride`** — Replaces `HeadlessChrome` with `Chrome` in both the User-Agent string and structured `userAgentMetadata` client hints (`brands`, `fullVersionList`, `platform`, `architecture`) so normal websites don't serve broken fallback layouts.
4. **Two-way JS ↔ Rust bridge:** Registers six `Runtime.addBinding` callbacks and injects `src/js/bootstrap_hooks.js` via `Page.addScriptToEvaluateOnNewDocument` (so hooks run in every new document before page scripts):

| Binding | Trigger in Page | Subtlety Handled |
| :--- | :--- | :--- |
| `__chrominal_focus` | `focusin` / `focusout` (capture phase) | `focusout` defers via `setTimeout(..., 0)` and checks `document.activeElement` so moving focus directly from one `<input>` to another doesn't briefly drop out of `Insert` mode |
| `__chrominal_copy` | `copy`, `cut`, and wrapped `navigator.clipboard.writeText` | Bridges page copies into terminal **OSC 52** so copying works locally and over SSH; swallows headless permission rejections on the wrapped promise |
| `__chrominal_selection` | `selectionchange` | Only fires on empty ↔ non-empty transitions (`hasSel !== lastHasSel`) to avoid flooding CDP on every drag pixel; tells Normal mode whether `y` should copy selection or wait for `yy`/`yf` |
| `__chrominal_scroll` | `scroll`, `resize`, `load` | Debounced to 50 ms and emits only when integer percentage changes; inspects `#__chrominal_reader` when the HTML Reader overlay is active |
| `__chrominal_contextmenu` | `contextmenu` (bubble phase) | Defers via `setTimeout(..., 0)` and re-checks `!e.defaultPrevented` so web apps with custom right-click menus (e.g., Google Docs, Figma) keep their menus while unhandled right-clicks open `chrominal`'s TUI context menu |
| `__chrominal_notice` | Intercepted `navigator.credentials.get/create` | Rejects non-conditional `publicKey` (WebAuthn passkey) calls with `NotAllowedError` and notifies the user, preventing unrenderable OS passkey sheets from wedging headless Chrome and letting sites fall back to password/OTP login |

### Failure-Mode Resilience

* **20-Second Startup Watchdog (`chrome.rs`):** On headless macOS or Linux over SSH, Chrome can hang indefinitely waiting on a Keychain or Secret Service GUI prompt. `ChromeProcess::spawn` starts a background watchdog thread waiting on a `Condvar` for 20 s. The first message received from Chrome disarms it; if the timer expires, the watchdog `SIGKILL`s Chrome and prints actionable guidance (`--use-mock-keychain` / `--password-store=basic`).
* **3-Stage Graceful Shutdown (`chrome.rs`):** On exit (`SIGINT`, `SIGTERM`, `SIGHUP`), the host sends `Browser.close` so Chrome flushes cookies and `localStorage` cleanly to disk, polling `try_wait` for up to **2 s**. If Chrome doesn't exit, it escalates to `SIGTERM` (500 ms), then `SIGKILL`.
* **5-Second Stuck-Page Probe (`viewport.rs`, `app/mod.rs`):** If a page enters an infinite JavaScript loop, CDP navigation or evaluation commands on that renderer will never complete. Before issuing navigation commands, `chrominal` sends a lightweight `Runtime.evaluate(0)` probe. If the probe goes unanswered for **5 seconds**, the main loop sends `Runtime.terminateExecution` to abort the runaway script and recover the tab.
* **CDP RTT Telemetry (`client.rs`):** Every non-ack request pushes `(id, Instant::now())` into a bounded 32-entry ring (`pending_rtts`). When the matching response arrives, `take_rtt_ms` feeds the measured round-trip time into `ScreencastController`, allowing adaptive frame pacing and render-DPR scaling to react when Chrome is overloaded.

---

## 7. Assumptions, Invariants & Trade-offs

### Key Invariants

1. **Single host per profile:** `chrominal.lock` (`LOCK_EX | LOCK_NB`) guarantees at most one host process ever spawns Chrome for a given profile directory; `chrominal.start.lock` (`LOCK_EX`) serializes both host startup and last-client teardown.
2. **Same-UID trust boundary:** `<profile>` is verified to be a non-symlink directory owned by `geteuid()` with mode `0700`, and `chrominal.sock` is `0600`. Any process running as the same user can still connect to `chrominal.sock`, which is the documented local trust boundary.
3. **Host never mutates screencast payloads:** The zero-parse fast path assumes Chrome's `Page.screencastFrame` JSON places `"method":"Page.screencastFrame"` within the first 128 bytes and `"sessionId":"..."` within either the first 128 bytes or the last 512 bytes. If Chrome ever changes that layout, `extract_screencast_session_id` safely returns `None` and falls back to full `serde_json` parsing—correctness is never compromised.
4. **No `--no-sandbox`, no extensions:** Chrome's renderer sandbox is always preserved, and `--disable-extensions` prevents rogue or incompatible extensions from altering DOM/CDP behavior.
5. **History is not persisted:** On host shutdown, Chrome's SQLite `History*` files are removed while cookies, sessions, and `chrominal_bookmarks.json` are preserved.

### Trade-offs & Alternatives Considered

* **Pipe transport vs. `--remote-debugging-port`:** Pipes require low-level `fcntl`/`dup2`/`pre_exec` code and a custom host daemon for multi-window sharing, whereas a TCP port could be shared directly by clients. The pipe + Unix socket design was chosen because it eliminates local TCP exposure, avoids WebSocket dependencies, and lets `HostMux` isolate tabs/windows cleanly across clients.
* **Synchronous OS threads vs. async runtime (`tokio`):** The host and client use blocking I/O on dedicated OS threads (`mpsc::channel`). Because each host serves a handful of local terminal windows and one Chrome pipe, thread-per-connection keeps the binary lean, avoids async cancellation hazards around `flock`/`pre_exec`, and keeps `HostMux` a synchronous, zero-dependency state machine.
* **Zero-parse fast path vs. streaming JSON parser:** Scanning only the 128-byte head and 512-byte tail with `memchr::memmem` is ~20 lines of code and achieves effectively zero overhead for the 99% hot path (`Page.screencastFrame`), with automatic fallback to `serde_json` for everything else.
