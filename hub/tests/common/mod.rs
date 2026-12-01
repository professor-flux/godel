//! Helpers shared by the seam tests.

#![allow(dead_code, clippy::unwrap_used)]

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use hub::{
    Clock, Datastore, End, Entry, Error, Event, Failure, Heard, Hub, Kind, Listener, Live, Name,
    Path, Refused, Schema, Seq, Span, Subscription, Time, Topic,
};
use hub_datastore_sqlite::Sqlite;
use hub_live_tokio::Broadcast;
use serde_json::{Value, json};
use tempfile::TempDir;

mod memory;
pub use memory::Memory;

/// How long a test waits for an event before it calls the stream stuck.
pub const WAIT: Duration = Duration::from_secs(5);

pub fn p(s: &str) -> Path {
    Path::parse(s).unwrap()
}

pub fn n(s: &str) -> Name {
    Name::parse(s).unwrap()
}

/// The topic written as its `Display`, `<owner>:<name>`.
pub fn t(s: &str) -> Topic {
    let (owner, name) = s.split_once(':').unwrap();
    Topic::new(p(owner), n(name))
}

/// A clock that reads what the test set, or fails when told to; clones share
/// one time and one state.
#[derive(Clone, Debug)]
pub struct SetClock {
    nanos: Arc<AtomicI64>,
    broken: Arc<AtomicBool>,
}

impl SetClock {
    pub fn at(nanos: i64) -> SetClock {
        SetClock {
            nanos: Arc::new(AtomicI64::new(nanos)),
            broken: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A clock that fails until it is mended.
    pub fn failing() -> SetClock {
        let clock = SetClock::at(0);
        clock.break_down();
        clock
    }

    pub fn advance(&self, nanos: i64) {
        self.nanos.fetch_add(nanos, Ordering::SeqCst);
    }

    pub fn break_down(&self) {
        self.broken.store(true, Ordering::SeqCst);
    }

    pub fn mend(&self) {
        self.broken.store(false, Ordering::SeqCst);
    }
}

impl Clock for SetClock {
    fn now(&self) -> Result<Time, Failure> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(Failure("the clock is broken".into()));
        }
        Ok(Time(self.nanos.load(Ordering::SeqCst)))
    }
}

/// A live port whose every listener hears only `Closed`.
#[derive(Debug)]
pub struct Closed;

/// The listener of [`Closed`].
#[derive(Debug)]
pub struct Deaf;

impl Listener for Deaf {
    async fn next(&mut self) -> Heard {
        Heard::End(End::Closed)
    }
}

impl Live for Closed {
    type Listener = Deaf;

    fn send(&self, _event: Event) {}

    fn listen(&self) -> Deaf {
        Deaf
    }
}

pub type SqliteHub<L = Broadcast> = Hub<Sqlite, L, SetClock>;

/// What keeps a store's files alive.
pub type Keep = Box<dyn Any + Send>;

/// A store that starts empty; the suite is written once over this.
pub trait Fresh: Datastore + Sized {
    /// The store, and what must live as long as it.
    fn fresh() -> (Keep, Self);
}

impl Fresh for Memory {
    fn fresh() -> (Keep, Memory) {
        (Box::new(()), Memory::new())
    }
}

impl Fresh for Sqlite {
    fn fresh() -> (Keep, Sqlite) {
        let (dir, store) = sqlite();
        (Box::new(dir), store)
    }
}

/// A hub on a fresh store of either kind, its clock at 0; keep `Keep` alive
/// as long as the hub.
pub fn fresh_hub<S: Fresh>() -> (Keep, Hub<S, Broadcast, SetClock>) {
    let (keep, store) = S::fresh();
    (keep, Hub::new(store, Broadcast::new(), SetClock::at(0)))
}

/// Emits `name::memory` and `name::sqlite`, each running the generic
/// `async fn name<S: Fresh>()` on its store. Extra arguments go to
/// `tokio::test`.
#[macro_export]
macro_rules! both {
    ($name:ident $(, $($args:tt)*)?) => {
        mod $name {
            #[tokio::test$(($($args)*))?]
            async fn memory() {
                super::$name::<$crate::common::Memory>().await
            }

            #[tokio::test$(($($args)*))?]
            async fn sqlite() {
                super::$name::<hub_datastore_sqlite::Sqlite>().await
            }
        }
    };
}

