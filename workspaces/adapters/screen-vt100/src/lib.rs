//! The `Screen` port of workspaces, on `vt100`.

use workspaces::Size;
use workspaces::ports::{Csi, Screen};

/// A screen copy kept by a `vt100` parser.
pub struct Vt100 {
    parser: vt100::Parser<Unhandled>,
}

impl Screen for Vt100 {
    fn new(size: Size) -> Vt100 {
        Vt100 {
            parser: vt100::Parser::new_with_callbacks(
                size.rows(),
                size.cols(),
                0,
                Unhandled::default(),
            ),
        }
    }

    fn process(&mut self, bytes: &[u8]) -> Vec<(Csi, (u16, u16))> {
        self.parser.process(bytes);
        std::mem::take(&mut self.parser.callbacks_mut().seen)
    }

    fn resize(&mut self, size: Size) {
        self.parser.set_size(size.rows(), size.cols());
    }

    fn redraw(&self) -> Vec<u8> {
        let screen = self.parser.screen();
        let mut bytes = Vec::new();
        if screen.alternate_screen() {
            bytes.extend(b"\x1b[?1049h");
        }
        bytes.extend(screen.state_formatted().into_bytes());
        bytes
    }
}

/// Collects each sequence the parser does not handle.
#[derive(Default)]
struct Unhandled {
    seen: Vec<(Csi, (u16, u16))>,
}

impl vt100::Callbacks for Unhandled {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let csi = Csi {
            intermediate: i1,
            first,
            last: c,
        };
        self.seen.push((csi, screen.cursor_position()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn csi(intermediate: Option<u8>, first: u16, last: char) -> Csi {
        Csi {
            intermediate,
            first,
            last,
        }
    }

    fn viewer(size: Size) -> vt100::Parser {
        vt100::Parser::new(size.rows(), size.cols(), 0)
    }

    #[test]
    fn names_each_unhandled_sequence_with_the_cursor() {
        let mut screen = Vt100::new(Size::default());
        let seen = screen.process(b"ab\r\n\x1b[3Cx\x1b[6n\x1b[>c\x1b[?u\x1b[14t");
        assert_eq!(
            seen,
            vec![
                (csi(None, 6, 'n'), (1, 4)),
                (csi(Some(b'>'), 0, 'c'), (1, 4)),
                (csi(Some(b'?'), 0, 'u'), (1, 4)),
                (csi(None, 14, 't'), (1, 4)),
            ]
        );
        assert!(screen.process(b"plain \x1b]11;?\x07 text").is_empty());
    }

    #[test]
    fn redraw_restores_screen_cursor_and_modes() {
        let mut program = Vt100::new(Size::default());
        program.process(b"main\x1b[?1049h\x1b[?2004h\x1b[?1h\x1b[?25l\x1b[5;10Halt");
        let mut viewer = viewer(Size::default());
        viewer.process(&program.redraw());
        let screen = viewer.screen();
        assert!(screen.alternate_screen());
        assert!(screen.bracketed_paste());
        assert!(screen.application_cursor());
        assert!(screen.hide_cursor());
        assert_eq!(screen.cursor_position(), (4, 12));
        assert_eq!(screen.contents().trim(), "alt");
    }

    #[test]
    fn resize_changes_what_is_redrawn() {
        let size = Size::new(10, 20).unwrap();
        let mut screen = Vt100::new(Size::default());
        screen.resize(size);
        screen.process(b"\x1b[10;1Hlast");
        let mut viewer = viewer(size);
        viewer.process(&screen.redraw());
        assert_eq!(viewer.screen().contents().trim(), "last");
        assert_eq!(viewer.screen().cursor_position(), (9, 4));
    }

    #[test]
    fn largest_screen_fits_a_line() {
        let (rows, cols) = (workspaces::MAX_ROWS, workspaces::MAX_COLS);
        let mut screen = Vt100::new(Size::new(rows, cols).unwrap());
        // Every cell a four-byte character in styles unlike its neighbour's.
        for i in 0..usize::from(rows) * usize::from(cols) {
            let (fg, bg) = (i % 256, (i + 128) % 256);
            let cell =
                format!("\x1b[0;1;2;3;4;5;7;9;38;2;{fg};{bg};{fg};48;2;{bg};{fg};{bg}m\u{1F600}",);
            screen.process(cell.as_bytes());
        }
        let bytes = screen.redraw().len();
        let line = bytes.div_ceil(3) * 4 + 1024;
        assert!(
            line <= wire::MAX_LINE,
            "{bytes} bytes take a {line}-byte line"
        );
    }
}
