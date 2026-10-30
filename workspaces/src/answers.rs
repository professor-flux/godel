//! The terminal's answers to the questions a process asks it.

use crate::ports::Csi;

/// The answer to one question, if it is one the terminal knows: the device
/// attributes, the cursor position, and its version. The keyboard flags'
/// question goes unanswered, so a process does not expect keys in a form no
/// viewer sends.
pub(crate) fn answer(csi: &Csi, (row, col): (u16, u16)) -> Option<Vec<u8>> {
    let answer = match (csi.intermediate, csi.last, csi.first) {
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

    fn csi(intermediate: Option<u8>, first: u16, last: char) -> Csi {
        Csi {
            intermediate,
            first,
            second: 0,
            last,
        }
    }

    #[test]
    fn answers_what_it_knows() {
        let at = (0, 0);
        assert_eq!(answer(&csi(None, 0, 'c'), at).unwrap(), b"\x1b[?62;22c");
        assert_eq!(
            answer(&csi(Some(b'>'), 0, 'c'), at).unwrap(),
            b"\x1b[>1;10;0c"
        );
        assert_eq!(answer(&csi(None, 6, 'n'), (1, 4)).unwrap(), b"\x1b[2;5R");
        assert_eq!(
            answer(&csi(Some(b'>'), 0, 'q'), at).unwrap(),
            b"\x1bP>|godel\x1b\\"
        );
    }

    #[test]
    fn leaves_the_rest_unanswered() {
        let at = (0, 0);
        assert!(answer(&csi(None, 5, 'n'), at).is_none());
        assert!(answer(&csi(Some(b'?'), 0, 'u'), at).is_none());
        assert!(answer(&csi(None, 14, 't'), at).is_none());
    }
}
