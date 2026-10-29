//! The SQLite tables and every query on them.

use std::num::NonZeroU64;

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{
    Entry, Error, Event, Kind, Path, Schema, Seq, Span, Time, Topic, Value, Version, failed,
};

/// `head` holds the last `Seq` given; it is never derived from the rows,
/// since a state's replaced entry is deleted. The triggers refuse any edit:
/// no version changes or goes, no entry changes, and no series entry goes.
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
CREATE TRIGGER IF NOT EXISTS versions_never_change BEFORE UPDATE ON versions
    BEGIN SELECT RAISE(ABORT, 'a version is never edited'); END;
CREATE TRIGGER IF NOT EXISTS versions_never_go BEFORE DELETE ON versions
    BEGIN SELECT RAISE(ABORT, 'a version is never removed'); END;
CREATE TRIGGER IF NOT EXISTS entries_never_change BEFORE UPDATE ON entries
    BEGIN SELECT RAISE(ABORT, 'an entry is never edited'); END;
CREATE TRIGGER IF NOT EXISTS series_entries_never_go BEFORE DELETE ON entries
    WHEN EXISTS (SELECT 1 FROM versions WHERE topic = OLD.topic AND kind = 'series')
    BEGIN SELECT RAISE(ABORT, 'a series entry is never removed'); END;
";

/// A topic at or below `?1`, whose subtree prefix is `?2`; segments hold no
/// `/`, so a text prefix ending in `/` compares by whole segments.
const IN_SUBTREE: &str = "(topic = ?1 OR substr(topic, 1, length(?2)) = ?2)";

pub(crate) fn open(file: &std::path::Path) -> Result<Connection, Error> {
    let conn = Connection::open(file).map_err(failed)?;
    conn.execute_batch(TABLES).map_err(failed)?;
    Ok(conn)
}

pub(crate) fn head(conn: &Connection) -> Result<Seq, Error> {
    conn.query_row("SELECT seq FROM head", [], |r| r.get(0))
        .map(Seq)
        .map_err(failed)
}

/// Gives out the next `Seq`.
pub(crate) fn next_seq(conn: &Connection) -> Result<Seq, Error> {
    conn.query_row("UPDATE head SET seq = seq + 1 RETURNING seq", [], |r| {
        r.get(0)
    })
    .map(Seq)
    .map_err(failed)
}

pub(crate) fn current(
    conn: &Connection,
    topic: &Topic,
) -> Result<Option<(Version, Schema)>, Error> {
    let row = conn
        .query_row(
            "SELECT version, kind, shape FROM versions WHERE topic = ?1
             ORDER BY version DESC LIMIT 1",
            [topic.to_string()],
            |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()
        .map_err(failed)?;
    row.map(|(version, kind, shape)| Ok((version_of(version)?, schema_of(&kind, &shape)?)))
        .transpose()
}

pub(crate) fn version(
    conn: &Connection,
    topic: &Topic,
    version: Version,
) -> Result<Option<Schema>, Error> {
    let row = conn
        .query_row(
            "SELECT kind, shape FROM versions WHERE topic = ?1 AND version = ?2",
            params![topic.to_string(), version.0.get()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(failed)?;
    row.map(|(kind, shape)| schema_of(&kind, &shape))
        .transpose()
}

pub(crate) fn add_version(
    conn: &Connection,
    seq: Seq,
    topic: &Topic,
    version: Version,
    schema: &Schema,
) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO versions (topic, version, seq, kind, shape) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            topic.to_string(),
            version.0.get(),
            seq.0,
            kind_name(schema.kind),
            schema.shape.to_string()
        ],
    )
    .map_err(failed)?;
    Ok(())
}

