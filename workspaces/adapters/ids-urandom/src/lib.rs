//! The `ids` port of workspaces, filled from `/dev/urandom`, which Linux
//! and macOS both have.

use std::io::Read;

use workspaces::Failed;
use workspaces::ports::{DRAW, Ids};

/// Where the kernel's random bytes are read.
const URANDOM: &str = "/dev/urandom";

/// Ids drawn from `/dev/urandom`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Urandom;

impl Ids for Urandom {
    async fn draw(&self) -> Result<[u8; DRAW], Failed> {
        // A read of a few bytes that never blocks once the kernel has
        // seeded it, as it has long before a user's service starts.
        let mut bytes = [0; DRAW];
        std::fs::File::open(URANDOM)
            .and_then(|mut file| file.read_exact(&mut bytes))
            .map_err(|e| Failed::because("could not read /dev/urandom", e))?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn draws_differ() {
        let first = Urandom.draw().await.unwrap();
        assert_ne!(first, Urandom.draw().await.unwrap());
    }
}
