//! A terminal's keyboard flags, as the kitty keyboard protocol defines them:
//! one stack for the main screen and one for the alternate, changed by the
//! process and replayed to a late viewer.
//! <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>

use std::collections::VecDeque;

use crate::ports::Csi;

/// The most entries a stack keeps; the protocol names no number.
const DEPTH: usize = 16;

/// The flags the protocol defines.
const KNOWN: u16 = 0b11111;

/// One screen's flags: those in force, and those a pop goes back to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stack {
    current: u16,
    below: VecDeque<u16>,
}

impl Stack {
    fn push(&mut self, flags: u16) {
        if self.below.len() + 1 == DEPTH {
            self.below.pop_front();
        }
        self.below.push_back(self.current);
        self.current = flags;
    }

    /// Takes `count` entries off; past the last the flags are reset.
    fn pop(&mut self, count: u16) {
        for _ in 0..count.min(DEPTH as u16) {
            self.current = self.below.pop_back().unwrap_or(0);
        }
    }

    /// Changes the flags in force; a mode the protocol does not name
    /// changes nothing.
    fn set(&mut self, flags: u16, mode: u16) {
        self.current = match mode {
            1 => flags,
            2 => self.current | flags,
            3 => self.current & !flags,
            _ => self.current,
        };
    }

    /// Bytes that build this stack on a terminal with none.
    fn replay(&self) -> Vec<u8> {
        let mut entries = self.below.iter().chain([&self.current]);
        let bottom = entries.next().copied().unwrap_or(0);
        let mut bytes = format!("\x1b[={bottom}u").into_bytes();
        for flags in entries {
            bytes.extend(format!("\x1b[>{flags}u").bytes());
        }
        bytes
    }

    fn is_blank(&self) -> bool {
        *self == Stack::default()
    }
}

/// The two stacks of one terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Keys {
    main: Stack,
    alternate: Stack,
}

impl Keys {
    fn stack(&mut self, alternate: bool) -> &mut Stack {
        match alternate {
            true => &mut self.alternate,
            false => &mut self.main,
        }
    }

    /// Applies `csi`, seen on the main or the alternate screen, if it
    /// changes the flags; anything else changes nothing. A pop count or a
    /// mode of 0 is read as one left out.
    pub(crate) fn apply(&mut self, csi: &Csi, alternate: bool) {
        let stack = self.stack(alternate);
        match (csi.intermediate, csi.last) {
            (Some(b'>'), 'u') => stack.push(csi.first & KNOWN),
            (Some(b'<'), 'u') => stack.pop(csi.first.max(1)),
            (Some(b'='), 'u') => stack.set(csi.first & KNOWN, csi.second.max(1)),
            _ => {}
        }
    }