/// Stores an entry; a state's new entry replaces its old one.
pub(crate) fn add_entry(
    conn: &Connection,
    kind: Kind,
    topic: &Topic,
    entry: &Entry,
) -> Result<(), Error> {
    if kind == Kind::State {
        conn.execute("DELETE FROM entries WHERE topic = ?1", [topic.to_string()])
            .map_err(failed)?;
    }
    conn.execute(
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

pub(crate) fn latest(conn: &Connection, topic: &Topic) -> Result<Option<Entry>, Error> {
    conn.query_row(
        "SELECT seq, time, version, value FROM entries WHERE topic = ?1 ORDER BY seq DESC LIMIT 1",
        [topic.to_string()],
        raw_entry,
    )
    .optional()
    .map_err(failed)?
    .map(entry_of)
    .transpose()
}

pub(crate) fn range(conn: &Connection, topic: &Topic, span: Span) -> Result<Vec<Entry>, Error> {
    let mut stmt = conn
        .prepare(
            "SELECT seq, time, version, value FROM entries
             WHERE topic = ?1 AND time >= ?2 AND time < ?3 ORDER BY seq",
        )
        .map_err(failed)?;
    let rows = stmt
        .query_map(
            params![topic.to_string(), span.from.0, span.to.0],
            raw_entry,
        )
        .map_err(failed)?;
    rows.map(|r| entry_of(r.map_err(failed)?)).collect()
}

/// The held events at or below `path`, in `Seq` order. The entries are,
/// with `after`, every one after it; without, each state's entry. With them
/// go every `Declared` after `after`, each topic's current `Declared`, and
/// the `Declared` of each version a sent entry names, so an entry, held or
/// live, never comes before its version's `Declared`.
pub(crate) fn held(
    conn: &Connection,
    path: &Path,
    after: Option<Seq>,
) -> Result<Vec<Event>, Error> {
    let at = path.to_string();
    let prefix = if path.segments().is_empty() {
        at.clone()
    } else {
        format!("{at}/")
    };
    // Which entries are sent, for `entries` aliased `e`; `?3` is `after`.
    let sent = match after {
        Some(_) => "e.seq > ?3",
        None => "?3 IS NULL AND e.topic IN (SELECT topic FROM versions WHERE kind = 'state')",
    };
    let versions = format!(
        "SELECT topic, version, seq, kind, shape FROM versions v WHERE {IN_SUBTREE}
         AND (seq > ?3
              OR version = (SELECT max(version) FROM versions WHERE topic = v.topic)
              OR EXISTS (SELECT 1 FROM entries e
                         WHERE e.topic = v.topic AND e.version = v.version AND {sent}))"
    );
    let entries = format!(
        "SELECT topic, seq, time, version, value FROM entries e WHERE {IN_SUBTREE} AND {sent}"
    );
    let after = after.map(|s| s.0);
    let mut events = Vec::new();

    let mut stmt = conn.prepare(&versions).map_err(failed)?;
    let rows = stmt
        .query_map(params![at, prefix, after], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u64>(1)?,
                r.get::<_, u64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(failed)?;
    for row in rows {
        let (topic, version, seq, kind, shape) = row.map_err(failed)?;
        events.push(Event::Declared {
            seq: Seq(seq),
            topic: topic_of(&topic)?,
            version: version_of(version)?,
            schema: schema_of(&kind, &shape)?,
        });
    }

    let mut stmt = conn.prepare(&entries).map_err(failed)?;
    let rows = stmt
        .query_map(params![at, prefix, after], |r| {
            Ok((r.get::<_, String>(0)?, raw_entry_at(r, 1)?))
        })
        .map_err(failed)?;
    for row in rows {
        let (topic, raw) = row.map_err(failed)?;
        events.push(Event::Published {
            topic: topic_of(&topic)?,
            entry: entry_of(raw)?,
        });
    }

    events.sort_by_key(Event::seq);
    Ok(events)
}

type RawEntry = (u64, i64, u64, String);

fn raw_entry(r: &Row<'_>) -> rusqlite::Result<RawEntry> {
    raw_entry_at(r, 0)
}

fn raw_entry_at(r: &Row<'_>, i: usize) -> rusqlite::Result<RawEntry> {
    Ok((r.get(i)?, r.get(i + 1)?, r.get(i + 2)?, r.get(i + 3)?))
}

fn entry_of((seq, time, version, value): RawEntry) -> Result<Entry, Error> {
    Ok(Entry {
        seq: Seq(seq),
        time: Time(time),
        version: version_of(version)?,
        value: serde_json::from_str::<Value>(&value).map_err(failed)?,
    })
}

fn version_of(n: u64) -> Result<Version, Error> {
    NonZeroU64::new(n)
        .map(Version)
        .ok_or_else(|| failed("a stored version is 0"))
}

fn topic_of(s: &str) -> Result<Topic, Error> {
    Path::parse(s).map_err(failed)
}

fn schema_of(kind: &str, shape: &str) -> Result<Schema, Error> {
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
