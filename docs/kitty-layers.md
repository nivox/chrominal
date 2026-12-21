# Differential Kitty Layers Compositor

How **chrominal** renders live Chrome frames inside a terminal emulator using the Kitty graphics protocol—combining z-index layering, horizontal-band scroll shifting, mixed-quality PNG/JPEG diffing, and bounded memory compaction so local rendering is near-instant and SSH bandwidth stays minimal.

---

## 1. Overview & Value

Uploading a full decoded viewport on every frame is prohibitively expensive: a `2000×1200` HiDPI frame is **7.2 MB** of raw RGB (or 300 KB–2 MB as PNG). Over SSH, sending full frames on every scroll tick saturates the link; even locally, re-uploading unchanged pixels burns CPU and terminal GPU memory, and naive image placement flickers over TUI overlays.

`chrominal`'s `Layers` compositor (`src/term/layers/`, `src/term/graphics/`, `src/ui/backend.rs`) treats the terminal's Kitty image store like a retained-mode 2D compositor:

* **Zero-upload scrolling:** Detects which horizontal band of the page scrolled (even inside inner scrollable containers or next to fixed sidebars) and shifts existing Kitty images via ~60-byte `a=p` re-placements, uploading only the newly exposed strip.
* **Crisp text during JPEG bursts:** Tracks per-placement lossiness and uses asymmetric diff tolerances so JPEG DCT ringing never overwrites already-rendered lossless PNG text.
* **Zero-repaint floating UI:** Exploits Kitty's z-index contract with `ratatui` cell backgrounds so modals, bars, hints, and cursors open and close without ever re-uploading page pixels.
* **Bounded terminal memory:** Automatically evicts covered patches, compacts past 96 placements or 200 MB, and flattens stacked strips into a single image when idle.

---

## 2. Architectural Breakdown

### Z-Index Layering & `ratatui` Transparency Contract

The Kitty graphics protocol defines a crucial z-index threshold at `-2³⁰` (`-1,073,741,824`):
* Images at **`z < -2³⁰`** draw **behind both terminal text AND non-default cell backgrounds**.
* Images at **`-2³⁰ ≤ z < 0`** draw **above cell backgrounds, but behind terminal text**.

`chrominal` structures every visual element into four planes around that boundary:

```text
  Top          │ Terminal text layer (ratatui bars, Telescope lists, prompts, dialogs)
  ─────────────┼──────────────────────────────────────────────────────────────────────────
  z = -1       │ Above cell bg, below text: Pointer / Caret RGBA sprite & Tab thumbnails
  ─────────────┼──────────────────────────────────────────────────────────────────────────
  z = -2       │ Above cell bg, below text: Hint badge RGBA sprites (5×7 bitmap pills)
  ─────────────┼──────────────────────────────────────────────────────────────────────────
  z < -2³⁰     │ Below text AND cell bg: Web page base & stacked delta rects
               │ (PAGE_BASE_Z = -2,000,000,000 ascending up to MAX_Z = -1,100,000,000)
```

This layout makes floating overlays (Telescope pickers, JS dialogs, context menus) nearly free:
1. Uncovered viewport cells in `ratatui` stay `Color::Reset` (transparent), letting the `z < -2³⁰` web page show through.
2. When a modal opens, `ratatui` paints its rectangle with an explicit `.bg(...)` color. Because the page lives below `-2³⁰`, the modal's cell backgrounds cleanly mask the page without deleting any Kitty images.
3. When the modal closes, `ratatui`'s incremental diff resets those cells back to `Color::Reset`, instantly revealing the cached page with **zero pixel re-uploads**.

### Atomic Synchronized Frames (`AnsiBackend`)

`chrominal` uses `ratatui` core (`default-features = false`, no `crossterm`) backed by a minimal custom `AnsiBackend` (`src/ui/backend.rs`) that writes raw ANSI escapes into `&mut Vec<u8>`. Every frame is assembled in a strict order inside a single buffer:
1. Kitty graphics commands (all using `C=1` so the terminal cursor never moves, and `q=2` to suppress OK replies).
2. `ratatui`'s incremental cell diff (with explicit cursor moves only when non-adjacent).
3. Final cursor visibility/position (when an inline prompt is active).

