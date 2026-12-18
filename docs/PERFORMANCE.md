# Performance & Observability Tooling

Reference for **chrominal**'s JSONL observability tracer, reproducible PTY scenario driver, and benchmark scripts.

---

## 1. Overview

`chrominal` includes two complementary performance tools with zero extra crate dependencies:

* **Built-in JSONL tracer (`src/trace.rs`):** Disabled by default (a single `AtomicBool::load` check). When enabled, emits timestamped JSON lines across terminal probing, CDP round-trips, key input, PNG decoding, `Layers` compositing, and PTY flushing.
* **PTY performance driver & analyzer (`examples/perf_driver.rs`):** Runs `chrominal` inside a real Unix PTY backed by the virtual Kitty terminal emulator, executes scripted scenarios, captures composited PNG/text screenshots, and summarizes trace latency breakdowns. It can also analyze traces captured directly in a real terminal (`--analyze`).

---

## 2. Capturing a Trace

Enable tracing via CLI flag or environment variable:

| Flag / Env var | Purpose |
| :--- | :--- |
| `--trace <path>` / `CHROMINAL_TRACE=<path>` | Write JSONL trace events to `<path>` (created/truncated on startup) |
| `CHROMINAL_CHROME_STDERR=<path>` | Redirect headless Chrome/Chromium `stderr` to `<path>` instead of `/dev/null` |

### Capturing in a Real Terminal

To diagnose latency in your actual terminal (e.g., Ghostty or Kitty):

```sh
cargo build --release --bin chrominal --example perf_driver

CHROMINAL_TRACE=/tmp/chrominal.jsonl CHROMINAL_CHROME_STDERR=/tmp/chrome.log \
  ./target/release/chrominal https://news.ycombinator.com
```

Interact with the page (for example, press `j`/`k` a few times and exit with `:q`), then summarize the trace:

```sh
./target/release/examples/perf_driver --analyze /tmp/chrominal.jsonl
```

---

## 3. JSONL Event Reference

Every line in the trace file is a JSON object with a common envelope:

```json
{"t_ms": 1755.0, "ev": "frame_render", ...}
```

* `t_ms`: Monotonic milliseconds elapsed since `chrominal` startup (rounded to `0.01 ms`).
* `ev`: Event name.

### Emitted Events

| Event (`ev`) | Fields | Description |
| :--- | :--- | :--- |
| `startup` | `scale`, `render_scale`, `format`, `quality`, `max_fps`, `no_autoplay`, `whole_frame`, `url` | Logged once after CLI parsing |
| `caps` | `probe_ms`, `transfer`, `local_fs`, `force_whole`, `pixel_mouse`, `xtversion`, `term_program`, `raw_reply_preview` | Terminal capability probe result (`transfer` is `SharedMem`, `LocalTempFile`, or `InlineZlib`; `raw_reply_preview` shows the first 120 chars of the terminal reply with `ESC` rendered as `^`) |
| `term_size` | `cols`, `rows`, `width_px`, `height_px`, `cell_w`, `cell_h`, `layout_scale` | Initial queried terminal dimensions and resolved CSS layout scale |
| `cdp_send` | `id`, `method`, `session_id` | Outgoing CDP request written to the Chrome host socket |
| `screencast_format` | `format`, `max_w`, `max_h`, `quality`, `render_dpr`, `every_nth_frame`, `tier` | Logged whenever `Page.startScreencast` starts or switches format / render tier |
| `cdp_frame` | `frame_id`, `b64_len`, `scroll_y`, `dev_w`, `dev_h` | Incoming `Page.screencastFrame` event from Chrome |
| `cdp_load` | `method`, `session_id` | `Page.loadEventFired` or `Page.frameStoppedLoading` |
| `input_key` | `code`, `ctrl`, `shift` | Decoded keyboard event received by the main loop |
| `frame_render` | `b64_len`, `png_len`, `format`, `b64_ms`, `decode_ms`, `layers_ms`, `total_ms`, `w`, `h`, `scroll_dy_hint`, `mode`, `strips`, `placed_count`, `bytes_out` | Per-frame decode + compositor timing, active format (`png`/`jpeg`), and output size |
| `idle_flatten` | `ms`, `bytes_out` | Triggered when `Layers` flattens stacked delta strips after 1 s idle |
| `ack` | `count`, `interval_ms`, `cooldown_ms`, `chrome_ms`, `cdp_rtt_ms` | Screencast frame acknowledgements sent to Chrome, with active pacing and RTT telemetry |
| `writer_submit` | `bytes`, `queued_before`, `dropped` | Frame bytes queued for the background PTY writer thread (appended without dropping; `dropped: false`) |
| `writer_flush` | `bytes`, `wait_ms`, `write_ms` | Background PTY writer completed writing a synchronized `CSI ? 2026 h/l` frame to stdout |

