# Pointer, Caret & Visual Selection Modes

How **chrominal** delivers zero-latency keyboard pointer control, Vim-style text navigation and selection (`CARET` / `VISUAL` / `V-LINE`), and full SGR pixel-mouse forwarding on top of headless Chrome.

---

## 1. Overview & Value

Links and inputs cover most browsing, but real web usage still needs pixel-level pointing (hovering dropdown menus, clicking canvas/SVG widgets, dragging sliders) and precise text selection (copying a code snippet, highlighting a paragraph, or right-clicking a word).

`chrominal` solves this with three complementary layers:
1. **Pointer mode (`m` / `M`):** A local RGBA arrow sprite at `z = -1` that moves at 0 ms local latency (~60 bytes per move over SSH), sends throttled hover events for CSS `:hover` menus, snaps to nearby clickable elements (`e`/`Tab`), and supports clicks and text selection.
2. **Caret / Visual / V-Line mode (`c` / `C` / `v` / `V`):** A Vim-style text cursor driven by Blink's native `Selection.modify` engine and rendered as a translucent cyan block sprite scaled to the active text's line height.
3. **Real SGR Mouse Forwarding (`src/app/mouse.rs`):** Native terminal mouse clicks (with double/triple-click synthesis), drags, and coalesced wheel scrolling mapped accurately into CSS pixels across HiDPI scales and zoom levels.

---

## 2. Coordinate Space Unification

Every pointer, caret, and mouse operation bridges three coordinate systems:

```text
  Terminal Cell / Pixel Space           Physical Viewport Pixels            Chrome CSS Pixels
  ───────────────────────────           ────────────────────────            ─────────────────
  • SGR cell: (col, row) 1-based  ──►   px_x = (col - 0.5) * cell_w   ──►   css_x = px_x / factor
  • SGR pixel (1016): (x, y) 1-b  ──►   px_x = x - 1                  ──►   css_y = (px_y - top_px) / factor
                                        top_px = row_offset * cell_h        factor = layout_scale * (zoom_pct / 100)
```

* **`mouse_to_css` (`src/app/mouse.rs`):** Rejects events landing on the optional top bar (`px_y < top_px`) or the always-on bottom bar (`px_y >= bot_px`), then divides by `effective_scale(layout_scale, zoom_pct)`.
* **Inverse mapping (`PointerCursor::encode_place` in `src/term/cursor.rs`):** Multiplies CSS coordinates `(x, y)` by `effective_scale` to get physical pixels `(px, py)`, converts to `(col = px / cell_w, row = row_offset + py / cell_h)`, and passes sub-cell pixel offsets `X = px % cell_w, Y = py % cell_h` to Kitty `a=p`.
* **Shared seeding:** Every real mouse event updates `last_mouse_css`, which seeds direct Pointer (`M`) and Caret (`C`) entry so switching between mouse and keyboard feels seamless.

---

## 3. Zero-Latency `z = -1` RGBA Sprites (`src/term/cursor.rs`)

Both the Pointer arrow and the Caret block share a single reserved Kitty image ID (`CURSOR_IMAGE_ID = 950_000`) placed at **`z = -1`** (above page pixels and cell backgrounds, below terminal text):

* **Pointer sprite (`pointer_sprite_rgba`):** A high-contrast 16×16 white arrow with a black outline on transparent alpha, nearest-neighbor scaled to `round(16 * effective_scale)` (clamped to `8..128` px).
* **Caret sprite (`caret_sprite_rgba`):** A terminal-style translucent cyan block cursor—1 px dark outer outline (`alpha=235`), 1 px bright cyan inner frame (`alpha=255`), and semi-transparent cyan fill (`alpha=115`)—sized dynamically from the DOM caret's measured CSS height:
  ```rust
  h = (height_css.max(10) as f64 * scale).round().clamp(10.0, 96.0);
  w = (height_css.max(10) as f64 * 0.55 * scale).round().clamp(8.0, 36.0);
  ```
  Because the interior is translucent, the character underneath remains legible on both light and dark websites.

### Upload-Once Caching
`PointerCursor` remembers `uploaded: Option<SpriteKind>` (`Pointer(size)` or `Caret(w, h)`). Moving the cursor only emits a ~60-byte `a=p,i=950000,p=1,X=...,Y=...,z=-1` placement—zero pixel uploads and zero page repaints. Re-uploads happen only when switching between Pointer and Caret, when line height or zoom changes, or after `Layers::reset()` calls `cursor.invalidate()`.

---

## 4. Pointer Mode Mechanics (`src/app/modes.rs`)

* **Multi-speed movement:** `h/j/k/l` moves by 1 terminal cell (in CSS px), `H/J/K/L` jumps 5 cells, and `Ctrl-h/j/k/l` steps by 4 CSS px for small targets.
* **Throttled hover feedback:** Moving in Pointer mode (when not selecting) dispatches `Input.dispatchMouseEvent(mouseMoved)` at most once every **50 ms** (`should_send_hover`) so CSS `:hover` dropdowns and tooltips appear naturally without flooding CDP.
* **Element snapping (`e` / `Tab`):** Evaluates a DOM query to jump the pointer directly onto the nearest clickable element's center.
* **Pointer Visual Selection (`v` / `V`):** Stores `cursor.anchor = Some((x, y))` and uses `document.caretRangeFromPoint(anchor)` → `caretRangeFromPoint(cursor)` to construct a live DOM `Selection` between anchor and pointer (expanding to full visual lines in `POINTER · V-LINE` mode).
* **Post-click behavior (`--after-click`):** `Enter`/`Space` dispatches `mousePressed` + `mouseReleased` and returns to `Normal` by default (`--after-click stay` keeps you in Pointer/Caret mode); `Shift-Enter` opens links in a new tab (falling back to middle-click for non-links).

