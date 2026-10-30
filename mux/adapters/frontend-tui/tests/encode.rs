//! The key encoder against xterm's table.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use mux_frontend_tui::{Modes, encode_key, encode_paste};
use proptest::prelude::*;

const PLAIN: Modes = Modes {
    app_cursor: false,
    bracketed_paste: false,
};
const APP: Modes = Modes {
    app_cursor: true,
    bracketed_paste: false,
};
const BRACKET: Modes = Modes {
    app_cursor: false,
    bracketed_paste: true,
};
const NONE: KeyModifiers = KeyModifiers::NONE;

fn enc(code: KeyCode, mods: KeyModifiers, modes: Modes) -> Option<Vec<u8>> {
    encode_key(&KeyEvent::new(code, mods), modes)
}

#[test]
fn keys_follow_the_processs_modes() {
    for (code, plain, app) in [
        (KeyCode::Up, &b"\x1b[A"[..], &b"\x1bOA"[..]),
        (KeyCode::Down, b"\x1b[B", b"\x1bOB"),
        (KeyCode::Right, b"\x1b[C", b"\x1bOC"),
        (KeyCode::Left, b"\x1b[D", b"\x1bOD"),
        (KeyCode::Home, b"\x1b[H", b"\x1bOH"),
        (KeyCode::End, b"\x1b[F", b"\x1bOF"),
    ] {
        assert_eq!(enc(code, NONE, PLAIN).as_deref(), Some(plain));
        assert_eq!(enc(code, NONE, APP).as_deref(), Some(app));
    }
    for modes in [PLAIN, APP] {
        let up = |m| enc(KeyCode::Up, m, modes);
        assert_eq!(
            up(KeyModifiers::CONTROL).as_deref(),
            Some(&b"\x1b[1;5A"[..])
        );
        assert_eq!(up(KeyModifiers::SHIFT).as_deref(), Some(&b"\x1b[1;2A"[..]));
        assert_eq!(up(KeyModifiers::ALT).as_deref(), Some(&b"\x1b[1;3A"[..]));
        let all = KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL;
        assert_eq!(up(all).as_deref(), Some(&b"\x1b[1;8A"[..]));
        assert_eq!(
            enc(KeyCode::End, KeyModifiers::CONTROL, modes).as_deref(),
            Some(&b"\x1b[1;5F"[..])
        );
    }
}

/// xterm sends Ctrl with `@ [ \ ] ^ _` as the control bytes NUL to US,
/// Ctrl-4 to Ctrl-7 as the last four, the form crossterm may report them in,
/// Ctrl-2 as NUL, Ctrl-3 as ESC, and Ctrl-8 and Ctrl-? as DEL.
#[test]
fn ctrl_punctuation_sends_its_control_byte() {
    let ctrl = KeyModifiers::CONTROL;
    for (c, byte) in [
        ('@', 0x00),
        ('[', 0x1b),
        ('\\', 0x1c),
        (']', 0x1d),
        ('^', 0x1e),
        ('_', 0x1f),
        ('4', 0x1c),
        ('5', 0x1d),
        ('6', 0x1e),
        ('7', 0x1f),
        ('2', 0x00),
        ('3', 0x1b),
        ('8', 0x7f),
        ('?', 0x7f),
    ] {
        assert_eq!(
            enc(KeyCode::Char(c), ctrl, PLAIN),
            Some(vec![byte]),
            "Ctrl-{c}"
        );
    }
    assert_eq!(
        enc(KeyCode::Char('\\'), ctrl | KeyModifiers::ALT, PLAIN),
        Some(vec![0x1b, 0x1c])
    );
}

