# Application Design

User experience, visual layout, interaction modes, and keybindings for **chrominal**.

---

## 1. Vision & Principles

* **Keyboard-first, Vim-native:** Every common browsing action — scrolling, clicking links, hovering/selecting with a cursor, searching, switching tabs — works cleanly without touching a mouse.
* **Single-tab visual focus:** Maximize viewport area. No horizontal tab strip; switch tabs through a fast Telescope-style fuzzy picker.
* **Modal clarity:** The current mode is always visible in the bottom bar with a distinct color badge, and `Esc` behaves predictably.
* **Zero-latency local feedback:** Hint filtering, Visual cursor movement, and tab-picker navigation update locally in the terminal without waiting on Chrome round-trips.

---

## 2. Screen Layout

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ Example Domain — https://example.com                     100%  [2/7]       │  ← Top bar (1 row, toggleable)
├────────────────────────────────────────────────────────────────────────────┤
│                                                                            │
│                                                                            │
│                         Web Page Viewport                                  │  ← Kitty graphics (z < -2³⁰)
│                       (full-bleed pixels)                                  │     Visual cursor at z = -1
│                                                                            │     Hint pills & modals as text
│                                                                            │
├────────────────────────────────────────────────────────────────────────────┤
│ NORMAL  gg                                                 42%  (or msg)   │  ← Bottom bar (1 row, always on)
└────────────────────────────────────────────────────────────────────────────┘
```

* **Top bar (optional, 1 row):** Sanitized page title & URL (truncated cleanly with Unicode width awareness), loading spinner while navigating, zoom percentage (shown when ≠ 100%), and tab counter `[current/total]`. Hidden with `--no-top-bar` or `:topbar`.
* **Bottom bar (always visible, 1 row):**
  * Left: Color-coded mode badge (`NORMAL` blue, `VISUAL` magenta, `CARET` cyan, `HINTS` yellow, `INSERT` green, `BROWSER` red).
  * Middle: Pending key sequence/count (e.g. `5j`, `g`), or active inline prompt (`?`).
  * Right: Contextual info — scroll percentage, Visual/Caret `(x, y)` coordinates (with `SELECT` when selecting), or transient status notices (`Copied`, `Passkey blocked`, `File chooser blocked`).

---

## 3. Interaction Modes & State Machine

```text
                       ┌──────────────────────────┐
           ┌──────────►│          NORMAL          │◄──────────┐
           │           └─┬──────┬──────┬───────┬──┘           │
           │ Esc         │v     │f/F   │i or   │b             │ Esc
           │             ▼      ▼      │focus  ▼              │ (or Ctrl-])
      ┌────┴─────┐  ┌────────┐ ┌─────┐ │  ┌─────────┐         │
      │  INSERT  │◄─┤ VISUAL │ │HINTS│ │  │ BROWSER │─────────┘
      └──────────┘  └────────┘ └─────┘ │  └─────────┘
           ▲          (Esc→Normal)     │  (all keys to Chrome)
           └───────────────────────────┘
                     (Esc→Normal + blur)

  Transient overlays from Normal (Esc returns to Normal):
    • Picker  (T / o / O / / / : / gl / gO) — Telescope-style fuzzy picker (tabs, bookmarks, live search, commands, links, outline, cookies)
    • Prompt  (?)            — Inline bottom-bar backward find editor
    • Dialog  (Chrome event) — JS alert / confirm / prompt modal
    • ContextMenu (r-click)  — Contextual browser menu (mouse/keyboard)
