//! The terminal is given back on every exit: the guard's drop, and the panic
//! hook before the panic prints, while the frontend runs; and a copy reaches
//! its clipboard.

use std::io::Write;
use std::sync::{Arc, Mutex};

use mux_frontend_tui::terminal::{Restore, copy, install_panic_hook_writing, notify};

/// What gives the terminal back, by xterm's control sequences: a synchronized
/// update ended, mouse reports off, alternate scroll on, bracketed paste off, the main screen,
/// the cursor shown. Raw mode writes no bytes.
const GIVEN_BACK: &[u8] =
    b"\x1b[?2026l\x1b[?1006l\x1b[?1002l\x1b[?1007h\x1b[?2004l\x1b[?1049l\x1b[?25h";

/// A writer the test reads after the guard and the hook wrote to it.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Shared {
    fn bytes(&self) -> Vec<u8> {
        self.0.lock().expect("not poisoned").clone()
    }
}

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("not poisoned").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[test]
fn terminal_is_restored_on_every_exit() {
    let mut out = Vec::new();
    drop(Restore::enter(&mut out).expect("enters"));
    for set in [
        &b"\x1b[?1049h"[..],
        b"\x1b[?2004h",
        b"\x1b[?1007l",
        b"\x1b[?1002h",
        b"\x1b[?1006h",
    ] {
        assert!(find(&out, set).is_some(), "{out:?} sets {set:?}");
    }
    assert!(out.ends_with(GIVEN_BACK), "{out:?}");

    // A panic: the hook gives the terminal back before the panic prints,
    // which the hook installed before it stands for, and the guard's drop
    // does again as the panic unwinds.
    let shared = Shared::default();
    let printed = shared.clone();
    std::panic::set_hook(Box::new(move |_| {
        let _ = printed.clone().write_all(b"PANIC");
    }));
    let hooked = shared.clone();
    let hook = install_panic_hook_writing(move || hooked.clone());
    let held = shared.clone();
    let panicked = std::panic::catch_unwind(move || {
        let _restore = Restore::enter(held).expect("enters");
        panic!("while holding the terminal");
    });
    assert!(panicked.is_err());
    let bytes = shared.bytes();
    let at = find(&bytes, b"PANIC").expect("the panic printed");
    assert!(bytes[..at].ends_with(GIVEN_BACK), "{bytes:?}");
    assert!(bytes.ends_with(GIVEN_BACK), "{bytes:?}");

    // Once the frontend is done, a panic is the hook's before it alone.
    drop(hook);
    let before = shared.bytes().len();
    assert!(std::panic::catch_unwind(|| panic!("after the frontend")).is_err());
    drop(std::panic::take_hook());
    assert_eq!(&shared.bytes()[before..], b"PANIC");
}

/// `OSC 52 ; c ; <base64> BEL`, by xterm's control sequences: the clipboard,
/// and the text in base64.
#[test]
fn a_copy_reaches_the_clipboard_by_osc_52() {
    let mut out = Vec::new();
    copy(&mut out, "hi").expect("writes");
    assert_eq!(out, b"\x1b]52;c;aGk=\x07");
}

/// One notification per nudge: `OSC 777 ; notify` on urxvt and foot, whose
/// `TERM` starts `rxvt` or `foot`, and `OSC 9` on any other.
#[test]
fn a_nudge_rings_and_notifies_through_the_terminal() {
    let nudge = |term: &str, text: &str| {
        let mut out = Vec::new();
        notify(&mut out, term, text).expect("writes");
        String::from_utf8(out).expect("text")
    };
    for term in ["xterm-256color", "xterm-ghostty", "wezterm", "screen", ""] {
        assert_eq!(
            nudge(term, "home/t1: needs you"),
            "\x07\x1b]9;home/t1: needs you\x07",
            "{term}"
        );
    }
    for term in ["rxvt-unicode-256color", "foot", "foot-extra"] {
        assert_eq!(
            nudge(term, "home/t1: done"),
            "\x07\x1b]777;notify;godel;home/t1: done\x07",
            "{term}"
        );
    }
    // No control character reaches the terminal, and no `;` splits a field.
    assert_eq!(
        nudge("xterm", "a\x07b\x1b]c;1;d"),
        "\x07\x1b]9;ab]c,1,d\x07"
    );
    assert_eq!(nudge("foot", "x;y"), "\x07\x1b]777;notify;godel;x,y\x07");
    // At most 100 characters of it.
    let long = "\u{2713}".repeat(150);
    let sent = nudge("xterm", &long);
    assert_eq!(sent, format!("\x07\x1b]9;{}\x07", "\u{2713}".repeat(100)));
}
