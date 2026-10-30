//! `hub-datastore-sqlite` keeps what it is given, in a file that refuses edits.

#![allow(clippy::unwrap_used)]

use std::num::NonZeroU64;

use hub::{Change, Current, Datastore, Entry, Held, Kind, Path, Schema, Seq, Span, Time, Version};
use hub_datastore_sqlite::Sqlite;
use serde_json::json;

fn series() -> Path {
    Path::parse("/w/p/series").unwrap()
}

fn state() -> Path {
    Path::parse("/w/p/state").unwrap()
}

fn v1() -> Version {
    Version(NonZeroU64::MIN)
}

fn declare(topic: &Path, seq: u64, kind: Kind) -> Change {
    Change::Declare(
        topic.clone(),
        Current {
            seq: Seq(seq),
            version: v1(),
            schema: Schema {
                kind,
                shape: json!({"type": "integer"}),
            },
        },
    )
}

fn entry(seq: u64, value: i64) -> Entry {
    Entry {
        seq: Seq(seq),
        time: Time(seq as i64 * 10),
        version: v1(),
        value: json!(value),
    }
}

/// Everything the store answers, through every read it has.
type Seen = (
    Seq,
    [Option<Current>; 2],
    [Option<Entry>; 2],
    Vec<Entry>,
    Held,
    Held,
);

fn seen(store: &Sqlite) -> Seen {
    let span = Span {
        from: Time(0),
        to: Time(1000),
    };
    (
        store.head().unwrap(),
        [
            store.current(&series()).unwrap(),
            store.current(&state()).unwrap(),
        ],
        [
            store.latest(&series()).unwrap(),
            store.latest(&state()).unwrap(),
        ],
        store.range(&series(), span).unwrap(),
        store.held(&Path::root(), None).unwrap(),
        store.held(&Path::root(), Some(Seq(0))).unwrap(),
    )
}

fn filled(store: &mut Sqlite) {
    store.save(declare(&series(), 1, Kind::Series)).unwrap();
    store.save(declare(&state(), 2, Kind::State)).unwrap();
    store.save(Change::Append(series(), entry(3, 1))).unwrap();
    store.save(Change::Append(series(), entry(4, 2))).unwrap();
    store.save(Change::Replace(state(), entry(5, 7))).unwrap();
    store.save(Change::Replace(state(), entry(6, 8))).unwrap();
}

#[test]
fn saved_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    let before = {
        let mut store = Sqlite::open(&file).unwrap();
        filled(&mut store);
        seen(&store)
    };
    let mut store = Sqlite::open(&file).unwrap();
    assert_eq!(seen(&store), before);
    assert_eq!(store.head().unwrap(), Seq(6));
    assert_eq!(store.latest(&state()).unwrap(), Some(entry(6, 8)));
    assert_eq!(store.held(&Path::root(), None).unwrap().entries.len(), 1);

    store.save(Change::Append(series(), entry(7, 3))).unwrap();
    assert!(store.head().unwrap() > Seq(6));
}

#[test]
fn the_file_refuses_edits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    let mut store = Sqlite::open(&file).unwrap();
    filled(&mut store);
    let before = seen(&store);

    let plain = rusqlite::Connection::open(&file).unwrap();
    assert!(plain.execute("UPDATE entries SET value = '9'", []).is_err());
    assert!(
        plain
            .execute("DELETE FROM entries WHERE topic = '/w/p/series'", [])
            .is_err()
    );
    assert!(
        plain
            .execute("UPDATE versions SET shape = '{}'", [])
            .is_err()
    );
    assert!(plain.execute("DELETE FROM versions", []).is_err());
    drop(plain);

    assert_eq!(seen(&store), before);
}

#[test]
fn a_failed_save_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Sqlite::open(&dir.path().join("hub.db")).unwrap();
    filled(&mut store);
    let before = seen(&store);

    // A replace deletes the old entry, then fails to add one under a `Seq`
    // already kept by the series: the delete must not stay.
    assert!(store.save(Change::Replace(state(), entry(3, 9))).is_err());
    assert_eq!(seen(&store), before);

    // A declare that fails before the head moves leaves the head alone.
    assert!(store.save(declare(&series(), 8, Kind::Series)).is_err());
    assert_eq!(seen(&store), before);
}

#[test]
fn open_without_a_log_fails() {
    // A database in memory keeps no log, so SQLite answers another mode.
    assert!(Sqlite::open(std::path::Path::new(":memory:")).is_err());
}

#[test]
fn open_in_a_missing_dir_fails() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Sqlite::open(&dir.path().join("missing").join("hub.db")).is_err());
}
