# Adaptive Screencast Streaming & Pacing

How **chrominal** streams frames from headless Chrome to the terminal so static pages stay lossless and razor-sharp, scrolling and video stay fluid, and slow CPUs or congested SSH links never starve keyboard and mouse input.

---

## 1. Overview & Value

Streaming a live web browser into a terminal has two competing goals:
* **Visual fidelity when reading:** Crisp text and UI chrome demand full-DPI, lossless PNG frames.
* **Responsiveness under motion or load:** Scrolling, animations, video, HiDPI viewports (e.g. `2000×1200+` px), slow CPUs, or SSH links can easily saturate PNG encoding/decoding or the PTY write pipe, causing input lag measured in seconds.

A fixed configuration fails in one direction or the other: always-PNG stutters on heavy pages; always-JPEG blurs text permanently; uncapped frame rates flood the terminal and starve keystrokes.

`chrominal` resolves this with a **closed-loop adaptive streaming pipeline** (`src/app/screencast.rs`, `src/app/decoder.rs`, `src/app/viewport.rs`, `src/term/tty.rs`) combining:
1. An **off-thread, latest-frame-wins decode & write pipeline** with strict backpressure.
2. **Activity-aware duty-cycle ACK pacing** with dynamic CPU/RTT cooldowns.
3. **Hysteretic `PNG ↔ JPEG` switching** that degrades during bursts and upgrades back to lossless PNG once the page settles.
4. **Adaptive render-DPR tiers** that reduce rasterization resolution and frame frequency under sustained overload **without triggering CSS layout reflows**.

---

## 2. Architectural Breakdown

Frames flow through three decoupled stages connected by bounded backpressure, all orchestrated by the single-owner main loop:

```text
  Chrome (--headless=new)
    │  Page.screencastFrame (base64 PNG/JPEG + metadata)
    ▼
  ┌─────────────────────────────────────────────────────────────────────┐
  │ Main Thread (src/app/mod.rs)                                        │
  │ • Coalesces burst of incoming frames → keeps only `newest_frame`    │
  │ • Pushes (session_id, frame_id) onto FIFO `chrome.ack_queue`        │
  │ • Stamps `frame_gen` (bumped on tab switch / resize / zoom)         │
  │ • Runs `ScreencastController` (format, render tier, ACK pacing)     │
  └──────────┬──────────────────────────────▲───────────────────────────┘
             │ DecodeRequest (1-slot)       │ AppEvent::FrameDecoded
             ▼                              │
  ┌──────────────────────────┐    ┌─────────┴───────────────────────────┐
  │ FrameDecoderThread       │    │ Layers Compositor (on Main Thread)  │
  │ • Single-slot overwrite  │    │ • Runs only when `writer.is_idle()` │
  │ • base64 + PNG/JPEG dec  │    │ • Diffs RGB, emits Kitty commands   │
  │ • macOS 500px RGB crop   │    └─────────┬───────────────────────────┘
  └──────────────────────────┘              │ Vec<u8> (append, never drop)
                                            ▼
                                  ┌─────────────────────────────────────┐
                                  │ WriterThread (src/term/tty.rs)      │
                                  │ • Wraps in CSI ? 2026 h ... l       │
                                  │ • Writes to stdout/PTY              │
                                  │ • Fires WriterIdle → wakes Main     │
                                  └─────────────────────────────────────┘
```

### Why `Page.startScreencast` Instead of Pull-Based `Page.captureScreenshot`

An intuitive alternative is to capture frames on demand with `Page.captureScreenshot` (optionally clipped to dirty regions). Benchmarks in `chrominal` against Hacker News, Reddit, documentation sites, and YouTube (`2000×1060`) showed `Page.captureScreenshot` took **59–94 ms** per round-trip—**2–3× slower** than `Page.startScreencast(png)` (**22–34 ms**)—because `captureScreenshot` issues an out-of-band compositor `CopyOutputRequest` rather than tapping Chrome's compositor frame sink. In addition, stacked scroll strips rapidly expand clipped bounding boxes to nearly the whole viewport, and small background animations trigger repeated ping-pong captures. Push-based `Page.startScreencast` with explicit ACK flow control is both faster and simpler.

---

## 3. Pipeline Backpressure & Stale-Frame Cancellation

### Single-Slot Latest-Frame-Wins Decoding (`FrameDecoderThread`)

Base64 decoding and PNG/JPEG decompression of a HiDPI frame can take 10–50 ms of CPU time. Running that on the main thread would freeze keystrokes and cursor movement.