/// A store file in a fresh directory; keep the directory alive as long as
/// the store.
pub fn sqlite() -> (TempDir, Sqlite) {
    let dir = tempfile::tempdir().unwrap();
    let store = Sqlite::open(&dir.path().join("hub.db")).unwrap();
    (dir, store)
}

/// A hub on a fresh store file, its clock at 0; keep the directory alive as
/// long as the hub.
pub fn sqlite_hub() -> (TempDir, SqliteHub) {
    let (dir, store) = sqlite();
    (dir, Hub::new(store, Broadcast::new(), SetClock::at(0)))
}

pub fn state(shape: Value) -> Schema {
    Schema {
        kind: Kind::State,
        shape,
    }
}

pub fn series(shape: Value) -> Schema {
    Schema {
        kind: Kind::Series,
        shape,
    }
}

pub fn int() -> Value {
    json!({ "type": "integer" })
}

pub fn string() -> Value {
    json!({ "type": "string" })
}

pub const ALL_TIME: Span = Span {
    from: Time(i64::MIN),
    to: Time(i64::MAX),
};

/// The refusal, or a panic naming what came back instead.
pub fn refused<T: std::fmt::Debug>(r: Result<T, Error>) -> Refused {
    match r {
        Err(Error::Refused(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Every event up to `Live`, which is not included.
pub async fn until_live<R: Listener>(sub: &mut Subscription<R>) -> Vec<Event> {
    until_live_at(sub).await.0
}

/// Every event up to `Live`, and the `Seq` that `Live` carries.
pub async fn until_live_at<R: Listener>(sub: &mut Subscription<R>) -> (Vec<Event>, Seq) {
    let mut events = Vec::new();
    loop {
        match tokio::time::timeout(WAIT, sub.next()).await {
            Ok(Ok(Event::Live(at))) => return (events, at),
            Ok(Ok(event)) => events.push(event),
            Ok(Err(end)) => panic!("stream ended before Live: {end:?}"),
            Err(_) => panic!("no Live within {WAIT:?}"),
        }
    }
}

/// The next `n` events.
pub async fn take<R: Listener>(sub: &mut Subscription<R>, n: usize) -> Vec<Event> {
    let mut events = Vec::new();
    while events.len() < n {
        match tokio::time::timeout(WAIT, sub.next()).await {
            Ok(Ok(event)) => events.push(event),
            Ok(Err(end)) => panic!(
                "stream ended ({end:?}) after {} of {n} events",
                events.len()
            ),
            Err(_) => panic!("only {} of {n} events within {WAIT:?}", events.len()),
        }
    }
    events
}

/// Whether nothing arrives for a short while.
pub async fn quiet<R: Listener>(sub: &mut Subscription<R>) -> bool {
    tokio::time::timeout(Duration::from_millis(100), sub.next())
        .await
        .is_err()
}

/// Everything the hub holds, as the user sees it from the start.
pub async fn dump<S: Datastore, L: Live>(hub: &Hub<S, L, SetClock>) -> Vec<Event> {
    let mut sub = hub
        .subscribe(&Path::root(), &Path::root(), None, Some(Seq(0)))
        .unwrap();
    until_live(&mut sub).await
}

pub fn published(events: &[Event], topic: &Topic) -> Vec<Entry> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Published { topic: t, entry } if t == topic => Some(entry.clone()),
            _ => None,
        })
        .collect()
}

/// Panics unless every `Published` follows the `Declared` of the version it names.
pub fn assert_schema_first(events: &[Event]) {
    let mut declared = std::collections::HashSet::new();
    for event in events {
        match event {
            Event::Declared { topic, version, .. } => {
                declared.insert((topic.clone(), *version));
            }
            Event::Published { topic, entry } => assert!(
                declared.contains(&(topic.clone(), entry.version)),
                "{topic} entry {:?} before its Declared, in {events:#?}",
                entry.seq
            ),
            Event::Removed { .. } | Event::Live(_) => {}
        }
    }
}

/// Panics unless the events' seqs strictly rise.
pub fn assert_rising(events: &[Event]) {
    let seqs: Vec<Seq> = events.iter().filter_map(Event::seq).collect();
    for pair in seqs.windows(2) {
        assert!(pair[0] < pair[1], "seq {:?} then {:?}", pair[0], pair[1]);
    }
}
