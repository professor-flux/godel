//! The hub: godel's shared store of published data.
//!
//! Processes declare topics, publish typed values to them, and read or
//! subscribe to what others published. The contract is `hub/docs/design.md`.

mod calls;
mod hub;
mod ports;
mod shape;
mod view;

use std::num::NonZeroU64;

pub use calls::{Answered, describe};
pub use hub::{Hub, Subscription};
pub use ports::{
    Change, Clock, Current, Datastore, Failure, Heard, Held, Listener, Live, Standing,
};
pub use serde_json::Value;
pub use wire::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The path a call is made as; the user is `/`.
pub type Caller = Path;

/// A topic is named by a path.
pub type Topic = Path;

/// What a topic keeps: one current value, or every value in time order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Kind {
    /// Keeps its latest entry.
    State,
    /// Keeps every entry.
    Series,
}

/// One declared shape of a topic, numbered from 1 at its path's first
/// declare.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct Version(pub NonZeroU64);

/// The number the hub gives each `Declared`, `Published` and `Removed`; it
/// only rises, may skip, and no two events share one.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct Seq(pub u64);

/// An instant, as nanoseconds since the Unix epoch.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct Time(pub i64);

/// A topic's kind and the JSON Schema its values must satisfy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Schema {
    /// What the topic keeps.
    pub kind: Kind,
    /// A JSON Schema, draft 2020-12.
    pub shape: Value,
}

/// A value the hub accepted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Span {
    /// The first time in the span.
    pub from: Time,
    /// The first time after the span.
    pub to: Time,
}

/// What a subscription sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    /// A topic was removed: no call shows it, nor anything it held.
    Removed {
        /// The event number.
        seq: Seq,
        /// The topic.
        topic: Topic,
    },
    /// Everything held up to this `Seq`, the hub's last when the subscription
    /// began, has been sent; what follows happens as it happens.
    Live(Seq),
}

impl Event {
    /// The event's number; `Live` has none of its own.
    pub fn seq(&self) -> Option<Seq> {
        match self {
            Event::Declared { seq, .. } | Event::Removed { seq, .. } => Some(*seq),
            Event::Published { entry, .. } => Some(entry.seq),
            Event::Live(_) => None,
        }
    }

    /// The topic the event is about; `Live` has none.
    pub fn topic(&self) -> Option<&Topic> {
        match self {
            Event::Declared { topic, .. }
            | Event::Published { topic, .. }
            | Event::Removed { topic, .. } => Some(topic),
            Event::Live(_) => None,
        }
    }
}

/// Why a subscription's stream ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum End {
    /// The subscriber fell too far behind the live events.
    Behind,
    /// The hub could not go on sending.
    Closed,
}

/// Why the hub refused a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// The access rule does not let the caller touch the topic or path.
    #[error("the access rule does not let the caller touch the topic or path")]
    OutOfReach,
    /// A call on a topic, or a version of it, never declared, or removed.
    #[error("a call on a topic, or a version of it, never declared, or removed")]
    Undeclared,
    /// A declare that changes the topic's kind.
    #[error("a declare that changes the topic's kind")]
    KindFixed,
    /// A range on a state topic.
    #[error("a range on a state topic")]
    WrongKind,
    /// A declare whose shape is not a valid JSON Schema.
    #[error("a declare whose shape is not a valid JSON Schema")]
    BadShape,
    /// A value that does not satisfy the current version's shape.
    #[error("a value that does not satisfy the current version's shape")]
    Mismatch,
    /// A subscribe from a `Seq` the hub has not reached.
    #[error("a subscribe from a `Seq` the hub has not reached")]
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

impl From<Error> for wire::Fault {
    fn from(error: Error) -> wire::Fault {
        match error {
            Error::Refused(refused) => {
                wire::Fault::refused(format!("{refused:?}"), refused.to_string())
            }
            Error::Failed(why) => wire::Fault::Failed(why),
        }
    }
}

impl End {
    /// The fault that ends a stream for this reason.
    pub fn fault(self) -> wire::Fault {
        match self {
            End::Behind => wire::Fault::refused(
                "Behind",
                "the subscriber fell behind; it resumes from the last `Seq` it saw",
            ),
            End::Closed => wire::Fault::Failed(
                "the hub could not go on sending; the subscriber resumes as for `Behind`".into(),
            ),
        }
    }
}
