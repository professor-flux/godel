//! `hub-datastore-sqlite` keeps what it is given, in a file that refuses edits.

#![allow(clippy::unwrap_used)]

use std::num::NonZeroU64;

use hub::{
    Change, Current, Datastore, Entry, Held, Kind, Name, Path, Schema, Seq, Span, Standing, Time,
    Topic, Version,
};
use hub_datastore_sqlite::Sqlite;
use serde_json::json;

/// The topic `name` of `owner`.
fn t(owner: &str, name: &str) -> Topic {
    Topic::new(Path::parse(owner).unwrap(), Name::parse(name).unwrap())
}

fn owner() -> Path {
    Path::parse("/w/p").unwrap()
}

fn series() -> Topic {
    t("/w/p", "series")
}

fn state() -> Topic {
    t("/w/p", "state")
}

fn gone() -> Topic {
    t("/w/p", "gone")
}

fn v1() -> Version {
    Version(NonZeroU64::MIN)
}

/// How many rows each table of the file holds: versions, entries, removals.
fn rows(file: &std::path::Path) -> [i64; 3] {
    let plain = rusqlite::Connection::open(file).unwrap();
    ["versions", "entries", "removals"].map(|table| {
        plain
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    })
}

fn declare(topic: &Topic, seq: u64, kind: Kind) -> Change {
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
    [Option<Standing>; 3],
    [Option<Entry>; 2],
    Vec<Entry>,
    Vec<Topic>,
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
            store.current(&gone()).unwrap(),
        ],
        [
            store.latest(&series()).unwrap(),
            store.latest(&state()).unwrap(),
        ],
        store.range(&series(), span).unwrap(),
        store.topics(&owner(), None).unwrap(),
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
    store.save(declare(&gone(), 7, Kind::State)).unwrap();
    store.save(Change::Remove(vec![(gone(), Seq(8))])).unwrap();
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
    assert_eq!(store.head().unwrap(), Seq(8));
    assert_eq!(store.latest(&state()).unwrap(), Some(entry(6, 8)));
    assert_eq!(store.held(&Path::root(), None).unwrap().entries.len(), 1);
    assert!(matches!(
        store.current(&gone()).unwrap(),
        Some(Standing::Removed(_))
    ));
    assert_eq!(store.topics(&owner(), None).unwrap().len(), 2);
    let resumed = store.held(&Path::root(), Some(Seq(0))).unwrap();
    assert_eq!(resumed.removals, vec![(gone(), Seq(8))]);

    store.save(Change::Append(series(), entry(9, 3))).unwrap();
    assert!(store.head().unwrap() > Seq(8));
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
            .execute("DELETE FROM entries WHERE name = 'series'", [])
            .is_err()
    );
    assert!(
        plain
            .execute("UPDATE versions SET shape = '{}'", [])
            .is_err()
    );
    assert!(plain.execute("DELETE FROM versions", []).is_err());
    assert!(plain.execute("UPDATE removals SET seq = 99", []).is_err());
    assert!(plain.execute("DELETE FROM removals", []).is_err());
    drop(plain);

    assert_eq!(seen(&store), before);
}

#[test]
fn a_removal_deletes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    let mut store = Sqlite::open(&file).unwrap();
    filled(&mut store);
    let [versions, entries, removals] = rows(&file);

    store
        .save(Change::Remove(vec![(state(), Seq(9)), (series(), Seq(10))]))
        .unwrap();
    assert_eq!(rows(&file), [versions, entries, removals + 2]);
    assert!(matches!(
        store.current(&state()).unwrap(),
        Some(Standing::Removed(_))
    ));
    assert_eq!(store.latest(&series()).unwrap(), None);
    assert!(store.topics(&owner(), None).unwrap().is_empty());

    // A fresh start's entry replaces only its own present.
    let v2 = Version(NonZeroU64::new(2).unwrap());
    let fresh = Current {
        seq: Seq(11),
        version: v2,
        schema: Schema {
            kind: Kind::State,
            shape: json!({}),
        },
    };
    store.save(Change::Declare(state(), fresh.clone())).unwrap();
    let new = Entry {
        version: v2,
        ..entry(12, 5)
    };
    store.save(Change::Replace(state(), new.clone())).unwrap();
    store
        .save(Change::Replace(
            state(),
            Entry {
                seq: Seq(13),
                ..new
            },
        ))
        .unwrap();
    assert_eq!(rows(&file), [versions + 1, entries + 1, removals + 2]);
    assert_eq!(
        store.current(&state()).unwrap(),
        Some(Standing::Present(fresh))
    );
    assert_eq!(
        store.latest(&state()).unwrap().map(|e| e.seq),
        Some(Seq(13))
    );
    assert_eq!(store.version(&state(), v1()).unwrap(), None);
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

