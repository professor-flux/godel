//! The `Screen` port of workspaces, on `vt100`.

use std::collections::VecDeque;

use workspaces::Size;
use workspaces::ports::{Csi, Screen, Unhandled};

/// The most rows of history a screen copy keeps above its screen.
pub const HISTORY_ROWS: usize = 2000;

/// The most bytes that history may take, so that it and the largest screen
/// still redraw within a line.
pub const HISTORY_BYTES: usize = 2 * 1024 * 1024;

/// A screen copy kept by a `vt100` parser.
pub struct Vt100 {
    parser: vt100::Parser<Seen>,
}

impl Screen for Vt100 {
    fn new(size: Size) -> Vt100 {
        Vt100 {
            parser: vt100::Parser::new_with_callbacks(size.rows(), size.cols(), 0, Seen::default()),
        }
    }

    fn process(&mut self, bytes: &[u8]) -> Vec<Unhandled> {
        self.parser.process(bytes);
        std::mem::take(&mut self.parser.callbacks_mut().seen)
    }

    fn resize(&mut self, size: Size) {
        self.parser.set_size(size.rows(), size.cols());
    }

    fn redraw(&self) -> Vec<u8> {
        let screen = self.parser.screen();
        let mut bytes = Vec::new();
        let history = &self.parser.callbacks().history;
        if !history.rows.is_empty() {
            // Each row goes in from the top, and then the screen's rows are
            // pushed up past it, so that all of them end above the screen.
            for row in &history.rows {
                bytes.extend(row.as_bytes());
                bytes.extend(b"\x1b[m\r\n");
            }
            let rows = screen.size().0.get();
            let shown = history.rows.len().min(usize::from(rows) - 1);
            bytes.extend(format!("\x1b[{rows};1H").into_bytes());
            bytes.extend(std::iter::repeat_n(b'\n', shown));
        }
        if screen.alternate_screen() {
            bytes.extend(b"\x1b[?1049h");
        }
        bytes.extend(screen.state_formatted().into_bytes());
        bytes
    }
}

impl Vt100 {
    /// Each row of the screen shown, as plain text with no escape codes and
    /// its trailing spaces trimmed; a wide character is written once.
    pub fn text(&self) -> Vec<String> {
        let screen = self.parser.screen();
        let (_, cols) = screen.size();
        screen
            .rows(0, cols.get())
            .map(|row| row.trim_end().to_owned())
            .collect()
    }
}

/// Collects each sequence the parser does not handle, and each row of the
/// main screen that scrolls off its top.
#[derive(Default)]
struct Seen {
    seen: Vec<Unhandled>,
    history: History,
}

/// Rows that scrolled off the top of the main screen, oldest first, each
/// with its colours and no trailing blanks.
#[derive(Default)]
struct History {
    rows: VecDeque<String>,
    bytes: usize,
}

impl History {
    fn push(&mut self, row: String) {
        self.bytes += row.len();
        self.rows.push_back(row);
        while self.rows.len() > HISTORY_ROWS || self.bytes > HISTORY_BYTES {
            let Some(old) = self.rows.pop_front() else {
                break;
            };
            self.bytes -= old.len();
        }
    }
}

