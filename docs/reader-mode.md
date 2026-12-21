# Dual Reader Mode & Viewport Sync

How **chrominal** extracts article content from arbitrary web pages into two complementary distraction-free views—a native `ratatui` **Text Reader** (`gr`) and an in-page **HTML Reader** overlay (`gR`)—while keeping reading position synchronized across all three views and supporting local search, Vim navigation, and `$EDITOR` handoff.

---

## 1. Overview & Value

Modern web pages often bury 800 words of prose inside megabytes of sidebars, sticky headers, popups, and custom fonts. In a terminal browser, that clutter costs both reading focus and streaming bandwidth.

`chrominal` provides **two** reader modes because different reading situations favor different trade-offs:

* **Text Reader (`gr`)** — Parses the extracted article as Markdown and renders it natively in `ratatui` using your terminal's own font, colors, and crisp native text rendering. While open, Kitty image streaming is **paused completely** (zero pixel uploads over SSH), while keeping clickable/jumpable links, Caret/Visual yanking, and live search.
* **HTML Reader (`gR`)** — Mounts a clean `#__chrominal_reader` overlay inside Chrome, styled dynamically from your terminal's probed color palette. Preserves inline images, web typography, and full DOM semantics while stripping page chrome.

Pressing `Tab` switches directly between Text Reader and HTML Reader—and `Esc` returns to the original page—without losing your place, thanks to **text-anchor viewport synchronization**.

---

## 2. Architectural Breakdown

```text
                        Live Web Page (Chrome DOM)
                                    │
                  reader_extract_js() + capturePos()
                 (clone, strip chrome, score density)
                                    ▼
                        ExtractedArticle {
                          title, url, byline,
                          markdown, html, scroll_pos
                        }
                         ╱                     ╲
         gr (Text Reader)                       gR (HTML Reader)
                ▼                                       ▼
  ┌──────────────────────────────┐     ┌────────────────────────────────┐
  │ ReaderState (ratatui)        │     │ #__chrominal_reader (in Chrome)│
  │ • pulldown-cmark + textwrap  │◄───►│ • Fixed overlay (72ch column)  │
  │ • Tracked LinkSpan/InlineSpan│ Tab │ • Themed from OSC 10/11/4      │
  │ • Local Jump, Caret, Search  │sync │ • Scoped /, n/N, f/m/c jumps   │
  │ • Kitty graphics paused      │     │ • Preserves images & web fonts │
  └──────────────┬───────────────┘     └────────────────────────────────┘
                 │ Ctrl-G
                 ▼
      $VISUAL / $EDITOR (0600 .md)
```

---

## 3. Article Extraction Heuristics (`src/ui/reader/extract.rs`)

`reader_extract_js()` runs a single non-destructive `Runtime.evaluate` pass over the live page to produce both clean Markdown and sanitized HTML simultaneously:

### 1. Non-Destructive Clone & Chrome Stripping
The script clones `document.body` (never mutating the live page) and removes non-article elements:
`script, style, noscript, template, svg, iframe, nav, aside, footer, header, form`, ARIA chrome landmarks (`navigation`, `banner`, `contentinfo`, `complementary`), `[aria-hidden="true"]`, and any existing `#__chrominal_reader`.

### 2. Semantic Root Selection + Link-Density Scoring
Many sites use semantic HTML (`<article>`, `<main>`, `[role="main"]`), while older or CMS-generated pages nest content inside generic `<div>`s. Extraction handles both:
1. First check `article`, `main`, or `[role="main"]`. Accept it immediately if its trimmed `innerText` is at least **200 characters**.
2. Otherwise, score every `article, main, section, div` candidate by **prose density penalized by link ratio**:
   ```js
   // Sum text inside prose blocks (p, li, pre, blockquote) vs text inside <a> tags
   if (textLen < 120) continue;
   const linkRatio = linkLen / Math.max(1, textLen);
   const score = textLen * (1 - Math.min(0.85, linkRatio));
   ```
   A sidebar or link directory with 90% link text is penalized down to 15% of its raw length, while an article body with mostly plain prose wins cleanly.