`FrameDecoderThread` (`src/app/decoder.rs`) runs decoding on a dedicated worker thread with a **single pending slot** (`Option<DecodeRequest>`):
* If a new screencast frame arrives while the worker is still decoding an earlier frame, `submit()` **overwrites** `guard.pending`, discarding the superseded intermediate frame before wasting CPU on it.
* Every request carries `frame_gen: u64`. Whenever `reset_viewport_graphics` runs (tab switch, resize, zoom, `:topbar`, entering Text Reader), `state.frame_gen` increments. Any decoded frame returning with an older `gen` or a non-active `session_id` is silently dropped.
* **Zero-decode PNG passthrough:** When `--whole-frame` (or WezTerm fallback) is active and the payload does not start with JPEG magic bytes (`0xFF 0xD8`), the worker skips RGB decoding entirely and returns `DecodedPayload::WholePng` so Chrome's PNG bytes can be sent directly via Kitty `f=100`.

### Non-Dropping `WriterThread` + `writer.is_idle()` Gating

A slow terminal emulator or congested SSH link can block `write(stdout)` for tens or hundreds of milliseconds. `WriterThread` (`src/term/tty.rs`) isolates stdout writes onto its own OS thread, wrapping every flush in a synchronized update (`CSI ? 2026 h ... CSI ? 2026 l`).

Crucially, `WriterThread::submit()` **appends** new bytes to its pending buffer rather than dropping older payloads. Dropping terminal bytes would corrupt terminal state by losing Kitty image delete commands (`a=d`) or `ratatui` incremental cell diffs.

Instead, backpressure happens *upstream*:
1. The main thread only runs `render_decoded_frame` (feeding `Layers`) when `writer.is_idle()` is `true`.
2. When `WriterThread` finishes flushing stdout and its pending buffer is empty, it sets `idle = true` and invokes its `on_idle` callback, waking the main loop immediately to render any `ready_frame` and send the next ACK.
3. On exit, `WriterThread::shutdown()` waits at most **1 second** for in-flight writes so a wedged terminal or dead SSH session can never hang shutdown.

---

## 4. Session-Tagged FIFO ACK Queue & Stall Recovery

Chrome's screencast capturer maintains a small internal window of unacknowledged frames. **If a single `Page.screencastFrame` is never acknowledged with `Page.screencastFrameAck`, Chrome stops sending frames permanently.**

At the same time, immediately ACKing every frame as soon as it arrives would let Chrome flood the pipe faster than the terminal can display. `chrominal` separates *receiving* from *acknowledging*:

1. Every incoming `Page.screencastFrame` pushes `(session_id, frame_id)` onto `chrome.ack_queue` (a FIFO `VecDeque`) while coalescing the image payload into `newest_frame`.
2. On each main-loop tick, `chrominal` sends **at most one** `Page.screencastFrameAck`—and only when the entire local pipeline is clear:
   ```rust
   if writer.is_idle()
       && !decoder.is_busy()
       && state.ready_frame.is_none()
       && !chrome.ack_queue.is_empty()
       && elapsed_since_last_ack >= ack_interval
       && elapsed_since_frame_done >= cooldown
   {
       chrome.ack_one_for_session(sid)?;
   }
   ```
3. **Flush before restart:** Before switching tabs, resizing, or changing screencast format/tier, `start_screencast` calls `chrome.flush_and_clear_acks()` to drain all queued ACKs before sending `Page.stopScreencast` → `Page.startScreencast`. Without flushing first, Chromium can fail to restart the capturer cleanly.
4. **1.5-second post-load stall watchdog:** Occasionally headless Chrome finishes loading a page (`Page.loadEventFired` / `Page.frameStoppedLoading`) without emitting a final screencast frame. `chrominal` records `pending_load_check = Some(now)` on load; if the terminal is focused, 1.5 s elapse, and `last_cdp_frame_at < loaded_at`, it automatically restarts `Page.startScreencast`.

---

## 5. Adaptive Duty-Cycle Pacing

Even when the local pipeline is idle, acknowledging frames at 30 fps while the user is reading a static page (or has a fuzzy picker open, or switched to another window) wastes Chrome compositor CPU and SSH bandwidth on blinking cursors or subtle ad animations.

`ScreencastController::ack_pacing` (`src/app/screencast.rs`) selects a target `ack_interval` across **six activity regimes** (always floored by `min_interval = 1 / --max-fps`, default 30 fps ≈ 33 ms):

