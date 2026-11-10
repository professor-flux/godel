# mux — conventions

The one blessed way each pattern of the mux's own code is done. What spans the
parts is in the root [conventions](../../docs/conventions.md).

## Crates

Where each lives is in the root [Crates](../../docs/conventions.md#crates)
block; what each does:

- `mux`: views, arrangements, access, layout, the views port.
- `mux-rpc-socket`: the daemon's server, per-view lock and watchers.
- `mux-views-hub`: the views port, kept in the hub.
- `mux-frontend-tui`: the terminal frontend.

## Stack

| Concern | Choice | Why |
|---|---|---|
| the core | names only the crates `mux_core_is_pure` allows; its calls are one `Describe`; `apply`, `see`, `layout`, `adopt`, `settle`, `seat`, `check`, `move_pane`, `hide`, `beside`, `float`, `tile` and `nudge` are plain functions | the core is tested with no daemon; one description gives the server, the command line and agent tools |
| the views port | a trait in the core, `Views`, whose `load` and `save` return `Send` futures; the core never calls it, so it runs no executor; `mux-rpc-socket` calls it, holding one `tokio` mutex per view across apply and save | the lock and the await live in the adapter, so the core stays a pure state machine; a test fills the port with a store in memory |
| drawing | `ratatui` on its `crossterm` backend, with no other feature | a double-buffered renderer that sends only the cells that changed ([Terminal](https://docs.rs/ratatui/latest/ratatui/struct.Terminal.html)); its documented Elm pattern is the shape of `step` ([TEA](https://ratatui.rs/concepts/application-patterns/the-elm-architecture/)) |
| the bars | ribbons of cell backgrounds in ANSI colours: `BRIGHT` for the view's tab shown, a mode's keys and the menu item the arrows are on, `RIBBON` for the rest, and `RIBBON_KEY` for a key that waits for the menu or whose words gave way; a key and its words each have a blank either side, so a bright key never touches its words; no powerline glyph | it reads as zellij's bar does, and needs no patched font ([zellij](https://zellij.dev/tutorials/basic-functionality/)) |
| where things lie | `logic/chrome.rs` answers where each tab, panel row, fold mark and foot item is, the text a tab and a foot item are drawn as, and what lies at a cell; `draw` and `step` both ask it | a click reads the same answer the frame was drawn from, so they cannot disagree; the panel is drawn by hand because a widget keeps its scroll to itself |
| the user's terminal | `crossterm`: raw mode, the alternate screen, events, `EnableBracketedPaste`, and `BeginSynchronizedUpdate` / `EndSynchronizedUpdate` around each frame; `CSI ? 1007 l` turns off alternate scroll; `CSI ? 1002 h` with `CSI ? 1006 h` for mouse presses, releases and drags, never bare motion; `OSC 52` to copy, its text encoded by `base64`'s standard engine; no focus changes | one crate for input and output, and the one ratatui draws through ([docs](https://docs.rs/crossterm/latest/crossterm/terminal/struct.BeginSynchronizedUpdate.html)); alternate scroll would turn the wheel into arrow keys an agent CLI takes as history; bare motion would wake `step` for nothing ([ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)) |
| giving the terminal back | one guard value undoes every mode the frontend set, on drop, and while `run` runs a panic hook does the same before the panic prints; a guard of its own puts the hook it found back; the guard writes to any writer, so its test checks the bytes it writes | a frontend that dies must not leave the user's terminal unusable |
| a process's screen | `vt100`, fed by the attach stream and resized at its `Screen` and each `Resized`; no callback answers or passes anything | it keeps a screen from bytes without drawing it, and reports the modes a process set: cursor keys and bracketed paste ([Screen](https://docs.rs/vt100/latest/vt100/struct.Screen.html)) |
| keys and the mouse to a process | the frontend's own encoder, from a `crossterm` event and the process's `vt100` modes | the encoders on offer write cursor keys in one fixed form whatever the process asked for ([terminput](https://github.com/aschey/terminput/blob/main/crates/terminput/src/encoder.rs)); the encoding is small, and the process's own modes decide it |
| layout | the core's own arithmetic on areas and weights, for the default rule and for arrangements | `adopt` must draw what the default draws to the cell (`adopt_draws_what_the_default_draws`), so both divide space the same way |
| typed commands | `shell-words` splits a typed line into arguments | the quoting a user expects from a shell, without running one ([docs](https://docs.rs/shell-words/latest/shell_words/fn.split.html)) |
| the frontend's logic | `step`, `draw` and the encoder live in the frontend's `logic` module, checked by `frontend_logic_has_no_effects`; the edges in `run` turn its `Effect`s into calls, frames and exits | the logic is tested without a terminal or socket |
| prefix | `Ctrl-Space`, pressed twice to send it; the one key the frontend takes in `Work` but Alt with an arrow | it arrives as NUL, the same byte as `Ctrl-@`, which a shell binds only to setting a mark and neither agent CLI the mux runs binds at all; `Ctrl-b`, `Ctrl-a`, `Ctrl-g` and `Ctrl-]` each are ([Claude Code](https://code.claude.com/docs/en/interactive-mode), [Codex](https://github.com/openai/codex/blob/main/codex-rs/tui/src/keymap.rs), [bash](https://www.gnu.org/software/bash/manual/bash.txt)) |
| actions | clicked at the foot, walked with arrows and Enter, or after the prefix: `w` new project, `a` new session, `s` start, `l` rename, `p` panel, `f` fold it, `c` close, `t` next tab, `n` next pane, `m` arrange, `r` run, `e` end, `q` quit; in the panel `l` renames and `e` ends the row selected; `y` confirms an end and any other key cancels it; in arrange mode arrows move the pane in focus, `h` hides it, `f` floats or tiles it, `d` restores the default and Esc leaves | each letter is on screen, so none needs remembering |
| moving focus | Alt with an arrow, spatially; a click | the standard of multiplexers, and no prefix to think of ([zellij](https://zellij.dev/documentation/keybindings-modes.html)) |
| a line between panes | taken from the pane, in the frontend, after the core's `layout` | the core lays out without lines, so its rule and `adopt_draws_what_the_default_draws` hold whatever a frontend draws; the line is how this frontend draws a split |
| the wheel and the mouse | to a process that asked for that report; else its own history, or arrows on the alternate screen; Shift is the terminal's own selection | the rule of `tmux`, `kitty` and WezTerm ([kitty](https://sw.kovidgoyal.net/kitty/conf/), [WezTerm](https://wezterm.org/config/mouse.html), [tmux](https://github.com/tmux/tmux/wiki/FAQ)) |
| tests | `proptest` for `layout`, `adopt`, `settle`, `seat`, `move_pane`, `hide`, `beside`, `float`, `tile`, `nudge`, access and `step`; `insta` snapshots of frames drawn on ratatui's `TestBackend`; the encoder checked against the byte tables of xterm's control sequences, in each mode ([ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)); the views adapter and the frontend's edges against stand-in daemons built on `wire-rpc-socket` | the core and the logic are tested without a terminal or socket; a frame is checked as the user would see it |
