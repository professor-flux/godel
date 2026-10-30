//! A datastore in memory that can be told to fail or panic, for the suite
//! that runs on every store.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hub::{
    Change, Current, Datastore, Entry, Failure, Held, Kind, Path, Schema, Seq, Span, Topic, Version,
};

/// What a [`Memory`] holds.
#[derive(Debug, Default)]
struct Rows {
    head: u64,
    /// Every version of a topic, oldest first.
    versions: BTreeMap<Topic, Vec<Current>>,
    /// A state's one entry or a series' entries, in `Seq` order.
    entries: BTreeMap<Topic, Vec<Entry>>,
}

/// The dials that make a [`Memory`] fail; clones share them.
#[derive(Clone, Debug)]
pub struct Switch {
    /// Port calls so far since the dials were last set.
    calls: Arc<AtomicUsize>,
    /// Calls beyond this many answer `Failure`.
    after: Arc<AtomicUsize>,
    /// The next call panics, once.
    panic_once: Arc<AtomicBool>,
}

impl Switch {
    /// Every port call after the next `after` answers `Failure`.
    pub fn fail_after(&self, after: usize) {
        self.calls.store(0, Ordering::SeqCst);
        self.after.store(after, Ordering::SeqCst);
    }

    /// Every port call answers again.
    pub fn restore(&self) {
        self.after.store(usize::MAX, Ordering::SeqCst);
    }

    /// The next port call panics while it holds the store.
    pub fn panic_once(&self) {
        self.panic_once.store(true, Ordering::SeqCst);
    }

    fn enter(&self) -> Result<(), Failure> {
        if self.panic_once.swap(false, Ordering::SeqCst) {
            panic!("the memory store panicked on purpose");
        }
        if self.calls.fetch_add(1, Ordering::SeqCst) >= self.after.load(Ordering::SeqCst) {
            return Err(Failure("the memory store is told to fail".into()));
        }
        Ok(())
    }
}

/// The datastore over maps; it keeps what `Sqlite` keeps.
#[derive(Debug)]
pub struct Memory {
    rows: Mutex<Rows>,
    switch: Switch,
}

impl Memory {
    /// A store that works until its [`Switch`] says otherwise.
    pub fn new() -> Memory {
        Memory {
            rows: Mutex::new(Rows::default()),
            switch: Switch {
                calls: Arc::new(AtomicUsize::new(0)),
                after: Arc::new(AtomicUsize::new(usize::MAX)),
                panic_once: Arc::new(AtomicBool::new(false)),
            },
        }
    }

    /// The dials, to keep after the store moves into a hub.
    pub fn switch(&self) -> Switch {
        self.switch.clone()
    }

    fn rows(&self) -> Result<MutexGuard<'_, Rows>, Failure> {
        self.switch.enter()?;
        Ok(self.rows.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Datastore for Memory {
    fn head(&self) -> Result<Seq, Failure> {
        Ok(Seq(self.rows()?.head))
    }

    fn current(&self, topic: &Topic) -> Result<Option<Current>, Failure> {
        Ok(self
            .rows()?
            .versions
            .get(topic)
            .and_then(|all| all.last().cloned()))
    }

    fn version(&self, topic: &Topic, version: Version) -> Result<Option<Schema>, Failure> {
        Ok(self.rows()?.versions.get(topic).and_then(|all| {
            all.iter()
                .find(|c| c.version == version)
                .map(|c| c.schema.clone())
        }))
    }

    fn latest(&self, topic: &Topic) -> Result<Option<Entry>, Failure> {
        Ok(self
            .rows()?
            .entries
            .get(topic)
            .and_then(|all| all.last().cloned()))
    }

    fn range(&self, topic: &Topic, span: Span) -> Result<Vec<Entry>, Failure> {
        Ok(self
            .rows()?
            .entries
            .get(topic)
            .into_iter()
            .flatten()
            .filter(|e| span.from <= e.time && e.time < span.to)
            .cloned()
            .collect())
    }

    fn held(&self, path: &Path, after: Option<Seq>) -> Result<Held, Failure> {
        let rows = self.rows()?;
        let mut held = Held::default();
        for (topic, all) in rows.versions.iter().filter(|(t, _)| t.is_at_or_below(path)) {
            held.versions
                .extend(all.iter().map(|c| (topic.clone(), c.clone())));
            let state = all.last().is_some_and(|c| c.schema.kind == Kind::State);
            for entry in rows.entries.get(topic).into_iter().flatten() {
                let kept = match after {
                    Some(after) => entry.seq > after,
                    None => state,
                };
                if kept {
                    held.entries.push((topic.clone(), entry.clone()));
                }
            }
        }
        Ok(held)
    }

    fn save(&mut self, change: Change) -> Result<(), Failure> {
        let mut rows = self.rows()?;
        let seq = match change {
            Change::Declare(topic, current) => {
                let seq = current.seq;
                rows.versions.entry(topic).or_default().push(current);
                seq
            }
            Change::Append(topic, entry) => {
                let seq = entry.seq;
                rows.entries.entry(topic).or_default().push(entry);
                seq
            }
            Change::Replace(topic, entry) => {
                let seq = entry.seq;
                rows.entries.insert(topic, vec![entry]);
                seq
            }
        };
        rows.head = seq.0;
        Ok(())
    }
}