### `frame_render.mode` Values

* `whole_png`: Whole frame sent as Chrome's original PNG (`f=100`, used by `--whole-frame`, zoom `!= 100%`, WezTerm, or SSH whole-frame fallback).
* `whole_rgb`: Whole frame uploaded as raw RGB (`t=t,f=24` locally, or `t=d,f=24,o=z` when no PNG is available).
* `scroll_delta`: Existing Kitty placements shifted via `a=p` + newly exposed band uploaded as delta strip(s).
* `delta`: Non-scroll partial update uploaded as changed horizontal strip(s).
* `noop`: Frame identical to the previous frame (`0` bytes emitted).

---

## 4. Performance Driver (`examples/perf_driver.rs`)

Build both binaries in release mode:

```sh
cargo build --release --bin chrominal --example perf_driver
```

### CLI Options

```text
target/release/examples/perf_driver [OPTIONS] [-- <CHROMINAL_ARGS...>]
```

| Flag | Default | Description |
| :--- | :--- | :--- |
| `--analyze <trace.jsonl>` | — | Parse an existing trace file, print the summary report, and exit |
| `--bin <path>` | `target/release/chrominal` | Path to the `chrominal` binary to drive |
| `--url <url>` | `about:blank` | Target URL to open (mutually exclusive with `--fixture`) |
| `--fixture <name>` | — | Start the local HTTP fixture server and open `home` (`/`), `scroll` (`/scroll`), or `hn` (`/hn`, a 100-row Hacker News-style table) |
| `--cols <u16>` | `200` | Virtual PTY width in terminal columns |
| `--rows <u16>` | `55` | Virtual PTY height in terminal rows |
| `--cell-w <u16>` | `10` | Cell pixel width (default `200 × 10 = 2000 px`) |
| `--cell-h <u16>` | `20` | Cell pixel height (default `55 × 20 = 1100 px`) |
| `--local-fs <true\|false>` | `true` | Whether the virtual terminal answers `OK` (`true`, local `t=t`) or `ENOTSUP` (`false`, SSH inline) to the Kitty temp-file probe |
| `--pty-bps <u64>` | `0` | Optional PTY read throttle in bytes/sec (`0` = unlimited) to simulate a slow terminal or congested SSH link |
| `--script <path>` | Built-in open/dump/quit | Path to a scenario script (see §5) |
| `--out-dir <path>` | `target/perf/latest` | Output directory for trace, logs, summary, and screenshots |
| `-- <args...>` | — | Extra arguments forwarded directly to `chrominal` (e.g., `--whole-frame`, `--scale 2`) |

### Output Artifacts

Each run writes the following files into `--out-dir`:

* `trace.jsonl`: Raw JSONL event stream from `chrominal`.
* `chrome_stderr.log`: Headless Chrome/Chromium `stderr`.
* `summary.txt`: Human-readable latency breakdown (also printed to stdout).
* `<name>.png` and `<name>.txt`: Composited PNG screenshot and plain-text grid snapshot for each `dump <name>` command in the scenario.

### Reading the Summary Report

* **`Caps` / `TermSize`:** Confirms whether `LocalTempFile` (`t=t`) or `InlineZlib` (`t=d,o=z`) was selected, the raw terminal probe reply, and the pixel resolution.
* **`Milestones (t_ms)`:** Wall-clock time from process start to `caps`, first `cdp_frame`, first `frame_render`, first `writer_flush`, and `cdp_load`.
* **`Frame renders`:** Format breakdown (`png`/`jpeg`), `format_switches`, distribution (`min`/`p50`/`p95`/`max`) of `enc_kb`, `b64_ms`, `decode_ms`, `layers_ms`, `total_ms`, writer queue `wait_ms`, PTY `write_ms`, and `bytes_out`, plus `idle_flattens` and `dropped_submits`.
* **`Key-to-frame latency (j/k)`:** For each `j`/`k` keypress, breaks down end-to-end latency into:
  * `cdp_frame`: Time from keypress until Chrome delivers the updated `Page.screencastFrame`.
  * `render`: Time from keypress until `chrominal` finishes decoding and compositing.
  * `flush`: Time from keypress until the background writer finishes writing the frame to the PTY (with `write=...ms`, active `fmt`, `mode`, and `bytes`).
