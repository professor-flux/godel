//! Serves any core over a Unix socket, and calls any part, in wire's call
//! format ([design](../../../docs/design.md)): one JSON-RPC 2.0 object per
//! line, at most [`wire::MAX_LINE`] bytes, `build` first on every connection.

mod client;
mod conn;
mod server;

use std::io;
use std::path::PathBuf;

pub use client::{Client, Error, Stream};
pub use server::{Answer, Handler, serve};

/// `$XDG_RUNTIME_DIR/godel/<part>.sock`, where the daemon of `part` listens.
pub fn socket_path(part: &str) -> io::Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))?;
    Ok(PathBuf::from(runtime)
        .join("godel")
        .join(format!("{part}.sock")))
}
