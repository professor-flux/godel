//! The terminal's answers to the questions a program asks it.

/// Collects the answers to the questions in the bytes the screen copy reads.
#[derive(Debug, Default)]
pub(crate) struct Answers {
    pub(crate) pending: Vec<u8>,
}

impl vt100::Callbacks for Answers {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if let Some(answer) = answer(i1, params, c, screen.cursor_position()) {
            self.pending.extend(answer);
        }
    }
}

/// The answer to one question, if it is one the terminal knows: the device
/// attributes, the cursor position, and its version.
pub(crate) fn answer(
    intermediate: Option<u8>,
    params: &[&[u16]],
    c: char,
    (row, col): (u16, u16),
) -> Option<Vec<u8>> {
    let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
    let answer = match (intermediate, c, first) {
        (None, 'c', 0) => b"\x1b[?62;22c".to_vec(),
        (Some(b'>'), 'c', 0) => b"\x1b[>1;10;0c".to_vec(),
        (None, 'n', 6) => format!("\x1b[{};{}R", row + 1, col + 1).into_bytes(),
        (Some(b'>'), 'q', 0) => b"\x1bP>|godel\x1b\\".to_vec(),
        _ => return None,
    };
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(bytes: &[u8]) -> Vec<u8> {
        let mut parser = vt100::Parser::new_with_callbacks(
            std::num::NonZeroU16::MIN.saturating_add(23),
            std::num::NonZeroU16::MIN.saturating_add(79),
            0,
            Answers::default(),
        );
        parser.process(bytes);
        std::mem::take(&mut parser.callbacks_mut().pending)
    }

    #[test]
    fn answers_what_it_knows() {
        assert_eq!(asked(b"\x1b[c"), b"\x1b[?62;22c");
        assert_eq!(asked(b"\x1b[0c"), b"\x1b[?62;22c");
        assert_eq!(asked(b"\x1b[>c"), b"\x1b[>1;10;0c");
        assert_eq!(asked(b"ab\r\n\x1b[3Cx\x1b[6n"), b"\x1b[2;5R");
        assert_eq!(asked(b"\x1b[>q"), b"\x1bP>|godel\x1b\\");
    }

    #[test]
    fn leaves_the_rest_unanswered() {
        assert!(asked(b"\x1b[5n\x1b[?u\x1b]11;?\x07\x1b[14t").is_empty());
    }
}
