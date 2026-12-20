# Testing & E2E Harness

Reference for **chrominal**'s test suites, the unified `chrominal-harness` E2E runner and interactive agent driver (`crates/chrominal-harness`), scenario JSON format, hint-alignment assertions, and terminal profile simulation.

---

## 1. Overview

`chrominal` has three complementary test layers. The `chrominal` binary itself contains **no test-only hooks, no control socket, and no embedded daemon** — all E2E and agent-driven tests spawn the real executable inside a Unix PTY backed by a headless Kitty graphics terminal emulator (`VirtualTerm`).

| Layer | Location | Purpose |
| :--- | :--- | :--- |
| **Unit & JS syntax tests** | `src/` (`cargo test --workspace`) | Fast logic tests for CDP mux, `Layers`, `ratatui` UI, keymaps, hint layout, and `oxc_parser` JS syntax checks |
| **PTY smoke tests** | `tests/smoke.rs` | Autonomous integration tests using `fake-chrome` (default) or real Chromium (`CHROMINAL_SMOKE=1`) |
| **Unified E2E & agent harness** | `crates/chrominal-harness` | Matrix scenario runner (`run`), interactive JSONL agent driver (`interactive`), trace analyzer (`analyze`), built-in terminal profiles (`profiles`), and `fake-chrome` mock CDP binary |

For latency tracing and benchmarking (`--trace`, `chrominal-harness run --summary`, `chrominal-harness analyze`), see [`docs/PERFORMANCE.md`](PERFORMANCE.md).

---

## 2. Running Tests

Run Cargo commands through the Nix development shell defined in `flake.nix`:

### Unit & Fast Smoke Tests

```sh
nix develop --command cargo test --workspace
```

This runs:
* All unit tests in `chrominal` (including `js_tests`)
* All `tests/smoke.rs` tests using `crates/chrominal-harness/src/bin/fake-chrome.rs`
* All unit tests in `chrominal-harness`

### Real-Chromium Smoke Tests

```sh
CHROMINAL_SMOKE=1 SMOKE_DUMP_DIR=target/smoke \
  nix develop --command cargo test --test smoke -- --test-threads=1
```

When `SMOKE_DUMP_DIR` is set, screenshots (`.png`) and text grids (`.txt`) are written to that directory.

### Building the Harness Binaries

```sh
nix develop --command cargo build --workspace
```

### Running Declarative E2E Scenarios

All `chrominal-harness` JSON scenarios live under `tests/scenarios/` and are split by intent:

* **`tests/scenarios/e2e/`** — Functional regression tests that verify correctness via `assert_*` steps (pass/fail, typically run on debug builds).
* **`tests/scenarios/perf/`** — Performance benchmark workloads that measure latency and throughput via `trace.jsonl` + `--summary` (no functional assertions; typically run on release builds; see [`docs/PERFORMANCE.md`](PERFORMANCE.md)).

```sh
# Fast fake-chrome scenario across 1x-standard and 2x-retina
target/debug/chrominal-harness run tests/scenarios/e2e/smoke_fake.json \
  --chrome fake \
  --out-dir target/e2e/smoke_fake

# Real-Chromium hint alignment matrix
target/debug/chrominal-harness run tests/scenarios/e2e/hints_alignment.json \
  --out-dir target/e2e/hints

# Filter to a single matrix variant
target/debug/chrominal-harness run tests/scenarios/e2e/hints_alignment.json \
  --profile 2x-retina \
  --out-dir target/e2e/hints
```

CLI flags for `chrominal-harness run`:

