//! Giving the user's terminal back: one guard undoes every mode the frontend
//! sets, on drop, and a panic hook does the same before the panic prints,
//! while the frontend runs.

use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crossterm::cursor::Show;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use crossterm::terminal::{
    self, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
};

/// `CSI ? 1007 l`: alternate scroll off, so the wheel is not sent as arrow keys.
const NO_ALTERNATE_SCROLL: &[u8] = b"\x1b[?1007l";
/// `CSI ? 1007 h`: alternate scroll on, as most terminals start.
const ALTERNATE_SCROLL: &[u8] = b"\x1b[?1007h";
/// `CSI ? 1002 h` and `CSI ? 1006 h`: presses, releases and drags, not bare
/// motion, in the form that has no limit on columns.
const MOUSE: &[u8] = b"\x1b[?1002h\x1b[?1006h";
/// What undoes [`MOUSE`].
const NO_MOUSE: &[u8] = b"\x1b[?1006l\x1b[?1002l";

/// The terminal's modes, set while the guard lives and undone when it drops.
pub struct Restore<W: Write> {
    out: W,
}

impl<W: Write> Restore<W> {
    /// Writes the alternate screen, bracketed paste on, alternate scroll off
    /// and mouse reports on to `out`; dropping the guard writes what undoes them.
    pub fn enter(out: W) -> io::Result<Restore<W>> {
        // The guard first, so a write that fails still gives back what was set.
        let mut guard = Restore { out };
        execute!(guard.out, EnterAlternateScreen, EnableBracketedPaste)?;
        guard.out.write_all(NO_ALTERNATE_SCROLL)?;
        guard.out.write_all(MOUSE)?;
        guard.out.flush()?;
        Ok(guard)
    }

    /// Turns raw mode on, until the guard drops. It takes the terminal the
    /// process runs in, so it fails where there is none.
    pub fn raw(&mut self) -> io::Result<()> {
        terminal::enable_raw_mode()
    }
}

impl<W: Write> Drop for Restore<W> {
    fn drop(&mut self) {
        let _ = give_back(&mut self.out);
    }
}

/// A synchronized update a frame left open ended, mouse reports off, alternate scroll on,
/// bracketed paste off, the main screen, the cursor shown, raw mode off; raw
/// mode is left alone when it was never turned on. Each is tried though one
/// before it failed; the first error is returned.
fn give_back(out: &mut impl Write) -> io::Result<()> {
    let sync = execute!(out, EndSynchronizedUpdate);
    let mouse = out.write_all(NO_MOUSE);
    let scroll = out.write_all(ALTERNATE_SCROLL);
    let modes = execute!(out, DisableBracketedPaste, LeaveAlternateScreen, Show);
    let raw = terminal::disable_raw_mode();
    sync.and(mouse).and(scroll).and(modes).and(raw)
}

/// Asks the terminal to put `text` on the clipboard, by `OSC 52`.
pub fn copy(out: &mut impl Write, text: &str) -> io::Result<()> {
    write!(out, "\x1b]52;c;{}\x07", STANDARD.encode(text))?;
    out.flush()
}

/// Rings the terminal's bell and asks it to show `text` as one notification:
/// by `OSC 777 ; notify` on a terminal whose `term`, its `TERM`, starts with
/// `rxvt` or `foot`, and by `OSC 9` on any other, each `BEL`-ended. No control
/// character of `text` is sent, each `;` is sent as `,`, so no terminal reads
/// a part of it as a field, and at most `NOTIFY_CHARS` characters of it.
pub fn notify(out: &mut impl Write, term: &str, text: &str) -> io::Result<()> {
    let text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| if c == ';' { ',' } else { c })
        .take(NOTIFY_CHARS)
        .collect();
    if ["rxvt", "foot"].iter().any(|t| term.starts_with(t)) {
        write!(out, "\x07\x1b]777;notify;godel;{text}\x07")?;
    } else {
        write!(out, "\x07\x1b]9;{text}\x07")?;
    }
    out.flush()
}

/// The most characters of a notification's text sent.
pub const NOTIFY_CHARS: usize = 100;

/// The hook a panic runs before the frontend's.
type Printing = Arc<dyn Fn(&PanicHookInfo<'_>) + Send + Sync + 'static>;

/// While it lives, a panic gives the terminal back before the hook it found
/// prints the panic; dropping it puts that hook back.
pub struct PanicHook {
    printing: Printing,
}

impl Drop for PanicHook {
    fn drop(&mut self) {
        // The hook cannot be set while a panic unwinds; the process is ending.
        if std::thread::panicking() {
            return;
        }
        let printing = Arc::clone(&self.printing);
        std::panic::set_hook(Box::new(move |info| printing(info)));
    }
}

/// Gives the terminal back on stdout before the panic hook already installed
/// prints the panic, so its message reaches the user's main screen, until the
/// guard it returns drops.
pub fn install_panic_hook() -> PanicHook {
    install_panic_hook_writing(io::stdout)
}

/// [`install_panic_hook`], giving back on the writer `out` makes; tests pass
/// one they read.
#[doc(hidden)]
pub fn install_panic_hook_writing<W: Write>(
    out: impl Fn() -> W + Send + Sync + 'static,
) -> PanicHook {
    let printing: Printing = Arc::from(std::panic::take_hook());
    let before = Arc::clone(&printing);
    std::panic::set_hook(Box::new(move |info| {
        let _ = give_back(&mut out());
        before(info);
    }));
    PanicHook { printing }
}
