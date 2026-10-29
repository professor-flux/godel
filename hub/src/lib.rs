//! The hub: godel's shared store of published data.
//!
//! Processes declare topics, publish typed values to them, and read or
//! subscribe to what others published. The contract is `hub/docs/design.md`.

mod hub;
mod path;
mod shape;
mod store;

use std::num::NonZeroU64;

pub use hub::{Hub, Subscription};
pub use path::{BadPath, Path};
pub use serde_json::Value;

/// The path a call is made as; the user is `/`.
pub type Caller = Path;

/// A topic is named by a path.
pub type Topic = Path;

/// What a topic keeps: one current value, or every value in time order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Keeps its latest entry.
    State,
    /// Keeps every entry.
    Series,
}

/// One declared shape of a topic, numbered from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub NonZeroU64);

/// The number the hub gives each event; it only rises and may skip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Seq(pub u64);

/// An instant, as nanoseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(pub i64);

/// A topic's kind and the JSON Schema its values must satisfy.
#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    /// What the topic keeps.
    pub kind: Kind,
    /// A JSON Schema, draft 2020-12.
    pub shape: Value,
}

/// A value the hub accepted.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The event number the hub gave it.
    pub seq: Seq,
    /// When the hub accepted it.
    pub time: Time,
    /// The version it was written under.
    pub version: Version,
    /// The value.
    pub value: Value,
}

/// The times from `from`, included, to `to`, excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// The first time in the span.
    pub from: Time,
    /// The first time after the span.
    pub to: Time,
}

/// What a subscription sends.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A version of a topic was declared.
    Declared {
        /// The event number.
        seq: Seq,
        /// The topic.
        topic: Topic,
        /// The version made.
        version: Version,
        /// Its schema.
        schema: Schema,
    },
    /// An entry was published to a topic.
    Published {
        /// The topic.
        topic: Topic,
        /// The entry.
        entry: Entry,
    },
    /// Everything held up to this `Seq`, the hub's last when the subscription
    /// began, has been sent; what follows happens as it happens.
    Live(Seq),
}

impl Event {
    /// The event's number; `Live` has none of its own.
    pub fn seq(&self) -> Option<Seq> {
        match self {
            Event::Declared { seq, .. } => Some(*seq),
            Event::Published { entry, .. } => Some(entry.seq),
            Event::Live(_) => None,
        }
    }

    /// The topic the event is about; `Live` has none.
    pub fn topic(&self) -> Option<&Topic> {
        match self {
            Event::Declared { topic, .. } | Event::Published { topic, .. } => Some(topic),
            Event::Live(_) => None,
        }
    }
}

/// Why the hub refused a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// The access rule does not let the caller touch the topic or path.
    #[error("out of reach")]
    OutOfReach,
    /// A call on a topic, or a version of it, never declared.
    #[error("undeclared")]
    Undeclared,
    /// A declare that changes the topic's kind.
    #[error("kind is fixed")]
    KindFixed,
    /// A range on a state topic.
    #[error("wrong kind")]
    WrongKind,
    /// A declare whose shape is not a valid JSON Schema.
    #[error("bad shape")]
    BadShape,
    /// A value that does not satisfy the current version's shape.
    #[error("mismatch")]
    Mismatch,
    /// A subscribe from a `Seq` the hub has not reached.
    #[error("ahead")]
    Ahead,
}

/// Why a call did not complete. Either way it changed nothing.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The hub refused the call.
    #[error("refused: {0}")]
    Refused(#[from] Refused),
    /// The hub could not complete the call.
    #[error("failed: {0}")]
    Failed(String),
}

fn failed(why: impl std::fmt::Display) -> Error {
    Error::Failed(why.to_string())
}
