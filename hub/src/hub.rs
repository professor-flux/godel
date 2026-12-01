//! The hub's calls.

use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::view::view;
use crate::{
    Caller, Change, Clock, Current, Datastore, End, Entry, Error, Event, Heard, Kind, Listener,
    Live, Name, Path, Refused, Schema, Seq, Span, Standing, Topic, Value, Version, failed, shape,
};

/// The shared store, on a datastore `S`, a live port `L` and a clock `C`.
#[derive(Debug)]
pub struct Hub<S, L, C> {
    inner: Mutex<Inner<S, L, C>>,
}

/// The ports sit under one lock, so an event is saved before it is sent, the
/// live port carries events in `Seq` order, and a subscription listens and
/// reads what is held with no call between.
#[derive(Debug)]
struct Inner<S, L, C> {
    store: S,
    live: L,
    clock: C,
}

/// A stream of events, from [`Hub::subscribe`], heard through `R`.
#[derive(Debug)]
pub struct Subscription<R> {
    owner: Path,
    name: Option<Name>,
    at: Seq,
    phase: Phase<R>,
}

/// Where a stream is: sending what is held, then `Live`, then what its
/// listener hears; or ended, for good.
#[derive(Debug)]
enum Phase<R> {
    Open { held: VecDeque<Event>, listener: R },
    Ended(End),
}

/// Whether a subscription that takes only `name`, if any, sends the event:
/// one of a topic of exactly that name, or any with none.
fn named(event: &Event, name: Option<&Name>) -> bool {
    match (event.topic(), name) {
        (Some(topic), Some(name)) => topic.name == *name,
        _ => true,
    }
}

