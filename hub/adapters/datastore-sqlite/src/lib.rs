//! `hub-datastore-sqlite` fills `Datastore` as `hub/docs/design.md` §4
//! defines it, on one SQLite file.

use std::num::NonZeroU64;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use hub::{
    Change, Current, Datastore, Entry, Failure, Held, Kind, Path, Schema, Seq, Span, Standing,
    Time, Topic, Value, Version,
};

/// `head` holds the last `Seq` saved; it is never derived from the rows,
/// since a state's replaced entry is deleted. A removal is a row of its own,
/// and a topic's present is its rows after its last. The triggers refuse any
/// edit: no version or removal changes or goes, no entry changes, and no
/// series entry goes.
const TABLES: &str = "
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

/// The `Seq` of the last removal of the topic `$topic` names, `0` if none;
/// a topic's present is what was saved after it.
macro_rules! since {
    ($topic:literal) => {
        concat!(
            "COALESCE((SELECT MAX(r.seq) FROM removals r WHERE r.topic = ",
            $topic,
            "), 0)"
        )
    };
}

/// A topic at or below `?1`, whose subtree prefix is `?2`; segments hold no
/// `/`, so a text prefix ending in `/` compares by whole segments.
const IN_SUBTREE: &str = "(topic = ?1 OR substr(topic, 1, length(?2)) = ?2)";

fn failed(why: impl std::fmt::Display) -> Failure {
    Failure(why.to_string())
}

/// The hub's store, in one SQLite file.
#[derive(Debug)]
pub struct Sqlite {
    conn: Connection,
}

impl Sqlite {
    /// Opens the store at `file`, making it if it does not exist.
    pub fn open(file: &std::path::Path) -> Result<Sqlite, Failure> {
        let conn = Connection::open(file).map_err(failed)?;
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
        conn.execute_batch(TABLES).map_err(failed)?;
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
        let row = self
            .conn
            .query_row(
                concat!(
                    "SELECT seq, version, kind, shape, ",
                    since!("?1"),
                    " FROM versions WHERE topic = ?1 ORDER BY version DESC LIMIT 1"
                ),
                [topic.to_string()],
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
        let row = self
            .conn
            .query_row(
                concat!(
                    "SELECT kind, shape FROM versions WHERE topic = ?1 AND version = ?2 AND seq > ",
                    since!("?1")
                ),
                params![topic.to_string(), version.0.get()],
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
                    "SELECT seq, time, version, value FROM entries WHERE topic = ?1 AND seq > ",
                    since!("?1"),
                    " ORDER BY seq DESC LIMIT 1"
                ),
                [topic.to_string()],
                raw_entry,
            )
            .optional()
            .map_err(failed)?
            .map(entry_of)
            .transpose()
    }

    fn range(&self, topic: &Topic, span: Span) -> Result<Vec<Entry>, Failure> {
        let mut stmt = self
            .conn
            .prepare(concat!(
                "SELECT seq, time, version, value FROM entries
                 WHERE topic = ?1 AND time >= ?2 AND time < ?3 AND seq > ",
                since!("?1"),
                " ORDER BY seq"
            ))
            .map_err(failed)?;
        let rows = stmt
            .query_map(
                params![topic.to_string(), span.from.0, span.to.0],
                raw_entry,
            )
            .map_err(failed)?;
        rows.map(|r| entry_of(r.map_err(failed)?)).collect()
    }

    fn topics(&self, path: &Path) -> Result<Vec<Topic>, Failure> {
        let (at, prefix) = subtree(path);
        let topics = format!(
            "SELECT DISTINCT topic FROM versions WHERE {IN_SUBTREE} AND seq > {}",
            since!("versions.topic")
        );
        let mut stmt = self.conn.prepare(&topics).map_err(failed)?;
        let rows = stmt
            .query_map(params![at, prefix], |r| r.get::<_, String>(0))
            .map_err(failed)?;
        rows.map(|r| topic_of(&r.map_err(failed)?)).collect()
    }

    fn held(&self, path: &Path, after: Option<Seq>) -> Result<Held, Failure> {
        let (at, prefix) = subtree(path);
        // Which entries are held; `?3` is `after`.
        let which = match after {
            Some(_) => "seq > ?3",
            None => "?3 IS NULL AND topic IN (SELECT topic FROM versions WHERE kind = 'state')",
        };
        let versions = format!(
            "SELECT topic, seq, version, kind, shape FROM versions WHERE {IN_SUBTREE} AND seq > {}",
            since!("versions.topic")
        );
        let entries = format!(
            "SELECT topic, seq, time, version, value FROM entries
             WHERE {IN_SUBTREE} AND {which} AND seq > {}",
            since!("entries.topic")
        );
        let removals =
            format!("SELECT topic, seq FROM removals WHERE {IN_SUBTREE} AND seq > ?3 ORDER BY seq");
        let mut held = Held::default();

        let mut stmt = self.conn.prepare(&versions).map_err(failed)?;
        let rows = stmt
            .query_map(params![at, prefix], |r| {
                Ok((r.get::<_, String>(0)?, raw_version_at(r, 1)?))
            })
            .map_err(failed)?;
        for row in rows {
            let (topic, raw) = row.map_err(failed)?;
            held.versions.push((topic_of(&topic)?, current_of(raw)?));
        }

        let mut stmt = self.conn.prepare(&entries).map_err(failed)?;
        let rows = stmt
            .query_map(params![at, prefix, after.map(|s| s.0)], |r| {
                Ok((r.get::<_, String>(0)?, raw_entry_at(r, 1)?))
            })
            .map_err(failed)?;
        for row in rows {
            let (topic, raw) = row.map_err(failed)?;
            held.entries.push((topic_of(&topic)?, entry_of(raw)?));
        }

        if let Some(after) = after {
            let mut stmt = self.conn.prepare(&removals).map_err(failed)?;
            let rows = stmt
                .query_map(params![at, prefix, after.0], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
                })
                .map_err(failed)?;
            for row in rows {
                let (topic, seq) = row.map_err(failed)?;
                held.removals.push((topic_of(&topic)?, Seq(seq)));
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
                        "DELETE FROM entries WHERE topic = ?1 AND seq > ",
                        since!("?1")
                    ),
                    [topic.to_string()],
                )
                .map_err(failed)?;
                add_entry(&tx, topic, entry)?;
                entry.seq
            }
            Change::Remove(removals) => {
                let mut last = None;
                for (topic, seq) in removals {
                    tx.execute(
                        "INSERT INTO removals (seq, topic) VALUES (?1, ?2)",
                        params![seq.0, topic.to_string()],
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

/// A path as text, and the prefix every topic below it starts with.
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
    tx.execute(
        "INSERT INTO versions (topic, version, seq, kind, shape) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            topic.to_string(),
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
    tx.execute(
        "INSERT INTO entries (seq, topic, time, version, value) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            entry.seq.0,
            topic.to_string(),
            entry.time.0,
            entry.version.0.get(),
            entry.value.to_string()
        ],
    )
    .map_err(failed)?;
    Ok(())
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

fn topic_of(s: &str) -> Result<Topic, Failure> {
    Path::parse(s).map_err(failed)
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
}