| Flag | Default | Description |
| :--- | :--- | :--- |
| `<scenario>` | *(required)* | Path to scenario JSON file |
| `--bin <path>` | sibling `chrominal` | Path to the `chrominal` executable (auto-resolves sibling binary next to `chrominal-harness`, falling back to `target/debug/chrominal`) |
| `--chrome <path\|fake>` | scenario value / auto | Override Chrome/Chromium binary (`fake` resolves the sibling `fake-chrome` binary) |
| `--out-dir <path>` | `target/e2e` | Directory for screenshots, annotated PNGs, `trace.jsonl`, and `chrome_stderr.log` |
| `--profile <name>` | all variants | Run only the matrix variant matching `<name>` |
| `--url <url>` | variant / scenario value | Override the target URL for all variants |
| `--pty-bps <u64>` | variant value (`0`) | Override PTY read throttle in bytes/sec (`0` = unlimited) |
| `--summary` | `false` | Write `<variant_dir>/summary.txt` and print the trace summary after each variant |

### Analyzing an Existing Trace

```sh
target/debug/chrominal-harness analyze /tmp/chrominal.jsonl
```

### Listing Built-in Terminal Profiles

```sh
target/debug/chrominal-harness profiles
```

---

## 3. Built-in Terminal Profiles & Matrix Variants

`chrominal-harness` simulates different terminal dimensions, cell pixel sizes (DPI/scale), `TIOCGWINSZ` fallback behavior, and SSH inline transfer through the PTY.

| Profile | Grid (`cols×rows`) | Cell (`w×h` px) | Pixels | `report_winsize_px` | `local_fs` | Purpose |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `1x-standard` | `100×30` | `8×16` | `800×480` | `true` | `true` | Baseline 1× terminal |
| `1x-wide` | `200×55` | `10×20` | `2000×1100` | `true` | `true` | Large 1× desktop window |
| `2x-retina` | `120×36` | `16×32` | `1920×1152` | `true` | `true` | Triggers auto `scale=2.0` (`cell_h >= 26`) |
| `2x-fractional` | `135×38` | `15×31` | `2025×1178` | `true` | `true` | Odd cell dimensions to catch rounding drift |
| `narrow-pane` | `60×24` | `9×18` | `540×432` | `true` | `true` | Small pane stressing hint collision layout |
| `zero-winsize-px` | `100×30` | `8×16` | `0×0` (via ioctl) | `false` | `true` | Forces `CSI 16 t` fallback in `src/term/size.rs` |
| `ssh-inline` | `120×36` | `10×20` | `1200×720` | `true` | `false` | Exercises inline zlib Kitty transfer (`t=d,o=z`) |

Each entry in a scenario's `matrix` array can select a base `profile` and override any field: `name`, `cols`, `rows`, `cell_w`, `cell_h`, `report_winsize_px`, `local_fs`, `scale`, `render_scale`, `no_top_bar`, `whole_frame`, `pty_bps`, `url`, and `extra_args`.

---

## 4. Scenario JSON Format

Scenarios are JSON files deserialized into `ScenarioFile` (`crates/chrominal-harness/src/protocol.rs`).

### Top-Level Fields

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `name` | `string` | *(required)* | Scenario name printed in output |
| `description` | `string` | `null` | Optional human-readable description |
| `url` | `string` | `null` | Explicit URL to open |
| `fixture` | `string` | `null` | Path served by `FixtureServer` (e.g., `"/hints_grid.html"`, `"/hn"`) |
| `fixture_dir` | `string` | `null` | Static directory served by `FixtureServer` (e.g., `"tests/fixtures"`) |
| `chrome` | `string` | `null` | Optional Chrome binary override |
| `default_profile` | `string` | `"1x-standard"` | Base profile when `matrix` is empty or omits `profile` |
| `matrix` | `MatrixVariant[]` | `[]` | List of terminal/scale configurations to run |
| `steps` | `Step[]` | *(required)* | Ordered sequence of actions, waits, and assertions |

### Step (`op`) Reference

Every step is a JSON object tagged with `"op"`:

