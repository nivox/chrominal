# Terminal Input, Modal Keymap & Command Registry

How **chrominal** parses heterogeneous terminal byte streams (Kitty keyboard protocol, xterm `modifyOtherKeys`, SGR pixel mouse, bracketed paste, OSC 52 replies) without `crossterm`, and routes them through a unified modal state machine, context-scoped Vim keymap, and data-driven command registry.

---

## 1. Overview & Value

Terminal input is notoriously messy: `Esc` is both a standalone key and the prefix byte of every CSI/OSC/APC sequence; legacy terminals collapse `Ctrl-I` into `Tab` and `Ctrl-M` into `Enter`; mouse coordinates can arrive in either 1-based cells or 1-based pixels; and Kitty graphics replies (`APC`) can arrive asynchronously on stdin.

On top of raw input, a keyboard-first browser needs a **single source of truth** for commands so that keybindings, the `:` command palette, contextual availability, and live help documentation never drift out of sync.

`chrominal` addresses both with three clean layers:
1. A zero-dependency, byte-at-a-time **incremental VT/Kitty/SGR parser** (`src/term/input.rs`).
2. A **7-mode state machine + orthogonal transient `Overlay`** enum (`src/input/mode.rs`).
3. A **specificity-aware `Keymap`** (`src/input/keymap.rs`) coupled to a declarative **`CommandSpec` registry** (`src/input/commands.rs`).

---

## 2. Incremental Terminal Input Parser (`src/term/input.rs`)

Instead of relying on `crossterm` (which conflicts with custom Kitty graphics probing and synchronized updates), `chrominal` puts stdin in raw `termios` mode, enables the exact terminal extensions it needs, and feeds raw bytes from a dedicated `libc::poll` input thread into `InputParser`.

### Enabled Input Extensions
* **Kitty keyboard protocol level 1 (`CSI > 1 u`)** + **xterm `modifyOtherKeys` (`CSI > 4 ; 1 m`):** Disambiguates `Esc`, `Shift+Esc`, `Shift+Enter`, `Ctrl+I` vs. `Tab`, and `Super/Cmd` on macOS across Kitty, Ghostty, WezTerm, and xterm-compatible terminals.
* **SGR mouse (`1000;1003;1006`) + SGR pixel mouse (`1016`, only when confirmed by `DECRQM`):** Reports button presses, releases, motion with active button bitmask, and wheel events.
* **Bracketed paste (`2004`):** Wraps pasted text in `CSI 200 ~ ... CSI 201 ~` so pasting into `Insert` mode dispatches a single `Input.insertText` instead of triggering hundreds of Normal-mode commands.
* **Focus reporting (`1004`):** Emits `CSI I` / `CSI O` so `ScreencastController` throttles ACKs to ~2 fps while the terminal window is unfocused.

### State Machine & Lone-`Esc` Disambiguation

`InputParser` is a 6-state byte machine: `Ground`, `Esc`, `Csi(buf)`, `Osc { buf, saw_esc }`, `IgnoreUntilSt { saw_esc }`, and `Paste(buf)`.

```text
  Ground ──(0x1b)──► Esc ──('[')──► Csi  (Kitty CSI u, arrows, SGR mouse, focus, paste start)
                      ├──(']')──► Osc    (OSC 52 clipboard read replies; BEL or ST terminated)
                      ├──('_'|'P')──► IgnoreUntilSt (silently drains stray Kitty APC/DCS replies)
                      └──(timeout ~15–25 ms with no next byte)──► flush_esc() → KeyCode::Esc
```

* **Zero-stall `Esc` in modern terminals:** Under Kitty keyboard protocol level 1, pressing `Esc` sends `CSI 27 u`, which resolves immediately in `State::Csi` with zero timeout.
* **Graceful legacy fallback:** In terminals without Kitty keyboard support, a lone `0x1b` leaves `InputParser` in `State::Esc` (`has_pending_esc() == true`). The input thread polls stdin with a short ~15–25 ms timeout and calls `flush_esc()`, emitting `KeyCode::Esc` if no sequence byte follows.

