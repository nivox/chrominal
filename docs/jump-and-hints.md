# Incremental Jump & Semantic Hints

How **chrominal** enables zero-latency, keyboard-only targeting of any link, input, or word on a web page—combining conflict-free prefix jumping, priority-weighted prefix-free Vimium hints, pixel-space collision avoidance, and sub-cell RGBA Kitty sprite badges.

---

## 1. Overview & Value

Mouse-free web browsing requires solving two different targeting problems:

1. **Targeting something you are already reading** (a link with text, a word where you want to start a text selection, or a button you want to hover): typing the first 1–3 letters of the word you're looking at is far faster than scanning a cluttered grid of random 2-letter codes.
2. **Targeting elements with no visible text** (icon-only buttons, image links, checkboxes, search boxes): you need deterministic labels covering every clickable or editable target in the viewport.

`chrominal` provides both in one unified subsystem (`src/hints/`):
* **Incremental Word-Start Jump** (`f`/`F` for links, `m` for Pointer, `c` for Caret, `v`/`V` for Visual/V-Line) — narrows matches as you type and assigns **conflict-free 1-character labels** the moment enough non-ambiguous keys remain.
* **Semantic Hints** (`d`/`D`/`yf` for all clickable elements, `gi` for inputs) — scores elements by semantic importance (giving main-content links 1-keystroke home-row labels) and renders non-overlapping badges.

Both mechanisms filter **locally in Rust** on every keystroke and render badges as **sub-cell RGBA Kitty sprites at `z = -2`**, keeping interaction instantaneous even over SSH and immune to coarse terminal character-cell alignment.

---

## 2. Architectural Breakdown

```text
  User presses `f`/`m`/`c`/`v` + first char     OR     User presses `d`/`D`/`yf`/`gi`
                       │                                             │
                       ▼ (1 CDP Runtime.evaluate)                    ▼ (1 CDP Runtime.evaluate)
     ┌───────────────────────────────────┐         ┌───────────────────────────────────┐
     │ link_jump_query_js /              │         │ hints_query.js / inputs_query.js  │
     │ text_jump_query_js                │         │ • Shadow DOM + same-origin iframe │
     │ • Word tokens + Range sub-pixel   │         │ • elementFromPoint occlusion check│
     │   prefix `rights` (k = 1..8)      │         │ • Semantic priority scoring       │
     └─────────────────┬─────────────────┘         └─────────────────┬─────────────────┘
                       │ Vec<JumpCandidate> (cached)                 │ Vec<HintTarget>
                       ▼                                             ▼
     ┌───────────────────────────────────┐         ┌───────────────────────────────────┐
     │ resolve_prefix_jump()             │         │ generate_labels()                 │
     │ • Successor-set exclusion         │         │ • Prefix-free home-row codes      │
     │ • Shared with Text Reader!        │         │ • 1-char for top semantic targets │
     └─────────────────┬─────────────────┘         └─────────────────┬─────────────────┘
                       └──────────────────────┬──────────────────────┘
                                              ▼
                       ┌─────────────────────────────────────────────┐
                       │ PxAllocator (src/hints/layout.rs)           │
                       │ • Pixel-space bounding boxes + gap          │
                       │ • Chebyshev ring_offsets(4) spiral search   │
                       └──────────────────────┬──────────────────────┘
                                              ▼
                       ┌─────────────────────────────────────────────┐
                       │ HintOverlay (src/hints/sprite.rs)           │
                       │ • 5×7 bitmap RGBA badges (integer/box-filt) │
                       │ • Image-ID cache + `a=d,d=z,z=-2` + `a=p`   │
                       └─────────────────────────────────────────────┘
```

---

## 3. Incremental Word-Start Jump

### The Core Algorithm: Conflict-Free 1-Char Labels (`resolve_prefix_jump`)

When jumping by word prefix, the central UX challenge is **disambiguation**: if you have typed `"re"` and a badge labeled `'s'` appears on `"read"`, pressing `'s'` becomes ambiguous—did you mean to type `"res"` (narrowing toward `"reset"`) or activate the badge `'s'`?