`WriterThread` wraps the entire buffer in `CSI ? 2026 h ... CSI ? 2026 l` (synchronized output), so the terminal emulator renders image shifts, delta strips, and UI chrome atomically in one vblank with zero tearing.

---

## 3. Startup Capability Probing & Transfer Paths

Before launching Chrome, `probe_terminal_caps` (`src/term/graphics/probe.rs`) sends a single pipelined burst of terminal queries ending with **Primary Device Attributes (`DA1`, `CSI c`)** as an ordered sentinel:

1. Kitty inline graphics query (`a=q,t=d,i=31`) — confirms Kitty graphics support at all.
2. Kitty POSIX shared-memory query (`a=q,t=s,i=33`) — tests zero-copy local shared memory.
3. Kitty temp-file query (`a=q,t=t,i=32`) — tests local shared filesystem fallback.
4. `DECRQM ?1016` — confirms SGR pixel-mouse support.
5. `OSC 10 / 11 / 4` — reads terminal fg, bg, blue, and cyan colors (used to theme HTML Reader mode).
6. `XTVERSION` (`CSI > q`) + `DA1` (`CSI c`) — identifies known terminal quirks (e.g., WezTerm's overlapping-placement bug forces `--whole-frame` mode) and signals end-of-replies.

Because terminals answer queries in order, receiving `DA1` without a reply for `i=31` immediately proves Kitty graphics are unsupported—without waiting for a full timeout.

### Three Pixel Transfer Paths (`src/term/graphics/transfer.rs`, `encode.rs`)

| Priority | Mode | Kitty Header | How Pixels Move | Cleanup / Security |
| :---: | :--- | :--- | :--- | :--- |
| **1 (local)** | `SharedMem` | `t=s,f=24,S=<len>` | `shm_open(O_CREAT\|O_EXCL, 0600)` → `ftruncate` → `mmap` → `memcpy`; name `/chr-<pid>-<n>` (≤31 bytes for macOS `PSHMNAMLEN`) | Terminal reads & unlinks; `ShmWriter` reaps after 64 draws and on `Drop` |
| **2 (local fallback)** | `LocalTempFile` | `t=t,f=24` | Writes raw RGB to `0600` (`O_NOFOLLOW`) file inside a `0700` `mkdtemp` directory (preferring `/tmp`) | Terminal reads & unlinks; reaps after 64 draws; cleans dead-PID dirs at startup |
| **3 (SSH / remote)** | `InlineZlib` | `t=d,f=24,o=z` | Compresses RGB with `flate2` (`zlib-rs`, level 3) and streams inline in 4096-byte base64 APC chunks | **Whole-frame SSH shortcut:** passes Chrome's already-compressed PNG (`f=100`) straight through instead of re-compressing 6–10 MB of raw RGB |

---

## 4. Horizontal-Band Scroll Detection & Placement Splitting

Real web pages rarely scroll as a single uniform rectangle—docs sites have fixed left sidebars, web apps have fixed headers/footers, and inner `overflow: auto` panes scroll independently of `window.scrollY`.

### Two-Tier Scroll Detection (`src/term/layers/scroll.rs`)

When `detect_scroll` is active (a Chrome `scrollOffsetY` delta occurred or scroll input happened within 300 ms) and the frame is at native 1:1 resolution (`target_cells.is_none()`), `Layers::find_scroll_regions` runs two strategies in order:

1. **Fast path — Hinted verification (`verify_scroll_hint`):**
   Chrome's `ScreencastMetadata` reports `scrollOffsetY`. Scaling `curr_scroll_y - prev_scroll_y` by `render_dpr` yields `scroll_dy_hint`. Instead of searching for an unknown shift, `verify_scroll_hint` divides the viewport into cell-wide columns (sampling up to 32 columns) and checks 24 evenly spaced rows per column in the overlap region. A column is marked as shifted by `dy` if at least **75%** (`hits * 4 >= total * 3`) of its sampled rows match within `eff_tol`.
2. **Fallback — Blind column-hash voting (`detect_scroll_regions_tol`):**
   If `window.scrollY` didn't change (e.g., scrolling inside a nested `<div>` or Slack/Gmail message list) or the hint didn't verify, `Layers` detects the shift purely from pixels:
   * Samples up to 16 columns across the frame.
   * Computes a 64-bit FNV-1a hash of every row slice in `prev` (quantizing bytes with `b >> 3` when `tol > 0` so minor JPEG noise produces identical hashes).
   * Keeps **only unique row hashes** from `prev` (eliminating solid-background rows that match everywhere).
   * Looks up each row of `curr` via binary search on the unique hashes and records candidate shift `delta = prev_y - curr_y`.
   * Counts votes for each `delta`; the mode wins if it receives at least `max(h / 6, 4)` votes.

Adjacent columns with the same `dy` are merged into `ScrollRegion { x, w, dy }`. `dominant_scroll_band` picks the widest non-zero band if it spans at least **33% of viewport width** (`best.w * 3 >= total_w`), and `apply_scroll_regions` requires at least **25% vertical overlap** (`overlap_h >= h / 4`) so huge jumps don't waste work shifting tiny slivers.

### Shifting & Splitting Placements Without Re-Uploading Pixels

Suppose a page has a fixed 300 px left sidebar and a scrolling main body `[300, 1200]`, and a prior full-width placement `P` spans `[0, 1200]` at `z = -2_000_000_000`:

```text
  Before scroll (dy = +80 px):
  ┌──────────────┬─────────────────────────────────────────┐
  │ Sidebar      │ Main content (part of placement P)      │  z = -2_000_000_000
  │ [0..300]     │ [300..1200]                             │
  └──────────────┴─────────────────────────────────────────┘

  After apply_scroll_regions (ZERO pixel uploads for existing image):
  ┌──────────────┬─────────────────────────────────────────┐
  │ P_left       │ P_center (same image_id, src_y += 80)   │  BOTH keep z = -2_000_000_000
  │ [0..300]     │ [300..1200, h -= 80]                    │
  │ (unshifted)  ├─────────────────────────────────────────┤
  │              │ ExposedBand [300..1200, y=h-80..h]      │  ← uploaded as new delta strip
  └──────────────┴─────────────────────────────────────────┘    at next ascending z
```

Key invariants of `apply_scroll_regions`:
* **Untouched regions emit zero bytes:** Any placement completely outside `[sx0, sx1]` is carried forward untouched.
* **Horizontal splitting reuses `image_id`:** A placement straddling `sx0` or `sx1` is split into up to 3 pieces (left unshifted, center shifted, right unshifted), all referencing the **same `image_id`** with clipped `x,y,w,h` source rects and sub-cell pixel offsets `X = piece_x0 % cell_w`, `Y = dst_y % cell_h`. The first visible piece reuses the original `placement_id` (updating it in place); extra pieces allocate new `placement_id`s.
* **Preserving the original `z` plane:** Split/shifted pieces keep `p.z` rather than allocating a new higher `z`. If they took a new `z`, an older base layer could jump *above* a newer delta strip painted on a fixed sidebar or sticky header!
* **Forced dirtying of `ExposedBand`:** `shift_prev_rgb_band` shifts `prev_rgb` in place only within `[sx0, sx1]` and returns `ExposedBand { x0, x1, y0, y1 }`. `find_changed_rects` unconditionally marks `ExposedBand` dirty—even if the newly scrolled-in area happens to be the exact same solid background color as what used to be at the bottom of `prev_rgb`, preventing stale pixels from lingering.
* **2-page scroll-back retention:** Every `LiveImage` tracks its cumulative `y_offset += dy`. Images scrolled completely off-screen are kept in terminal memory until `|y_offset| > 2 * h`, so scrolling back up re-places them instantaneously with zero pixel re-uploads.

---

## 5. Mixed-Quality Diffing & Screen-Accurate `prev_rgb`

Because `chrominal` switches dynamically between lossless `PNG` and lossy `JPEG` ([`adaptive-streaming.md`](adaptive-streaming.md)), `Layers` must handle three distinct comparison cases without degrading static text:

| Current Screen State | Incoming Frame | `eff_tol` | Why |
| :--- | :--- | :---: | :--- |
| Any | Lossless PNG (`diff_tolerance = 0`) | **`0`** | Exact byte comparison; upgrades any lossy JPEG strips back to pixel-perfect PNG |
| All placements lossy (`is_lossy = true`) | Lossy JPEG (`diff_tolerance = 8`) | **`8`** | Ignores minor re-compression jitter between consecutive JPEGs |
| Any placement crisp (`is_lossy = false`) | Lossy JPEG (`diff_tolerance = 8`) | **`18`** | **Protects crisp PNG text:** JPEG DCT ringing around 1 px text edges can differ by 10–16 per channel; raising tolerance to `18` prevents unchanged PNG regions from being overwritten by blurry JPEG patches |

### The Screen-Accurate `prev_rgb` Invariant

After uploading delta rects, `Layers` does **not** blindly replace `self.prev_rgb` with `view.rgb`. Instead, it calls:

```rust
copy_rects_into_prev(&mut self.prev_rgb, view.rgb, view.w, &rects);
```

This single invariant makes mixed-quality rendering work seamlessly:
1. Unchanged PNG regions retain their exact lossless reference pixels in `prev_rgb` throughout a JPEG scroll burst (so subtle drift never accumulates).
2. When the page settles and Chrome switches back to lossless `PNG` (`eff_tol = 0`), any region that was *never* overwritten by JPEG matches `prev_rgb` byte-for-byte (`0` bytes uploaded), while every strip that *was* uploaded as JPEG differs from the crisp PNG and gets cleanly upgraded.

### Single-Pass 16-Byte Diffing & Rect Shaping (`src/term/layers/diff.rs`)

For each row `y`, `diff_row_x_span` scans 16 bytes at a time (`as_chunks::<16>()`, auto-vectorizing cleanly to NEON/SSE2) from left and right to find the tight horizontal changed span `[rx0, rx1]`.

As consecutive changed rows accumulate into an active `ChangedRect`, `find_changed_rects` flushes and starts a new rect if:
* The row crosses into or out of the scroll `ExposedBand`, OR
* Merging this row would more than double the rect's width (`merged_w > old_w * 2`), OR
* The existing rect is more than twice as wide as the new row (`old_w > row_w * 2`).

This prevents a narrow 12 px scrollbar tick adjacent to a 1600 px header change from merging into a single giant bounding box.

Finally, `coalesce_changed_rects(rects, 8)` merges vertically adjacent rects separated by **`<= 8 px`** whenever their combined width is within `1.5×` of the wider rect (`nw * 2 <= max_w * 3`). That eliminates micro-strip fragmentation (e.g., 20 separate 14 px text lines with 4 px leading between them collapse into 1 clean upload).

---

## 6. Downscaled Render-DPR Cell Snapping

When adaptive render-DPR ([`adaptive-streaming.md`](adaptive-streaming.md)) renders Chrome below the terminal's physical pixel resolution (`target_cells = Some((cols, rows))`), Kitty upscales images to fit target cell counts via `c=<cols>,r=<rows>`.

If a delta rect were placed at arbitrary pixel offsets while the base image was cell-scaled, sub-pixel rounding would create visible 1 px seams. `snap_rect_to_cells` (`src/term/layers/mod.rs`) solves this by snapping every delta rect to whole terminal cell boundaries `(c0..c1, r0..r1)` and projecting those exact cell boundaries back into source image coordinates `(x0..x1, y0..y1)` so the uploaded patch aligns pixel-for-pixel with the scaled base frame.

---

## 7. Eviction, Memory Budgets & Idle Flattening

Stacked delta rects can accumulate over long browsing sessions. `Layers` enforces four cleanup mechanisms so terminal memory and placement counts stay strictly bounded:

1. **Immediate covered-strip eviction (`evict_covered_placements`):**
   Every time a new delta rect is placed, any older `PlacedRect` completely contained within its bounds is immediately deleted (`a=d,d=i,i=<id>,p=<pid>`). If no remaining placements reference that `image_id`, the image data itself is freed (`a=d,d=I,i=<id>`) and `total_bytes` is decremented.
2. **Compaction to whole frame:**
   `Layers::update` automatically compacts into a single `emit_whole` frame (deleting all prior `live_images` and resetting `next_z = PAGE_BASE_Z`) whenever any of four thresholds trips:
   * More than **50%** of viewport pixels changed (`changed_px * 2 > total_px`),
   * Placement count would exceed **`MAX_PLACEMENTS` (`96`)**,
   * Tracked terminal image memory reaches **`MAX_TERMINAL_BYTES` (`200 MB`)**, or
   * Z-index approaches **`MAX_Z` (`-1,100,000,000`)** (leaving >100M headroom below `-2³⁰`).
3. **1-second idle flattening (`maybe_idle_flatten`):**
   When the page has stacked deltas (`has_deltas == true`) and 1 second has elapsed with no new updates (and both writer and decoder are idle), `Layers` emits a single whole-frame image directly from its in-memory `prev_rgb` snapshot—**zero Chrome round-trip**—deleting all old delta images. This frees GPU memory and ensures the *next* scroll starts from a clean single placement (one `a=p` shift instead of dozens).
4. **Hard reset (`reset()`):**
   On tab switch, terminal resize, zoom change, `:topbar` toggle, or entering Text Reader, `Layers::reset` emits `a=d,d=A` (delete all images and placements) and invalidates cached cursor/hint/preview sprites so no ghost placements can ever survive across viewport geometry changes.

---

## 8. Assumptions, Invariants & Trade-offs

### Key Invariants

1. **Page placements always obey `z < -2³⁰`:** `PAGE_BASE_Z` starts at `-2,000,000,000` and compacts before reaching `-1,100,000,000` (`< -1,073,741,824`), guaranteeing `ratatui` modals with explicit `.bg(...)` always mask the page cleanly.
2. **`prev_rgb` reflects the terminal screen, not the latest Chrome frame:** Only actually uploaded delta rects (and scrolled bands) update `prev_rgb`, preserving lossless reference pixels in untouched regions during JPEG bursts.
3. **Split scroll placements never change `z`:** Preserving `p.z` on split/shifted pieces guarantees z-ordering invariants against fixed sidebars and sticky headers.
4. **Every terminal-allocated resource has a bounded reaper:** Unread `shm_open` objects and temp files are capped at 64 entries and unlinked on `Drop` (with stale-PID directory cleanup on startup).

### Trade-offs & Alternatives Considered

* **Kitty `a=p` z-stacked layers vs. Kitty `a=f` animation frame edits:** Kitty's animation frame editing (`a=f`) allows in-place pixel patching of a single image, avoiding stacked placements, but has uneven support across non-Kitty terminals (Ghostty, WezTerm) and cannot express zero-copy partial-band scroll shifts alongside fixed sidebars. Z-stacked `a=p` placements + covered-strip eviction + 1 s idle flattening work uniformly across Kitty and Ghostty while keeping placement counts small.
* **Cell-snapped delta rects vs. whole-frame fallback during downscaled DPR:** Snapping delta rects to cell boundaries lets lower-DPR tiers still benefit from small partial updates (e.g., blinking carets, hover states) without visible sub-pixel seams, falling back cleanly to whole-frame upload only when >50% of the viewport changes.
* **WezTerm whole-frame fallback:** WezTerm has a known bug with overlapping Kitty placements at different z-indices; detecting `WezTerm` during startup probing and setting `force_whole_frame = true` trades differential bandwidth savings for guaranteed visual correctness.
