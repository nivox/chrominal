# Generic Telescope Pickers & Multi-Tab Lifecycle

How **chrominal** maximizes viewport area through single-tab focus—backing seven distinct fuzzy workflows (Tabs, Live Find, Links, Outline, Bookmarks, Cookies, and the `:` Command Palette) with one reusable two-pane Telescope picker widget and a lightweight, opener-aware `TabManager`.

---

## 1. Overview & Value

Traditional browsers spend 1–2 permanent rows on a horizontal tab strip, which shrinks the viewport and quickly becomes unreadable past 8–10 tabs. In a terminal, where vertical rows are precious and keyboard navigation is primary, a **single-tab viewport + Telescope-style fuzzy picker** is both cleaner and faster.

By factoring the floating two-pane picker into a single generic widget (`PickerState<T>` in `src/ui/picker.rs`), `chrominal` delivers consistent navigation, fuzzy ranking, scrolling, and rich previews across seven workflows:

| Workflow | Trigger | Payload (`PickerPayload`) | Preview Pane |
| :--- | :---: | :--- | :--- |
| **Tab Switcher** | `T` | `Tab(target_id)` | Downscaled cached screenshot at `z = -1` |
| **Live Find in Page** | `/` | `SearchMatch` / `ReaderSearchMatch` | Highlighted paragraph preview + `(×N)` count |
| **Command Palette** | `:` | `Command(CommandId)` | Rendered Markdown docs, shortcuts & arg specs |
| **Fuzzy Link Picker** | `gl` | `Link { idx, href }` | Full URL & alt text |
| **Document Outline** | `gO` | `Outline { idx }` | Heading level & surrounding section excerpt |
| **Bookmarks / Open** | `o` / `O` | `Bookmark { url, new_tab }` | Saved URL (falls back to typing any URL/search) |
| **Cookies** | `:cookies` | `Cookie { name, domain, path }` | Cookie metadata (`Ctrl-d`/`Ctrl-x` deletes) |

---

## 2. Generic Two-Pane Picker Architecture (`src/ui/picker.rs`)

### Responsive Layout & Zero-Repaint Masking
`PickerState<T>` renders as a centered floating overlay (`Clear` + explicit `.bg(...)` cells). Because the web page lives at `z < -2³⁰` ([`kitty-layers.md`](kitty-layers.md)), the picker's cell backgrounds mask the page cleanly without deleting any page images; closing the picker restores `Color::Reset` and reveals the page instantaneously. When terminal width drops below **90 columns** (or `show_preview == false`), the picker automatically collapses from two side-by-side panes to a single list pane.

### Fuzzy Ranking (`src/ui/fuzzy.rs`)
`FuzzyMatcher` wraps `nucleo-matcher` (`CaseMatching::Smart`, `Normalization::Smart`, `AtomKind::Fuzzy`) and reuses internal `Utf32Str` scratch buffers across candidates to avoid per-item allocations.

`PickerState::refilter` layers four ranking rules on top of raw fuzzy scores:
1. **Exact title match boost:** `item.title.eq_ignore_ascii_case(q)` gets `i32::MAX / 2` so typing `:q` or `:open` always pins the exact command to the top.
2. **Exact alias match boost:** Matching an alias (e.g., `:o` for `open`, `:bd` for close) gets `i32::MAX / 2 - 1`.
3. **Title-over-URL preference (`score_title_and_url`):** Title matches receive a `+25` bonus over subtitle/URL matches, and matched character indices highlight directly in the title.
4. **First-token filtering (`first_token_filter`):** In the `:` Command Palette, typing `:open https://example.com` filters commands using **only the first whitespace-delimited token** (`open`), so trailing arguments remain intact for execution while the command's Markdown preview stays visible!

### Live Search-as-You-Type (`set_raw_items`)
For `/` Live Find, Chrome (or Text Reader) already performs substring filtering and returns ordered matches with `%` position, nearest heading, and `(×N)` per-paragraph counts. Calling `set_raw_items` bypasses fuzzy re-scoring, preserves document order, computes substring highlight indices directly in the title, and highlights every occurrence of the query in the preview pane (`highlight_query_in_preview`).