`resolve_prefix_jump` (`src/hints/layout.rs`) eliminates this ambiguity mathematically by excluding every **successor character** of every matching word from the available hint alphabet:

```rust
// Given current query `q` and all candidates whose words start with `q`:
if matching.is_empty() { return PrefixJumpMatch::NoMatches; }
if matching.len() == 1 { return PrefixJumpMatch::Single(matching[0].0); } // instant jump!

// 1. Collect every character that immediately follows `q` in any matching word.
let mut successors = HashSet::new();
for (_, words) in &matching {
    for w in words {
        if let Some(rest) = w.strip_prefix(&q) {
            if let Some(next_ch) = rest.chars().next() {
                successors.insert(next_ch.to_ascii_lowercase());
            }
        }
    }
}

// 2. Subtract successors from the 26-letter home-row-ordered alphabet.
let available: Vec<char> = JUMP_HINT_KEYS
    .iter()
    .copied()
    .filter(|ch| !successors.contains(ch))
    .collect();

// 3. Only show 1-char labels once every matching candidate can get a conflict-free key.
if matching.len() > available.len() {
    return PrefixJumpMatch::TooMany; // keep typing to narrow further
}

// 4. Sort by semantic priority descending and zip with home-row keys.
matching.sort_by_key(|(i, _)| std::cmp::Reverse(priority_at(*i)));
PrefixJumpMatch::Hints(matching.into_iter().zip(available).collect())
```

#### Concrete Walkthrough

Suppose the viewport has four matching links for query `"re"`: `"read"`, `"render"`, `"reply"`, and `"reset"`.
1. **Successors:** `'a'`, `'n'`, `'p'`, `'s'`.
2. **Available keys:** `JUMP_HINT_KEYS` (`s,a,d,f,j,k,l,g,h,e,w,c,m,p,r,u,i,o,q,t,v,b,n,y,x,z`) minus `{a, n, p, s}` → starts with `d, f, j, k, ...`.
3. Because `4 <= 22`, the four candidates immediately receive 1-char badges **`D`**, **`F`**, **`J`**, **`K`** (highest priority first).
4. Now **every keypress is unambiguous**:
   * Press `d`/`f`/`j`/`k` → activates that target immediately (not a successor of `"re"`).
   * Press `s` → cannot be a hint label, so it narrows `"re"` → `"res"`, leaving only `"reset"`, which triggers `PrefixJumpMatch::Single` and activates immediately!

Because `resolve_prefix_jump` is generic over closures `(words_at, priority_at)`, the **exact same function** powers both live Chrome pages (`compute_jump_hints`) and the native `ratatui` Text Reader (`src/ui/reader/jump.rs`).

### Single-Query Caching & Generation Guard

To keep typing lag-free, only the **first** character sends a CDP `Runtime.evaluate` (`link_jump_query_js` or `text_jump_query_js`, capped at 250 viewport candidates). Every subsequent character (and `Backspace`) filters the cached `Vec<JumpCandidate>` locally in Rust with zero Chrome round-trip.

Each `JumpSession` maintains a monotonic `gen: u64` counter (`src/app/modes.rs`). If the user presses `Backspace` back to empty or cancels with `Esc` before Chrome's initial query returns, the bumped `gen` causes the late CDP response to be ignored.

### Sub-Pixel Prefix Anchoring (`MEASURE_WORD_JS`)

Where should a jump badge appear? If you've typed `"ren"` on the word `"render"`, placing the badge at the start of `"render"` obscures the letters you're looking at, while placing it at the end of the element drifts far from the word.

Both `text_jump_query_js` and `link_jump_query_js` share `MEASURE_WORD_JS` (`src/hints/scripts.rs`), which uses the DOM `Range` API to measure the exact CSS right-edge (`getClientRects()[0].right`) for prefixes of length `k = 1..=min(wordLen, 8)`:

