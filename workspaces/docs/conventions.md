# workspaces — conventions

The one blessed way each pattern of workspaces' own code is done. What spans
the parts is in the root [conventions](../../docs/conventions.md).

## Stack

| Concern | Choice | Why |
|---|---|---|
| terminals | `pty-process` with the `async` feature | tokio-native reads, writes and resize; the child becomes a session leader with the terminal as its controlling terminal ([source](https://git.tozt.net/pty-process/plain/src/sys.rs)) |
| screen copy | `vt100` | serialises the screen, cursor and input modes as bytes that redraw them, and hands each unknown sequence to a callback with the screen, so the cursor position can be answered ([callbacks](https://git.tozt.net/vt100-rust/plain/src/callbacks.rs), [screen](https://git.tozt.net/vt100-rust/plain/src/screen.rs)); pure Rust, unlike the Zig-built alternatives |
| cgroups | each holder starts under `systemd-run --user --scope --send-sighup`; an end or a dead holder is `systemctl --user stop` of that scope | the user's service manager is the standard owner of cgroups; stopping a scope kills every process in it by default, after SIGTERM and SIGHUP ([systemd.kill](https://man7.org/linux/man-pages/man5/systemd.kill.5.html), [systemd-run](https://www.man7.org/linux/man-pages/man1/systemd-run.1.html)) |
| claiming | a holder takes `flock` on its path's lock file and keeps it for its life; lock files are never removed; the server holds a lock file of its own | the kernel drops a lock when its holder dies, so a live holder is told from a dead one, and a lock file that is never removed cannot be replaced under a racing start ([flock(2)](https://man7.org/linux/man-pages/man2/flock.2.html)) |
| terminal bytes on the wire | base64 inside the JSON-RPC message, in chunks of at most 64 KiB; a line is at most 8 MiB | one framing for every message; a third more bytes is small at a terminal's rate ([RFC 4648 §4](https://www.rfc-editor.org/rfc/rfc4648#section-4)); the maximum holds the screen of a 400×200 terminal with every cell styled |
| locations | `directories`: sockets and lock files in the runtime directory; workspace folders under `~/godel` | the platform's standard place for files that live as long as the user's service manager |
| tests | `tempfile`; a test runs a program through `pty-process` and reads its screen with its own `vt100` | a test checks what is on screen, not the timing of bytes |