| Priority | Regime Condition | Target Interval | Effective Cap |
| :--- | :--- | :--- | :--- |
| 1 | Terminal unfocused (DEC mode `1004` focus-out) | `max(500 ms, min_interval)` | ~2 fps |
| 2 | TUI overlay open (Picker, Prompt, Dialog, ContextMenu, Reader) | `max(400 ms, min_interval)` | ~2.5 fps |
| 3 | User input or command within last `500 ms` | `min_interval` | `--max-fps` (30 fps) |
| 4 | Passive animation / substantial change (`≥ 16,000 px`) within `1.5 s` | `max(66 ms, min_interval)` | ~15 fps |
| 5 | Post-input settle (`500 ms – 2 s` after activity) | `max(100 ms, min_interval)` | ~10 fps |
| 6 | Idle static or subtle animation (`> 2 s` since activity & substantial change) | `max(400 ms, min_interval)` | ~2.5 fps |

### Dynamic CPU & RTT Cooldown

In addition to `ack_interval`, `ack_pacing` computes a post-frame **duty-cycle cooldown** measured from `last_frame_done_at`:

```rust
let cost_excess = (self.last_frame_cost_ms - 20.0).max(0.0);
let rtt_excess  = (self.cdp_rtt_ms_ewma    - 60.0).max(0.0);
let cooldown_ms = (cost_excess * 1.25 + rtt_excess * 0.5).min(300.0);
```

* When a frame costs `≤ 20 ms` locally and Chrome's CDP round-trip time is `≤ 60 ms`, `cooldown_ms` is `0`—full speed.
* On slower hardware where decoding + compositing takes e.g. `60 ms`, `cooldown_ms` adds `50 ms` of breathing room after each frame so keyboard input and CDP commands aren't starved by continuous back-to-back frame work.
* Capped at `300 ms` so the display never freezes even under extreme load.

---

## 6. Adaptive `PNG ↔ JPEG` Switching

With `--format auto` (the default), every tab starts in lossless `PNG`. `ScreencastController::on_frame` monitors each non-noop frame (unless `--whole-frame` is forced) and switches to `JPEG` (`--quality`, default `85`) when PNG becomes too expensive, then upgrades back to `PNG` once the page becomes still.

```text
                        3 consecutive heavy frames
                       (≥500 KB OR ≥20 ms dec OR ≥35 ms pipe)
                        OR ≥4 burst frames in 500 ms
                   ┌───────────────────────────────────────────┐
                   │                                           ▼
              ┌─────────┐                                 ┌─────────┐
              │   PNG   │                                 │  JPEG   │
              │lossless │                                 │ q=85    │
              └─────────┘                                 └─────────┘
                   ▲                                           │
                   └───────────────────────────────────────────┘
                     ≥500 ms with no non-noop visual change
                     AND ≥500 ms since last scroll input
                     AND ≥1.5 s since last downgrade
```

### Criteria & Edge Cases

1. **Consecutive heavy frames (`heavy_streak >= 3`):**
   A frame is "heavy" if `encoded_len >= 500 KB`, `decode_total_ms >= 20 ms`, **or** `client_ms >= 35 ms`.
   * *Why this does NOT require a large `changed_px` (the "N100 PNG trap"):* Consider a photo-heavy page with a tiny 500 px loading spinner animating every 100 ms on a low-power CPU (like an Intel N100). Even though only 500 pixels changed, Chrome still encodes and sends a 2.8 MB full-viewport PNG on every tick! Allowing heavy PNGs to trigger downgrade regardless of `changed_px` escapes this trap in 3 frames.
2. **Burst detection (`recent_frames.len() >= 4` in `500 ms`):**
   A frame enters the 500 ms sliding window if it is **substantial** (`changed_px >= 16,000 px`, roughly a `126×126` region) AND moderately heavy (`encoded_len >= 250 KB` or `decode_total_ms >= 15 ms`). Four such frames in half a second—typical of fast scrolling or video playback—switch immediately to JPEG.
3. **Streak decay:** If more than **2 seconds** elapse between frames, `heavy_streak` and `slow_streak` reset to `0` so isolated heavy paints during normal reading never accumulate into a spurious downgrade.
4. **Quiet-settle lossless upgrade (`maybe_idle_upgrade`):**
   Checked only when `writer.is_idle() && !decoder.is_busy()`. Returns to `PNG` when:
   * At least **1.5 s** have passed since `last_downgrade` (prevents ping-ponging),
   * At least **500 ms** have passed since `last_any_change_at` (a tiny continuous animation blocks upgrading back to PNG), and
   * At least **500 ms** have passed since `last_scroll_input`.
