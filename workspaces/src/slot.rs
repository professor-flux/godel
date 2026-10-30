//! A holder's slot: its name, derived from where it is and never looked up.

use std::fmt;
use std::os::unix::ffi::OsStrExt;

use wire::Path;

/// 128-bit FNV-1a of the runtime directory, a NUL and the path, in 32
/// lowercase hex characters: a fixed length, so socket paths stay short and
/// unit names stay valid, and distinct per runtime directory, so two trees
/// never share a scope.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Slot(String);

impl Slot {
    /// The slot of the holder at `path` under `runtime_dir`.
    pub fn of(runtime_dir: &std::path::Path, path: &Path) -> Slot {
        let mut bytes = runtime_dir.as_os_str().as_bytes().to_vec();
        bytes.push(0);
        bytes.extend(path.to_string().as_bytes());
        Slot(format!("{:032x}", fnv1a_128(&bytes)))
    }

    /// `name` as a slot, if `Slot::of` could have made it.
    pub fn parse(name: &str) -> Option<Slot> {
        (name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Slot(name.to_owned()))
    }

    /// The holder's files, without an extension, under `runtime_dir`: the
    /// one place this path is made.
    pub fn files(&self, runtime_dir: &std::path::Path) -> std::path::PathBuf {
        holders(runtime_dir).join(&self.0)
    }

    /// The directory of every holder's files under `runtime_dir`.
    pub fn dir(runtime_dir: &std::path::Path) -> std::path::PathBuf {
        holders(runtime_dir)
    }

    /// The slot and the runtime directory whose [`Slot::files`] are
    /// `files`, if they are a slot's.
    pub fn from_files(files: &std::path::Path) -> Option<(Slot, std::path::PathBuf)> {
        let slot = Slot::parse(files.file_name()?.to_str()?)?;
        let runtime_dir = files.parent()?.parent()?.to_path_buf();
        (slot.files(&runtime_dir) == files).then_some((slot, runtime_dir))
    }

    /// Its 32 characters.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The directory of every holder's files under `runtime_dir`.
pub(crate) fn holders(runtime_dir: &std::path::Path) -> std::path::PathBuf {
    runtime_dir.join("holders")
}

fn fnv1a_128(bytes: &[u8]) -> u128 {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    bytes.iter().fold(OFFSET, |hash, byte| {
        (hash ^ u128::from(*byte)).wrapping_mul(PRIME)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_fnv1a_128() {
        assert_eq!(fnv1a_128(b""), 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d);
        assert_eq!(fnv1a_128(b"a"), 0xd228_cb69_6f1a_8caf_7891_2b70_4e4a_8964);
    }

    #[test]
    fn fixed_length_and_distinct() {
        let p = |t| Path::parse(t).unwrap();
        let dir = std::path::Path::new("/run/user/1/godel");
        let a = Slot::of(dir, &p("/a"));
        assert_eq!(Slot::parse(a.as_str()).as_ref(), Some(&a));
        assert!(Slot::parse("server").is_none());
        assert!(Slot::parse(&a.as_str().to_uppercase()).is_none());
        assert_eq!(a, Slot::of(dir, &p("/a")));
        assert_ne!(a, Slot::of(dir, &p("/b")));
        assert_ne!(a, Slot::of(std::path::Path::new("/other"), &p("/a")));
    }

    #[test]
    fn files_name_their_slot() {
        let dir = std::path::Path::new("/run/user/1/godel");
        let a = Slot::of(dir, &Path::parse("/a").unwrap());
        assert_eq!(
            Slot::from_files(&a.files(dir)),
            Some((a, dir.to_path_buf()))
        );
        assert_eq!(Slot::from_files(&dir.join("x").join("holders")), None);
        assert_eq!(Slot::from_files(std::path::Path::new("/")), None);
    }
}
