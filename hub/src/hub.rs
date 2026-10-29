//! The hub's calls.

use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use rusqlite::Connection;
use tokio::sync::broadcast;

use crate::{
    Caller, Entry, Error, Event, Kind, Path, Refused, Schema, Seq, Span, Time, Topic, Value,
    Version, failed, shape, store,
};

/// How many live events a subscriber may leave unread, over all topics,
/// before its stream is ended.
const BEHIND: usize = 1024;

/// The shared store.
#[derive(Debug)]
pub struct Hub {
    inner: Mutex<Inner>,
}

/// The store and the live channel sit under one lock, so an event is stored
/// before it is sent and the channel carries events in `Seq` order.
#[derive(Debug)]
struct Inner {
    conn: Connection,
    live: broadcast::Sender<Event>,
}

/// A stream of events, from [`Hub::subscribe`].
#[derive(Debug)]
pub struct Subscription {
    path: Path,
    held: VecDeque<Event>,
    sent_live: bool,
    at: Seq,
    live: Option<broadcast::Receiver<Event>>,
}

/// Reads reach a path at or below the caller's workspace.
fn reads(caller: &Caller, path: &Path) -> Result<(), Refused> {
    if path.is_at_or_below(&caller.parent()) {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

/// Writes reach a topic strictly below the caller.
fn writes(caller: &Caller, topic: &Topic) -> Result<(), Refused> {
    if topic.is_below(caller) {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

fn now() -> Result<Time, Error> {
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(failed)?;
    i64::try_from(since.as_nanos()).map(Time).map_err(failed)
}

impl Hub {
    /// Opens the store at `file`, making it if it does not exist.
    pub fn open(file: impl AsRef<std::path::Path>) -> Result<Hub, Error> {
        let conn = store::open(file.as_ref())?;
        let (live, _) = broadcast::channel(BEHIND);
        Ok(Hub {
            inner: Mutex::new(Inner { conn, live }),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, Error> {
        self.inner
            .lock()
            .map_err(|_| failed("the hub's lock is poisoned"))
    }

    /// Runs `f` in one transaction; on any error nothing is kept. An event it
    /// returns is sent once the transaction is stored.
    fn write<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<(T, Option<Event>), Error>,
    ) -> Result<T, Error> {
        let mut inner = self.lock()?;
        let Inner { conn, live } = &mut *inner;
        let tx = conn.transaction().map_err(failed)?;
        let (out, event) = f(&tx)?;
        tx.commit().map_err(failed)?;
        if let Some(event) = event {
            // An error here only means no one is subscribed.
            let _ = live.send(event);
        }
        Ok(out)
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T, Error>) -> Result<T, Error> {
        f(&self.lock()?.conn)
    }

    /// Declares a topic's schema: its first declare fixes its kind, and a new
    /// shape makes a new version.
    pub fn declare(
        &self,
        caller: &Caller,
        topic: &Topic,
        schema: Schema,
    ) -> Result<Version, Error> {
        writes(caller, topic)?;
        self.write(|conn| {
            let version = match store::current(conn, topic)? {
                None => {
                    shape::check(&schema.shape)?;
                    Version(NonZeroU64::MIN)
                }
                Some((current, old)) => {
                    if old.kind != schema.kind {
                        return Err(Refused::KindFixed.into());
                    }
                    shape::check(&schema.shape)?;
                    if old.shape == schema.shape {
                        return Ok((current, None));
                    }
                    let next = current
                        .0
                        .checked_add(1)
                        .ok_or_else(|| failed("versions ran out"))?;
                    Version(next)
                }
            };
            let seq = store::next_seq(conn)?;
            store::add_version(conn, seq, topic, version, &schema)?;
            let event = Event::Declared {
                seq,
                topic: topic.clone(),
                version,
                schema,
            };
            Ok((version, Some(event)))
        })
    }

    /// Publishes a value to a topic, under its current version.
    pub fn publish(&self, caller: &Caller, topic: &Topic, value: Value) -> Result<Entry, Error> {
        writes(caller, topic)?;
        self.write(|conn| {
            let (version, schema) = store::current(conn, topic)?.ok_or(Refused::Undeclared)?;
            if !shape::fits(&schema.shape, &value)? {
                return Err(Refused::Mismatch.into());
            }
            let entry = Entry {
                seq: store::next_seq(conn)?,
                time: now()?,
                version,
                value,
            };
            store::add_entry(conn, schema.kind, topic, &entry)?;
            let event = Event::Published {
                topic: topic.clone(),
                entry: entry.clone(),
            };
            Ok((entry, Some(event)))
        })
    }

    /// The schema of one version of a topic.
    pub fn schema(
        &self,
        caller: &Caller,
        topic: &Topic,
        version: Version,
    ) -> Result<Schema, Error> {
        reads(caller, topic)?;
        self.read(|conn| store::version(conn, topic, version)?.ok_or(Refused::Undeclared.into()))
    }

    /// A state's entry or a series' last; none if nothing is published yet.
    pub fn latest(&self, caller: &Caller, topic: &Topic) -> Result<Option<Entry>, Error> {
        reads(caller, topic)?;
        self.read(|conn| {
            store::current(conn, topic)?.ok_or(Refused::Undeclared)?;
            store::latest(conn, topic)
        })
    }

    /// A series' entries whose time is in the span, in `Seq` order.
    pub fn range(&self, caller: &Caller, topic: &Topic, span: Span) -> Result<Vec<Entry>, Error> {
        reads(caller, topic)?;
        self.read(|conn| {
            let (_, schema) = store::current(conn, topic)?.ok_or(Refused::Undeclared)?;
            if schema.kind == Kind::State {
                return Err(Refused::WrongKind.into());
            }
            store::range(conn, topic, span)
        })
    }

    /// Subscribes to every topic at or below `path`: from `after`, every held
    /// event after it; without, the current view. Then `Live`, then each
    /// change as it happens.
    pub fn subscribe(
        &self,
        caller: &Caller,
        path: &Path,
        after: Option<Seq>,
    ) -> Result<Subscription, Error> {
        reads(caller, path)?;
        let inner = self.lock()?;
        let at = store::head(&inner.conn)?;
        if after.is_some_and(|after| after > at) {
            return Err(Refused::Ahead.into());
        }
        // Registered before reading what is held: no event falls between.
        let live = inner.live.subscribe();
        let held = store::held(&inner.conn, path, after)?;
        drop(inner);
        Ok(Subscription {
            path: path.clone(),
            at,
            held: held.into(),
            sent_live: false,
            live: Some(live),
        })
    }
}

impl Subscription {
    /// The next event; `None` once the stream has ended, which it does when
    /// the subscriber falls behind. Resume from the last `Seq` seen, `Live`'s
    /// included.
    pub async fn next(&mut self) -> Option<Event> {
        if let Some(event) = self.held.pop_front() {
            return Some(event);
        }
        if !self.sent_live {
            self.sent_live = true;
            return Some(Event::Live(self.at));
        }
        let live = self.live.as_mut()?;
        loop {
            match live.recv().await {
                Ok(event) => {
                    let new = event.seq() > Some(self.at);
                    if new && event.topic().is_some_and(|t| t.is_at_or_below(&self.path)) {
                        return Some(event);
                    }
                }
                Err(_) => {
                    self.live = None;
                    return None;
                }
            }
        }
    }
}
