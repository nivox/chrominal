# Usage, Keymap & Environment Reference

Complete CLI flags, environment variables, screen layout, and default keybindings for **chrominal**.

---

## 1. CLI & Environment Variables

```text
chrominal [OPTIONS] [URL]
```

`[URL]` is normalized using the same rules as `o` / `O` / `:open`:
* Full URLs (`https://...`, `http://...`, `file://...`, `about:...`, `data:...`) are opened as-is.
* `localhost`, `127.*`, `[::1]` prepend `http://`; bare domains containing a dot (e.g., `example.com`) prepend `https://`.
* Anything else (or anything containing whitespace) becomes a web search query.
* Omitting `[URL]` opens the built-in `chrominal` start page.

Running `chrominal` multiple times shares the same profile as independent browser windows ([`cdp-integration.md`](cdp-integration.md)).

| Flag | Environment Variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `--config <path>` | `CHROMINAL_CONFIG` | XDG default | Path to TOML configuration file |
| `--no-config` | — | Off | Ignore config files and `CHROMINAL_CONFIG` |
| `--chrome <path>` | `CHROMINAL_CHROME` | Auto-detect | Path or binary name of system Chrome/Chromium |
| `--scale <f64>` | `CHROMINAL_SCALE` | Auto (from cell px) | CSS layout scale factor (`2.0` on HiDPI terminals, `1.0` otherwise) |
| `--render-scale <auto\|f64>` | `CHROMINAL_RENDER_SCALE` | `auto` | Chrome render DPR (`auto` adapts under load with a `1.0` floor; e.g., `1.0` to save CPU on HiDPI) |
| `--hint-scale <f64>` | `CHROMINAL_HINT_SCALE` | `1.5` | Hint badge and font scale factor (`0.5`–`4.0`) |
| `--format <auto\|png\|jpeg>` | `CHROMINAL_FORMAT` | `auto` | Screencast image format (`auto` switches dynamically between PNG and JPEG) |
| `--quality <1-100>` | `CHROMINAL_QUALITY` | `85` | JPEG screencast quality |
| `--max-fps <1-60>` | `CHROMINAL_MAX_FPS` | `30` | Maximum screencast frame rate |
| `--after-click <normal\|stay>` | `CHROMINAL_AFTER_CLICK` | `normal` | Mode after clicking in Pointer/Caret mode (`normal` exits to Normal, `stay` remains in mode) |
| `--dark-mode <off\|prefer\|force>` | `CHROMINAL_DARK_MODE` | `off` | Dark mode for web pages (`off`, `prefer`, or `force`; change per tab with `:dark`) |
| `--autoplay` / `--no-autoplay` | — | On | Allow or require user gesture before media autoplay |
| `--top-bar` / `--no-top-bar` | — | On | Start with the 1-row top bar visible or hidden (toggle anytime with `:topbar`) |
| `--whole-frame` / `--no-whole-frame` | `CHROMINAL_TRANSFER=png` | Off | Force whole-frame PNG rendering or differential `Layers` |
| `--trace <path>` | `CHROMINAL_TRACE` | Off | Write JSONL observability trace to `<path>` (see [`PERFORMANCE.md`](PERFORMANCE.md)) |
| — | `CHROMINAL_CHROME_STDERR` | `/dev/null` | Redirect headless Chrome/Chromium `stderr` to `<path>` |
| — | `VISUAL` / `EDITOR` | `vi` | External editor used by `Ctrl-G` in Text Reader and Insert mode |
| — | `XDG_DATA_HOME` | `~/.local/share` | Base directory for `$XDG_DATA_HOME/chrominal/profile` |
| `--version` / `--help` | — | — | Print version or CLI usage |

---

## 2. Configuration & Custom Shortcuts (`config.toml`)

`chrominal` reads an optional TOML configuration file from `$XDG_CONFIG_HOME/chrominal/config.toml` (fallback: `~/.config/chrominal/config.toml`). Precedence is **CLI flags > environment variables > config file > built-in defaults**. See [`default_config.toml`](default_config.toml) for every option and default binding.

Customize shortcuts per mode or reader under `[keys.<scope>]` (`normal`, `normal_selection`, `reader_html`, `reader_text`, `pointer`, `caret`, `reader_caret`, `insert`, `browser`):

```toml
[keys]
inherit_defaults = true

[keys.normal]
"J" = "scroll-half down"
"u" = false                # unbind default (false or "")

[keys.pointer]
"z" = "snap"

[keys.reader_text]
"q" = "exit"
```