    /// Bytes that give a terminal with none these stacks, leaving it on its
    /// main screen, sent ahead of what redraws the screen. None while both
    /// stacks are as they began, so a process that sets no flags changes
    /// nothing.
    pub(crate) fn replay(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if !self.main.is_blank() {
            bytes.extend(self.main.replay());
        }
        if !self.alternate.is_blank() {
            bytes.extend(b"\x1b[?1049h");
            bytes.extend(self.alternate.replay());
            bytes.extend(b"\x1b[?1049l");
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Keys {
        /// The flags in force on the main or the alternate screen.
        fn flags(&self, alternate: bool) -> u16 {
            match alternate {
                true => self.alternate.current,
                false => self.main.current,
            }
        }
    }

    fn csi(intermediate: u8, first: u16, second: u16) -> Csi {
        Csi {
            intermediate: Some(intermediate),
            first,
            second,
            last: 'u',
        }
    }

    fn push(flags: u16) -> Csi {
        csi(b'>', flags, 0)
    }

    fn pop(count: u16) -> Csi {
        csi(b'<', count, 0)
    }

    fn set(flags: u16, mode: u16) -> Csi {
        csi(b'=', flags, mode)
    }

    #[test]
    fn a_pop_goes_back_and_an_empty_stack_resets() {
        let mut keys = Keys::default();
        keys.apply(&push(1), false);
        keys.apply(&push(3), false);
        assert_eq!(keys.flags(false), 3);
        keys.apply(&pop(0), false);
        assert_eq!(keys.flags(false), 1);
        keys.apply(&pop(9), false);
        assert_eq!(keys, Keys::default());
        keys.apply(&set(5, 1), false);
        keys.apply(&pop(1), false);
        assert_eq!(keys, Keys::default());
    }

    #[test]
    fn a_set_follows_its_mode() {
        let mut keys = Keys::default();
        keys.apply(&set(0b101, 0), false);
        assert_eq!(keys.flags(false), 0b101);
        keys.apply(&set(0b010, 2), false);
        assert_eq!(keys.flags(false), 0b111);
        keys.apply(&set(0b100, 3), false);
        assert_eq!(keys.flags(false), 0b011);
        keys.apply(&set(0b001, 1), false);
        assert_eq!(keys.flags(false), 0b001);
        keys.apply(&set(0b111, 9), false);
        assert_eq!(keys.flags(false), 0b001);
    }

    #[test]
    fn each_screen_has_its_stack() {
        let mut keys = Keys::default();
        keys.apply(&push(1), false);
        keys.apply(&push(8), true);
        assert_eq!((keys.flags(false), keys.flags(true)), (1, 8));
        keys.apply(&pop(1), true);
        assert_eq!((keys.flags(false), keys.flags(true)), (1, 0));
    }

    #[test]
    fn a_full_stack_evicts_its_oldest() {
        let mut keys = Keys::default();
        for flags in 1..=20 {
            keys.apply(&push(flags & KNOWN), false);
        }
        assert_eq!(keys.main.below.len(), DEPTH - 1);
        keys.apply(&pop(DEPTH as u16 - 1), false);
        assert_eq!(keys.flags(false), 5);
        keys.apply(&pop(1), false);
        assert_eq!(keys.flags(false), 0);
    }

    #[test]
    fn only_known_flags_are_kept() {
        let mut keys = Keys::default();
        keys.apply(&push(0b111111), false);
        assert_eq!(keys.flags(false), 0b11111);
        keys.apply(&set(0b111111, 1), true);
        assert_eq!(keys.flags(true), 0b11111);
    }

    #[test]
    fn a_huge_pop_empties_a_full_stack() {
        let mut keys = Keys::default();
        for flags in 1..=DEPTH as u16 {
            keys.apply(&push(flags & KNOWN), false);
        }
        keys.apply(&pop(u16::MAX), false);
        assert_eq!(keys, Keys::default());
    }

    #[test]
    fn other_sequences_change_nothing() {
        let mut keys = Keys::default();
        keys.apply(
            &Csi {
                intermediate: None,
                first: 0,
                second: 0,
                last: 'u',
            },
            false,
        );
        keys.apply(&csi(b'?', 0, 0), false);
        assert_eq!(keys, Keys::default());
    }

    #[test]
    fn a_replay_is_empty_until_a_flag_changes() {
        assert!(Keys::default().replay().is_empty());
    }

    #[test]
    fn a_replay_builds_both_stacks() {
        let mut keys = Keys::default();
        keys.apply(&push(1), false);
        keys.apply(&push(5), false);
        keys.apply(&set(2, 1), true);
        assert_eq!(
            keys.replay(),
            b"\x1b[=0u\x1b[>1u\x1b[>5u\x1b[?1049h\x1b[=2u\x1b[?1049l"
        );
    }

    /// What `replay` builds on a terminal with none: its bytes read back
    /// by these rules.
    fn replayed(bytes: &[u8]) -> Keys {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let (mut keys, mut alternate) = (Keys::default(), false);
        for sequence in text.split('\x1b').filter(|s| !s.is_empty()) {
            match sequence {
                "[?1049h" => alternate = true,
                "[?1049l" => alternate = false,
                _ => {
                    let intermediate = sequence.as_bytes()[1];
                    let first = sequence[2..sequence.len() - 1].parse().unwrap();
                    keys.apply(&csi(intermediate, first, 0), alternate);
                }
            }
        }
        keys
    }

    #[test]
    fn a_replay_gives_back_full_stacks() {
        let mut keys = Keys::default();
        for flags in 1..=20 {
            keys.apply(&push(flags & KNOWN), false);
            keys.apply(&push((flags + 7) & KNOWN), true);
        }
        let replay = keys.replay();
        assert_eq!(replayed(&replay), keys);
        // The most a replay adds to a line of wire.
        assert!(replay.len() <= 2 * DEPTH * 6 + 16, "{}", replay.len());
    }
}