#[test]
fn plain_keys() {
    assert_eq!(enc(KeyCode::Char('a'), NONE, PLAIN), Some(b"a".to_vec()));
    assert_eq!(
        enc(KeyCode::Char('é'), NONE, PLAIN),
        Some("é".as_bytes().to_vec())
    );
    assert_eq!(
        enc(KeyCode::Char('A'), KeyModifiers::SHIFT, PLAIN),
        Some(b"A".to_vec())
    );
    assert_eq!(
        enc(KeyCode::Char('a'), KeyModifiers::ALT, PLAIN),
        Some(b"\x1ba".to_vec())
    );
    assert_eq!(
        enc(KeyCode::Char('c'), KeyModifiers::CONTROL, PLAIN),
        Some(vec![0x03])
    );
    assert_eq!(
        enc(KeyCode::Char('C'), KeyModifiers::CONTROL, PLAIN),
        Some(vec![0x03])
    );
    assert_eq!(
        enc(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            PLAIN
        ),
        Some(b"\x1b\x03".to_vec())
    );
    assert_eq!(
        enc(KeyCode::Char(' '), KeyModifiers::CONTROL, PLAIN),
        Some(vec![0x00])
    );
    assert_eq!(enc(KeyCode::Enter, NONE, PLAIN), Some(b"\r".to_vec()));
    assert_eq!(enc(KeyCode::Tab, NONE, PLAIN), Some(b"\t".to_vec()));
    assert_eq!(
        enc(KeyCode::BackTab, KeyModifiers::SHIFT, PLAIN),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(enc(KeyCode::Backspace, NONE, PLAIN), Some(vec![0x7f]));
    assert_eq!(enc(KeyCode::Esc, NONE, PLAIN), Some(vec![0x1b]));
}

#[test]
fn nothing_is_sent_for_keys_xterm_is_silent_on() {
    assert_eq!(enc(KeyCode::Null, NONE, PLAIN), None);
    assert_eq!(enc(KeyCode::F(13), NONE, PLAIN), None);
    let release = KeyEvent {
        kind: KeyEventKind::Release,
        state: KeyEventState::NONE,
        ..KeyEvent::new(KeyCode::Char('a'), NONE)
    };
    assert_eq!(encode_key(&release, PLAIN), None);
}

#[test]
fn function_keys() {
    let f = |n| enc(KeyCode::F(n), NONE, PLAIN);
    for (n, s) in [(1, "P"), (2, "Q"), (3, "R"), (4, "S")] {
        assert_eq!(f(n), Some(format!("\x1bO{s}").into_bytes()));
    }
    for (n, c) in [
        (5, 15),
        (6, 17),
        (7, 18),
        (8, 19),
        (9, 20),
        (10, 21),
        (11, 23),
        (12, 24),
    ] {
        assert_eq!(f(n), Some(format!("\x1b[{c}~").into_bytes()));
    }
    assert_eq!(
        enc(KeyCode::F(1), KeyModifiers::CONTROL, PLAIN),
        Some(b"\x1b[1;5P".to_vec())
    );
    assert_eq!(
        enc(KeyCode::F(5), KeyModifiers::SHIFT, PLAIN),
        Some(b"\x1b[15;2~".to_vec())
    );
}

#[test]
fn edit_keys() {
    for (code, n) in [
        (KeyCode::Insert, 2),
        (KeyCode::Delete, 3),
        (KeyCode::PageUp, 5),
        (KeyCode::PageDown, 6),
    ] {
        assert_eq!(
            enc(code, NONE, PLAIN),
            Some(format!("\x1b[{n}~").into_bytes())
        );
        assert_eq!(
            enc(code, NONE, APP),
            Some(format!("\x1b[{n}~").into_bytes())
        );
        assert_eq!(
            enc(code, KeyModifiers::CONTROL, PLAIN),
            Some(format!("\x1b[{n};5~").into_bytes())
        );
    }
}

#[test]
fn paste_without_brackets_is_verbatim() {
    assert_eq!(encode_paste("a\nb", PLAIN), b"a\nb".to_vec());
}

#[test]
fn paste_cannot_close_its_bracket() {
    assert_eq!(
        encode_paste("a\x1b[201~b", BRACKET),
        b"\x1b[200~ab\x1b[201~".to_vec()
    );
}

#[test]
fn paste_keeps_nul_inside_the_bracket() {
    assert_eq!(
        encode_paste("x\0y", BRACKET),
        b"\x1b[200~x\0y\x1b[201~".to_vec()
    );
}

proptest! {
    #[test]
    fn a_paste_closes_its_bracket_only_at_its_end(text in ".*", glue in "[\\x1b\\[0-9~]{0,12}") {
        // Includes a close nested in another, whose removal would rejoin the rest.
        let text = format!("{text}\x1b[201~{glue}\x1b[2\x1b[201~01~");
        let out = encode_paste(&text, BRACKET);
        let close = b"\x1b[201~";
        let hits = out.windows(close.len()).filter(|w| w == close).count();
        prop_assert_eq!(hits, 1);
        prop_assert!(out.ends_with(close));
    }
}
