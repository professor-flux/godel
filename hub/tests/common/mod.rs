//! Helpers shared by the seam tests.

#![allow(dead_code, clippy::unwrap_used)]

use std::time::Duration;

use hub::{Entry, Error, Event, Hub, Kind, Path, Refused, Schema, Seq, Span, Time};
use serde_json::{Value, json};
use tempfile::TempDir;

/// How long a test waits for an event before it calls the stream stuck.
pub const WAIT: Duration = Duration::from_secs(5);

pub fn p(s: &str) -> Path {
    Path::parse(s).unwrap()
}

/// A hub on a fresh store; keep the directory alive as long as the hub.
pub fn hub() -> (TempDir, Hub) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path().join("hub.db")).unwrap();
    (dir, hub)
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
pub async fn until_live(sub: &mut hub::Subscription) -> Vec<Event> {
    until_live_at(sub).await.0
}

/// Every event up to `Live`, and the `Seq` that `Live` carries.
pub async fn until_live_at(sub: &mut hub::Subscription) -> (Vec<Event>, Seq) {
    let mut events = Vec::new();
    loop {
        match tokio::time::timeout(WAIT, sub.next()).await {
            Ok(Some(Event::Live(at))) => return (events, at),
            Ok(Some(event)) => events.push(event),
            Ok(None) => panic!("stream ended before Live"),
            Err(_) => panic!("no Live within {WAIT:?}"),
        }
    }
}

/// The next `n` events.
pub async fn take(sub: &mut hub::Subscription, n: usize) -> Vec<Event> {
    let mut events = Vec::new();
    while events.len() < n {
        match tokio::time::timeout(WAIT, sub.next()).await {
            Ok(Some(event)) => events.push(event),
            Ok(None) => panic!("stream ended after {} of {n} events", events.len()),
            Err(_) => panic!("only {} of {n} events within {WAIT:?}", events.len()),
        }
    }
    events
}

/// Whether nothing arrives for a short while.
pub async fn quiet(sub: &mut hub::Subscription) -> bool {
    tokio::time::timeout(Duration::from_millis(100), sub.next())
        .await
        .is_err()
}

/// Everything the hub holds, as the user sees it from the start.
pub async fn dump(hub: &Hub) -> Vec<Event> {
    let mut sub = hub
        .subscribe(&Path::root(), &Path::root(), Some(Seq(0)))
        .unwrap();
    until_live(&mut sub).await
}

pub fn published(events: &[Event], topic: &Path) -> Vec<Entry> {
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
            Event::Live(_) => {}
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