---

## 3. Modal State Machine & Orthogonal Overlays (`src/input/mode.rs`)

`chrominal` separates **page interaction mode** (`Mode`) from **transient UI overlays** (`Overlay`):

* **`Mode` (7 states):** `Normal`, `Insert`, `Browser`, `Pointer`, `Caret`, `Hints`, `Jump`.
* **`Overlay` (7 states):** `None`, `Prompt`, `Picker(PickerState<PickerPayload>)`, `Dialog`, `ContextMenu`, `Reader`, `Help`. (`:help` opens a scrollable quick-start guide; `:shortcuts` opens a searchable Telescope `Picker` listing all actions across all modes.)

Whenever `Overlay` is not `Overlay::None`, the overlay intercepts keyboard input first (and `Esc` dismisses the overlay back to the underlying `Mode`), while `Mode` governs how keys interact with the web page once `Overlay::None` is active.

### Why `Insert` and `Browser` Are Separate Modes

* **`Insert` mode** exists specifically for typing into editable DOM fields (`<input>`, `<textarea>`, `contenteditable`). It enters automatically via the `__chrominal_focus` bootstrap hook when an editable element receives focus, supports `Ctrl-G` to edit the field in `$VISUAL`/`$EDITOR`, and pressing **`Esc` both blurs the DOM element and returns to `Normal`**.
* **`Browser` (passthrough) mode** (`b`) forwards **every** key—including `j`/`k`, `Ctrl-*`, and `Tab`—straight to Chrome via `Input.dispatchKeyEvent` (`keyDown` + `keyUp` with synthesized DOM `code` and `windowsVirtualKeyCode`). This lets keyboard-heavy web apps (Gmail, GitHub, Figma, Jira) behave natively, with `Esc` (or `Ctrl-]`) returning to `Normal`.

---

## 4. Specificity-Aware Unified `Keymap` (`src/input/keymap.rs`)

All mode and reader bindings are declared as data (`Vec<KeyBinding>`) across 9 scopes:
* `normal` (specificity `0`), `normal_selection` (specificity `1`), `reader_html` (specificity `1`)
* `reader_text` (specificity `0`)
* `pointer` (specificity `0`)
* `caret` (specificity `0`, shared by web Caret and Text Reader Caret), `reader_caret` (specificity `1`)
* `insert` (specificity `0`, counts and multi-key sequences disabled)
* `browser` (specificity `0`, counts and multi-key sequences disabled)

Each binding specifies:
* `scope`: one of the 9 `BindingScope` values above.
* `keys`: 1- or multi-key sequence parsed by `parse_key_sequence` and canonicalized by `KeyEvent::canonical` (normalizing Kitty `Shift` on plain `Char` and `Ctrl-<UPPER>` → lowercase).
* `command`: `Option<CommandId>` (`None` represents an explicit unbind tombstone in overlay scopes) plus `args` and `label`.
* `accepts_count`: whether a preceding Vim repeat count applies (capped at `999`, or `200` in Caret/ReaderCaret; disabled in `insert` and `browser`).

Users can customize any scope via `[keys.<scope>]` in `config.toml` (with `inherit_defaults = true` by default and `false` or `""` to unbind). See [`default_config.toml`](default_config.toml).

### Resolving Prefix Conflicts via Scope Specificity

Consider the `y` key in Normal mode:
* Base scope (`Normal`, specificity `0`) binds `yy` (yank URL) and `yf` (yank hinted link).
* Context scope (`NormalWithSelection`, specificity `1`) binds single-key `y` (copy active page selection).

When the user presses `y`, `Keymap::handle_key` checks all bindings matching the current `AppContext`:

```rust
// Higher-specificity exact match wins immediately over longer base prefixes!
if let Some(b) = best_exact {
    if b.scope.specificity() > 0 || !has_longer_prefix {
        return Some(resolve(b));
    }
}
if has_longer_prefix {
    self.pending = seq; // wait for next key (e.g., `yy` or `yf`)
    return None;
}
```

