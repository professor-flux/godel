//! `hub-datastore-sqlite` fills `Datastore` as `hub/docs/design.md` §4
//! defines it, on one SQLite file.

use std::num::NonZeroU64;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use hub::{
    Change, Current, Datastore, Entry, Failure, Held, Kind, Name, Path, Schema, Seq, Span,
    Standing, Time, Topic, Value, Version,
};

/// `head` holds the last `Seq` saved; it is never derived from the rows,
/// since a state's replaced entry is deleted. A topic is its `owner` and
/// `name` columns. A removal is a row of its own, and a topic's present is
/// its rows after its last. The triggers refuse any edit: no version or
/// removal changes or goes, no entry changes, and no series entry goes.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS head (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    seq INTEGER NOT NULL
);
INSERT OR IGNORE INTO head VALUES (0, 0);
CREATE TABLE IF NOT EXISTS versions (
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    version INTEGER NOT NULL,
    seq INTEGER NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('state', 'series')),
    shape TEXT NOT NULL,
    PRIMARY KEY (owner, name, version)
);
CREATE TABLE IF NOT EXISTS entries (
    seq INTEGER PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    time INTEGER NOT NULL,
    version INTEGER NOT NULL,
    value TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS entries_by_time ON entries (owner, name, time);
CREATE TABLE IF NOT EXISTS removals (
    seq INTEGER PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS removals_by_topic ON removals (owner, name, seq);
CREATE TRIGGER IF NOT EXISTS versions_never_change BEFORE UPDATE ON versions
    BEGIN SELECT RAISE(ABORT, 'a version is never edited'); END;
CREATE TRIGGER IF NOT EXISTS versions_never_go BEFORE DELETE ON versions
    BEGIN SELECT RAISE(ABORT, 'a version is never removed'); END;
CREATE TRIGGER IF NOT EXISTS entries_never_change BEFORE UPDATE ON entries
    BEGIN SELECT RAISE(ABORT, 'an entry is never edited'); END;
CREATE TRIGGER IF NOT EXISTS series_entries_never_go BEFORE DELETE ON entries
    WHEN EXISTS (SELECT 1 FROM versions
                 WHERE owner = OLD.owner AND name = OLD.name AND kind = 'series')
    BEGIN SELECT RAISE(ABORT, 'a series entry is never removed'); END;
CREATE TRIGGER IF NOT EXISTS removals_never_change BEFORE UPDATE ON removals
    BEGIN SELECT RAISE(ABORT, 'a removal is never edited'); END;
CREATE TRIGGER IF NOT EXISTS removals_never_go BEFORE DELETE ON removals
    BEGIN SELECT RAISE(ABORT, 'a removal is never removed'); END;
";

/// The `Seq` of the last removal of the topic `$owner` and `$name` name,
/// `0` if none; a topic's present is what was saved after it.
macro_rules! since {
    ($owner:literal, $name:literal) => {
        concat!(
            "COALESCE((SELECT MAX(r.seq) FROM removals r WHERE r.owner = ",
            $owner,
            " AND r.name = ",
            $name,
            "), 0)"
        )
    };
}

/// An owner at or below `?1`, whose subtree prefix is `?2`; segments hold no
/// `/`, so a text prefix ending in `/` compares by whole segments.
const IN_SUBTREE: &str = "(owner = ?1 OR substr(owner, 1, length(?2)) = ?2)";

/// A name at or below `?2`, or any name when `?2` is null; by whole
/// segments, as `IN_SUBTREE`.
const IN_PREFIX: &str = "(?2 IS NULL OR name = ?2 OR substr(name, 1, length(?2) + 1) = ?2 || '/')";

fn failed(why: impl std::fmt::Display) -> Failure {
    Failure(why.to_string())
}

/// The hub's store, in one SQLite file.
#[derive(Debug)]
pub struct Sqlite {
    conn: Connection,
}

impl Sqlite {
    /// Opens the store at `file`, making it if it does not exist. A store
    /// whose topics are one path is moved to owner and name first, all in
    /// the one transaction that makes the tables, so a move that fails
    /// leaves the file as it was and `open` answers why.
    pub fn open(file: &std::path::Path) -> Result<Sqlite, Failure> {
        let mut conn = Connection::open(file).map_err(failed)?;
        // One sync of the log per commit, and every commit synced before it
        // returns, so a saved `Seq` is never handed out again after a power cut.
        let mode = conn
            .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .map_err(failed)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(failed(format!(
                "the file keeps a {mode} journal, not a log"
            )));
        }
        conn.pragma_update(None, "synchronous", "FULL")
            .map_err(failed)?;
        let tx = conn.transaction().map_err(failed)?;
        let old = has_paths(&tx).map_err(failed)?;
        if old {
            set_paths_aside(&tx).map_err(|e| failed(format!("moving the store's topics: {e}")))?;
        }
        tx.execute_batch(TABLES).map_err(failed)?;
        let notes = if old {
            move_paths(&tx)
                .map_err(|Failure(e)| failed(format!("moving the store's topics: {e}")))?
        } else {
            Vec::new()
        };
        tx.commit().map_err(failed)?;
        for note in notes {
            eprintln!("{note}");
        }
        Ok(Sqlite { conn })
    }
}

impl Sqlite {
    /// The platform's standard file for the store: `godel/hub.db` in the
    /// state directory.
    pub fn default_file() -> Result<std::path::PathBuf, Failure> {
        let dirs = directories::BaseDirs::new().ok_or_else(|| failed("no home directory"))?;
        let state = dirs.state_dir().unwrap_or_else(|| dirs.data_local_dir());
        Ok(state.join("godel").join("hub.db"))
    }
}

impl Datastore for Sqlite {
    fn head(&self) -> Result<Seq, Failure> {
        self.conn
            .query_row("SELECT seq FROM head", [], |r| r.get(0))
            .map(Seq)
            .map_err(failed)
    }

    fn current(&self, topic: &Topic) -> Result<Option<Standing>, Failure> {
        let [owner, name] = keys(topic);
        let row = self
            .conn
            .query_row(
                concat!(
                    "SELECT seq, version, kind, shape, ",
                    since!("?1", "?2"),
                    " FROM versions WHERE owner = ?1 AND name = ?2 ORDER BY version DESC LIMIT 1"
                ),
                [owner, name],
                |r| Ok((raw_version(r)?, r.get::<_, u64>(4)?)),
            )
            .optional()
            .map_err(failed)?;
        let Some((raw, since)) = row else {
            return Ok(None);
        };
        let current = current_of(raw)?;
        Ok(Some(if current.seq.0 > since {
            Standing::Present(current)
        } else {
            Standing::Removed(current)
        }))
    }

    fn version(&self, topic: &Topic, version: Version) -> Result<Option<Schema>, Failure> {
        let [owner, name] = keys(topic);
        let row = self
            .conn
            .query_row(
                concat!(
                    "SELECT kind, shape FROM versions
                     WHERE owner = ?1 AND name = ?2 AND version = ?3 AND seq > ",
                    since!("?1", "?2")
                ),
                params![owner, name, version.0.get()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(failed)?;
        row.map(|(kind, shape)| schema_of(&kind, &shape))
            .transpose()
    }

    fn latest(&self, topic: &Topic) -> Result<Option<Entry>, Failure> {
        self.conn
            .query_row(
                concat!(
                    "SELECT seq, time, version, value FROM entries
                     WHERE owner = ?1 AND name = ?2 AND seq > ",
                    since!("?1", "?2"),
                    " ORDER BY seq DESC LIMIT 1"
                ),
                keys(topic),
                raw_entry,
            )
            .optional()
            .map_err(failed)?
            .map(entry_of)
            .transpose()
    }

    fn range(&self, topic: &Topic, span: Span) -> Result<Vec<Entry>, Failure> {
        let [owner, name] = keys(topic);
        let mut stmt = self
            .conn
            .prepare(concat!(
                "SELECT seq, time, version, value FROM entries
                 WHERE owner = ?1 AND name = ?2 AND time >= ?3 AND time < ?4 AND seq > ",
                since!("?1", "?2"),
                " ORDER BY seq"
            ))
            .map_err(failed)?;
        let rows = stmt
            .query_map(params![owner, name, span.from.0, span.to.0], raw_entry)
            .map_err(failed)?;
        rows.map(|r| entry_of(r.map_err(failed)?)).collect()
    }

    fn topics(&self, owner: &Path, prefix: Option<&Name>) -> Result<Vec<Topic>, Failure> {
        let topics = format!(
            "SELECT DISTINCT name FROM versions WHERE owner = ?1 AND {IN_PREFIX} AND seq > {}",
            since!("versions.owner", "versions.name")
        );
        let mut stmt = self.conn.prepare(&topics).map_err(failed)?;
        let rows = stmt
            .query_map(
                params![owner.to_string(), prefix.map(Name::to_string)],
                |r| r.get::<_, String>(0),
            )
            .map_err(failed)?;
        rows.map(|r| {
            let name = Name::parse(&r.map_err(failed)?).map_err(failed)?;
            Ok(Topic::new(owner.clone(), name))
        })
        .collect()
    }

    fn held(&self, owner: &Path, after: Option<Seq>) -> Result<Held, Failure> {
        let (at, prefix) = subtree(owner);
        // Which entries are held; `?3` is `after`.
        let which = match after {
            Some(_) => "seq > ?3",
            None => {
                "?3 IS NULL AND (owner, name) IN (SELECT owner, name FROM versions WHERE kind = 'state')"
            }
        };
        let versions = format!(
            "SELECT owner, name, seq, version, kind, shape FROM versions
             WHERE {IN_SUBTREE} AND seq > {}",
            since!("versions.owner", "versions.name")
        );
        let entries = format!(
            "SELECT owner, name, seq, time, version, value FROM entries
             WHERE {IN_SUBTREE} AND {which} AND seq > {}",
            since!("entries.owner", "entries.name")
        );
        let removals = format!(
            "SELECT owner, name, seq FROM removals WHERE {IN_SUBTREE} AND seq > ?3 ORDER BY seq"
        );
        let mut held = Held::default();

        let mut stmt = self.conn.prepare(&versions).map_err(failed)?;
        let rows = stmt
            .query_map(params![at, prefix], |r| {
                Ok((raw_topic(r)?, raw_version_at(r, 2)?))
            })
            .map_err(failed)?;
        for row in rows {
            let (topic, raw) = row.map_err(failed)?;
            held.versions.push((topic_of(topic)?, current_of(raw)?));
        }

        let mut stmt = self.conn.prepare(&entries).map_err(failed)?;
        let rows = stmt
            .query_map(params![at, prefix, after.map(|s| s.0)], |r| {
                Ok((raw_topic(r)?, raw_entry_at(r, 2)?))
            })
            .map_err(failed)?;
        for row in rows {
            let (topic, raw) = row.map_err(failed)?;
            held.entries.push((topic_of(topic)?, entry_of(raw)?));
        }

        if let Some(after) = after {
            let mut stmt = self.conn.prepare(&removals).map_err(failed)?;
            let rows = stmt
                .query_map(params![at, prefix, after.0], |r| {
                    Ok((raw_topic(r)?, r.get::<_, u64>(2)?))
                })
                .map_err(failed)?;
            for row in rows {
                let (topic, seq) = row.map_err(failed)?;
                held.removals.push((topic_of(topic)?, Seq(seq)));
            }
        }
        Ok(held)
    }

    fn save(&mut self, change: Change) -> Result<(), Failure> {
        let tx = self.conn.transaction().map_err(failed)?;
        let seq = match &change {
            Change::Declare(topic, current) => {
                add_version(&tx, topic, current)?;
                current.seq
            }
            Change::Append(topic, entry) => {
                add_entry(&tx, topic, entry)?;
                entry.seq
            }
            Change::Replace(topic, entry) => {
                tx.execute(
                    concat!(
                        "DELETE FROM entries WHERE owner = ?1 AND name = ?2 AND seq > ",
                        since!("?1", "?2")
                    ),
                    keys(topic),
                )
                .map_err(failed)?;
                add_entry(&tx, topic, entry)?;
                entry.seq
            }
            Change::Remove(removals) => {
                let mut last = None;
                for (topic, seq) in removals {
                    let [owner, name] = keys(topic);
                    tx.execute(
                        "INSERT INTO removals (seq, owner, name) VALUES (?1, ?2, ?3)",
                        params![seq.0, owner, name],
                    )
                    .map_err(failed)?;
                    last = Some(*seq);
                }
                match last {
                    Some(seq) => seq,
                    None => return Ok(()),
                }
            }
        };
        tx.execute("UPDATE head SET seq = ?1", [seq.0])
            .map_err(failed)?;
        tx.commit().map_err(failed)
    }
}

/// A topic's owner and name, as the columns hold them.
fn keys(topic: &Topic) -> [String; 2] {
    [topic.owner.to_string(), topic.name.to_string()]
}

/// A path as text, and the prefix every owner below it starts with.
fn subtree(path: &Path) -> (String, String) {
    let at = path.to_string();
    let prefix = if path.segments().is_empty() {
        at.clone()
    } else {
        format!("{at}/")
    };
    (at, prefix)
}

fn add_version(tx: &Transaction<'_>, topic: &Topic, current: &Current) -> Result<(), Failure> {
    let [owner, name] = keys(topic);
    tx.execute(
        "INSERT INTO versions (owner, name, version, seq, kind, shape)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            owner,
            name,
            current.version.0.get(),
            current.seq.0,
            kind_name(current.schema.kind),
            current.schema.shape.to_string()
        ],
    )
    .map_err(failed)?;
    Ok(())
}

fn add_entry(tx: &Transaction<'_>, topic: &Topic, entry: &Entry) -> Result<(), Failure> {
    let [owner, name] = keys(topic);
    tx.execute(
        "INSERT INTO entries (seq, owner, name, time, version, value)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            entry.seq.0,
            owner,
            name,
            entry.time.0,
            entry.version.0.get(),
            entry.value.to_string()
        ],
    )
    .map_err(failed)?;
    Ok(())
}

type RawTopic = (String, String);

fn raw_topic(r: &Row<'_>) -> rusqlite::Result<RawTopic> {
    Ok((r.get(0)?, r.get(1)?))
}

fn topic_of((owner, name): RawTopic) -> Result<Topic, Failure> {
    Ok(Topic::new(
        Path::parse(&owner).map_err(failed)?,
        Name::parse(&name).map_err(failed)?,
    ))
}

type RawVersion = (u64, u64, String, String);

fn raw_version(r: &Row<'_>) -> rusqlite::Result<RawVersion> {
    raw_version_at(r, 0)
}

fn raw_version_at(r: &Row<'_>, i: usize) -> rusqlite::Result<RawVersion> {
    Ok((r.get(i)?, r.get(i + 1)?, r.get(i + 2)?, r.get(i + 3)?))
}

fn current_of((seq, version, kind, shape): RawVersion) -> Result<Current, Failure> {
    Ok(Current {
        seq: Seq(seq),
        version: version_of(version)?,
        schema: schema_of(&kind, &shape)?,
    })
}

type RawEntry = (u64, i64, u64, String);

fn raw_entry(r: &Row<'_>) -> rusqlite::Result<RawEntry> {
    raw_entry_at(r, 0)
}

fn raw_entry_at(r: &Row<'_>, i: usize) -> rusqlite::Result<RawEntry> {
    Ok((r.get(i)?, r.get(i + 1)?, r.get(i + 2)?, r.get(i + 3)?))
}

fn entry_of((seq, time, version, value): RawEntry) -> Result<Entry, Failure> {
    Ok(Entry {
        seq: Seq(seq),
        time: Time(time),
        version: version_of(version)?,
        value: serde_json::from_str::<Value>(&value).map_err(failed)?,
    })
}

fn version_of(n: u64) -> Result<Version, Failure> {
    NonZeroU64::new(n)
        .map(Version)
        .ok_or_else(|| failed("a stored version is 0"))
}

fn schema_of(kind: &str, shape: &str) -> Result<Schema, Failure> {
    let kind = match kind {
        "state" => Kind::State,
        "series" => Kind::Series,
        other => return Err(failed(format!("a stored kind is {other:?}"))),
    };
    Ok(Schema {
        kind,
        shape: serde_json::from_str(shape).map_err(failed)?,
    })
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::State => "state",
        Kind::Series => "series",
    }
}

