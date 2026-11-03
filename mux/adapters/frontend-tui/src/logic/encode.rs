//! Keys and pastes as the bytes xterm sends for them
//! (<https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>).

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use vt100::{MouseProtocolEncoding, MouseProtocolMode};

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

/// The button number of a report, before modifiers, and whether it reports a
/// press rather than a release.
fn mouse_button(kind: MouseEventKind) -> Option<(u8, bool)> {
    let number = |button| match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    match kind {
        MouseEventKind::Down(button) => Some((number(button), true)),
        MouseEventKind::Up(button) => Some((number(button), false)),
        MouseEventKind::Drag(button) => Some((number(button) + 32, true)),
        MouseEventKind::ScrollUp => Some((64, true)),
        MouseEventKind::ScrollDown => Some((65, true)),
        _ => None,
    }
}

/// Whether a process in mouse mode `mode` asked for reports of this kind.
pub fn asks_for(mode: MouseProtocolMode, kind: MouseEventKind) -> bool {
    // The oldest mode reports a button alone: no wheel, and no modifier.
    let oldest = mode == MouseProtocolMode::Press;
    match kind {
        MouseEventKind::Down(_) => mode != MouseProtocolMode::None,
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
            mode != MouseProtocolMode::None && !oldest
        }
        MouseEventKind::Up(_) => matches!(
            mode,
            MouseProtocolMode::PressRelease
                | MouseProtocolMode::ButtonMotion
                | MouseProtocolMode::AnyMotion
        ),
        MouseEventKind::Drag(_) => matches!(
            mode,
            MouseProtocolMode::ButtonMotion | MouseProtocolMode::AnyMotion
        ),
        _ => false,
    }
}

/// The bytes that report `mouse` at (`row`, `col`) of a process's screen, from
/// 0, in the protocol it asked for; none when it did not ask for this kind of
/// report, or the older forms cannot say where.
pub fn encode_mouse(
    mouse: &MouseEvent,
    (row, col): (u16, u16),
    mode: MouseProtocolMode,
    encoding: MouseProtocolEncoding,
) -> Option<Vec<u8>> {
    if !asks_for(mode, mouse.kind) {
        return None;
    }
    let oldest = mode == MouseProtocolMode::Press;
    let (button, pressed) = mouse_button(mouse.kind)?;
    let held = |modifier| !oldest && mouse.modifiers.contains(modifier);
    let mods = 4 * u8::from(held(KeyModifiers::SHIFT))
        + 8 * u8::from(held(KeyModifiers::ALT))
        + 16 * u8::from(held(KeyModifiers::CONTROL));
    let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);
    if encoding == MouseProtocolEncoding::Sgr {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{};{x};{y}{end}", button + mods).into_bytes());
    }
    // The older forms cannot say which button came up.
    let code = u32::from(if pressed { button } else { 3 } + mods) + 32;
    let values = [code, x + 32, y + 32];
    let mut out = b"\x1b[M".to_vec();
    for value in values {
        if encoding == MouseProtocolEncoding::Utf8 {
            out.extend(char::from_u32(value)?.to_string().into_bytes());
        } else {
            out.push(u8::try_from(value).ok()?);
        }
    }
    Some(out)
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
