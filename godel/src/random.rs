//! The kernel's random bytes.

use std::io::Read as _;

/// Where the kernel's random bytes are read.
const URANDOM: &str = "/dev/urandom";

/// `N` random bytes from the kernel.
pub fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    std::fs::File::open(URANDOM)?.read_exact(&mut bytes)?;
    Ok(bytes)
}