```

### Why `Insert` and `Browser` Are Separate
* **`Insert` mode** is for typing into `<input>`, `<textarea>`, and `contenteditable` fields. Plain `Esc` returns to `Normal` and blurs the active element. It can be entered manually (`i`) or automatically when clicking/hinting an editable element (and exits to `Normal` when the element blurs).
* **`Browser` (Passthrough) mode** forwards **every** key — including `Ctrl-*` and `j`/`k` — straight to Chrome so keyboard-heavy web apps (Gmail, GitHub, Figma, Jira, in-page modals) behave natively. Pressing `Esc` (or `Ctrl-]`) returns to `Normal`.

---

## 4. Keybindings

### Normal Mode
| Keys | Action |
| :--- | :--- |
| `j` / `k` / `h` / `l` | Scroll down / up / left / right (supports counts, e.g. `5j`) |
| `Ctrl-d` / `Ctrl-u` (or `u`) | Scroll half-page down / up |
| `gg` / `G` | Scroll to top / bottom |
| `H` / `L` | History back / forward |
| `r` / `R` | Reload / hard reload (bypass cache) |
| `o` / `O` | Open URL or search in current tab / new tab |
| `/` / `?` | Live **Find in Page** picker (`/` — works in main page, HTML reader overlay, and text reader with per-paragraph match counts and highlighted preview) / backward find prompt (`?`) |
| `n` / `N` | Next / previous find match (scoped to active view) |
| `f` / `F` | Incremental **Link Jump**: highlights clickable elements with visible text; type word-start prefix to narrow, and conflict-free 1-char hint labels appear as soon as enough non-successor keys remain (unique match activates immediately; `f` current tab, `F` new tab) |
| `d` / `D` / `yf` | All **Semantic Hints**: click in current tab (`d`) / open in new tab (`D`) / yank link URL (`yf`) (main-content links get 1-char home-row keys) |
| `gi` | Focus visible input / search box (immediately enters Insert if 1 input, or shows input-only hints) |
| `gl` | Open Telescope **Fuzzy Link Picker** (all page links & buttons; `Enter` clicks, `Ctrl-T` opens in new tab) |
| `gO` | Open Telescope **Outline Picker** (headings `h1`–`h4` and ARIA landmarks) |
| `]h` / `[h` | Jump to next / previous heading (`h1`–`h4`) |
| `gr` / `gR` | Open native `ratatui` **Text Reader** (`gr`) / toggle **Reader Mode** in-page HTML overlay (`gR`; `Tab` switches views with synchronized viewport, `Ctrl-G` opens in `$EDITOR`) |
| `v` / `V` | Enter **Visual** (cursor) mode via incremental word-start **Jump** (`v`) or directly at mouse pointer (`V`) |
| `c` / `C` | Enter **Caret** (text) mode via incremental word-start **Jump** (`c`) or directly at active selection/mouse (`C`) |
| `i` | Enter **Insert** mode (only when an editable input is focused; use `gi` to focus an input, or `b` for Browser mode) |
| `b` | Enter **Browser** (passthrough) mode |
| `T` | Open Telescope-style **Tab Switcher** |
| `t` | Open new tab (focuses `o` prompt) |
| `x` | Close current tab |
| `gt` / `gT` / `Ctrl-^` | Next tab / previous tab / last-used tab |
| `y` | Copy selected text (when text is selected on the page) |
| `yy` | Yank current URL to clipboard (OSC 52) |
| `p` / `P` | Open clipboard URL in current / new tab |
| `+` / `-` / `0` | Zoom in / out / reset |
| `:` | Open context-aware **Command Picker** with Markdown preview of description, bound shortcuts, and arguments (`Tab` completes command name; `Enter` runs with optional arguments, e.g. `:reader [text\|html]`, `:cookies [clear [domain\|.]]`, `:q`, `:open`, `:tabnew`, `:reload [hard]`, `:bm`, `:chrome`, `:topbar`, `:help`) |

### Visual (Cursor) Mode
| Keys | Action |
| :--- | :--- |
| `h` / `j` / `k` / `l` | Move cursor by 1 terminal cell (supports counts) |
| `H` / `J` / `K` / `L` | Coarse jump (5 cells) |
| `Ctrl-h` / `j` / `k` / `l` | Fine pixel step (4 px) for small targets |
| `Enter` / `Space` | Left-click at cursor |
| `m` | Middle-click at cursor (open in new tab) |
| `R` | Right-click at cursor |
| `c` | Switch to **Caret** mode at the current cursor position |
| `s` | Start/toggle visual selection at cursor marker (moving cursor selects from marker to cursor) |
| `y` | Copy active selection (or yank link/text under cursor if none) |
| `i` | Left-click at cursor and enter **Insert** mode |
| `e` / `Tab` | Snap cursor to nearest clickable element |
| `Esc` | Exit visual selection keeping the selection (or hide cursor and return to **Normal** mode) |

### Caret (Text) Mode
| Keys | Action |
| :--- | :--- |
| `h` / `j` / `k` / `l` | Move caret by character / line (supports counts, e.g. `5j`) |
| `w` / `b` | Move caret forward / backward by word (supports counts) |
| `^` / `0` / `$` | Move caret to start / end of visual line |
| `{` / `}` | Move caret to start / end of paragraph (supports counts) |
| `s` | Toggle text selection (motions extend selection instead of moving) |
| `Enter` / `Space` | Left-click at caret (returns to Normal by default; see `--after-click`) |
| `m` | Middle-click at caret (open link in new tab) |
| `R` | Right-click at caret |
| `i` | Left-click at caret and enter **Insert** mode |
| `y` | Copy active selection via OSC 52 |
| `v` | Switch to **Visual** mode at the current caret position |
| `Esc` | Exit selection keeping the selection (or hide caret and return to **Normal** mode) |

### Hints Mode
| Keys | Action |
| :--- | :--- |
| Hint chars (`a`–`z`) | Narrow matching hints; unique match activates immediately |
| `Backspace` | Remove last typed hint character |
| `Esc` | Cancel hints and return to **Normal** mode |

### Insert & Browser Modes
* **Insert:** Activated automatically whenever an editable input field is focused (`gi`, clicking an input in Visual/Caret/Normal mode, or `i` when an input is already focused). All text and editing keys go to Chrome; `Ctrl-G` opens the focused input's current text in `$VISUAL`/`$EDITOR` and replaces the field's content on exit; `Esc` blurs the focused element and returns to `Normal`. Bracketed paste forwards via `Input.insertText`.
* **Browser:** Entered with `b`; keys go straight to Chrome; `Esc` (or `Ctrl-]`) returns to `Normal`.
* **Mouse:** Pointer movement, clicks (including double/triple-click tracking), drags, and wheel scrolling are forwarded to Chrome in `Normal`, `Browser`, and `Insert` modes (ignored over modals and in `Visual`/`Hints`). Unhandled right-clicks open a mouse- and keyboard-navigable TUI context menu (links, images, selection, navigation) without interfering with web apps that provide their own `contextmenu` handler.

### Inline Prompt (`?`)
* Standard single-line editing (`Left`/`Right`, `Home`/`End`, `Ctrl-a`/`Ctrl-e`, `Ctrl-w`, `Ctrl-u`, `Backspace`, `Delete`, bracketed paste).
* `Enter` submits; `Esc` cancels and returns to `Normal`.

---

## 5. Visual (Cursor) & Caret (Text) Mode Details

* **Rendering:** In Visual mode, a high-contrast RGBA pointer sprite (and in Caret mode, a terminal-style translucent cyan block cursor sprite with high-contrast border) is scaled by effective DPR at upload time (`a=t,f=32`) and repositioned via `a=p` at `z = -1` (above page pixels, below text). Moving the Visual cursor costs ~60 bytes over SSH, has zero Chrome round-trip latency, and never repaints the page.
* **Caret text navigation:** Entering Caret mode (`c` via incremental word-start jump, or `C` directly) snaps to the nearest visible text node; motions use Blink's `Selection.modify` (supporting counts and auto-scroll) and update the Kitty block caret sprite to the focus caret's bounding rect.
* **Post-click mode (`--after-click`):** Clicking (`Enter`/`Space`/`m`) in Visual or Caret mode returns to `Normal` by default; pass `--after-click stay` (or `CHROMINAL_AFTER_CLICK=stay`) to remain in Visual/Caret mode.
* **Hover feedback:** Visual mode sends throttled `Input.dispatchMouseEvent(mouseMoved)` (at most every ~50 ms while moving without selection) so CSS `:hover` menus and tooltips respond naturally.
* **Coordinates:** Bottom bar shows the cursor/caret CSS pixel coordinates `(x, y)` and `SELECT` when selection is active.

---

## 6. Vimium-Style Link Hints

1. **Discovery:** Pressing `f`, `F`, or `yf` runs a single `Runtime.evaluate` collecting visible, non-occluded clickable elements (`a[href]`, `button`, `input`, `select`, `textarea`, `[role="button"|"link"|"tab"|"menuitem"]`, `[onclick]`, `[tabindex]`, `label`, `summary`), traversing open shadow roots and same-origin iframes. Returns viewport bounding rects, click centers, element kind (editable vs clickable), href (for `yf`), and the current `scrollOffsetX/Y`.
2. **Prefix-free codes:** Generates labels from the 14-character Vimium alphabet (`sadfjklewcmpgh`) using a prefix-free scheme sized to the target count so no label is a prefix of another.
3. **Rendering:** Draws colored pills (e.g., bold dark text on yellow background; matched prefix dimmed) as plain terminal text via `ratatui` at the cell nearest each element's top-left, maintaining a 1-cell horizontal gap between adjacent pills and hiding overflowing hints in dense clusters until typing narrows matches. Filtering on each keystroke happens locally in <1 ms with zero Chrome repaint.
4. **Activation & staleness:** On unique match, clears pills and dispatches real CDP `mousePressed` + `mouseReleased` at the stored CSS-pixel center (middle button for `F`; copies `href` via OSC 52 for `yf`). If the target is editable, transitions to `Insert` mode. If a screencast frame arrives with a different `scrollOffsetX/Y` while hints are open, hints are canceled so stale coordinates are never clicked.

---

## 7. First-Class Tabs & Telescope-Style Tab Switcher

Pressing `T` opens a centered floating overlay (collapsing to a single list pane when terminal width `< 90` columns):

```text
╭─ Tabs (3/7) ───────────────╮╭─ Preview ──────────────────╮
│ > docs                     ││                            │
│────────────────────────────││   [downscaled cached       │
│ > *Rust std::io docs       ││    screenshot of selected  │
│    doc.rust-lang.org/...   ││    tab at z = -1]          │
│   Kitty Graphics Protocol  ││                            │
│    sw.kovidgoyal.net/...   ││                            │
│   MDN Web Docs             ││                            │
╰────────────────────────────╯╰────────────────────────────╯
```

* **Ordering & fuzzy matching:** Tabs default to most-recently-used (MRU) order. Typing filters by title and URL using a built-in subsequence scorer (weighting consecutive runs, word boundaries, title over URL, and recency), highlighting matched characters.
* **Preview pane:** Displays the highlighted tab's downscaled cached screenshot at `z = -1` inside the bordered preview box. Over SSH, each thumbnail is transmitted once and cached by Kitty image ID while the picker is open; moving selection is a ~60-byte `a=p` re-placement. All preview placements are deleted on close.
* **Picker keys:** Type to filter; `Ctrl-j`/`Ctrl-k`, `Ctrl-n`/`Ctrl-p`, or `↑`/`↓` to move (list scrolls to keep the active selection visible); `Enter` to switch; `Ctrl-d`/`Ctrl-x` to close the highlighted tab in place; `Esc` to cancel.
* **Opener-aware closing:** Closing a tab returns focus to its `opener` tab if still open, otherwise to the most recently used tab.
* **Reusability:** The picker widget is generic over item lists and preview providers (plain text, Markdown, or Kitty thumbnails) and backs tabs, links, outline, bookmarks, cookies, live search, and the `:` command palette.

---

## 8. Search, URL Prompt, Clipboard & Dialogs

* **Find in page (`/` / `?`):** `/` opens a live search-as-you-type Telescope picker showing `%` position, matched word (collapsing multiple occurrences in the same paragraph with a `(×N)` match count), nearest section heading, and a highlighted paragraph preview. In HTML Reader mode, search, jumping, and `n`/`N` stay scoped to `#__chrominal_reader`; in Text Reader mode, `/` opens the same live search picker locally over the article and highlights all visible matches (with a distinct active-line highlight) while `n`/`N` steps through them. `?` opens the backward find prompt (`window.find`).
* **Reader Mode viewport sync (`gr` / `gR` / `Tab`):** Switching between the main page, `ratatui` text reader, and HTML reader overlay preserves reading position using text-anchor matching (with Markdown inline stripping and tie-breaking by scroll ratio) and a scroll-ratio fallback.
* **URL normalization (CLI `[URL]`, `o` / `O`, `:open`, `:tabnew`):** Recognizes full URLs (`https://...`, `file://...`), `localhost` / IP / bare hosts with dots (prepends `https://` or `http://` for local), and falls back to a web search query for plain terms.
* **Clipboard:** Page copies (`copy`/`cut` or `navigator.clipboard.writeText`) and `yy`/`yf`/`y` emit **OSC 52** so copying works seamlessly over SSH. Pasting uses terminal bracketed paste (`CSI 200 ~ ... CSI 201 ~`) forwarded via `Input.insertText`.
* **JS dialogs & headless notices:** `alert`, `confirm`, and `prompt` render as a small centered `ratatui` modal (`Enter` accepts, `Esc` dismisses) so Chrome never hangs. Refused passkey prompts and intercepted file choosers display a non-blocking notice in the bottom bar.

