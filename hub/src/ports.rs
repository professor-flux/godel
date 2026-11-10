//! The ports the core drives, as `hub/docs/design.md` §4 defines them: a
//! port only fetches a fact or carries out an order; the core decides.

use std::future::Future;

use crate::{End, Entry, Error, Event, Path, Schema, Seq, Span, Time, Topic, Version};

/// Why a datastore or clock call did not complete; the core answers
/// `Failed` for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure(pub String);

impl From<Failure> for Error {
    fn from(failure: Failure) -> Error {
        Error::Failed(failure.0)
    }
}

/// A topic's newest version, with the `Seq` of its `Declared`.
#[derive(Clone, Debug, PartialEq)]
pub struct Current {
    /// The `Seq` of the version's `Declared`.
    pub seq: Seq,
    /// The version.
    pub version: Version,
    /// Its schema.
    pub schema: Schema,
}

/// Where a path stands: its newest version, and whether its topic was
/// removed since.
#[derive(Clone, Debug, PartialEq)]
pub enum Standing {
    /// The topic is there, at this version.
    Present(Current),
    /// The topic was removed after this, its path's last version.
    Removed(Current),
}

/// What a datastore holds under a path, for the core to pick a view from;
/// only each topic's present, its rows since its path's last removal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    /// Every present version of every topic under the path.
    pub versions: Vec<(Topic, Current)>,
    /// With a `Seq`, every present entry after it; with none, each present
    /// state's entry.
    pub entries: Vec<(Topic, Entry)>,
    /// With a `Seq`, every removal after it, by its `Seq`; with none, none.
    pub removals: Vec<(Topic, Seq)>,
}

/// An order to save one event.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A new version of a topic.
    Declare(Topic, Current),
    /// A series' new entry, kept beside the others.
    Append(Topic, Entry),
    /// A state's new entry, in place of its present one.
    Replace(Topic, Entry),
    /// Each topic removed at its `Seq`; every row stays.
    Remove(Vec<(Topic, Seq)>),
}

/// Where the hub keeps what it accepted. A topic's present is its versions
/// and entries saved after its path's last removal; every read but
/// `current` and `head` sees only that.
pub trait Datastore: Send + 'static {
    /// The last `Seq` saved, `0` before any.
    fn head(&self) -> Result<Seq, Failure>;
    /// The path's newest version, if it was ever declared, and whether its
    /// topic was removed since.
    fn current(&self, topic: &Topic) -> Result<Option<Standing>, Failure>;
    /// The schema of one present version of a topic.
    fn version(&self, topic: &Topic, version: Version) -> Result<Option<Schema>, Failure>;
    /// The topic's present entry with the highest `Seq`, if any.
    fn latest(&self, topic: &Topic) -> Result<Option<Entry>, Failure>;
    /// The topic's present entries in the span, in `Seq` order.
    fn range(&self, topic: &Topic, span: Span) -> Result<Vec<Entry>, Failure>;
    /// Every present topic at or below `path`.
    fn topics(&self, path: &Path) -> Result<Vec<Topic>, Failure>;
    /// Every present version of every topic at or below `path`, and, with
    /// `after`, every present entry and every removal after it, or with
    /// none, each present state topic's entry.
    fn held(&self, path: &Path, after: Option<Seq>) -> Result<Held, Failure>;
    /// Makes the whole change or none of it.
    fn save(&mut self, change: Change) -> Result<(), Failure>;
}

/// What a listener heard: an event, or why it hears no more.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// An event sent after the listener was made.
    Event(Event),
    /// Why the listener ended.
    End(End),
}

/// One subscriber's ear on the live events.
pub trait Listener: Send + 'static {
    /// The next event, or `Behind` once the listener left more unheard than
    /// the live adapter's bound, or `Closed`.
    fn next(&mut self) -> impl Future<Output = Heard> + Send;
}

/// Carries each saved event to every listener.
pub trait Live: Send + Sync + 'static {
    /// The listener [`Live::listen`] makes.
    type Listener: Listener;
    /// Gives the event to every listener without waiting on any; with none,
    /// it does nothing.
    fn send(&self, event: Event);
    /// A listener that hears every event sent after it was made.
    fn listen(&self) -> Self::Listener;
}

/// Tells the time.
pub trait Clock: Send + 'static {
    /// Now.
    fn now(&self) -> Result<Time, Failure>;
}
