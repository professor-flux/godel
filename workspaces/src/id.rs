//! Ids: the last segment of every node workspaces makes, drawn at random
//! from the `ids` port.

use wire::Segment;

/// How many characters an id has.
pub(crate) const LENGTH: usize = 8;

/// The characters an id is made of.
const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// The bytes below it map onto the alphabet evenly: 252 is 7 × 36.
const EVEN: u8 = 252;

/// The id `bytes` make, taking each byte below [`EVEN`] in turn as one
/// character, or none if fewer than [`LENGTH`] are; no character is likelier
/// than another.
pub(crate) fn of(bytes: &[u8]) -> Option<Segment> {
    let id: String = bytes
        .iter()
        .filter(|b| **b < EVEN)
        .take(LENGTH)
        .map(|b| char::from(ALPHABET[usize::from(*b % 36)]))
        .collect();
    if id.len() < LENGTH {
        return None;
    }
    Segment::new(id).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_eight_of_the_alphabet() {
        let bytes: Vec<u8> = (0..=255).collect();
        let id = of(&bytes).unwrap();
        assert_eq!(id.as_str(), "abcdefgh");
        let last = of(&[35, 71, 107, 143, 179, 215, 251, 0]).unwrap();
        assert_eq!(last.as_str(), "9999999a");
    }

    #[test]
    fn uneven_bytes_are_skipped() {
        let bytes = [252, 253, 254, 255, 1, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(of(&bytes).unwrap().as_str(), "bcdefghi");
        assert_eq!(of(&[255; 32]), None);
        assert_eq!(of(&[0; 7]), None);
    }

    #[test]
    fn every_character_is_as_likely() {
        let mut counts = [0usize; 36];
        for b in 0..EVEN {
            let id = of(&[b; LENGTH]).unwrap();
            let c = id.as_str().as_bytes()[0];
            let at = ALPHABET.iter().position(|a| *a == c).unwrap();
            counts[at] += 1;
        }
        assert!(counts.iter().all(|n| *n == 7), "{counts:?}");
    }
}