* **`VirtualTerm`:** Total Kitty protocol bytes received, image uploads, placements, deletes, and remaining active placements on exit.

---

## 5. Scenario Script Syntax

Scenario scripts live in `tools/scenarios/` and are plain text files with one command per line. Blank lines and lines starting with `#` are ignored.

### Commands

| Command | Arguments | Behavior |
| :--- | :--- | :--- |
| `wait_image` | `<timeout_ms>` | Wait until at least one Kitty image placement is active |
| `wait_next_image` | `<timeout_ms>` | Wait until `kitty_stats.placements` or `image_uploads` increments |
| `wait_text` | `<timeout_ms> <substring>` | Wait until the virtual terminal's text grid contains `<substring>` |
| `sleep` | `<ms>` | Pause for `<ms>` milliseconds |
| `key` | `<chars>` | Write `<chars>` to the PTY. Supports escape sequences: `\r`, `\n`, and `\xHH` (e.g., `\x1b` for `Esc`, `\x03` for `Ctrl-C`) |
| `dump` | `<name>` | Save `<out-dir>/<name>.png` (composited) and `<out-dir>/<name>.txt` (text grid) |
| `mark` | `<label>` | Print a timestamped `[<ms>ms] MARK: <label>` line to stderr |
| `exit` | `<timeout_ms>` | Wait up to `<timeout_ms>` for `chrominal` to exit cleanly |

### Example (`tools/scenarios/open_and_scroll.txt`)

```text
# Wait for initial paint and capture baseline
wait_image 20000
sleep 500
dump 01_initial

# Scroll down twice and capture each step
mark scroll_j1
key j
wait_next_image 10000
sleep 200
dump 02_after_j1

mark scroll_j2
key j
wait_next_image 10000
sleep 200
dump 03_after_j2

# Wait past the 1 s idle-flatten window and capture
sleep 1500
dump 04_after_idle

# Scroll back up and quit cleanly
mark scroll_k1
key k
wait_next_image 10000
sleep 200
dump 05_after_k1

key :q\r
exit 10000
```

---

## 6. Matrix Runner (`tools/perf.sh`)

`tools/perf.sh` builds release `chrominal` and `perf_driver`, then runs a scenario (defaulting to `tools/scenarios/open_and_scroll.txt`) against the `/hn` fixture at `200×55` (`2000×1100` px) in three modes:

1. `local_t` (`--local-fs true`) → `target/perf/local_t/`
2. `ssh_inline` (`--local-fs false`) → `target/perf/ssh_inline/`
3. `whole_frame` (`--local-fs true -- --whole-frame`) → `target/perf/whole_frame/`

```sh
./tools/perf.sh
# Or with a custom scenario:
./tools/perf.sh tools/scenarios/my_scenario.txt
```

### Real-Site Benchmark Suite (`tools/perf_sites.sh`)

`tools/perf_sites.sh` runs `tools/scenarios/scroll_burst.txt` (initial paint, rapid 6× `j` scroll burst, post-scroll settle, 1 s / 3.5 s idle windows, and 3× `k` scroll-back) at `200×55` (`2000×1100` px, `--scale 2`) against four representative live sites:

1. `news.ycombinator.com` (static text-heavy single-column)
2. `www.reddit.com` (3-column layout with fixed sidebars + scrolling center feed)
3. `docs.commercetools.com` (heavy graphics + continuous animation)
4. `www.youtube.com/watch?v=dQw4w9WgXcQ` (video playback + scrolling comments)

```sh
./tools/perf_sites.sh baseline
./tools/perf_sites.sh my_experiment
# Outputs to target/perf/sites/<tag>/<site>/
```
