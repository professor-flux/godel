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
| the core | names only the crates `mux_core_is_pure` allows; its calls are one `Describe`; `apply`, `see`, `layout`, `adopt`, `settle`, `check`, `move_pane`, `hide`, `beside`, `float`, `tile` and `nudge` are plain functions | the core is tested with no daemon; one description gives the server, the command line and agent tools |
| the views port | a trait in the core, `Views`, whose `load` and `save` return `Send` futures; the core never calls it, so it runs no executor; `mux-rpc-socket` calls it, holding one `tokio` mutex per view across apply and save | the lock and the await live in the adapter, so the core stays a pure state machine; a test fills the port with a store in memory |
| drawing | `ratatui` on its `crossterm` backend, with no other feature | a double-buffered renderer that sends only the cells that changed ([Terminal](https://docs.rs/ratatui/latest/ratatui/struct.Terminal.html)); its documented Elm pattern is the shape of `step` ([TEA](https://ratatui.rs/concepts/application-patterns/the-elm-architecture/)) |
| the panel | `tui-tree-widget`'s `Tree`, built afresh each frame from the model | an open-source tree with folds and scrolling, on the same `ratatui` ([docs](https://docs.rs/tui-tree-widget/0.24.1/tui_tree_widget/)) |
| the user's terminal | `crossterm`: raw mode, the alternate screen, events, `EnableBracketedPaste`, and `BeginSynchronizedUpdate` / `EndSynchronizedUpdate` around each frame; `CSI ? 1007 l` turns off alternate scroll; no mouse capture, no focus changes | one crate for input and output, and the one ratatui draws through ([docs](https://docs.rs/crossterm/latest/crossterm/terminal/struct.BeginSynchronizedUpdate.html)); alternate scroll would turn the wheel into arrow keys an agent CLI takes as history ([ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)) |
| giving the terminal back | one guard value undoes every mode the frontend set, on drop, and while `run` runs a panic hook does the same before the panic prints; a guard of its own puts the hook it found back; the guard writes to any writer, so its test checks the bytes it writes | a frontend that dies must not leave the user's terminal unusable |
| a process's screen | `vt100`, fed by the attach stream and resized at its `Screen` and each `Resized`; no callback answers or passes anything | it keeps a screen from bytes without drawing it, and reports the modes a process set: cursor keys and bracketed paste ([Screen](https://docs.rs/vt100/latest/vt100/struct.Screen.html)) |
| keys to a process | the frontend's own encoder, from a `crossterm` event and the process's `vt100` modes | the encoders on offer write cursor keys in one fixed form whatever the process asked for ([terminput](https://github.com/aschey/terminput/blob/main/crates/terminput/src/encoder.rs)); the encoding is small, and the process's own modes decide it |
| layout | the core's own arithmetic on areas and weights, for the default rule and for arrangements | `adopt` must draw what the default draws to the cell (`adopt_draws_what_the_default_draws`), so both divide space the same way |
| typed commands | `shell-words` splits a typed line into arguments | the quoting a user expects from a shell, without running one ([docs](https://docs.rs/shell-words/latest/shell_words/fn.split.html)) |
| the frontend's logic | `step`, `draw` and the encoder live in the frontend's `logic` module, checked by `frontend_logic_has_no_effects`; the edges in `run` turn its `Effect`s into calls, frames and exits | the logic is tested without a terminal or socket |
| prefix | `Ctrl-Space`, pressed twice to send it | it arrives as NUL, the same byte as `Ctrl-@`, which a shell binds only to setting a mark and neither agent CLI the mux runs binds at all; `Ctrl-b`, `Ctrl-a`, `Ctrl-g` and `Ctrl-]` each are ([Claude Code](https://code.claude.com/docs/en/interactive-mode), [Codex](https://github.com/openai/codex/blob/main/codex-rs/tui/src/keymap.rs), [bash](https://www.gnu.org/software/bash/manual/bash.txt)) |
| actions | after the prefix: `a` new session, `s` start, `p` panel, `f` fold it, `c` close, `t` next tab, `n` next pane, `m` arrange, `r` run, `e` end, `q` quit; `y` confirms an end and any other key cancels it; in arrange mode arrows move the pane in focus, `h` hides it, `f` floats or tiles it, `d` restores the default and Esc leaves | one plain letter each, shown at the foot, so none needs remembering |
| tests | `proptest` for `layout`, `adopt`, `settle`, `move_pane`, `hide`, `beside`, `float`, `tile`, `nudge`, access and `step`; `insta` snapshots of frames drawn on ratatui's `TestBackend`; the encoder checked against the byte tables of xterm's control sequences, in each mode ([ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)); the views adapter and the frontend's edges against stand-in daemons built on `wire-rpc-socket` | the core and the logic are tested without a terminal or socket; a frame is checked as the user would see it |