5. **Interaction with `Layers`:** Switching to JPEG does *not* blur static text that was already rendered in PNG. As detailed in [`kitty-layers.md`](kitty-layers.md), `Layers` tracks per-placement `is_lossy` state and uses a higher diff tolerance (`18`) when comparing incoming JPEG pixels against existing crisp PNG placements—and when PNG resumes, only the lossy strips are upgraded.

---

## 7. Decoupled Layout Scale vs. Adaptive Render-DPR Tiers

On high-DPI displays (e.g., 2× Retina terminals at `2686×1554` physical pixels), even JPEG decoding and compositing can saturate a slow CPU. The obvious way to reduce pixel count is to shrink the viewport—but shrinking CSS viewport dimensions would **reflow the page**, changing line wraps, responsive breakpoints, and scroll positions mid-scroll.

`chrominal` avoids reflows by **decoupling CSS layout scale from Chrome's render DPR**:

* **CSS viewport dimensions** are fixed by `layout_scale` (`--scale`, auto-inferred from terminal cell pixel size) and `zoom_pct`:
  ```rust
  eff_layout = layout_scale * (zoom_pct as f64 / 100.0);
  css_w = (term_width_px  as f64 / eff_layout).round();
  css_h = (vp_height_px   as f64 / eff_layout).round();
  ```
* **Render DPR** (`deviceScaleFactor` in `Emulation.setDeviceMetricsOverride`) and screencast `maxWidth`/`maxHeight` are controlled independently by `--render-scale` (default `auto`) across four tiers:

| Tier | Ratio of `eff_layout` | On 2× Display (`zoom=100%`) | On 1× Display (`zoom=100%`) | `everyNthFrame` |
| :---: | :---: | :---: | :---: | :---: |
| **0** | `1.0×` | `2.0` DPR (full res) | `1.0` DPR | `1` (every commit) |
| **1** | `0.75×` | `1.5` DPR (56% pixels) | `1.0` DPR *(no-op, skipped)* | `1` (every commit) |
| **2** | `0.5×` | `1.0` DPR (25% pixels) | `1.0` DPR | `2` (every 2nd commit) |
| **3** | `0.375×` | `1.0` DPR *(floored)* | `1.0` DPR | `3` (every 3rd commit) |

### What `everyNthFrame` Does (and Why It Complements ACK Pacing)

`everyNthFrame` is a Chromium-side parameter passed to `Page.startScreencast`. It tells Chrome's compositor capturer to only grab, encode (PNG/JPEG), base64-encode, and ship every $N$-th compositor frame (`1` = every commit, `2` = skip 1 out of 2, `3` = skip 2 out of 3). Skipped frames are discarded **inside Chrome before any image encoding or pipe IPC occurs**.

It solves two problems that client-side `ack_pacing` and DPR scaling cannot solve alone:

1. **Relief on 1× displays (where DPR is already at the `1.0` floor):** On a 1× display, `chrominal` refuses to drop render DPR below `1.0` because sub-1× text becomes unreadable. Without `everyNthFrame`, Tiers 1–3 would all do nothing on 1× hardware. Stepping to `everyNthFrame = 2` (Tier 2) or `3` (Tier 3) cuts Chrome's capture/encode CPU and pipe traffic by 50–67% while keeping every delivered frame at crisp `1.0` DPR.
2. **Reducing Chrome-side burst work during continuous motion:** `ack_pacing` throttles *when* `chrominal` releases the next ACK, but during active scrolling (`ack_interval = 33 ms`) or 60 Hz video/animations, Chrome's compositor still tries to capture and encode immediately on every ACK. Combining spatial downscaling (Tier 1: `1.5` DPR, still `everyNthFrame = 1` for smooth motion) with temporal decimation (Tier 2: `everyNthFrame = 2`, Tier 3: `everyNthFrame = 3`) gives a staged escape valve when spatial downscaling alone isn't enough.

### Key Algorithmic Rules

1. **The `1.0` DPR Auto-Floor:**
   `render_dpr_for_tier` clamps automatic DPR to `floor = eff_layout.min(1.0)`. Rendering below `1.0` DPR makes text noticeably blurry on 1× monitors, so `auto` never drops below `1.0` (only an explicit manual `--render-scale <f64>` can go down to `0.25`).