* **When text is selected:** `y` has specificity `1`, so it fires `YankSelection` **immediately** with no timeout.
* **When nothing is selected:** `NormalWithSelection` doesn't match, `has_longer_prefix` is `true`, and `Keymap` buffers `pending = [y]` waiting for `y` or `f` (displaying `y` in the bottom bar).

The exact same mechanism lets `Esc` and `Tab` bind cleanly inside `NormalReaderOverlay` without interfering with base Normal mode.

### Reverse Shortcut Lookup (`bindings_for`)
Because bindings are structured data pointing to `CommandId`, `keymap.bindings_for(cmd, ctx)` dynamically looks up every shortcut currently bound to a command in the active context. The `:` Command Palette, `:help`, `:shortcuts`, and the start page's `<kbd>` hints all query this table—guaranteeing documentation can never go stale.

---

## 5. Declarative Command Registry (`src/input/commands.rs`)

Every user-invocable action is defined once in `ALL_COMMANDS: &[CommandSpec]`:

```rust
pub struct CommandSpec {
    pub id: CommandId,
    pub name: &'static str,           // e.g. "reader", "cookies", "reload"
    pub aliases: &'static [&'static str],
    pub summary: &'static str,        // 1-line picker subtitle
    pub description: &'static str,    // Markdown preview in Command Palette / :shortcuts
    pub args: &'static [ArgSpec],     // Named args + ArgChoice values/aliases
    pub scopes: &'static [BindingScope], // Valid [keys.<scope>] contexts
    pub accepts_count: bool,
    pub available: fn(&AppContext) -> bool,
    pub show_in_picker: bool,
}
```

* **Context-aware filtering:** Each command carries a pure predicate `available(&AppContext) -> bool` (e.g., `has_multiple_tabs`, `has_selection`, `has_last_search`, `in_reader_overlay`). Opening `:` builds an `AppContext` snapshot and only surfaces commands that make sense right now.
* **Unified validation (`parse_command_for_scope`):** Both config loading (`Keymap::from_config`) and command execution validate command names, scope compatibility, and argument choices against `ALL_COMMANDS`.
* **Context-aware `:` vs. `:help` and `:shortcuts`:** Opening `:` (available in every mode except `Insert` and `Browser`) only surfaces commands triggerable in the current `AppContext` (`show_in_picker && available(ctx)`). Running `:help` opens a scrollable quick-start guide with your active shortcuts, while `:shortcuts` opens a searchable picker listing **all** actions across every mode and reader with their contexts, arguments, and live active shortcuts.

---

## 6. Assumptions, Invariants & Trade-offs

### Key Invariants
1. **Single execution path:** Keybindings do not bypass `CommandId`; they resolve into `ResolvedCommand { command, args, count }` and run through `execute_command`.
2. **Bounded repeat counts:** Normal-mode counts cap at `999` and Caret-mode counts cap at `200`, preventing accidental `999999j` from stalling Chrome.
3. **Safe APC/OSC draining:** Unrecognized or late terminal replies (`APC`, `DCS`) are silently drained until `ST` (`ESC \`) in `State::IgnoreUntilSt`, never leaking escape garbage as keypresses.

### Trade-offs & Alternatives Considered
* **Custom `InputParser` vs. `crossterm`:** `crossterm` owns stdin/stdout abstractions that interfere with raw Kitty capability probing (`a=q` + `DA1`) and synchronized `CSI ? 2026 h/l` frames. A ~300-line custom `InputParser` gives full control over Kitty keyboard level 1, pixel mouse `1016`, and OSC 52 reads with zero external terminal-driver dependencies.
* **Data-driven `Keymap` + `CommandSpec` vs. hardcoded `match`:** Slightly more upfront boilerplate, but unlocks reverse shortcut lookup, context-filtered Command Palette, `:help` / `:shortcuts` discovery, argument completion (`Tab`), and `[keys.<scope>]` user configuration without duplicating command logic.
