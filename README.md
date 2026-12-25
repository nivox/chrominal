<p align="center">
  <img src="logo_tagline.webp" alt="chrominal — a criminally nerdy way to use Chrome from the terminal" width="600">
</p>

<p align="center">
  A keyboard-first, Vim-style terminal web browser driven by your system Chrome/Chromium via the Kitty graphics protocol.
</p>

---

**chrominal** renders real, modern web pages straight inside your terminal emulator — complete with full JavaScript, CSS, images, and mouse support — while giving you a fast, modal, Vim-native workflow and a minimal Rust binary with no bundled Chromium or Electron runtime.

## Showcase

| Start Page | Real Chrome Rendering |
| :---: | :---: |
| ![chrominal start page](screenshots/01_start.png) | ![Hacker News rendered inside chrominal](screenshots/02_hn.png) |
| **Link Hints** | **Command Palette** |
| ![Semantic link hints on Hacker News](screenshots/03_hints.png) | ![Command palette with Markdown documentation preview](screenshots/04_command_palette.png) |
| **Live Find in Page** | **Tab Switcher with Thumbnail Preview** |
| ![Live find in page picker with highlighted preview](screenshots/05_find.png) | ![Telescope-style tab switcher with live thumbnail preview](screenshots/06_tab_switcher.png) |
| **Text Reader** | **HTML Reader** |
| ![Native terminal Markdown text reader](screenshots/07_reader_text.png) | ![In-page HTML reader overlay](screenshots/08_reader_html.png) |


## Features

### Real Chrome
* **System browser engine:** Drives your externally installed Google Chrome, Chromium, Brave, or Edge in `--headless=new` mode over the Chrome DevTools Protocol (CDP). Updates and security patches come straight from your OS or package manager.
* **Pixel-accurate Kitty graphics rendering:** Uses a custom differential `Layers` compositor to preserve crisp text while minimizing bandwidth:
  * Horizontal-band scroll detection shifts unchanged regions via Kitty re-placements (`a=p`) with zero pixel re-uploads.
  * Adaptive `PNG ↔ JPEG` switching keeps static pages lossless and automatically switches to JPEG during scrolling, video, or heavy animations — then upgrades back to lossless PNG once settled.
  * Adaptive render-DPR scaling (`--render-scale auto`) keeps interaction responsive on slower hardware or high-DPI screens.
  * Uses POSIX shared memory (`t=s`) locally, private temp files (`t=t`) as fallback, and zlib-compressed inline transfers (`t=d,o=z`) over SSH.
* **Shared per-profile Chrome host:** Multiple `chrominal` instances connect to a single auto-spawned background host per profile, acting like multiple windows of the same browser (shared cookies, storage, and sessions; independent viewports, tabs, and UI state). When the last window closes, the host shuts down Chrome cleanly.
* **First-class tabs & popups:** Full multi-tab support with `window.opener` preserved for OAuth/sign-in flows. Switch tabs through a Telescope-style fuzzy picker featuring live cached screenshot thumbnails at `z = -1`.
* **Remote & headless ready:** Works on macOS (Apple Silicon & Intel) and Linux with no X11 or Wayland required, including over SSH. Page copies bridge to your local clipboard via **OSC 52**, and JS dialogs (`alert`/`confirm`/`prompt`) render as inline modals so headless Chrome never hangs.
* **Full mouse support:** Clicks (including double/triple-click), drags, wheel scrolling, and unhandled right-clicks (opening a TUI context menu without interfering with custom web app menus) all work alongside the keyboard.

### Keyboard-First
* **Modal, Vim-native workflow:** The bottom bar always shows the active mode badge:
  * `NORMAL` — Scrolling with repeat counts, history navigation, tab management, URL/search navigation, bookmarks, cookies, and zoom controls.
  * `HINTS` — Incremental word-start **Link Jump** narrows clickable elements as you type and assigns conflict-free 1-char labels; **Semantic Hints** cover all clickable targets with prefix-free Vimium-style labels rendered locally with zero Chrome round-trip.
  * `POINTER` — Zero-latency pixel pointer (via word-start jump `m` or direct `M`) drawn as a Kitty sprite at `z = -1` (~60 bytes per move over SSH), with hover feedback, element snapping, `v`/`V` visual selection, and click actions.
  * `CARET` / `VISUAL` / `V-LINE` — Vim-style text navigation (`c`/`C`) by character, word, line, and paragraph, with character-wise (`v`) and line-wise (`V`) visual selection and OSC 52 yanking.
  * `INSERT` — Automatically entered when focusing `<input>`, `<textarea>`, or `contenteditable` fields, with support for editing the active field in `$VISUAL`/`$EDITOR`. Returning to `NORMAL` blurs the field.
  * `BROWSER` — Passthrough mode forwards every key straight to Chrome for keyboard-heavy web apps (Gmail, GitHub, Figma, Jira).