/// Whether the file keeps each topic as one path, in a `topic` column.
fn has_paths(tx: &Transaction<'_>) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('versions') WHERE name = 'topic')",
        [],
        |r| r.get(0),
    )
}

/// Puts the path-keyed tables aside as `old_*`, without their triggers and
/// indexes, so `TABLES` makes the owner and name tables in their place.
fn set_paths_aside(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "
DROP TRIGGER versions_never_change;
DROP TRIGGER versions_never_go;
DROP TRIGGER entries_never_change;
DROP TRIGGER series_entries_never_go;
DROP TRIGGER removals_never_change;
DROP TRIGGER removals_never_go;
DROP INDEX entries_by_time;
DROP INDEX removals_by_topic;
ALTER TABLE versions RENAME TO old_versions;
ALTER TABLE entries RENAME TO old_entries;
ALTER TABLE removals RENAME TO old_removals;
",
    )
}

/// Copies every row of the `old_*` tables into the owner and name tables,
/// each with its `seq`, `time`, `version`, `kind`, `shape` and `value` as
/// they were and its path split by `split`, then drops the old tables. Answers
/// a line for the log for each topic named by its last segment, for `open`
/// to print once the move is committed.
fn move_paths(tx: &Transaction<'_>) -> Result<Vec<String>, Failure> {
    let paths: Vec<String> = {
        let mut stmt = tx
            .prepare(
                "SELECT topic FROM old_versions UNION SELECT topic FROM old_entries
                 UNION SELECT topic FROM old_removals",
            )
            .map_err(failed)?;
        stmt.query_map([], |r| r.get(0))
            .map_err(failed)?
            .collect::<rusqlite::Result<_>>()
            .map_err(failed)?
    };
    tx.execute_batch("CREATE TEMP TABLE split (topic TEXT PRIMARY KEY, owner TEXT, name TEXT);")
        .map_err(failed)?;
    let mut notes = Vec::new();
    for path in &paths {
        let (topic, by_last) = split(path)?;
        if by_last {
            notes.push(format!(
                "hub: migrated topic {path} as {topic} by its last segment"
            ));
        }
        let [owner, name] = keys(&topic);
        tx.execute(
            "INSERT INTO temp.split (topic, owner, name) VALUES (?1, ?2, ?3)",
            params![path, owner, name],
        )
        .map_err(failed)?;
    }
    tx.execute_batch(
        "
INSERT INTO versions (owner, name, version, seq, kind, shape)
    SELECT s.owner, s.name, o.version, o.seq, o.kind, o.shape
    FROM old_versions o JOIN temp.split s ON s.topic = o.topic;
INSERT INTO entries (seq, owner, name, time, version, value)
    SELECT o.seq, s.owner, s.name, o.time, o.version, o.value
    FROM old_entries o JOIN temp.split s ON s.topic = o.topic;
INSERT INTO removals (seq, owner, name)
    SELECT o.seq, s.owner, s.name
    FROM old_removals o JOIN temp.split s ON s.topic = o.topic;
",
    )
    .map_err(failed)?;
    for table in ["versions", "entries", "removals"] {
        let count = |t: &str| -> Result<i64, Failure> {
            tx.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .map_err(failed)
        };
        let (old, new) = (count(&format!("old_{table}"))?, count(table)?);
        if old != new {
            return Err(failed(format!("{table} kept {new} of {old} rows")));
        }
    }
    tx.execute_batch(
        "DROP TABLE old_versions; DROP TABLE old_entries; DROP TABLE old_removals;
         DROP TABLE temp.split;",
    )
    .map_err(failed)?;
    Ok(notes)
}

