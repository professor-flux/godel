//! Keys and pastes as the bytes xterm sends for them
//! (<https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>).

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// The modes of the process behind a pane that change what a key sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modes {
    /// Application cursor keys: arrows, Home and End send `ESC O`, not `ESC [`.
    pub app_cursor: bool,
    /// Bracketed paste: a paste is wrapped in `ESC [ 200 ~` and `ESC [ 201 ~`.
    pub bracketed_paste: bool,
}

impl From<&vt100::Screen> for Modes {
    fn from(screen: &vt100::Screen) -> Self {
        Modes {
            app_cursor: screen.application_cursor(),
            bracketed_paste: screen.bracketed_paste(),
        }
    }
}

const ESC: u8 = 0x1b;
const PASTE_OPEN: &[u8] = b"\x1b[200~";
const PASTE_CLOSE: &[u8] = b"\x1b[201~";
const ANY_MODIFIER: KeyModifiers = KeyModifiers::SHIFT
    .union(KeyModifiers::ALT)
    .union(KeyModifiers::CONTROL);

/// `1 + shift + 2·alt + 4·ctrl`; 1 means no modifier.
fn modifier_param(mods: KeyModifiers) -> u8 {
    1 + u8::from(mods.contains(KeyModifiers::SHIFT))
        + 2 * u8::from(mods.contains(KeyModifiers::ALT))
        + 4 * u8::from(mods.contains(KeyModifiers::CONTROL))
}

/// `intro final` unmodified, `ESC [ 1 ; m final` with modifiers.
fn final_key(intro: &[u8], fin: u8, mods: KeyModifiers) -> Vec<u8> {
    if mods.intersects(ANY_MODIFIER) {
        format!("\x1b[1;{}{}", modifier_param(mods), char::from(fin)).into_bytes()
    } else {
        let mut out = intro.to_vec();
        out.push(fin);
        out
    }
}

/// `ESC [ n ~`, or `ESC [ n ; m ~` with modifiers.
fn tilde_key(n: u8, mods: KeyModifiers) -> Vec<u8> {
    if mods.intersects(ANY_MODIFIER) {
        format!("\x1b[{n};{}~", modifier_param(mods)).into_bytes()
    } else {
        format!("\x1b[{n}~").into_bytes()
    }
}

/// `ESC` first when Alt is held.
fn alt_prefixed(mods: KeyModifiers, mut bytes: Vec<u8>) -> Vec<u8> {
    if mods.contains(KeyModifiers::ALT) {
        bytes.insert(0, ESC);
    }
    bytes
}

/// The bytes a key press sends to the process, or `None` for a key xterm
/// sends nothing for (a release, a lock key, a function key past F12).
pub fn encode_key(key: &KeyEvent, modes: Modes) -> Option<Vec<u8>> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let mods = key.modifiers;
    let cursor_intro: &[u8] = if modes.app_cursor { b"\x1bO" } else { b"\x1b[" };
    let cursor = |fin: u8| final_key(cursor_intro, fin, mods);
    Some(match key.code {
        KeyCode::Char(c) => {
            let ctrl = mods.contains(KeyModifiers::CONTROL);
            let bytes = match c {
                ' ' if ctrl => vec![0x00],
                // `@ [ \ ] ^ _` and letters, as their control bytes.
                '@' | '[' | '\\' | ']' | '^' | '_' | 'a'..='z' | 'A'..='Z' if ctrl => {
                    vec![(c as u8) & 0x1f]
                }
                // Ctrl-4 to Ctrl-7, as xterm sends them and crossterm may
                // report Ctrl with `\ ] ^ _`.
                '4'..='7' if ctrl => vec![c as u8 - b'4' + 0x1c],
                // Ctrl-2 as NUL, Ctrl-3 as ESC, Ctrl-8 and Ctrl-? as DEL.
                '2' if ctrl => vec![0x00],
                '3' if ctrl => vec![ESC],
                '8' | '?' if ctrl => vec![0x7f],
                _ => c.to_string().into_bytes(),
            };
            alt_prefixed(mods, bytes)
        }
        KeyCode::Enter => alt_prefixed(mods, b"\r".to_vec()),
        KeyCode::Tab => alt_prefixed(mods, b"\t".to_vec()),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => alt_prefixed(mods, vec![0x7f]),
        KeyCode::Esc => alt_prefixed(mods, vec![ESC]),
        KeyCode::Up => cursor(b'A'),
        KeyCode::Down => cursor(b'B'),
        KeyCode::Right => cursor(b'C'),
        KeyCode::Left => cursor(b'D'),
        KeyCode::Home => cursor(b'H'),
        KeyCode::End => cursor(b'F'),
        KeyCode::Insert => tilde_key(2, mods),
        KeyCode::Delete => tilde_key(3, mods),
        KeyCode::PageUp => tilde_key(5, mods),
        KeyCode::PageDown => tilde_key(6, mods),
        KeyCode::F(n @ 1..=4) => final_key(b"\x1bO", b'O' + n, mods),
        KeyCode::F(n @ 5..=12) => {
            tilde_key([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)], mods)
        }
        _ => return None,
    })
}

/// A paste as bytes: every `ESC [ 201 ~` removed from the text, so the text
/// cannot close its own bracket; wrapped in the bracket when the process asked.
pub fn encode_paste(text: &str, modes: Modes) -> Vec<u8> {
    let mut body = text.as_bytes().to_vec();
    // Removing one occurrence can join its neighbours into another: repeat.
    while let Some(at) = body
        .windows(PASTE_CLOSE.len())
        .position(|w| w == PASTE_CLOSE)
    {
        body.drain(at..at + PASTE_CLOSE.len());
    }
    if !modes.bracketed_paste {
        return body;
    }
    let mut out = Vec::with_capacity(body.len() + PASTE_OPEN.len() + PASTE_CLOSE.len());
    out.extend_from_slice(PASTE_OPEN);
    out.extend_from_slice(&body);
    out.extend_from_slice(PASTE_CLOSE);
    out
}