/// The topics of a `held`'s versions, entries and removals, each sorted.
fn held_topics(held: &Held) -> [Vec<Topic>; 3] {
    let mut versions: Vec<Topic> = held.versions.iter().map(|(t, _)| t.clone()).collect();
    let mut entries: Vec<Topic> = held.entries.iter().map(|(t, _)| t.clone()).collect();
    let mut removals: Vec<Topic> = held.removals.iter().map(|(t, _)| t.clone()).collect();
    versions.sort();
    entries.sort();
    removals.sort();
    [versions, entries, removals]
}

#[test]
fn owner_subtree_respects_segments() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Sqlite::open(&dir.path().join("hub.db")).unwrap();
    let (x, y, z) = (t("/a", "x"), t("/a/b", "y"), t("/ab", "z"));
    let (gone_y, gone_z) = (t("/a/b", "gone"), t("/ab", "gone"));
    for (seq, topic) in [&x, &y, &z, &gone_y, &gone_z].into_iter().enumerate() {
        store
            .save(declare(topic, seq as u64 + 1, Kind::State))
            .unwrap();
    }
    for (seq, topic) in [(6, &x), (7, &y), (8, &z)] {
        store
            .save(Change::Replace(topic.clone(), entry(seq, 1)))
            .unwrap();
    }
    store
        .save(Change::Remove(vec![
            (gone_y.clone(), Seq(9)),
            (gone_z.clone(), Seq(10)),
        ]))
        .unwrap();

    let a = Path::parse("/a").unwrap();
    let mine = vec![x.clone(), y.clone()];
    assert_eq!(
        held_topics(&store.held(&a, None).unwrap()),
        [mine.clone(), mine.clone(), vec![]]
    );
    assert_eq!(
        held_topics(&store.held(&a, Some(Seq(0))).unwrap()),
        [mine.clone(), mine, vec![gone_y.clone()]]
    );
    let all = vec![x, y, z];
    assert_eq!(
        held_topics(&store.held(&Path::root(), Some(Seq(0))).unwrap()),
        [all.clone(), all, vec![gone_y, gone_z]]
    );
}

#[test]
fn name_prefix_respects_segments() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Sqlite::open(&dir.path().join("hub.db")).unwrap();
    let names = ["memory", "memory/x", "memory2", "report", "memory/gone"];
    for (seq, name) in names.into_iter().enumerate() {
        store
            .save(declare(&t("/a", name), seq as u64 + 1, Kind::State))
            .unwrap();
    }
    store
        .save(declare(&t("/a/b", "memory/y"), 6, Kind::State))
        .unwrap();
    store
        .save(Change::Remove(vec![(t("/a", "memory/gone"), Seq(7))]))
        .unwrap();

    let a = Path::parse("/a").unwrap();
    let sorted = |mut topics: Vec<Topic>| {
        topics.sort();
        topics
    };
    let memory = Name::parse("memory").unwrap();
    assert_eq!(
        sorted(store.topics(&a, Some(&memory)).unwrap()),
        vec![t("/a", "memory"), t("/a", "memory/x")]
    );
    assert_eq!(
        sorted(store.topics(&a, None).unwrap()),
        vec![
            t("/a", "memory"),
            t("/a", "memory/x"),
            t("/a", "memory2"),
            t("/a", "report")
        ]
    );
    assert_eq!(
        store.topics(&Path::parse("/a/b").unwrap(), None).unwrap(),
        vec![t("/a/b", "memory/y")]
    );
    assert!(store.topics(&Path::root(), None).unwrap().is_empty());
}