/// An old topic path as an owner and a name. If a segment is one of
/// `HEADS`, the first such segment starts the name and all before it is the
/// owner. Otherwise the owner is the longest leading run of segments shaped
/// as node ids and the name the rest; a path of ids alone is its parent's
/// topic named by its last segment, and the `bool` says so. Used only to
/// read a store written before topics had owners.
fn split(path: &str) -> Result<(Topic, bool), Failure> {
    let parsed = Path::parse(path).map_err(failed)?;
    let segments: Vec<&str> = parsed.segments().iter().map(|s| s.as_str()).collect();
    let (at, by_last) = match segments.iter().position(|s| HEADS.contains(s)) {
        Some(head) => (head, false),
        None => {
            let ids = segments.iter().take_while(|s| is_id(s)).count();
            if ids == segments.len() {
                (ids.saturating_sub(1), true)
            } else {
                (ids, false)
            }
        }
    };
    let (owner, name) = segments.split_at(at);
    let owner = Path::new(owner.iter().copied()).map_err(failed)?;
    let name = Name::new(name.iter().copied())
        .map_err(|_| failed(format!("the topic {path:?} has no name")))?;
    Ok((Topic::new(owner, name), by_last))
}

/// The first segments of the names the bridge keeps for a session, which
/// start a name wherever they sit in an old path.
const HEADS: [&str; 8] = [
    "status",
    "turn",
    "usage",
    "report",
    "tasks",
    "conversation",
    "memory",
    "facts",
];

