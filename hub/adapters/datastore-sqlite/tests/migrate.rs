//! `hub-datastore-sqlite` moves a store whose topics are one path to owner
//! and name columns, once, on open.

#![allow(clippy::unwrap_used)]

use std::num::NonZeroU64;

use hub::{
    Change, Current, Datastore, Entry, Kind, Name, Path, Schema, Seq, Span, Standing, Time, Topic,
    Version,
};
use hub_datastore_sqlite::Sqlite;
use rusqlite::{Connection, params};
use serde_json::json;

/// The store's tables while a topic was one path.
const OLD_TABLES: &str = "
CREATE TABLE IF NOT EXISTS head (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    seq INTEGER NOT NULL
);
INSERT OR IGNORE INTO head VALUES (0, 0);
CREATE TABLE IF NOT EXISTS versions (
    topic TEXT NOT NULL,
    version INTEGER NOT NULL,
    seq INTEGER NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('state', 'series')),
    shape TEXT NOT NULL,
    PRIMARY KEY (topic, version)
);
CREATE TABLE IF NOT EXISTS entries (
    seq INTEGER PRIMARY KEY,
    topic TEXT NOT NULL,
    time INTEGER NOT NULL,
    version INTEGER NOT NULL,
    value TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS entries_by_time ON entries (topic, time);
CREATE TABLE IF NOT EXISTS removals (
    seq INTEGER PRIMARY KEY,
    topic TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS removals_by_topic ON removals (topic, seq);
CREATE TRIGGER IF NOT EXISTS versions_never_change BEFORE UPDATE ON versions
    BEGIN SELECT RAISE(ABORT, 'a version is never edited'); END;
CREATE TRIGGER IF NOT EXISTS versions_never_go BEFORE DELETE ON versions
    BEGIN SELECT RAISE(ABORT, 'a version is never removed'); END;
CREATE TRIGGER IF NOT EXISTS entries_never_change BEFORE UPDATE ON entries
    BEGIN SELECT RAISE(ABORT, 'an entry is never edited'); END;
CREATE TRIGGER IF NOT EXISTS series_entries_never_go BEFORE DELETE ON entries
    WHEN EXISTS (SELECT 1 FROM versions WHERE topic = OLD.topic AND kind = 'series')
    BEGIN SELECT RAISE(ABORT, 'a series entry is never removed'); END;
CREATE TRIGGER IF NOT EXISTS removals_never_change BEFORE UPDATE ON removals
    BEGIN SELECT RAISE(ABORT, 'a removal is never edited'); END;
CREATE TRIGGER IF NOT EXISTS removals_never_go BEFORE DELETE ON removals
    BEGIN SELECT RAISE(ABORT, 'a removal is never removed'); END;
";

/// A store with the old tables, filled by hand.
struct Old(Connection);

impl Old {
    fn new(file: &std::path::Path) -> Old {
        let conn = Connection::open(file).unwrap();
        conn.execute_batch(OLD_TABLES).unwrap();
        Old(conn)
    }

    fn version(&self, topic: &str, version: u64, seq: u64, kind: &str, shape: &str) -> &Old {
        self.0
            .execute(
                "INSERT INTO versions (topic, version, seq, kind, shape) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![topic, version, seq, kind, shape],
            )
            .unwrap();
        self.head(seq)
    }

    fn entry(&self, topic: &str, seq: u64, version: u64, value: i64) -> &Old {
        self.0
            .execute(
                "INSERT INTO entries (seq, topic, time, version, value) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![seq, topic, seq as i64 * 10, version, value.to_string()],
            )
            .unwrap();
        self.head(seq)
    }

    fn removal(&self, topic: &str, seq: u64) -> &Old {
        self.0
            .execute(
                "INSERT INTO removals (seq, topic) VALUES (?1, ?2)",
                params![seq, topic],
            )
            .unwrap();
        self.head(seq)
    }

    fn head(&self, seq: u64) -> &Old {
        self.0.execute("UPDATE head SET seq = ?1", [seq]).unwrap();
        self
    }
}

/// The topic `name` of `owner`.
fn t(owner: &str, name: &str) -> Topic {
    Topic::new(Path::parse(owner).unwrap(), Name::parse(name).unwrap())
}

fn v(n: u64) -> Version {
    Version(NonZeroU64::new(n).unwrap())
}

fn entry(seq: u64, version: u64, value: i64) -> Entry {
    Entry {
        seq: Seq(seq),
        time: Time(seq as i64 * 10),
        version: v(version),
        value: json!(value),
    }
}

/// The columns of a table of the file.
fn columns(file: &std::path::Path, table: &str) -> Vec<String> {
    let plain = Connection::open(file).unwrap();
    let mut stmt = plain
        .prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
        .unwrap();
    stmt.query_map([table], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Every table, index and trigger of the file, as SQLite keeps its text.
fn schema(file: &std::path::Path) -> Vec<(String, Option<String>)> {
    let plain = Connection::open(file).unwrap();
    let mut stmt = plain
        .prepare("SELECT name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn splits_old_paths() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    let cases = [
        ("/workspaces", t("/", "workspaces")),
        ("/mux-main", t("/", "mux-main")),
        (
            "/nv8w8h9s/e1vtd4iw/memory/x",
            t("/nv8w8h9s/e1vtd4iw", "memory/x"),
        ),
        (
            "/nv8w8h9s/e1vtd4iw/report",
            t("/nv8w8h9s/e1vtd4iw", "report"),
        ),
        (
            "/nv8w8h9s/e1vtd4iw/progress",
            t("/nv8w8h9s/e1vtd4iw", "progress"),
        ),
        ("/nv8w8h9s/e1vtd4iw", t("/nv8w8h9s", "e1vtd4iw")),
        ("/godel/memory/x", t("/godel", "memory/x")),
        ("/godel/conversation", t("/godel", "conversation")),
        ("/pelican/report", t("/pelican", "report")),
        ("/p/s/features/memory/x", t("/p/s/features", "memory/x")),
    ];
    {
        let old = Old::new(&file);
        for (i, (path, _)) in cases.iter().enumerate() {
            let seq = 2 * i as u64 + 1;
            old.version(path, 1, seq, "state", "{}")
                .entry(path, seq + 1, 1, i as i64);
        }
    }

    let store = Sqlite::open(&file).unwrap();
    for (i, (path, topic)) in cases.iter().enumerate() {
        let seq = 2 * i as u64 + 1;
        assert!(
            matches!(store.current(topic).unwrap(), Some(Standing::Present(c)) if c.seq == Seq(seq)),
            "{path} is {topic}"
        );
        assert_eq!(
            store.latest(topic).unwrap(),
            Some(entry(seq + 1, 1, i as i64)),
            "{path} is {topic}"
        );
    }
    let mut kept: Vec<Topic> = cases.iter().map(|(_, t)| t.clone()).collect();
    kept.sort();
    let mut found: Vec<Topic> = store
        .held(&Path::root(), None)
        .unwrap()
        .versions
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    found.sort();
    assert_eq!(found, kept);
    assert_eq!(
        columns(&file, "versions"),
        ["owner", "name", "version", "seq", "kind", "shape"]
    );
    assert_eq!(
        columns(&file, "entries"),
        ["seq", "owner", "name", "time", "version", "value"]
    );
    assert_eq!(columns(&file, "removals"), ["seq", "owner", "name"]);
}

const SERIES: &str = "/nv8w8h9s/e1vtd4iw/log";
const STATE: &str = "/nv8w8h9s/e1vtd4iw/report";
const GONE: &str = "/nv8w8h9s/memory/x";

/// A series of 3 entries, a state redeclared to version 2, a removed topic.
fn old_store(file: &std::path::Path) {
    Old::new(file)
        .version(SERIES, 1, 1, "series", r#"{"type":"integer"}"#)
        .entry(SERIES, 2, 1, 1)
        .entry(SERIES, 3, 1, 2)
        .entry(SERIES, 4, 1, 3)
        .version(STATE, 1, 5, "state", r#"{"type":"integer"}"#)
        .version(STATE, 2, 6, "state", r#"{"type":"number"}"#)
        .entry(STATE, 7, 2, 9)
        .version(GONE, 1, 8, "state", "{}")
        .entry(GONE, 9, 1, 4)
        .removal(GONE, 10);
}

fn series() -> Topic {
    t("/nv8w8h9s/e1vtd4iw", "log")
}

fn state() -> Topic {
    t("/nv8w8h9s/e1vtd4iw", "report")
}

fn gone() -> Topic {
    t("/nv8w8h9s", "memory/x")
}

fn integer() -> Schema {
    Schema {
        kind: Kind::State,
        shape: json!({"type": "integer"}),
    }
}

#[test]
fn keeps_seq_versions_and_removals() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    old_store(&file);

    let mut store = Sqlite::open(&file).unwrap();
    assert_eq!(store.head().unwrap(), Seq(10));
    assert_eq!(store.latest(&series()).unwrap(), Some(entry(4, 1, 3)));
    let span = Span {
        from: Time(0),
        to: Time(1000),
    };
    assert_eq!(
        store.range(&series(), span).unwrap(),
        vec![entry(2, 1, 1), entry(3, 1, 2), entry(4, 1, 3)]
    );
    assert_eq!(
        store.current(&state()).unwrap(),
        Some(Standing::Present(Current {
            seq: Seq(6),
            version: v(2),
            schema: Schema {
                kind: Kind::State,
                shape: json!({"type": "number"}),
            },
        }))
    );
    assert_eq!(store.version(&state(), v(1)).unwrap(), Some(integer()));
    assert_eq!(store.latest(&state()).unwrap(), Some(entry(7, 2, 9)));
    assert!(matches!(
        store.current(&gone()).unwrap(),
        Some(Standing::Removed(c)) if c.seq == Seq(8)
    ));
    assert_eq!(store.latest(&gone()).unwrap(), None);
    assert!(
        store
            .topics(&Path::parse("/nv8w8h9s").unwrap(), None)
            .unwrap()
            .is_empty()
    );
    let mut owned = store
        .topics(&Path::parse("/nv8w8h9s/e1vtd4iw").unwrap(), None)
        .unwrap();
    owned.sort();
    assert_eq!(owned, vec![series(), state()]);
    let resumed = store.held(&Path::root(), Some(Seq(0))).unwrap();
    assert_eq!(resumed.removals, vec![(gone(), Seq(10))]);

    // The file still refuses edits, and the store goes on from its head.
    let plain = Connection::open(&file).unwrap();
    assert!(plain.execute("DELETE FROM versions", []).is_err());
    assert!(plain.execute("UPDATE entries SET value = '0'", []).is_err());
    assert!(
        plain
            .execute("DELETE FROM entries WHERE name = 'log'", [])
            .is_err()
    );
    assert!(plain.execute("DELETE FROM removals", []).is_err());
    drop(plain);
    store
        .save(Change::Replace(state(), entry(11, 2, 10)))
        .unwrap();
    assert_eq!(store.latest(&state()).unwrap(), Some(entry(11, 2, 10)));
    store
        .save(Change::Declare(
            gone(),
            Current {
                seq: Seq(12),
                version: v(2),
                schema: integer(),
            },
        ))
        .unwrap();
    assert_eq!(store.head().unwrap(), Seq(12));
    assert_eq!(store.version(&gone(), v(1)).unwrap(), None);
}

#[test]
fn second_open_is_a_no_op() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    old_store(&file);

    let read = |store: &Sqlite| {
        (
            store.head().unwrap(),
            store.current(&state()).unwrap(),
            store.current(&gone()).unwrap(),
            store.latest(&series()).unwrap(),
            store.held(&Path::root(), Some(Seq(0))).unwrap(),
        )
    };
    let first = read(&Sqlite::open(&file).unwrap());
    let tables = schema(&file);
    let second = read(&Sqlite::open(&file).unwrap());
    assert_eq!(second, first);
    assert_eq!(schema(&file), tables);
}

#[test]
fn failed_migration_leaves_old_store() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    old_store(&file);
    Old(Connection::open(&file).unwrap()).version("not a path", 1, 11, "state", "{}");
    let tables = schema(&file);

    assert!(Sqlite::open(&file).is_err());
    assert_eq!(
        columns(&file, "versions"),
        ["topic", "version", "seq", "kind", "shape"]
    );
    assert_eq!(schema(&file), tables);
    let plain = Connection::open(&file).unwrap();
    let count = |table: &str| -> i64 {
        plain
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        [count("versions"), count("entries"), count("removals")],
        [5, 5, 1]
    );
}
