//! Giving the user's terminal back: one guard undoes every mode the frontend
//! sets, on drop, and a panic hook does the same before the panic prints,
//! while the frontend runs.

use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::sync::Arc;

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

/// The terminal's modes, set while the guard lives and undone when it drops.
pub struct Restore<W: Write> {
    out: W,
}

impl<W: Write> Restore<W> {
    /// Writes the alternate screen, bracketed paste on and alternate scroll
    /// off to `out`; dropping the guard writes what undoes them.
    pub fn enter(out: W) -> io::Result<Restore<W>> {
        // The guard first, so a write that fails still gives back what was set.
        let mut guard = Restore { out };
        execute!(guard.out, EnterAlternateScreen, EnableBracketedPaste)?;
        guard.out.write_all(NO_ALTERNATE_SCROLL)?;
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

/// A synchronized update a frame left open ended, alternate scroll on,
/// bracketed paste off, the main screen, the cursor shown, raw mode off; raw
/// mode is left alone when it was never turned on. Each is tried though one
/// before it failed; the first error is returned.
fn give_back(out: &mut impl Write) -> io::Result<()> {
    let sync = execute!(out, EndSynchronizedUpdate);
    let scroll = out.write_all(ALTERNATE_SCROLL);
    let modes = execute!(out, DisableBracketedPaste, LeaveAlternateScreen, Show);
    let raw = terminal::disable_raw_mode();
    sync.and(scroll).and(modes).and(raw)
}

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
