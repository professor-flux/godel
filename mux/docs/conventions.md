# mux — conventions

The one blessed way each pattern of the mux's own code is done. What spans the
parts is in the root [conventions](../../docs/conventions.md).

## Stack

| Concern | Choice | Why |
|---|---|---|
| drawing | `ratatui` on its `crossterm` backend | a double-buffered renderer that sends only the cells that changed ([Terminal](https://docs.rs/ratatui/latest/ratatui/struct.Terminal.html)); its documented Elm pattern is the shape of `step` ([TEA](https://ratatui.rs/concepts/application-patterns/the-elm-architecture/)) |
| the user's terminal | `crossterm`: raw mode, events, focus changes, and `BeginSynchronizedUpdate` / `EndSynchronizedUpdate` around each frame | one crate for input and output, and the one ratatui draws through ([docs](https://docs.rs/crossterm/latest/crossterm/terminal/struct.BeginSynchronizedUpdate.html)) |
| a process's screen | `vt100`, fed by the attach stream and resized at its `Screen` and each `Resized`; its callbacks catch the synchronized updates and clipboard writes it does not handle itself | it keeps a screen from bytes without drawing it, and reports the modes a process set: cursor keys, keypad, bracketed paste, mouse mode and encoding ([Screen](https://docs.rs/vt100/latest/vt100/struct.Screen.html), [Callbacks](https://docs.rs/vt100/latest/vt100/trait.Callbacks.html)) |
| keys to a process | the mux's own encoder, from a `crossterm` event and the process's `vt100` modes | the encoders on offer write cursor keys and mouse reports in one fixed form whatever the process asked for ([terminput](https://github.com/aschey/terminput/blob/main/crates/terminput/src/encoder.rs)); the encoding is small, and the process's own modes decide it, as another multiplexer does per pane ([zellij](https://github.com/zellij-org/zellij/blob/main/zellij-server/src/panes/terminal_pane.rs)) |
| layout | the mux's own rule, as arithmetic on areas | a few lines of the Behaviour rule; the tiling crates for ratatui lay out a split tree the user builds by hand, which the mux has none of |
| typed commands | `shell-words` splits a typed line into arguments | the quoting a user expects from a shell, without running one ([docs](https://docs.rs/shell-words/latest/shell_words/fn.split.html)) |
| the pure core | `step` and `layout` live in their own crate, `mux/core`, whose only dependency is `vt100`; `pure_core_has_no_effects` fails if its manifest names another, or its source names `std::io`, `std::net`, `std::time`, `std::thread` or `std::process` in any form, brace imports included | the core stays testable without a terminal; a crate boundary blocks a runtime or terminal by structure, which a check on names alone cannot |
| prefix | `Ctrl-Space`, pressed twice to send it | it arrives as NUL, the same byte as `Ctrl-@`, which a shell binds only to setting a mark and neither agent CLI the mux runs binds at all; `Ctrl-b`, `Ctrl-a`, `Ctrl-g` and `Ctrl-]` each are ([Claude Code](https://code.claude.com/docs/en/interactive-mode), [Codex](https://github.com/openai/codex/blob/main/codex-rs/tui/src/keymap.rs), [bash](https://www.gnu.org/software/bash/manual/bash.txt)) |
| tests | `proptest` for `layout` and `step`; `insta` snapshots of frames drawn on ratatui's `TestBackend`; the encoder checked against the byte tables of xterm's control sequences, in each mode ([ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)) | the pure core is tested without a terminal; a frame is checked as the user would see it |