---

## 5. Caret, Visual & V-Line Mode (`src/input/caret.rs`, `src/app/modes.rs`)

### Shared Vim Caret Keymap
`CaretKeymap` (`src/input/caret.rs`) parses numeric repeat counts (clamped to `200`, treating leading `0` as line-start rather than a count) and maps keys to `CaretCommand` (`Character`, `Word`, `Line`, `LineBoundary`, `ParagraphBoundary`). The exact same keymap drives **both** HTML Caret mode and the native Text Reader's Caret mode.

### Snapping Into Text (`snap_caret_at`)
Entering Caret mode at `(x, y)` (from `c` jump, `C` direct entry, or switching from Pointer with `c`) must land on a real text node even if `(x, y)` is in whitespace margin:
1. Calls `document.caretRangeFromPoint(x, y)` (falling back to `caretPositionFromPoint`).
2. Checks whether the resulting range is inside a `TEXT_NODE` (`nodeType === 3`) within **32 CSS px** of `(x, y)`.
3. If not (e.g., `(x, y)` is in empty gutter space), walks `document.createTreeWalker(document.body, SHOW_TEXT)` over visible viewport text nodes, picks the node whose bounding box has minimum Euclidean distance to `(x, y)`, and collapses a range to its start or end edge.

### Blink `Selection.modify` & Auto-Scroll (`move_caret`)
Motions run inside Chrome via Blink's native `Selection.modify(alter, direction, granularity)`:
* `alter` is `'move'` in `CARET` mode and `'extend'` in `VISUAL` mode.
* `granularity` maps directly to `'character'`, `'word'`, `'line'`, `'lineboundary'`, and `'paragraphboundary'`.
* After applying `count` steps, the script measures a collapsed `Range` at `(s.focusNode, s.focusOffset)` to get `{ x, y, h }` for the Kitty caret sprite. If the caret moved outside `[0, window.innerHeight]`, it calls `scrollIntoView({ block: 'nearest' })` and re-measures so the viewport follows the caret automatically.

### How `V-LINE` Works Across Arbitrary DOM Layouts (`move_caret_vline`)
Web pages do not have a flat array of text lines—lines depend on CSS wrapping, fonts, and floats. Worse, calling `Selection.modify('extend', ...)` directly on an already line-expanded selection would lose track of which line the user originally anchored on when reversing direction (e.g., pressing `V`, `j`, `j`, then `k`).

`chrominal` solves this by storing two logical DOM points on `window`:
* `window.__chrominal_vline_anchor` — the original anchor point where `V` was pressed.
* `window.__chrominal_vline_focus` — the moving focus point.

On each `V-LINE` motion:
1. Collapse selection to `focus` and run `s.modify('move', direction, granularity)` `count` times to find `newFocus`.
2. Call `expandVLine(s, anchor, newFocus)`, which uses `Selection.modify` with `'lineboundary'` to expand from the start of the earlier visual line to the end of the later visual line—whether `newFocus` is below *or* above `anchor`.
3. Measure `newFocus`'s bounding rect to position the Kitty caret sprite accurately.

---

## 6. SGR Mouse Forwarding & Multi-Click Synthesis (`src/app/mouse.rs`)

In `Normal`, `Browser`, and `Insert` modes (and inside the right-click context menu overlay), real terminal mouse events are forwarded to Chrome:
* **Multi-click tracking (`ClickTracker`):** Terminals report raw press/release events without a `clickCount`. `ClickTracker` tracks `(last_button, last_pos, last_down_at, count)`: consecutive presses of the same button within **`500 ms`** and **`±5 CSS px`** cycle `clickCount` `1 → 2 → 3 → 1` (enabling native double-click word selection and triple-click paragraph selection in Chrome), and `on_up` sends the matching `clickCount` on `mouseReleased`.
* **Coalescing in the main loop (`src/app/mod.rs`):** High-polling-rate mice and trackpads can emit dozens of `mouseMoved` or `wheel` events per frame. Each event-loop iteration keeps only the **last** `mouseMoved` and **sums** all wheel ticks into a single `Input.dispatchMouseEvent(mouseWheel)` call so Chrome never builds up an input backlog.

---

## 7. Assumptions, Invariants & Trade-offs

### Key Invariants
1. **Single cursor slot:** `CURSOR_IMAGE_ID = 950_000` at `z = -1` is never shared with page layers (`z < -2³⁰`) or hint sprites (`z = -2`), and `encode_hide()` always clears both the placement and active selection state.
2. **Focus/anchor integrity in `V-LINE`:** Storing logical `anchor`/`focus` separate from the visually expanded `Selection` guarantees reversing selection direction (`j` then `k`) shrinks back cleanly to the original anchor line.
3. **Mouse events are suppressed in modal targeting modes:** Pointer, Caret, Hints, and Jump ignore terminal mouse events so stray trackpad bumps don't fight keyboard positioning.

### Trade-offs & Alternatives Considered
* **Kitty sprite cursor vs. DOM/CSS fake cursor:** Rendering the pointer/caret as a DOM element would incur a full Chrome repaint + screencast round-trip on every `h/j/k/l` keypress (~30–80 ms lag). Keeping the sprite in Kitty at `z = -1` makes Pointer movement instantaneous (~60 bytes/move) with zero Chrome involvement.
* **Blink `Selection.modify` vs. custom DOM text walker:** Re-implementing Unicode word boundaries, bidi text, and CSS visual line wrapping in custom JS would be fragile and huge. Delegating motions to Blink's built-in `Selection.modify` gives native browser fidelity in ~40 lines of JS.