```js
for (let k = 1; k <= Math.min(wLen, 8); k++) {
  pr.setStart(node, pos);
  pr.setEnd(node, Math.min(pos + k, rawLen));
  const pb = pr.getClientRects()[0];
  rights.push(pb && pb.width > 0 ? r10(pb.right) : r10(wb.left + k * charW));
}
```

When `compute_jump_hints` positions each badge, it looks up `w.prefix_right(q_chars)` (falling back to `charW` extrapolation past 8 chars) and anchors the badge at `(prefix_right, cy)`—so the badge sits **immediately after the last letter you typed** and slides smoothly rightward as you type!

### Non-Destructive In-Page Highlighting

* **Text Jump (`m`, `c`, `v`, `V`):** Uses Chrome's **CSS Custom Highlight API** (`CSS.highlights`) to paint two layered highlights—`::highlight(chrominal-jump-prefix)` (solid gold on the typed prefix) and `::highlight(chrominal-jump-word)` (translucent gold on the remainder of each matching word)—without mutating a single DOM node or triggering layout reflows.
* **Link Jump (`f`, `F`):** Sets `data-chrominal-link-hl="1"` on matching clickable elements to draw a crisp gold outline and soft tint, clearing the attribute on exit.

---

## 4. Semantic Hints (`d` / `D` / `yf` / `gi`)

When you want to target *any* interactive element (including unlabeled icons, images, or inputs), `src/js/hints_query.js` collects all visible targets in one DOM pass:

### Discovery, Occlusion & Deduplication