### Cached `z = -1` Thumbnail Previews
When browsing tabs in `T`, `PickerState::update_preview` uploads each tab's `CachedThumb` at most **once** per picker session into `uploaded_previews: HashMap<usize, u32>` starting at `PREVIEW_IMAGE_ID_BASE = 900_000` (at `z = -1`, above the modal's `.bg(...)` cell background and below text):
* Moving up and down the tab list re-places the cached image ID via a ~60-byte `a=p` command—instant even over SSH.
* Tracking `last_placed_item` avoids redundant re-placements when the selection hasn't changed.
* Closing the picker (or resizing via `invalidate_previews()`) deletes all uploaded preview images cleanly.

---

## 3. Multi-Tab Lifecycle (`src/tabs.rs`)

`TabManager` tracks all tabs owned by the current `chrominal` window:

```rust
pub struct Tab {
    pub target_id: String,
    pub session_id: Option<String>,       // CDP flatten:true session
    pub opener_target_id: Option<String>, // Preserves window.opener lineage
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub mru_seq: u64,                     // Monotonic recency counter
    pub thumbnail: Option<CachedThumb>,   // Downscaled <= 360×240 RGB
}
```

### Key Lifecycle Mechanics

1. **Single Active Screencast:**
   Only the currently visible tab runs `Page.startScreencast`. Before switching away (`switch_to_tab` in `src/app/viewport.rs`), `chrominal`:
   * Grabs `layers.prev_frame()` and downscales it via `downscale_rgb` to at most **`360×240` px** (nearest-neighbor aspect-preserving, ~260 KB max) into `tab.thumbnail`.
   * Sends `Page.stopScreencast` to the departing tab so background tabs consume zero screencast CPU/bandwidth.
   * Flushes `chrome.ack_queue`, resets `Layers` (`frame_gen += 1`), sends `Target.activateTarget`, and starts `Page.startScreencast` on the newly focused tab.
2. **MRU Ordering (`mru_seq`):**
   Every `add_tab` and `activate` stamps the tab with a monotonically increasing `mru_seq`. The `T` tab picker lists tabs in descending MRU order (`mru_order()`), and `Ctrl-^` (`activate_last_used()`) jumps directly to the highest-`mru_seq` non-active tab.
3. **Opener-Aware Closing (`remove_tab`):**
   When closing the active tab (`x` or `Ctrl-d` in the picker), `TabManager` checks `removed.opener_target_id`:
   * If the opener tab is still open, focus returns directly to the **opener** (even if you visited another tab in between)—matching natural popup/OAuth and "open link in new tab" reading flows.
   * Otherwise, focus falls back to the **most recently used** remaining tab.

---

## 4. Assumptions, Invariants & Trade-offs

### Key Invariants
1. **Isolated Kitty ID namespaces:** Preview thumbnails start at `900_000`, cursor sprites use `950_000`, hint badges start at `960_000`, and page layers use `10..`—guaranteeing image IDs never collide across subsystems.
2. **Thumbnail memory bound:** Every cached tab thumbnail is downscaled to `<= 360×240` RGB (`<= 259 KB`), keeping memory negligible even with dozens of open tabs.
3. **Preview cleanup on close:** Every picker exit path clears its `z = -1` preview placements so thumbnails never linger over the web page.

### Trade-offs & Alternatives Considered
* **Telescope fuzzy picker vs. permanent horizontal tab bar:** A horizontal tab bar costs 1 permanent row and truncates titles to 10 characters once 10+ tabs are open. A fuzzy MRU picker with live thumbnails keeps 100% of the viewport for content and scales effortlessly to 50+ tabs.
* **Nearest-neighbor `downscale_rgb` vs. Lanczos/bicubic:** Thumbnails are small preview aids generated synchronously during tab switch. Nearest-neighbor downscaling takes `< 0.5 ms` with zero extra dependencies and looks crisp at `360×240`.
