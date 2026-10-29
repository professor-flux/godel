//! A holder's name, derived from where it is: never looked up.

use std::os::unix::ffi::OsStrExt;

use crate::Path;

/// 128-bit FNV-1a of the runtime directory, a NUL and the path, in hex: a
/// fixed length, so socket paths stay short and unit names stay valid, and
/// distinct per runtime directory, so two trees never share a scope.
/// Whether `name` is one `holder_id` could have made.
pub(crate) fn is_holder_id(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn holder_id(runtime_dir: &std::path::Path, path: &Path) -> String {
    let mut bytes = runtime_dir.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes.extend(path.to_string().as_bytes());
    format!("{:032x}", fnv1a_128(&bytes))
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
        let a = holder_id(dir, &p("/a"));
        assert!(is_holder_id(&a), "{a}");
        assert!(!is_holder_id("server") && !is_holder_id(&a.to_uppercase()));
        assert_eq!(a, holder_id(dir, &p("/a")));
        assert_ne!(a, holder_id(dir, &p("/b")));
        assert_ne!(a, holder_id(std::path::Path::new("/other"), &p("/a")));
    }
}