/// Whether a segment has a node id's shape: 8 characters of `a-z0-9`.
fn is_id(segment: &str) -> bool {
    segment.len() == 8
        && segment
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_commit_is_synced_to_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let store = Sqlite::open(&dir.path().join("hub.db")).unwrap();
        let mode: String = store
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        let sync: i64 = store
            .conn
            .pragma_query_value(None, "synchronous", |r| r.get(0))
            .unwrap();
        assert_eq!((mode.as_str(), sync), ("wal", 2), "2 is FULL");
    }

    #[test]
    fn a_topic_named_by_its_last_segment_is_noted_not_printed() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE versions (topic TEXT, version INTEGER, seq INTEGER, kind TEXT, shape TEXT);
             CREATE TABLE entries (seq INTEGER, topic TEXT, time INTEGER, version INTEGER, value TEXT);
             CREATE TABLE removals (seq INTEGER, topic TEXT);
             INSERT INTO versions VALUES ('/nv8w8h9s/e1vtd4iw', 1, 1, 'state', '{}');
             INSERT INTO versions VALUES ('/nv8w8h9s/e1vtd4iw/report', 1, 2, 'state', '{}');
             ALTER TABLE versions RENAME TO old_versions;
             ALTER TABLE entries RENAME TO old_entries;
             ALTER TABLE removals RENAME TO old_removals;",
        )
        .unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute_batch(TABLES).unwrap();
        let notes = move_paths(&tx).unwrap();
        assert_eq!(
            notes,
            ["hub: migrated topic /nv8w8h9s/e1vtd4iw as /nv8w8h9s:e1vtd4iw by its last segment"]
        );
    }
}