/// Reads reach an owner at or below the caller's workspace.
fn reads(caller: &Caller, owner: &Path) -> Result<(), Refused> {
    if owner.is_at_or_below(&caller.parent()) {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

/// Writes reach an owner at or below the caller, or the caller's workspace
/// unless that is `/`.
fn writes(caller: &Caller, owner: &Path) -> Result<(), Refused> {
    let workspace = caller.parent();
    if owner.is_at_or_below(caller) || (*owner == workspace && !workspace.is_root()) {
        Ok(())
    } else {
        Err(Refused::OutOfReach)
    }
}

/// The topic's current version, unless it was never declared or is removed.
fn present(standing: Option<Standing>) -> Result<Current, Refused> {
    match standing {
        Some(Standing::Present(current)) => Ok(current),
        None | Some(Standing::Removed(_)) => Err(Refused::Undeclared),
    }
}

/// The version after `version`.
fn next_version(version: Version) -> Result<Version, Error> {
    version
        .0
        .checked_add(1)
        .map(Version)
        .ok_or_else(|| failed("versions ran out"))
}

/// The `Seq` after `head`.
fn next_seq(head: Seq) -> Result<Seq, Error> {
    head.0
        .checked_add(1)
        .map(Seq)
        .ok_or_else(|| failed("the event numbers ran out"))
}

impl<S: Datastore, L: Live, C: Clock> Hub<S, L, C> {
    /// A hub on `store`, sending through `live`, telling time by `clock`.
    pub fn new(store: S, live: L, clock: C) -> Hub<S, L, C> {
        Hub {
            inner: Mutex::new(Inner { store, live, clock }),
        }
    }

    /// A panic in a port leaves the store as the last whole save made it, so
    /// a poisoned lock is taken back, not held against every later call.
    fn lock(&self) -> MutexGuard<'_, Inner<S, L, C>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Declares a topic's schema: its first declare fixes its kind, and a new
    /// shape makes a new version.
    pub fn declare(
        &self,
        caller: &Caller,
        topic: &Topic,
        schema: Schema,
    ) -> Result<Version, Error> {
        writes(caller, &topic.owner)?;
        let mut inner = self.lock();
        let current = inner.store.current(topic)?;
        let head = inner.store.head()?;
        let version = match current {
            None => {
                shape::check(&schema.shape)?;
                Version(NonZeroU64::MIN)
            }
            Some(Standing::Present(last) | Standing::Removed(last))
                if last.schema.kind != schema.kind =>
            {
                return Err(Refused::KindFixed.into());
            }
            Some(Standing::Present(current)) => {
                shape::check(&schema.shape)?;
                if current.schema.shape == schema.shape {
                    return Ok(current.version);
                }
                next_version(current.version)?
            }
            // A fresh topic, under the version after its last life's last.
            Some(Standing::Removed(last)) => {
                shape::check(&schema.shape)?;
                next_version(last.version)?
            }
        };
        let seq = next_seq(head)?;
        let event = Event::Declared {
            seq,
            topic: topic.clone(),
            version,
            schema: schema.clone(),
        };
        let current = Current {
            seq,
            version,
            schema,
        };
        inner.store.save(Change::Declare(topic.clone(), current))?;
        inner.live.send(event);
        Ok(version)
    }

    /// Publishes a value to a topic, under its current version.
    pub fn publish(&self, caller: &Caller, topic: &Topic, value: Value) -> Result<Entry, Error> {
        writes(caller, &topic.owner)?;
        let mut inner = self.lock();
        let current = inner.store.current(topic)?;
        let head = inner.store.head()?;
        let current = present(current)?;
        if !shape::fits(&current.schema.shape, &value)? {
            return Err(Refused::Mismatch.into());
        }
        // Read after the checks, so a failing clock never hides a refusal.
        let time = inner.clock.now()?;
        let entry = Entry {
            seq: next_seq(head)?,
            time,
            version: current.version,
            value,
        };
        let event = Event::Published {
            topic: topic.clone(),
            entry: entry.clone(),
        };
        let change = match current.schema.kind {
            Kind::State => Change::Replace(topic.clone(), entry.clone()),
            Kind::Series => Change::Append(topic.clone(), entry.clone()),
        };
        inner.store.save(change)?;
        inner.live.send(event);
        Ok(entry)
    }

    /// Removes every topic of exactly `owner` whose name is at or below
    /// `prefix`, or every one of its topics with none, and answers them, in
    /// name order: no call shows them again, and each subscriber hears
    /// `Removed`.
    pub fn remove(
        &self,
        caller: &Caller,
        owner: &Path,
        prefix: Option<&Name>,
    ) -> Result<Vec<Topic>, Error> {
        writes(caller, owner)?;
        let mut inner = self.lock();
        let mut topics = inner.store.topics(owner, prefix)?;
        let head = inner.store.head()?;
        if topics.is_empty() {
            return Ok(topics);
        }
        topics.sort();
        let mut seq = head;
        let mut removals = Vec::with_capacity(topics.len());
        for topic in &topics {
            seq = next_seq(seq)?;
            removals.push((topic.clone(), seq));
        }
        inner.store.save(Change::Remove(removals.clone()))?;
        for (topic, seq) in removals {
            inner.live.send(Event::Removed { seq, topic });
        }
        Ok(topics)
    }

    /// The schema of one version of a topic.
    pub fn schema(
        &self,
        caller: &Caller,
        topic: &Topic,
        version: Version,
    ) -> Result<Schema, Error> {
        reads(caller, &topic.owner)?;
        let inner = self.lock();
        inner
            .store
            .version(topic, version)?
            .ok_or(Refused::Undeclared.into())
    }

    /// A state's entry or a series' last; none if nothing is published yet.
    pub fn latest(&self, caller: &Caller, topic: &Topic) -> Result<Option<Entry>, Error> {
        reads(caller, &topic.owner)?;
        let inner = self.lock();
        present(inner.store.current(topic)?)?;
        Ok(inner.store.latest(topic)?)
    }

    /// A series' entries whose time is in the span, in `Seq` order.
    pub fn range(&self, caller: &Caller, topic: &Topic, span: Span) -> Result<Vec<Entry>, Error> {
        reads(caller, &topic.owner)?;
        let inner = self.lock();
        let current = present(inner.store.current(topic)?)?;
        if current.schema.kind == Kind::State {
            return Err(Refused::WrongKind.into());
        }
        Ok(inner.store.range(topic, span)?)
    }

    /// Subscribes to every topic whose owner is at or below `owner`, and
    /// whose name is `name` when one is given: from `after`, every held event
    /// after it; without, the current view. Then `Live`, then each change as
    /// it happens.
    pub fn subscribe(
        &self,
        caller: &Caller,
        owner: &Path,
        name: Option<&Name>,
        after: Option<Seq>,
    ) -> Result<Subscription<L::Listener>, Error> {
        reads(caller, owner)?;
        let inner = self.lock();
        let at = inner.store.head()?;
        if after.is_some_and(|after| after > at) {
            return Err(Refused::Ahead.into());
        }
        // Listening before reading what is held: no event falls between.
        let listener = inner.live.listen();
        let held = inner.store.held(owner, after)?;
        drop(inner);
        let mut held: VecDeque<Event> = view(held, after)
            .into_iter()
            .filter(|event| named(event, name))
            .collect();
        held.push_back(Event::Live(at));
        Ok(Subscription {
            owner: owner.clone(),
            name: name.cloned(),
            at,
            phase: Phase::Open { held, listener },
        })
    }
}

impl<R: Listener> Subscription<R> {
    /// The next event, or the reason the stream ended; once ended it gives
    /// that same end again. `Behind` means the subscriber fell behind: resume
    /// from the last `Seq` seen, `Live`'s included.
    pub async fn next(&mut self) -> Result<Event, End> {
        loop {
            let (held, listener) = match &mut self.phase {
                Phase::Ended(end) => return Err(*end),
                Phase::Open { held, listener } => (held, listener),
            };
            if let Some(event) = held.pop_front() {
                return Ok(event);
            }
            match listener.next().await {
                Heard::Event(event) => {
                    let new = event.seq() > Some(self.at);
                    if new
                        && event
                            .topic()
                            .is_some_and(|t| t.owner.is_at_or_below(&self.owner))
                        && named(&event, self.name.as_ref())
                    {
                        return Ok(event);
                    }
                }
                Heard::End(end) => {
                    self.phase = Phase::Ended(end);
                    return Err(end);
                }
            }
        }
    }
}