| `op` | Fields | Description |
| :--- | :--- | :--- |
| `key` | `key` | Send a named key (e.g., `"f"`, `"Esc"`, `"Enter"`, `"Ctrl+d"`, `"Shift+Tab"`), encoded using Kitty keyboard level 1 when active or legacy VT otherwise |
| `text` | `text` | Send raw text bytes (e.g., `":q\r"`) |
| `mouse` | `action`, `button` (`0`), `x`, `y` | Send SGR / SGR-pixel mouse event (`down`, `up`, `move`, `drag`, `wheel_up`, `wheel_down`) |
| `paste` | `text` | Send bracketed paste (`\x1b[200~...\x1b[201~`) |
| `resize` | `cols`, `rows`, `cell_w`, `cell_h` | Resize PTY (`TIOCSWINSZ` + `SIGWINCH`) and `VirtualTerm` |
| `sleep` | `ms` | Wait for a fixed duration in milliseconds |
| `wait_image` | `timeout_ms` (`10000`) | Wait until at least one Kitty image placement exists |
| `wait_next_image` | `timeout_ms` (`10000`) | Wait until `kitty_stats.placements` or `kitty_stats.image_uploads` increments |
| `wait_frame` | `timeout_ms` (`10000`), `after_seq` (`null`) | Wait until `CSI ? 2026 l` completes a synchronized frame past `after_seq` (defaults to current seq) |
| `wait_idle` | `quiet_ms` (`300`), `timeout_ms` (`10000`) | Wait until no PTY bytes arrive for `quiet_ms` |
| `wait_text` | `needle`, `timeout_ms` (`10000`) | Wait until `needle` appears in the terminal text grid |
| `wait_text_gone` | `needle`, `timeout_ms` (`10000`) | Wait until `needle` disappears from the terminal text grid |
| `inspect` | `include_spans` (`false`) | Emit a `ScreenSnapshot` (lines, optional styled spans, cursor, modes, placements with pixel rects, `kitty_stats`, `osc52_writes`) |
| `screenshot` | `name` (`null`) | Save a composited RGBA PNG (`<out_dir>/<name>.png`) and record it as the baseline for `assert_pixel_diff` |
| `assert_text` | `contains` (`null`), `not_contains` (`null`), `row` (`null`) | Assert text presence/absence on the full screen or a single 0-indexed row |
| `assert_placements` | `min` (`null`), `max` (`null`), `check_z_contract` (`false`) | Assert Kitty placement count and z-index contract (`page < -2^30`, cursor `z = -1`, never `>= 0`) |
| `assert_hints` | `targets`, `config`, `annotate_name` (`null`) | Match rendered hint pills against color-keyed page targets and assert pixel alignment (see [Section 5](#5-hint-to-target-positioning-assertions)) |
| `assert_pixel_diff` | `min_ratio` (`null`), `max_ratio` (`null`), `tolerance` (`4`) | Compare current composited frame against the previous `screenshot` or `assert_pixel_diff` |
| `assert_osc52` | `contains` | Assert an OSC 52 clipboard write contains the given substring |
| `mark` | `label` | Print a timestamped `[<ms>ms] MARK: <label>` marker to stderr |
| `exit` | `timeout_ms` (`10000`), `expect_success` (`true`) | Wait for `chrominal` to exit and verify exit status |

### Example Scenario

```json
{
  "name": "smoke_fake",
  "url": "https://example.test",
  "default_profile": "1x-standard",
  "matrix": [
    { "profile": "1x-standard" },
    { "profile": "2x-retina" }
  ],
  "steps": [
    { "op": "wait_image", "timeout_ms": 10000 },
    { "op": "wait_frame", "timeout_ms": 5000, "after_seq": 0 },
    { "op": "assert_placements", "min": 1, "check_z_contract": true },
    { "op": "screenshot", "name": "01_initial" },
    { "op": "resize", "cols": 110, "rows": 32, "cell_w": 8, "cell_h": 16 },
    { "op": "sleep", "ms": 200 },
    { "op": "text", "text": ":q\r" },
    { "op": "exit", "timeout_ms": 5000, "expect_success": true }
  ]
}
```

---

## 5. Hint-to-Target Positioning Assertions

`assert_hints` verifies hint pill placement end-to-end without any instrumentation in `chrominal`:

1. **Hint pills** are extracted from `VirtualTerm`'s cell grid by finding contiguous runs with the hint pill background (`Rgb(245, 205, 50)` from `src/hints/mod.rs`), giving each pill's `label`, cell span, and exact pixel rect.
2. **Targets** are detected by rendering **only the Kitty page layer (`z < -2^30`)** via `render_page_layer_rgba` (excluding ratatui overlays and text) and finding the bounding box of each `ColorTargetSpec`'s RGB color within `tolerance` (default `10`).
3. Each detected target is matched to the closest available pill, reporting `dx_px`, `dy_px`, `center_dx_px`, `center_dy_px`, `edge_distance_px`, and `overlaps`.
4. Whenever `annotate_name` is set **or** the assertion fails, the harness writes an annotated PNG drawing target boxes (green), hint pill boxes (cyan), and connector lines (yellow if passing, red if failing).

`HintAssertionConfig` fields:

| Field | Default | Description |
| :--- | :--- | :--- |
| `max_dx_px` | `null` | Maximum allowed `|pill.x - target.x|` in pixels |
| `max_dy_px` | `null` | Maximum allowed `|pill.y - target.y|` in pixels |
| `max_edge_distance_px` | `null` | Maximum allowed edge-to-edge distance between pill and target |
| `require_all_targets` | `true` | Fail if any configured color target is not detected on the page |
| `forbid_pill_overlap` | `true` | Fail if any two hint pills overlap |

See [`tests/fixtures/hints_grid.html`](../tests/fixtures/hints_grid.html) and [`tests/scenarios/e2e/hints_alignment.json`](../tests/scenarios/e2e/hints_alignment.json) for a working example.

---

## 6. Interactive Agent Mode (JSONL)

`chrominal-harness interactive` uses the **exact same `StepExecutor` and `Step` schema** as `run`, reading one JSON `Step` per line from `stdin` and emitting one JSON `StepResult` per line to `stdout`:

```sh
target/debug/chrominal-harness interactive \
  --chrome fake \
  --profile 1x-standard \
  --out-dir target/e2e/interactive \
  --record target/e2e/recorded.json
```

On startup it prints a readiness line:

```json
{"ready":true,"profile":"1x-standard","cols":100,"rows":30,"cell_w":8,"cell_h":16,"out_dir":"target/e2e/interactive"}
```

Each `StepResult` contains:
* `ok`, `step_index`, `op`, `elapsed_ms`, and optional `error`
* `snapshot` (on `inspect`), `hint_report` (on `assert_hints`), `pixel_diff` (on `assert_pixel_diff`), `screenshot_path` (on `screenshot` or annotated `assert_hints`)
* `trace_events`: any new JSONL lines emitted by `chrominal --trace` since the previous step
* `beacons`: any new `POST /__beacon` payloads received by `FixtureServer` since the previous step

When `--record <path>` is passed, the executed steps are saved as a replayable scenario JSON file on exit:

```sh
target/debug/chrominal-harness run target/e2e/recorded.json --chrome fake
```

---

## 7. Fixtures & `FixtureServer`

`FixtureServer` (`crates/chrominal-harness/src/http.rs`) serves local HTTP pages on `127.0.0.1:0`:

* **Built-in routes:** `/`, `/second`, `/hn`, `/article`, `/scroll`
* **Static files:** When `fixture_dir` is specified, files are served from that directory (falling back to built-in routes if not found).
* **Beacon endpoint (`POST /__beacon`):** Accepts JSON payloads from fixture pages (e.g., `getBoundingClientRect()` and `devicePixelRatio` on load) and returns them in `StepResult.beacons`.
