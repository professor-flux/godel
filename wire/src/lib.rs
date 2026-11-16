//! The call format every part of godel speaks, and the shapes the parts share
//! ([design](../docs/design.md)). Types only: nothing here does I/O.

mod build;
mod bytes;
mod describe;
mod fault;
mod message;
mod path;
mod topic;
mod words;

pub use build::{BUILD, Build, BuildAnswer};
pub use bytes::{Bytes, CHUNK};
pub use describe::{BadDescribe, Call, Checked, Describe, Param, Schema, decode, schema_of};
pub use fault::{ErrorObject, Fault, Kind};
pub use message::{Id, Message, Note, Reply, Request};
pub use path::{BadPath, Path, Segment};
pub use topic::{Name, Topic};
pub use words::{Invocation, Parts, Tool, Usage, Words};

/// The longest line either side of a connection reads or writes.
pub const MAX_LINE: usize = 16 * 1024 * 1024;
