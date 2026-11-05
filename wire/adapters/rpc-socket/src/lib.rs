//! Serves any core over a Unix socket, and calls any part, in wire's call
//! format ([design](../../../docs/design.md)): one JSON-RPC 2.0 object per
//! line, at most [`wire::MAX_LINE`] bytes, `build` first on every connection.

mod client;
mod conn;
mod server;

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

pub use client::{Client, Error, Stream};
pub use server::{Answer, Handler, serve};

/// `<runtime>/godel/<part>.sock`, where the daemon of `part` listens. The
/// runtime directory is `$XDG_RUNTIME_DIR`; on macOS without it,
/// `~/Library/Caches`.
pub fn socket_path(part: &str) -> io::Result<PathBuf> {
    // `home_dir` reads the user database when `HOME` is unset:
    // https://doc.rust-lang.org/std/env/fn.home_dir.html
    let base = runtime_base(std::env::var_os("XDG_RUNTIME_DIR"), std::env::home_dir())?;
    Ok(base.join("godel").join(format!("{part}.sock")))
}

/// The runtime directory, from `$XDG_RUNTIME_DIR` (`xdg`) and the user's
/// home: `xdg` on every platform; without it, `~/Library/Caches` on macOS
/// and nothing elsewhere.
fn runtime_base(xdg: Option<OsString>, home: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(xdg) = xdg.filter(|x| !x.is_empty()) {
        return Ok(PathBuf::from(xdg));
    }
    if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library").join("Caches"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home directory"))
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "XDG_RUNTIME_DIR is not set",
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn xdg_wins_everywhere() {
        assert_eq!(
            runtime_base(Some("/run/user/1".into()), Some("/h".into())).unwrap(),
            PathBuf::from("/run/user/1")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_falls_back_to_caches() {
        assert_eq!(
            runtime_base(None, Some("/Users/u".into())).unwrap(),
            PathBuf::from("/Users/u/Library/Caches")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_without_a_home_is_not_found() {
        assert_eq!(
            runtime_base(None, None).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_needs_xdg() {
        assert_eq!(
            runtime_base(None, Some("/h".into())).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