### 3. Structured Markdown Walking & Highlighter-Aware Code Blocks
Walking the chosen `root` produces Markdown (`# Title`, `> Source:`, `> Author:`, headings `h1`–`h4`, blockquotes, ordered/unordered lists with nested block preservation, and paragraphs):
* **Resolved links & image placeholders:** `<a href>` resolves relative URLs against `location.href` and emits `[text](url)` for `http(s)` links; `<img alt>` emits `[Image: alt]`.
* **Code-block line preservation (`preText`):** Modern web syntax highlighters (Expressive Code `.ec-line`, CodeMirror `.cm-line`, Monaco `.view-line`, or block `<div>`/`<p>` wrappers) often render each line as a separate element without literal `\n` characters. `preText` detects block tags and highlighter line classes, injects explicit newlines, and automatically switches the Markdown fence to `~~~~` whenever the code itself contains ```` ``` ````.
* **Fallback safety net:** If structured walking produces `<= 5` lines (e.g., a page built entirely from `<div>`s without `<p>` tags), extraction falls back to `root.innerText || document.body.innerText`.

---

## 4. Dual Rendering Architecture

### Native Text Reader (`src/ui/reader/markdown.rs`, `render.rs`, `caret.rs`, `jump.rs`)

When Text Reader opens, the main loop (`src/app/mod.rs`) calls `layers.reset()` and discards incoming screencast frames until Text Reader closes, eliminating all image decoding and Kitty transfer overhead.

#### Markdown Parsing & Span Re-Projection Across Soft Wraps
`parse_and_wrap_markdown` parses the extracted Markdown with `pulldown-cmark` (with tables and strikethrough enabled) and wraps each block to `cols.saturating_sub(4).clamp(20, 88)` columns using `textwrap` (SMAWK optimal wrapping, `AsciiSpace`, `NoHyphenation`).

A subtle problem arises when you want **clean display text** (no ugly raw `[text](https://...)` URLs cluttering the screen) **and** clickable/jumpable links that may wrap across two terminal lines. `BlockBuf::flush` solves this by tracking character-indexed `LinkSpan` and `InlineSpan` (`Code`, `Emphasis`, `Strong`) offsets in the unwrapped block, then projecting each span onto every wrapped output line:

```rust
// As textwrap emits each wrapped line, advance `cursor` past any eaten spaces:
let body_start = cursor;
let body_end   = body_start + body_len;

// Intersect every block-level LinkSpan [ls.start_col, ls.end_col) with this line:
for ls in &self.links {
    let s = ls.start_col.max(body_start);
    let e = ls.end_col.min(body_end);
    if s < e {
        line_links.push(LinkSpan {
            link_id: ls.link_id,
            start_col: lead_chars + (s - body_start),
            end_col:   lead_chars + (e - body_start),
        });
    }
}
```

This keeps link highlights, `f`/`F` Link Jump, and Caret link-under-cursor actions pixel- and column-accurate even across soft-wrapped lines and terminal resizes.

#### Local Vim Workflow Inside Text Reader
Because all text lives in Rust memory, Text Reader supports the full keyboard-first workflow with zero Chrome round-trips:
* **Incremental Jump (`f`/`F` links, `c`/`v`/`V` words):** `src/ui/reader/jump.rs` feeds visible wrapped lines and `ReaderLink`s into the exact same `resolve_prefix_jump` algorithm ([`jump-and-hints.md`](jump-and-hints.md)), rendering conflict-free 1-char labels inline.
* **Caret / Visual / V-Line (`src/ui/reader/caret.rs`):** Full Vim motions (`h/j/k/l`, `w/b`, `0/^/$`, `{/}`) and selection yanking via OSC 52.

### In-Page HTML Reader Overlay (`reader_overlay_mount_js`)

Pressing `gR` (or `Tab` from Text Reader) mounts a full-viewport `<div id="__chrominal_reader">` (`position: fixed; inset: 0; z-index: 2147483647`) centered to a `72ch` reading column and locks the underlying page's `overflow: hidden`.

* **Automatic terminal color theming:** Uses the terminal's `OSC 10/11/4` colors probed at startup (`bg`, `fg`, `blue`, `cyan`). Computes perceptual luminance (`0.299R + 0.587G + 0.114B > 128`) to pick sensible light/dark fallbacks when a terminal doesn't answer color queries, and derives secondary surfaces by RGB blending (`code_bg = blend(bg, fg, 0.08)`, `border = blend(bg, fg, 0.18)`, `muted = blend(fg, bg, 0.35)`).
* **CSS isolation:** Strips `style`, `class`, `color`, and `bgcolor` attributes from every element inside the extracted HTML body and applies `!important` CSS variables (`--cr-bg`, `--cr-fg`, `--cr-link`, `--cr-subheading`) so hostile site stylesheets cannot break contrast or layout.

---

## 5. Bidirectional Viewport Sync (`ReaderScrollPos`)

### Why Scroll-Ratio Sync Alone Fails

A raw web page often contains a 400 px header, a hero banner, related-article cards, and a long comment section below the article—all of which are stripped in Reader Mode. Being 45% down the live page might correspond to 70% down the extracted article, so syncing by scroll percentage alone regularly drops you several screens away from the paragraph you were reading.

### Text-Anchor + Ratio Sync

`chrominal` represents reading position as a pair:

```rust
pub struct ReaderScrollPos {
    pub anchor: String, // normalized snippet (up to 100 chars) of the top visible prose block
    pub ratio: f64,     // 0.0..=1.0 scroll ratio (tie-breaker & fallback)
}
```

#### Step 1: Capturing the Anchor
* **From DOM (live page or `#__chrominal_reader`, `src/js/reader_capture_pos.js`):**
  If `scrollTop <= 8`, returns `{ anchor: '', ratio: 0 }`. Otherwise scans leaf block elements (`h1..h4, p, li, blockquote, pre, td, figcaption`—skipping containers that have child block elements and skipping page chrome when outside `#__chrominal_reader`). Picks the first visible block whose normalized `innerText` is **`>= 20` chars** (sliced to 100 chars), keeping a `>= 8`-char fallback if only short headings are visible.
* **From Text Reader (`extract_viewport_anchor` in `src/ui/reader/mod.rs`):**
  Scans up to 12 wrapped lines starting at `self.scroll`, skipping blank lines, code fences, and injected `> Source:` / `> Author:` metadata, stripping Markdown block prefixes (`# `, `> `, `- `, `1. `), and joining up to 3 lines of the first prose block into a 100-char normalized anchor.

#### Step 2: Matching & Tie-Breaking
When restoring position in either the DOM (`src/js/reader_scroll_to_pos.js`) or Text Reader (`find_anchor_line`), the matcher uses a **3-tier substring probe** so minor formatting differences between DOM text and Markdown don't break matching:

| Tier | Score | Probe Substring | Purpose |
| :---: | :---: | :--- | :--- |
| **1** | `3` | `anchor[0..60]` *(or exact match if `len < 16`)* | High-confidence match on paragraph start |
| **2** | `2` | `anchor[0..28]` *(when `>= 12` chars)* | Survives trailing inline formatting or truncation differences |
| **3** | `1` | `anchor[12..42]` *(when `anchor.len() > 40`)* | Survives leading prefix differences (e.g., list numbers or icon text) |

If multiple blocks match at the same score (such as repeated subheadings or boilerplate), the matcher breaks ties by choosing the candidate whose document position `elRatio` is closest to `pos.ratio` (`min |elRatio - ratio|`). If no block matches at all (e.g., you were viewing an image or stripped comment section), it falls back cleanly to `round(maxScroll * ratio)`.

#### Deferred Sync in Text Reader
Because Text Reader's wrapped line count depends on the terminal width at render time, `ReaderState::new_at(article, pos)` stores `pending_sync = Some(pos)`. On the first render pass, `ensure_wrapped(content_w)` wraps the Markdown and immediately consumes `pending_sync` via `apply_scroll_pos(&pos, vis_h)`.

---

## 6. Scoped Search & `$EDITOR` Handoff

### View-Scoped Live Search (`/`, `n`, `N`)
* **In Text Reader:** `/` opens the exact same Telescope live-search picker, populated locally by `ReaderState::search_matches` (up to 200 matches). Wrapped lines are grouped back into logical paragraphs so multiple hits in the same paragraph collapse into one picker entry with a `(×N)` count, `%` position, nearest `H1`–`H4` heading, and a 520-character preview window centered on the match. All visible occurrences are highlighted in the reader, with `n`/`N` stepping cleanly across lines.
* **In HTML Reader:** `search_page_js`, `text_jump_query_js`, and `link_jump_query_js` all resolve their traversal root as `document.getElementById('__chrominal_reader') || document.body`, ensuring live search, `n`/`N`, and jump targets stay strictly scoped to the reader overlay rather than jumping to hidden content underneath.

### `$EDITOR` Handoff (`Ctrl-G`)
Pressing `Ctrl-G` in Text Reader (or in Insert mode on an input field) hands control cleanly to `$VISUAL`, `$EDITOR`, or `vi`:
1. Pauses the input thread (`input_paused` atomic flag, waiting up to 120 ms for acknowledgment) and waits up to 200 ms for `WriterThread` to finish flushing.
2. Calls `raw_tty.suspend_for_child()` (restoring cooked termios and leaving the alternate screen).
3. Writes the article Markdown to a private `0600` temp file (`chrominal-edit-<pid>.md`) and spawns the editor inheriting stdio.
4. On editor exit, calls `raw_tty.resume_from_child()`, clears `terminal` and `Layers`, invalidates cached sprites, and redraws cleanly.

---

## 7. Assumptions, Invariants & Trade-offs

### Key Invariants

1. **Extraction never mutates the live DOM:** All stripping happens on `document.body.cloneNode(true)`; exiting HTML Reader removes `#__chrominal_reader` and restores `overflow: ''`, leaving the original page intact.
2. **Text Reader guarantees zero Kitty traffic:** While Text Reader is active, `Layers` is reset and incoming screencast frames are dropped before decoding.
3. **Viewport sync is always bounded and safe:** Anchors under 4 characters fall back to ratio; all ratios are clamped to `[0.0, 1.0]` and line indices to `[0, max_scroll]`.
4. **Sanitized terminal output:** Every string pushed into `BlockBuf` passes through `ui::sanitize`, stripping control characters (`C0`, `C1`, `ESC`, `DEL`) before reaching `ratatui`.

### Trade-offs & Alternatives Considered

* **Lightweight heuristic extractor vs. bundling Mozilla Readability:** Bundling Readability.js would add ~100 KB of third-party JS to inject on every extraction. The ~150-line semantic-tag + link-density scorer handles the vast majority of articles, documentation sites, and blogs with instant execution, zero external JS dependencies, and direct Markdown + HTML dual output tailored to `chrominal`'s syntax-highlighter and viewport-sync needs.
* **Two reader views vs. Text Reader only:** Text Reader is unbeatable for SSH bandwidth and terminal-native aesthetics, but technical articles often rely on diagrams, charts, and equations rendered as images or MathML. Keeping HTML Reader one `Tab` keystroke away—with synced scroll position—gives the best of both worlds.