impl vt100::Callbacks for Seen {
    fn on_scroll(&mut self, contents: vt100::capture::RowContents<'_>, alternate_screen: bool) {
        if alternate_screen {
            return;
        }
        let mut row = String::new();
        let mut state = vt100::capture::BasicFormattedCaptureState::default();
        // Writing to a `String` cannot fail.
        let _ = contents.write_formatted_basic(&mut row, &mut state);
        self.history.push(row);
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let param = |at: usize| params.get(at).and_then(|p| p.first()).copied();
        let csi = Csi {
            intermediate: i1,
            first: param(0).unwrap_or(0),
            second: param(1).unwrap_or(0),
            last: c,
        };
        self.seen.push(Unhandled {
            csi,
            cursor: screen.cursor_position(),
            alternate: screen.alternate_screen(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn csi(intermediate: Option<u8>, first: u16, last: char) -> Csi {
        Csi {
            intermediate,
            first,
            second: 0,
            last,
        }
    }

    fn at(csi: Csi, cursor: (u16, u16)) -> Unhandled {
        Unhandled {
            csi,
            cursor,
            alternate: false,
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
                at(csi(None, 6, 'n'), (1, 4)),
                at(csi(Some(b'>'), 0, 'c'), (1, 4)),
                at(csi(Some(b'?'), 0, 'u'), (1, 4)),
                at(csi(None, 14, 't'), (1, 4)),
            ]
        );
        assert!(screen.process(b"plain \x1b]11;?\x07 text").is_empty());
    }

    #[test]
    fn names_the_screen_and_parameters_of_keyboard_flags() {
        let mut screen = Vt100::new(Size::default());
        let seen = screen.process(b"\x1b[>1u\x1b[?1049h\x1b[=5;2u\x1b[?1049l\x1b[<2u");
        let flags: Vec<_> = seen
            .iter()
            .map(|s| (s.csi.intermediate, s.csi.first, s.csi.second, s.alternate))
            .collect();
        assert_eq!(
            flags,
            vec![
                (Some(b'>'), 1, 0, false),
                (Some(b'='), 5, 2, true),
                (Some(b'<'), 2, 0, false),
            ]
        );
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
    fn text_is_each_row_plain_and_trimmed() {
        let size = Size::new(3, 10).unwrap();
        let mut screen = Vt100::new(size);
        screen.process(b"\x1b[31mred\x1b[0m   \r\n\x1b[2m\xe4\xb8\xad x\x1b[0m\r\n");
        assert_eq!(screen.text(), vec!["red", "\u{4e2d} x", ""]);
        screen.process(b"\x1b[?1049h\x1b[Halt");
        assert_eq!(screen.text(), vec!["alt", "", ""]);
    }

    fn history_viewer(size: Size) -> vt100::Parser {
        vt100::Parser::new(size.rows(), size.cols(), 5000)
    }

    fn lines(range: std::ops::Range<usize>) -> Vec<u8> {
        range
            .map(|n| format!("{n}\r\n"))
            .collect::<String>()
            .into_bytes()
    }

    /// The viewer's rows `at` rows back into its history.
    fn back(viewer: &mut vt100::Parser, at: usize) -> String {
        viewer.screen_mut().set_scrollback(at);
        let contents = viewer.screen().contents();
        viewer.screen_mut().set_scrollback(0);
        contents
    }

    #[test]
    fn redraw_puts_what_scrolled_off_above_the_screen() {
        let size = Size::new(3, 10).unwrap();
        let mut program = Vt100::new(size);
        program.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9");
        let mut viewer = history_viewer(size);
        viewer.process(&program.redraw());
        assert_eq!(viewer.screen().contents(), "7\n8\n9");
        assert_eq!(viewer.screen().cursor_position(), (2, 1));
        assert_eq!(viewer.screen().scrollback_len(), 6);
        assert_eq!(back(&mut viewer, 6), "1\n2\n3");
        assert_eq!(back(&mut viewer, 3), "4\n5\n6");
    }

    #[test]
    fn redraw_of_a_screen_that_never_scrolled_adds_no_history() {
        let size = Size::new(3, 10).unwrap();
        let mut program = Vt100::new(size);
        program.process(b"one\r\ntwo");
        let mut viewer = history_viewer(size);
        viewer.process(&program.redraw());
        assert_eq!(viewer.screen().scrollback_len(), 0);
        assert_eq!(viewer.screen().contents(), "one\ntwo");
    }

    #[test]
    fn history_keeps_its_colours() {
        let size = Size::new(2, 10).unwrap();
        let mut program = Vt100::new(size);
        program.process(b"\x1b[31mred\x1b[m\r\nplain\r\nlast");
        let mut viewer = history_viewer(size);
        viewer.process(&program.redraw());
        viewer.screen_mut().set_scrollback(1);
        let screen = viewer.screen();
        assert_eq!(screen.cell(0, 0).unwrap().fgcolor(), vt100::Color::Idx(1));
        assert_eq!(screen.cell(1, 0).unwrap().fgcolor(), vt100::Color::Default);
    }

    #[test]
    fn the_alternate_screen_leaves_the_main_history_alone() {
        let size = Size::new(3, 10).unwrap();
        let mut program = Vt100::new(size);
        program.process(&lines(0..5));
        program.process(b"\x1b[?1049h");
        program.process(&lines(100..110));
        let mut viewer = history_viewer(size);
        viewer.process(&program.redraw());
        assert!(viewer.screen().alternate_screen());
        viewer.process(b"\x1b[?1049l");
        assert_eq!(viewer.screen().scrollback_len(), 3);
        assert_eq!(back(&mut viewer, 3), "0\n1\n2");
    }

    #[test]
    fn history_keeps_the_latest_rows() {
        let size = Size::new(3, 10).unwrap();
        let mut program = Vt100::new(size);
        program.process(&lines(0..HISTORY_ROWS + 102));
        let mut viewer = history_viewer(size);
        viewer.process(&program.redraw());
        assert_eq!(viewer.screen().scrollback_len(), HISTORY_ROWS);
        assert_eq!(back(&mut viewer, HISTORY_ROWS).lines().next(), Some("100"));
    }

    #[test]
    fn largest_screen_and_history_fit_a_line() {
        let (rows, cols) = (workspaces::MAX_ROWS, workspaces::MAX_COLS);
        let mut screen = Vt100::new(Size::new(rows, cols).unwrap());
        // Every cell a four-byte character in styles unlike its neighbour's,
        // past the screen until history is as large as it may be.
        let past = 100;
        for i in 0..(usize::from(rows) + past) * usize::from(cols) {
            let (fg, bg) = (i % 256, (i + 128) % 256);
            let cell =
                format!("\x1b[0;1;2;3;4;5;7;9;38;2;{fg};{bg};{fg};48;2;{bg};{fg};{bg}m\u{1F600}",);
            screen.process(cell.as_bytes());
        }
        let history = &screen.parser.callbacks().history;
        assert!(history.bytes <= HISTORY_BYTES);
        assert!(history.bytes > HISTORY_BYTES / 2, "{}", history.bytes);
        let bytes = screen.redraw().len();
        let line = bytes.div_ceil(3) * 4 + 1024;
        assert!(
            line <= wire::MAX_LINE,
            "{bytes} bytes take a {line}-byte line"
        );
    }
}
