# Performance & Observability Tooling

Reference for **chrominal**'s JSONL observability tracer and `chrominal-harness` performance scenarios and trace analyzer.

---

## 1. Overview

`chrominal` includes three complementary performance tools:

* **Live performance bar (`:perfbar`):** Optional 1-row bar above the bottom status bar displaying the active rendering format/quality (`PNG`/`JPG <q>%` with `auto`/`whole`), rolling 1 s rendered FPS, effective render DPR and `everyNthFrame` tier, Kitty layer area breakdown (`keep`/`shift`/`repl` %, retaining the last non-noop frame while `idle`), and compositor mode + live placement count.
* **Built-in JSONL tracer (`src/trace.rs`):** Disabled by default (a single `AtomicBool::load` check). When enabled, emits timestamped JSON lines across terminal probing, CDP round-trips, key input, PNG decoding, `Layers` compositing, and PTY flushing.
* **`chrominal-harness` (`run --summary` & `analyze`):** Runs declarative JSON scenarios inside a real Unix PTY backed by the virtual Kitty terminal emulator, captures screenshots and logs, and summarizes trace latency breakdowns (`--summary`). `chrominal-harness analyze <trace.jsonl>` also summarizes traces captured directly in a real terminal.

For E2E regression scenarios, hint-alignment assertions, terminal profile simulation, and interactive agent driving via `chrominal-harness`, see [`docs/TESTING.md`](TESTING.md).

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
cargo build --release --bin chrominal --bin chrominal-harness

CHROMINAL_TRACE=/tmp/chrominal.jsonl CHROMINAL_CHROME_STDERR=/tmp/chrome.log \
  ./target/release/chrominal https://news.ycombinator.com
```

Interact with the page (for example, press `j`/`k` a few times and exit with `:q`), then summarize the trace:

```sh
./target/release/chrominal-harness analyze /tmp/chrominal.jsonl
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

## 4. Running Performance Scenarios (`chrominal-harness`)

Build both binaries in release mode:

```sh
nix develop --command cargo build --release --workspace
```

`chrominal-harness` automatically resolves the sibling `chrominal` binary, so `--bin` is optional:

```sh
target/release/chrominal-harness run tests/scenarios/perf/open_and_scroll.json \
  --out-dir target/perf \
  --summary
```

### Relevant CLI Options

| Flag | Default | Description |
| :--- | :--- | :--- |
| `--bin <path>` | sibling `chrominal` | Path to the `chrominal` binary to drive |
| `--url <url>` | variant / scenario value | Override target URL for all variants |
| `--profile <name>` | all variants | Run only the matrix variant matching `<name>` |
| `--pty-bps <u64>` | variant value (`0`) | Optional PTY read throttle in bytes/sec (`0` = unlimited) to simulate a slow terminal or congested SSH link |
| `--out-dir <path>` | `target/e2e` | Output directory for per-variant traces, logs, screenshots, and (with `--summary`) `summary.txt` |
| `--summary` | `false` | Write `<variant_dir>/summary.txt` and print the trace summary after each variant |

### Output Artifacts

Each variant writes the following files into `<out_dir>/<variant_name>/`:

* `trace.jsonl`: Raw JSONL event stream from `chrominal`.
* `chrome_stderr.log`: Headless Chrome/Chromium `stderr`.
* `summary.txt`: Human-readable latency breakdown (only written when `--summary` is passed; also printed to stdout).
* `<name>.png`: Composited PNG screenshot for each `screenshot` step in the scenario.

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

## 5. Performance Scenarios (`tests/scenarios/perf/`)

All `chrominal-harness` JSON scenarios live under `tests/scenarios/` using the schema documented in [`docs/TESTING.md`](TESTING.md#4-scenario-json-format):

* **`tests/scenarios/e2e/`** — Functional regression scenarios that assert correctness (`assert_*` steps, pass/fail).
* **`tests/scenarios/perf/`** — Performance benchmark scenarios that drive workloads and report latency/throughput metrics via `--summary` (no functional assertions):
  * [`tests/scenarios/perf/open_and_scroll.json`](../tests/scenarios/perf/open_and_scroll.json): Opens `/hn` at `1x-wide` (`200×55`, `2000×1100` px) across three matrix variants (`local_t`, `ssh_inline`, `whole_frame`), scrolls down/up, waits past the 1 s idle-flatten window, and quits cleanly.
  * [`tests/scenarios/perf/scroll_burst.json`](../tests/scenarios/perf/scroll_burst.json): Captures initial paint, rapid 6× `j` scroll burst, post-scroll settle, 1 s / 3.5 s idle windows, and 3× `k` scroll-back at `1x-wide` (`--scale 2`) across four live sites (`hn`, `reddit`, `commercetools`, `youtube`).

### Running the Live-Site Benchmark Matrix

```sh
# All 4 sites (outputs to target/perf/sites/baseline/{hn,reddit,commercetools,youtube}/)
target/release/chrominal-harness run tests/scenarios/perf/scroll_burst.json \
  --out-dir target/perf/sites/baseline \
  --summary

# Single site
target/release/chrominal-harness run tests/scenarios/perf/scroll_burst.json \
  --profile reddit \
  --out-dir target/perf/sites/my_experiment \
  --summary
```