* **Telescope-style fuzzy pickers:** One reusable two-pane picker widget powers:
  * **Tab Switcher** with thumbnail previews
  * **Live Find in Page** with match counts and highlighted paragraph previews
  * **Link Picker** and **Document Outline** (plus heading jumps)
  * **Command Palette** with Markdown documentation preview, current bound shortcut lookup, and completion
  * **Bookmarks** and **Cookies** management

### Reader Mode
* **Dual reader views:**
  * **Text Reader** — crisp, reflowable Markdown rendered natively in your terminal's own colors with clickable/jumpable links, caret navigation, and zero image streaming overhead.
  * **HTML Reader** — an in-page overlay inside Chrome for clean, distraction-free reading with web typography.
* **Synchronized viewport position:** Switch between the main page, text reader, and HTML overlay while keeping your reading position synced via text-anchor matching (with scroll-ratio fallback).
* **Scoped search & `$EDITOR` handoff:** Live search stays scoped to the active reader view, and you can open the extracted article directly in `$VISUAL`/`$EDITOR`.

---

## Requirements

* **Terminal emulator** supporting the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) (e.g., [Kitty](https://sw.kovidgoyal.net/kitty/), [Ghostty](https://ghostty.org/), [WezTerm](https://wezterm.org/)).
  * *Note:* Terminal multiplexers (`tmux`, `screen`, `Zellij`) are currently out of scope for v1.
* **System browser:** Google Chrome, Chromium, Brave, or Microsoft Edge installed locally (or specified via `--chrome` / `CHROMINAL_CHROME`).
* **Platform:** Linux or macOS (Apple Silicon or Intel).

---

## Building & Usage

Build with Cargo (or enter the reproducible dev shell via Nix):

```sh
nix develop --command cargo build --release
# or, with a local Rust toolchain:
cargo build --release
```

Run `chrominal` with an optional URL or search query:

```sh
chrominal
chrominal https://example.com
chrominal rust ratatui
```

### Common Options

| Flag | Env Var | Default | Description |
| :--- | :--- | :--- | :--- |
| `--config <path>` | `CHROMINAL_CONFIG` | XDG default | Path to TOML configuration file |
| `--no-config` | — | Off | Ignore config files and `CHROMINAL_CONFIG` |
| `--chrome <path>` | `CHROMINAL_CHROME` | Auto-detect | Path or binary name of Chrome/Chromium |
| `--scale <f64>` | `CHROMINAL_SCALE` | Auto (cell px) | CSS layout scale factor (`2` on HiDPI, `1` otherwise) |
| `--render-scale <auto\|f64>` | `CHROMINAL_RENDER_SCALE` | `auto` | Chrome render DPR (adapts under load; floor `1.0`) |
| `--hint-scale <f64>` | `CHROMINAL_HINT_SCALE` | `1.5` | Hint badge and font scale factor (`0.5`–`4.0`) |
| `--format <auto\|png\|jpeg>` | `CHROMINAL_FORMAT` | `auto` | Screencast image format |
| `--quality <1-100>` | `CHROMINAL_QUALITY` | `85` | JPEG screencast quality |
| `--max-fps <1-60>` | `CHROMINAL_MAX_FPS` | `30` | Maximum screencast frame rate |
| `--after-click <normal\|stay>` | `CHROMINAL_AFTER_CLICK` | `normal` | Mode after clicking in Pointer/Caret mode |
| `--autoplay` / `--no-autoplay` | — | On | Allow or require user gesture before media autoplay |
| `--top-bar` / `--no-top-bar` | — | On | Start with the 1-row top bar visible or hidden |
| `--whole-frame` / `--no-whole-frame` | `CHROMINAL_TRANSFER=png` | Off | Force whole-frame PNG rendering or incremental layers |

### Configuration

`chrominal` supports an optional **TOML** configuration file loaded from:

* `$XDG_CONFIG_HOME/chrominal/config.toml` (fallback: `~/.config/chrominal/config.toml`)
* Or an explicit path via `--config <path>` / `CHROMINAL_CONFIG` (pass `--no-config` to ignore config files).

Precedence is **CLI flags > environment variables > config file > built-in defaults**. Unknown keys or invalid values fail fast at startup.

See [`docs/default_config.toml`](docs/default_config.toml) for the full, commented reference covering all options, defaults, and valid ranges (including extra Chrome args, search engine, homepage, profile directory, hint alphabet, zoom levels, scroll/cursor steps, reader layout, and history cleanup on exit).

---

## Security

### Why This Design Is Secure
* **No embedded browser runtime:** `chrominal` does not bundle Chromium, Electron, or CEF. All web rendering and JavaScript execution happen inside your system-installed browser, patched on your OS/package manager's schedule.
* **No TCP debugging port:** Chrome is launched with `--remote-debugging-pipe` using two inherited anonymous Unix pipes (`fd 3` and `fd 4`). No localhost WebSocket port is opened, so other processes cannot discover or hijack a debugging endpoint over TCP.
* **Chrome sandbox stays enabled:** `--no-sandbox` is never passed.
* **Isolated, locked-down profile:** Data lives in its own `0700` directory (`$XDG_DATA_HOME/chrominal/profile` or `~/.local/share/chrominal/profile`) with ownership verification, extensions disabled (`--disable-extensions`), and password manager onboarding / autofill server communication disabled.
* **Private local IPC & temp frames:** The shared Chrome host's Unix socket (`chrominal.sock`) is bound with `0600` permissions inside the `0700` profile directory. Local temp-file frames (`t=t`) are created in a `0700` `mkdtemp` directory (refusing symlinks in shared `$TMPDIR`) with `0600` per-file permissions so other users on the machine cannot read rendered authenticated pages.
* **Terminal escape sanitization:** Untrusted page-sourced strings (titles, URLs, dialog messages, link labels) have control characters (`C0`, `C1`, `ESC`, `DEL`) stripped or replaced before being written to the terminal, guarding against terminal escape injection.

### Current Security Concerns & Limitations
* **Same-UID local trust boundary:** Any process running as your own user account can connect to `chrominal.sock` (gaining full CDP control over the shared Chrome host and open sessions) and access the `0700` profile directory.
* **Single shared profile:** Named profiles and ephemeral/incognito sessions (`--profile`, `--incognito`) are not implemented yet. All `chrominal` windows share one persistent cookie jar and session store.
* **Keyring workarounds on headless SSH:** On headless systems where macOS Keychain or Linux keyring prompts hang Chrome startup, users may need `--use-mock-keychain` (macOS) or `--password-store=basic` (Linux) via `browser.chrome_args` in `config.toml` — which causes Chrome to store cookies unencrypted inside the `0700` profile directory.
* **Expanded parser surface:** Visiting untrusted sites still executes arbitrary JavaScript inside Chrome's renderer sandbox, and `chrominal` injects bootstrap scripts / evaluates DOM queries over CDP (for hints, selection hooks, context menus, and reader extraction). Rendering frames in the terminal also relies on your terminal emulator's Kitty graphics / APC / OSC 52 parsers.
* **No extensions or built-in ad/tracker blocker:** `--disable-extensions` is always set, so you cannot install browser extensions (e.g., uBlock Origin) inside `chrominal`.
* **OSC 52 clipboard exposure:** Page-triggered copies (`copy`/`cut`, `navigator.clipboard.writeText`) are bridged to your terminal via OSC 52. Depending on your terminal emulator's OSC 52 settings, a malicious page could write to your clipboard without a confirmation prompt.

---

## Inspiration

`chrominal` stands on the shoulders of two great projects that proved a real Chromium browser inside a terminal is genuinely practical:

* **[KittyBrowser (`graiz/KittyBrowser`)](https://github.com/graiz/KittyBrowser)** — Inspired `chrominal`'s core architecture: a Rust client driving an externally installed headless Chrome/Chromium instance over the Chrome DevTools Protocol, streaming pixel-accurate frames via the Kitty graphics protocol across modern terminals (Kitty, Ghostty, WezTerm), and working seamlessly over SSH with OSC 52 clipboard integration.
* **[terminal-browser (`konaito/terminal-browser`)](https://github.com/konaito/terminal-browser)** — Inspired treating the terminal pane as a fully interactive graphical browser viewport with SGR mouse support (clicks, scrolling, form interaction) and lightweight SSH-friendly remote web previewing without manual port forwarding.

Building on those foundations, `chrominal` focuses specifically on a **keyboard-first, Vim-native modal UX**, **single-tab focus with Telescope-style fuzzy pickers**, a **differential `Layers` compositor with adaptive PNG↔JPEG streaming**, **dual Reader Mode with synced viewports**, and **pipe-only CDP transport (`--remote-debugging-pipe`)** with a shared per-profile Chrome host.