---

## 9. CLI & Environment Variables

```text
chrominal [OPTIONS] [URL]
```

`[URL]` is normalized using the same rules as `o`/`O` (bare domains default to `https://`, `localhost` to `http://`, omitted opens the chrominal start page). Running `chrominal` multiple times shares the same profile as independent browser windows.

| Flag | Env var | Default | Description |
| :--- | :--- | :--- | :--- |
| `--chrome <path>` | `CHROMINAL_CHROME` | Auto-detect | Path or binary name of system Chrome/Chromium |
| `--scale <f64>` | `CHROMINAL_SCALE` | Auto (from cell px) | CSS layout scale factor (`2` on HiDPI/Retina terminals, `1` otherwise) |
| `--render-scale <auto\|f64>` | `CHROMINAL_RENDER_SCALE` | `auto` | Chrome render DPR (`auto` adapts under load without dropping below `1.0`; e.g. `1.0` to save CPU on HiDPI) |
| `--hint-scale <f64>` | `CHROMINAL_HINT_SCALE` | `1.5` | Hint badge and font scale factor (`0.5`–`4.0`) |
| `--format <auto\|png\|jpeg>` | `CHROMINAL_FORMAT` | `auto` | Screencast image format (`auto` switches dynamically between PNG and JPEG) |
| `--quality <1-100>` | `CHROMINAL_QUALITY` | `85` | JPEG screencast quality |
| `--max-fps <1-60>` | `CHROMINAL_MAX_FPS` | `30` | Maximum screencast frame rate |
| `--after-click <normal\|stay>` | `CHROMINAL_AFTER_CLICK` | `normal` | Mode after clicking in Visual/Caret mode (`normal` exits to Normal, `stay` remains in mode) |
| `--no-autoplay` | — | Off | Require user gesture before media autoplay |
| `--no-top-bar` | — | Off | Start with the 1-row top bar hidden |
| `--whole-frame` | `CHROMINAL_TRANSFER=png` | Auto | Force whole-frame PNG rendering (disable layers) |
| `--version` / `--help` | — | — | Print version or usage |