1. **Recursive traversal:** Walks `document`, any open **Shadow DOM** (`el.shadowRoot`), and any **same-origin `<iframe>`** (`iframe.contentDocument`), accumulating `(ox, oy)` frame offsets so click coordinates are always in top-level viewport CSS pixels.
2. **Visibility & occlusion filtering:** Skips disabled, `aria-hidden="true"`, `< 2×2` px, off-screen, and CSS-hidden elements (`display: none`, `visibility: hidden`, `opacity: 0`, `pointer-events: none`), then calls `root.elementFromPoint(cx - ox, cy - oy)` to reject elements hidden behind modals, sticky headers, or overlays.
3. **Smart deduplication:**
   * Targets whose centers are within **`±4 px`** collapse into one entry (preferring editable inputs or higher semantic priority).
   * Duplicate `href` links within **`±400 px` horizontally and `±180 px` vertically** (such as a card's thumbnail image and its headline both linking to the same URL) collapse into a single hint, keeping the one with the longer accessible name.

### Semantic Priority Scoring

Rather than assigning labels in raw top-to-bottom DOM order (where a site's top navigation bar steals all the best 1-character home-row keys), `computeScore` ranks each element:

| Signal | Score | Rationale |
| :--- | :---: | :--- |
| Inside `<main>`, `<article>`, or `[role="main"]` (and not chrome) | `+100` | Primary reading content gets 1-char keys first |
| Inside `<header>`, `<nav>`, `<aside>`, `<footer>`, or landmark chrome | `-40` | Navigation/footer links gracefully take 2-char keys |
| `<summary>` or inside/containing `<h1>`–`<h3>` | `+40` | Headings and disclosure toggles are high-value targets |
| Editable input or `[role="searchbox"]` | `+30` | Search and form inputs are frequent targets |
| Named `<button>`, `[role="button"]`, or submit `<input>` | `+20` | Primary actions stand out over bare links |
| Unnamed tiny target (`nameLen == 0`, `< 32×32` px) | `-20` | Avoid wasting prime keys on tiny icon-only widgets |
| Vertical reading zone (`35%` down viewport) | `0..+12` | Subtle tie-breaker favoring the upper-middle viewport |

### Prefix-Free Label Generation (`generate_labels`)

`HintSession::from_json` sorts targets by `(-priority, top, left, y, x)` and generates prefix-free codes from the 14-character home-row alphabet `HINT_ALPHABET = [s, a, d, f, j, k, l, e, w, c, m, p, g, h]` ($k = 14$):

* **`count <= 14`:** 1-char codes directly from `HINT_ALPHABET`.
* **`14 < count <= 196` ($k^2$):** Computes the *minimum* number of trailing letters needed as 2-char prefixes:
  ```rust
  let prefixes = (count - k).div_ceil(k - 1).min(k);
  let singles  = k - prefixes;
  ```
  The first `singles` letters of `HINT_ALPHABET` become **1-character codes** (assigned to the highest-priority main-content links), and the remaining `prefixes` letters expand into `prefixes × 14` **2-character codes**.
  * *Example (`count = 40`):* `prefixes = ceil(26 / 13) = 2` (`g`, `h`), leaving **`12` single-character home-row keys** (`s, a, d, f, j, k, l, e, w, c, m, p`) plus `28` two-character codes (`gs..gh`, `hs..hh`) = `40` prefix-free codes!
* **`count > 196`:** Uniform fixed-length base-14 codes (3+ chars).

Because no label is ever a prefix of another, typing a complete label always resolves to a **unique match** and activates immediately with no `Enter` key required.

---

## 5. Pixel-Space Collision Layout & RGBA Sprite Badges

### Why RGBA Kitty Sprites (`z = -2`) Instead of Terminal Text Cells

Rendering hint pills as plain `ratatui` text cells forces every badge onto the coarse terminal character grid (e.g., `10×20` px cells), causing pills on dense toolbars or small links to collide or drift noticeably away from their targets.

Instead, `chrominal` lays out hints in **exact terminal pixels** (`PxAllocator` in `src/hints/layout.rs`) and renders them as **RGBA Kitty sprites at `z = -2`** (`HintOverlay` in `src/hints/sprite.rs`)—above the web page (`z < -2³⁰`) and below the pointer/caret sprite (`z = -1`) and terminal text.

### Non-Overlapping Pixel Allocation (`PxAllocator`)

Each badge's pixel size is determined by `effective_badge_scale = (badge_dpi_scale(cell_w, cell_h) * --hint-scale).clamp(0.5, 8.0)`, where `badge_dpi_scale` is `2.0` on HiDPI terminals (`cell_h >= 26 || cell_w >= 14`) and `1.0` otherwise, independent of page zoom.

For each target in priority order:
1. Compute desired pixel position: `raw_x = round(anchor_x * scale)`, `raw_y = vp_top + round(anchor_y * scale) - badge_h / 2`, clamped to the viewport.
2. Check if the box fits without overlapping any already-placed box (enforcing a minimum `gap = round(2.0 * px_scale)` px).
3. If occupied, walk `ring_offsets(4)`—an expanding Chebyshev spiral stepping by `(badge_w + gap, badge_h + gap)` that prefers **same-row right/left** first, then rows above/below.
4. If no free box exists within radius 4 (an ultra-dense cluster), mark `t.visible = false`. In Semantic Hints, typing a prefix calls `assign_cells_subset` on only the remaining matching targets, so previously crowded hints immediately become visible as soon as neighbors filter out.

### Crisp 5×7 Bitmap Rasterization & Image-ID Caching

Each badge is designed on a logical `(6 * n + 5) × 13` pixel grid: a 1 px dark border, high-contrast gold background (`#F5CD32`), and 5×7 bitmap uppercase glyphs (rendered in dimmed ochre for already-typed prefix characters and near-black for remaining characters).

* **Integer scales (`1.0`, `2.0`, `3.0`, …):** `rasterize_badge_integer` duplicates each logical pixel into an exact `s × s` block for razor-sharp edges.
* **Fractional scales (e.g., default `--hint-scale 1.5`):** `rasterize_badge_fractional` draws a crisp integer-width border (`floor(px_scale)`) and uses **area-weighted box filtering** (`sample_logical_box`) over the interior so glyphs stay smooth and legible instead of exhibiting jagged nearest-neighbor distortion.

`HintOverlay` caches uploaded sprites in `uploaded: HashMap<(String, usize, u32), u32>` keyed by `(label_upper, matched_len, scale_key)` starting at image ID `960_000`. On each frame:
1. Computes `desired: Vec<RenderedHint>`. If `desired == self.last_rendered`, emits **0 bytes**.
2. Otherwise, clears the entire `z = -2` plane in one 24-byte command (`\x1b_Ga=d,d=z,z=-2,q=2;\x1b\\`).
3. Uploads any not-yet-cached badge via `a=t,f=32,t=d` and places every visible badge via `a=p,i=<id>,p=<pid>,X=<px_x % cell_w>,Y=<px_y % cell_h>,q=2,C=1,z=-2`. Over SSH, once common badges are cached, narrowing hints costs only ~60 bytes per visible badge.

---

## 6. Activation & Staleness Protection

* **Scroll-offset staleness guard:** Both `HintSession` and `JumpSession` record `(scroll_x, scroll_y)` captured atomically by the DOM query. If an incoming `Page.screencastFrame` arrives with a different `scrollOffsetX` or `scrollOffsetY` while hints are open, `chrominal` immediately cancels the session so a page auto-scroll or delayed scroll momentum can never cause a click on the wrong target.
* **Activation dispatch:**
  * Normal click (`f`, `d`): dispatches real CDP `mousePressed` + `mouseReleased` at `(x, y)` (ensuring JS click handlers, menus, and focus events fire naturally). If `target.editable` is true, automatically enters `Insert` mode.
  * New tab (`F`, `D`): opens `target.href` via `Target.createTarget` (or falls back to middle-click if no `href` is present).
  * Yank (`yf`): copies `target.href` to the terminal clipboard via OSC 52.
  * Pointer / Caret / Visual Jump (`m`, `c`, `v`, `V`): moves the pointer or places a collapsed/extended DOM `Selection` at `(x, y)` and transitions directly into the target mode.

---

## 7. Assumptions, Invariants & Trade-offs

### Key Invariants

1. **Zero keystroke ambiguity in Jump mode:** Visible jump labels are strictly disjoint from the successor set of all currently matching words (`labels ∩ successors = ∅`).
2. **Prefix-free Semantic Hints:** No hint label is ever a prefix of another label in the same `HintSession`, so activation never requires pressing `Enter`.
3. **Zero overlap among visible badges:** Every `visible == true` target has a disjoint pixel box separated by at least `gap` pixels (verified end-to-end by `chrominal-harness`'s `assert_hints` pixel-alignment tests).
4. **Cross-origin iframes (OOPIFs) are skipped:** `hints_query.js` wraps `iframe.contentDocument` in `try/catch`; cross-origin iframes require per-frame CDP target attachment (deferred out of v1).

### Trade-offs & Alternatives Considered

* **Kitty sprite badges (`z = -2`) vs. DOM-injected hint overlays:** Injecting `<div>` badges into the page DOM would wait on Chrome's compositor + screencast round-trip on every single keystroke (30–80 ms lag) and could be broken by site CSS (`z-index`, `overflow: hidden`, CSP). Rendering badges locally as Kitty RGBA sprites gives `< 1 ms` local keystroke feedback and works identically regardless of page CSS.
* **Kitty sprite badges vs. `ratatui` text cells:** Plain text cells are simpler, but coarse cell snapping causes collisions on dense sites and breaks visual alignment when terminal fonts are large. Pixel-exact Kitty sprites cost a tiny one-time upload (~500 bytes per cached badge) and align accurately across 1×, 2×, and fractional-DPI terminals.
* **Two modes (Word-Start Jump vs. Semantic Hints) vs. one:** Word-start jump (`f`) is dramatically faster for text links (usually 1–2 natural letters you already know) and seamlessly generalizes to Pointer (`m`), Caret (`c`), and Visual (`v`/`V`), while Semantic Hints (`d`) remains essential as a universal fallback for unlabeled icons and form controls.