2. **No-Op Tier Skipping (`step_tier`):**
   Because of the `1.0` floor, on a 1× display Tier 0 and Tier 1 produce the exact same `(dpr=1.0, everyNth=1)`. When stepping down or up, `step_tier` loops until either `render_dpr` or `everyNthFrame` actually changes. On a 1× display, stepping down jumps directly from Tier 0 → Tier 2 and returns `RestartScreencast` (skipping a redundant `Emulation.setDeviceMetricsOverride` round-trip).
3. **Ordered Degradation (`format_settled`):**
   When `--format auto` is active, render-DPR will **not** step down while still in `PNG`. Switching `PNG → JPEG` is tried first; only if overload persists in `JPEG` does `ScreencastController` step down render tiers.
4. **Why Client Cost + CDP RTT, Not Ack-to-Frame Wall Time:**
   Ack-to-frame elapsed time includes idle time when Chrome simply had nothing new to paint (e.g., 300 ms between animations would look like a "slow" frame on a fast machine). Instead, overload is judged strictly by:
   * **Overloaded:** `client_ms >= 30 ms` (`b64_ms + decode_ms + layers_ms`) **OR** `cdp_rtt_ms_ewma >= 80 ms` (30% EWMA of non-ack CDP command round-trips).
   * **Very fast:** `client_ms <= 12 ms` **AND** `cdp_rtt_ms_ewma <= 30 ms`.
5. **Asymmetric Hysteresis:**
   * **Step down:** 3 consecutive overloaded frames + `1.5 s` minimum since `last_tier_change`.
   * **Step up:** 5 consecutive very fast frames + `5.0 s` minimum since `last_tier_change`.
6. **Clean Terminal Upscaling:**
   When a lower-DPR frame arrives whose pixel dimensions are smaller than the terminal viewport (`w < width_px - cell_w` or `h < vp_height_px - cell_h`), `render_decoded_frame` passes `target_cells = Some((cols, vp_rows))` to `Layers`, instructing the terminal emulator via Kitty `c`/`r` placement parameters to upscale the frame smoothly across the exact viewport cells.

---

## 8. Assumptions, Invariants & Trade-offs

### Key Invariants

1. **Every received `Page.screencastFrame` is ACKed exactly once (or flushed before stop):** `ack_queue` never drops an entry; `flush_and_clear_acks` drains it before any `Page.stopScreencast` or tab switch.
2. **Stale frames never paint:** `frame_gen` increments on every viewport/tab/zoom reset, and both submission to `FrameDecoderThread` and consumption of `ready_frame` verify `gen == state.frame_gen && sid == active_session_id`.
3. **Zero layout reflow on DPR adaptation:** Changing render tier never alters `css_w` or `css_h` in `Emulation.setDeviceMetricsOverride`; only `deviceScaleFactor` and screencast `maxWidth`/`maxHeight`/`everyNthFrame` change.
4. **Resetting a tab restores PNG:** `ScreencastController::on_reset()` (called on tab switch and zoom) clears streaks and returns `Auto` mode to lossless `PNG` so newly focused tabs start sharp.
5. **Text Reader pauses graphics cleanly:** When Text Reader is visible, `Layers` is reset and incoming frames are discarded (`state.ready_frame = None`), avoiding unnecessary decoding while reading pure terminal text.

### Trade-offs & Alternatives Considered

* **Single-slot decoder vs. multi-threaded decode pool:** A pool of decoder threads could decode multiple frames in parallel, but screencast frames are sequential snapshots of the same viewport—decoding an older frame in parallel with a newer one only wastes CPU and risks out-of-order completion. A 1-slot overwrite worker guarantees bounded memory and always prioritizes the newest frame.
* **Client-side adaptive DPR vs. fixed `--scale`:** Fixed DPR is simpler, but high-DPI laptops and low-power remote hosts differ by 10× in decode/compositor throughput. Decoupled render tiers with a `1.0` DPR floor give 2× displays smooth fallback under heavy motion while keeping 1× displays crisp and zero-reflow.
* **Hysteretic PNG↔JPEG vs. always-JPEG at high quality:** Even at quality 95, JPEG introduces chroma subsampling and DCT ringing around sharp 1 px subpixel-antialiased text. Keeping static pages in lossless PNG and using JPEG strictly as a motion/load pressure valve preserves desktop-grade text sharpness.