Run `:help` for a scrollable quick-start guide (with your active keybindings) or `:shortcuts` to browse all actions across every mode and reader along with their valid contexts, arguments, and currently bound keys.

---

## 3. Screen Layout

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ Example Domain — https://example.com                     100%  [2/7]       │  ← Top bar (1 row, toggleable)
├────────────────────────────────────────────────────────────────────────────┤
│                                                                            │
│                         Web Page Viewport                                  │  ← Kitty graphics (z < -2³⁰)
│                       (full-bleed pixels)                                  │     Hint badges at z = -2
│                                                                            │     Pointer/Caret & previews at z = -1
│                                                                            │     TUI modals as text on top
├────────────────────────────────────────────────────────────────────────────┤
│ NORMAL  gg                                                 42%  (or msg)   │  ← Bottom bar (1 row, always on)
└────────────────────────────────────────────────────────────────────────────┘
```

* **Top bar (optional, 1 row):** Sanitized title & URL, loading spinner while navigating, zoom percentage (when ≠ 100%), and tab counter `[current/total]`.
* **Bottom bar (always visible, 1 row):**
  * Left: Color-coded mode badge (`NORMAL` blue, `POINTER` indigo, `CARET` cyan, `VISUAL` / `V-LINE` magenta, `HINTS` yellow, `JUMP` orange, `INSERT` green, `BROWSER` red).
  * Middle: Pending key sequence/count (e.g., `5j`, `g`), or active inline prompt (`?`).
  * Right: Scroll percentage, Pointer/Caret CSS `(x, y)` coordinates, or transient status notices.

---

## 3. Default Keymap

### Normal Mode

| Keys | Action |
| :--- | :--- |
| `j` / `k` / `h` / `l` | Scroll down / up / left / right (supports counts, e.g. `5j`) |
| `Ctrl-d` / `Ctrl-u` (or `u`) | Scroll half-page down / up |
| `gg` / `G` | Scroll to top / bottom |
| `H` / `L` | History back / forward |
| `r` / `R` | Reload / hard reload (bypass cache) |
| `o` / `O` | Open URL, search, or bookmark in current tab / new tab |
| `/` / `?` | Live **Find in Page** picker (`/` — works in page, HTML reader, and Text Reader) / backward find prompt (`?`) |
| `n` / `N` | Next / previous find match (scoped to active view) |
| `f` / `F` | Incremental **Link Jump** in current tab (`f`) / new tab (`F`) |
| `d` / `D` / `yf` | All **Semantic Hints**: click (`d`) / open in new tab (`D`) / yank link URL (`yf`) |
| `gi` | Focus visible input / search box (enters Insert immediately if 1 input, or shows input hints) |
| `gl` | Open Telescope **Fuzzy Link Picker** (`Enter` clicks, `Ctrl-t` opens in new tab) |
| `gO` | Open Telescope **Document Outline Picker** (`h1`–`h4` headings & ARIA landmarks) |
| `]h` / `[h` | Jump to next / previous heading (`h1`–`h4`) |
| `gr` / `gR` | Open native **Text Reader** (`gr`) / toggle in-page **HTML Reader** (`gR`; `Tab` switches views with synced position, `Ctrl-G` opens in `$EDITOR`) |
| `m` / `M` | Enter **Pointer** mode via incremental word-start Jump (`m`) or directly at last mouse position (`M`) |
| `c` / `C` | Enter **Caret** mode via incremental word-start Jump (`c`) or directly at active selection/mouse (`C`) |
| `v` / `V` | Word-start Jump straight into character-wise **Visual** (`v`) or line-wise **V-Line** (`V`) selection |
| `i` | Enter **Insert** mode (when an editable input is focused) |
| `b` | Enter **Browser** (passthrough) mode |
| `T` | Open Telescope **Tab Switcher** |
| `t` | Open new tab |
| `x` | Close current tab |
| `gt` / `gT` / `Ctrl-^` | Next tab / previous tab / last-used tab |
| `y` | Copy active page selection via OSC 52 (when text is selected) |
| `yy` | Yank current URL to clipboard (OSC 52) |
| `p` / `P` | Open clipboard URL in current / new tab |
| `+` / `-` / `0` | Zoom in / out / reset |
| `:` | Open context-aware **Command Palette** (available in all modes except Insert and Browser; `Tab` completes command name; e.g. `:reader [text\|html]`, `:cookies [clear [domain\|.]]`, `:q`, `:open`, `:tabnew`, `:reload [hard]`, `:bm`, `:chrome`, `:topbar`, `:help`, `:shortcuts`) |

### Pointer Mode

| Keys | Action |
| :--- | :--- |
| `h` / `j` / `k` / `l` | Move pointer by 1 terminal cell (supports counts, e.g. `5j`) |
| `H` / `J` / `K` / `L` | Coarse jump (configurable via `navigation.pointer_coarse_cells`, default 5 cells) |
| `Ctrl-h` / `j` / `k` / `l` | Fine step (configurable via `navigation.pointer_fine_px`, default 4 CSS px) |
| `Enter` / `Space` | Left-click at pointer (returns to Normal unless `--after-click stay`) |
| `Shift-Enter` | Open link at pointer in a new tab (falls back to middle-click) |
| `R` | Right-click at pointer |
| `c` | Switch to **Caret** mode at pointer position |
| `f` | Incremental word-start **Jump** to reposition pointer |
| `v` / `V` | Toggle or switch between `POINTER · VISUAL` and `POINTER · V-LINE` selection |
| `y` | Copy active selection (or yank link/text under pointer), staying in Pointer mode |
| `i` | Left-click at pointer and enter **Insert** mode |
| `e` / `Tab` | Snap pointer to nearest clickable element |
| `Esc` | Clear active selection, or exit Pointer mode to **Normal** |

### Caret / Visual / V-Line Mode

| Keys | Action |
| :--- | :--- |
| `h` / `j` / `k` / `l` | Move caret by character / line (supports counts, e.g. `5j`) |
| `w` / `b` | Move caret forward / backward by word (supports counts) |
| `^` / `0` / `$` | Move caret to start / end of visual line |
| `{` / `}` | Move caret to start / end of paragraph (supports counts) |
| `v` / `V` | Toggle or switch between **VISUAL** and **V-LINE** selection |
| `f` | Incremental word-start **Jump** (moves caret, or extends active selection) |
| `Enter` / `Space` | Left-click at caret (returns to Normal unless `--after-click stay`) |
| `Shift-Enter` | Open link at caret in a new tab (falls back to middle-click) |
| `R` | Right-click at caret |
| `i` | Left-click at caret and enter **Insert** mode |
| `y` | Copy active selection via OSC 52 (or link URL under caret) and return to Caret mode |
| `m` | Switch to **Pointer** mode at caret position |
| `Esc` | Clear active selection, or exit Caret mode to **Normal** |

### Hints & Jump Modes

| Keys | Action |
| :--- | :--- |
| Characters (`a`–`z`) | Narrow matching hints/words; unique match or conflict-free 1-char jump label activates immediately |
| `Backspace` | Remove last typed character |
| `Esc` | Cancel and return to previous mode |

### Telescope Pickers (`T`, `/`, `:`, `o`/`O`, `gl`, `gO`, `:cookies`)

| Keys | Action |
| :--- | :--- |
| Printable text | Filter items live |
| `Ctrl-j` / `Ctrl-k`, `Ctrl-n` / `Ctrl-p`, `↑` / `↓` | Move selection |
| `Enter` | Activate selected item (or submit typed URL/command) |
| `Tab` | Complete command name (in `:` Command Palette) |
| `Ctrl-t` | Open selected link in a new tab (in `gl` Link Picker) |
| `Ctrl-d` / `Ctrl-x` | Close highlighted tab / delete highlighted bookmark or cookie |
| `Esc` | Close picker |

### Insert, Browser & Inline Prompt (`?`)

* **Insert:** All typing and editing keys go to Chrome; `Ctrl-G` opens the focused input's text in `$VISUAL`/`$EDITOR` and writes it back on exit; bracketed paste forwards via `Input.insertText`; `Esc` blurs the input and returns to `Normal`.
* **Browser:** Every key goes straight to Chrome; `Esc` (or `Ctrl-]`) returns to `Normal`.
* **Inline Prompt (`?`):** Standard line editing (`Left`/`Right`, `Home`/`End`, `Ctrl-a`/`Ctrl-e`, `Ctrl-w`, `Ctrl-u`, `Backspace`, `Delete`, bracketed paste); `Enter` submits; `Esc` cancels.
* **Mouse:** Clicks (including double/triple-click), drags, wheel scrolling, and unhandled right-clicks (opening the TUI context menu) work in `Normal`, `Browser`, and `Insert` modes.
