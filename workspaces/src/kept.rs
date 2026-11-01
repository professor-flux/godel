//! The kept tree: every process's path, command, kind and folder, as the `tree` port
//! keeps it, and how what is read back joins what the holders hold.

use std::collections::{BTreeMap, BTreeSet};

use futures::channel::oneshot;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wire::Path;

use crate::ports::Entry;
use crate::{Command, Folder, Kind, Process};

/// What is kept of one process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// What it runs.
    pub command: Command,
    /// What it is in the tree.
    pub kind: Kind,
    /// Where it starts.
    pub folder: Folder,
}

impl Record {
    /// What is kept of `process`.
    pub(crate) fn of(process: &Process) -> Record {
        Record {
            command: process.command.clone(),
            kind: process.kind,
            folder: process.folder.clone(),
        }
    }
}

/// Every kept process, in the order of their paths. It is kept as
/// `[KeptProcess]`, whose shape is pinned.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<KeptProcess>", into = "Vec<KeptProcess>")]
pub struct Kept(Vec<(Path, Record)>);

// The kept tree as the hub keeps it has types of its own, so the core's
// public types can change without changing its shape. Their schemas take
// their descriptions from doc comments, so these carry plain comments
// only: the shape is pinned by `kept_shape_is_pinned`.

// One kept process: its place in the tree, what it runs, what it is and
// where it starts. A path's own schema is wire's, so it is kept as a
// string, read back as a path.
#[derive(Serialize, Deserialize, JsonSchema)]
struct KeptProcess {
    #[schemars(with = "String")]
    path: Path,
    command: KeptCommand,
    kind: KeptKind,
    folder: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
enum KeptKind {
    Plain,
    Session,
}

// The shape a build kept a tree in before processes had kinds and folders.
mod older {
    use super::{JsonSchema, KeptCommand, Path};
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, JsonSchema)]
    pub(super) struct KeptProcess {
        #[schemars(with = "String")]
        pub(super) path: Path,
        pub(super) command: KeptCommand,
    }
}

// A command: its arguments, the program first, and the variables added to
// its environment.
#[derive(Serialize, Deserialize, JsonSchema)]
struct KeptCommand {
    #[schemars(length(min = 1))]
    argv: Vec<String>,
    env: Vec<(String, String)>,
}

impl TryFrom<Vec<KeptProcess>> for Kept {
    type Error = &'static str;

    fn try_from(processes: Vec<KeptProcess>) -> Result<Kept, Self::Error> {
        let processes = processes.into_iter().map(|p| {
            let mut argv = p.command.argv.into_iter();
            let program = argv
                .next()
                .ok_or("a kept command has at least one argument")?;
            let command = Command {
                program,
                args: argv.collect(),
                env: p.command.env,
            };
            let kind = match p.kind {
                KeptKind::Plain => Kind::Plain,
                KeptKind::Session => Kind::Session,
            };
            let folder = Folder::parse(p.folder).map_err(|_| "a folder is absolute")?;
            let record = Record {
                command,
                kind,
                folder,
            };
            Ok((p.path, record))
        });
        Ok(Kept::of(
            processes.collect::<Result<Vec<_>, Self::Error>>()?,
        ))
    }
}

impl From<Kept> for Vec<KeptProcess> {
    fn from(kept: Kept) -> Vec<KeptProcess> {
        kept.0
            .into_iter()
            .map(|(path, record)| KeptProcess {
                path,
                command: KeptCommand {
                    argv: std::iter::once(record.command.program)
                        .chain(record.command.args)
                        .collect(),
                    env: record.command.env,
                },
                kind: match record.kind {
                    Kind::Plain => KeptKind::Plain,
                    Kind::Session => KeptKind::Session,
                },
                folder: record.folder.into(),
            })
            .collect()
    }
}

impl Kept {
    /// The tree of `processes`, one per path, a later one winning.
    pub fn of(processes: impl IntoIterator<Item = (Path, Record)>) -> Kept {
        let by_path: BTreeMap<Path, Record> = processes.into_iter().collect();
        Kept(by_path.into_iter().collect())
    }

    /// What is kept at `path`.
    fn get(&self, path: &Path) -> Option<&Record> {
        self.0.iter().find(|(p, _)| p == path).map(|(_, r)| r)
    }
}

/// The JSON Schema of [`Kept`], the shape its topic is declared with.
pub fn shape() -> Value {
    wire::schema_of::<Vec<KeptProcess>>()
}

/// The JSON Schema of the shape an older build kept a tree in.
pub fn older_shape() -> Value {
    wire::schema_of::<Vec<older::KeptProcess>>()
}

/// The tree an entry keeps, if its shape is `shape()` or an older build's,
/// compared as JSON, and its value is of it. An older build's process is
/// plain, and in `root`.
fn read(entry: &Entry, root: &Folder) -> Option<Kept> {
    if entry.shape == shape() {
        return serde_json::from_value(entry.value.clone()).ok();
    }
    if entry.shape != older_shape() {
        return None;
    }
    let older: Vec<older::KeptProcess> = serde_json::from_value(entry.value.clone()).ok()?;
    let processes = older.into_iter().map(|p| KeptProcess {
        path: p.path,
        command: p.command,
        kind: KeptKind::Plain,
        folder: root.clone().into(),
    });
    Kept::try_from(processes.collect::<Vec<_>>()).ok()
}

/// What is kept once the tree read back joins what is held: a `held`
/// record wins at its path, a `kept` one at or below an `ended` path is
/// dropped, and every other kept one is saved. Gives the tree and the paths
/// saved.
fn merge(held: &[(Path, Record)], kept: Kept, ended: &[Path]) -> (Kept, Vec<Path>) {
    let is_held = |path: &Path| held.iter().any(|(p, _)| p == path);
    let saved: Vec<(Path, Record)> = Kept::of(kept.0)
        .0
        .into_iter()
        .filter(|(p, _)| !is_held(p) && !ended.iter().any(|e| p.is_at_or_below(e)))
        .collect();
    let paths = saved.iter().map(|(p, _)| p.clone()).collect();
    (
        Kept::of(saved.into_iter().chain(held.iter().cloned())),
        paths,
    )
}

/// Whether the daemon has read the kept tree.
#[derive(Debug)]
pub(crate) enum TreeState {
    /// Not yet: the hub has not answered. Nothing is written, the paths
    /// ends removed meanwhile are dropped from what is read, and the holders
    /// `found` before it, which know no kind or folder, are given theirs.
    Unread {
        ended: Vec<Path>,
        found: BTreeSet<Path>,
    },
    /// It is read, and each change is written.
    Read,
    /// It is in a shape this build does not know, so it is never read,
    /// declared over or written, and the holders `found` are never given
    /// their kind or folder.
    Foreign { found: BTreeSet<Path> },
}

/// What the daemon keeps, and how far the hub has taken it: each change
/// counts one, and the one writer sends the latest.
#[derive(Debug)]
pub(crate) struct Keeping {
    tree: TreeState,
    kept: BTreeMap<Path, Record>,
    /// The latest change made.
    changes: u64,
    /// The latest change the hub took.
    taken: u64,
    /// Whether the hub took the last call made to it.
    reachable: bool,
    /// Wakes the writer once a change is due.
    wake: Option<oneshot::Sender<()>>,
    /// Calls waiting until the hub takes their change.
    writes: Vec<(u64, oneshot::Sender<()>)>,
}

impl Default for Keeping {
    fn default() -> Keeping {
        Keeping {
            tree: TreeState::Unread {
                ended: Vec::new(),
                found: BTreeSet::new(),
            },
            kept: BTreeMap::new(),
            changes: 0,
            taken: 0,
            reachable: true,
            wake: None,
            writes: Vec::new(),
        }
    }
}

/// What joining the kept tree read gives.
#[derive(Debug, Default)]
pub(crate) struct Joined {
    /// Each process it saves, which no holder holds.
    pub(crate) saved: Vec<(Path, Record)>,
    /// Each process a holder holds whose kind or folder it gave.
    pub(crate) placed: Vec<(Path, Record)>,
}

/// What the writer does next.
pub(crate) enum Step {
    /// Waits until the hub answers again.
    Answers,
    /// Reads the kept tree.
    Read,
    /// Writes the tree as it is at this change.
    Write(u64, Kept),
    /// Waits until a change is due; an error is the daemon gone.
    Wait(oneshot::Receiver<()>),
    /// Never writes.
    Stop,
}

impl Keeping {
    /// Whether the kept tree is read, so a path it does not keep holds
    /// nothing.
    pub(crate) fn is_read(&self) -> bool {
        matches!(self.tree, TreeState::Read)
    }

    /// Whether `path` is of a holder whose kind and folder only a tree
    /// not read can give.
    pub(crate) fn unplaced(&self, path: &Path) -> bool {
        match &self.tree {
            TreeState::Unread { found, .. } | TreeState::Foreign { found } => found.contains(path),
            TreeState::Read => false,
        }
    }

    /// What is kept at `path`.
    pub(crate) fn kept(&self, path: &Path) -> Option<&Record> {
        self.kept.get(path)
    }

    /// The latest change made.
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// Keeps `record` at `path`.
    pub(crate) fn keep(&mut self, path: &Path, record: &Record) {
        if self.kept.get(path) != Some(record) {
            self.kept.insert(path.clone(), record.clone());
            self.changed();
        }
    }

    /// A holder was found at `path` before the read.
    pub(crate) fn found(&mut self, path: &Path) {
        if let TreeState::Unread { found, .. } = &mut self.tree {
            found.insert(path.clone());
        }
    }

    /// A start gave `path` its kind and folder: what the read holds there
    /// gives neither.
    pub(crate) fn started(&mut self, path: &Path) {
        if let TreeState::Unread { found, .. } | TreeState::Foreign { found } = &mut self.tree {
            found.remove(path);
        }
    }

    /// Keeps nothing at `path`.
    pub(crate) fn unkeep(&mut self, path: &Path) {
        if self.kept.remove(path).is_some() {
            self.changed();
        }
    }

    /// An end began at `path`: what is read at or below it is dropped.
    pub(crate) fn ended(&mut self, path: &Path) {
        if let TreeState::Unread { ended, .. } = &mut self.tree {
            ended.push(path.clone());
        }
    }

    fn changed(&mut self) {
        self.changes += 1;
        if let Some(wake) = self.wake.take() {
            let _ = wake.send(());
        }
    }

    /// What a call that changed what is kept waits on before it answers:
    /// the hub taking that change. None when nothing is written, or the
    /// hub does not answer, so the call answers at once.
    pub(crate) fn written(&mut self) -> Option<oneshot::Receiver<()>> {
        if !self.is_read() || !self.reachable || self.taken >= self.changes {
            return None;
        }
        let (done, written) = oneshot::channel();
        self.writes.push((self.changes, done));
        Some(written)
    }

    /// What the writer does next.
    pub(crate) fn step(&mut self) -> Step {
        if !self.reachable {
            return Step::Answers;
        }
        match self.tree {
            TreeState::Unread { .. } => Step::Read,
            TreeState::Foreign { .. } => Step::Stop,
            TreeState::Read if self.changes > self.taken => {
                Step::Write(self.changes, Kept(self.kept.clone().into_iter().collect()))
            }
            TreeState::Read => {
                let (wake, woken) = oneshot::channel();
                self.wake = Some(wake);
                Step::Wait(woken)
            }
        }
    }

    /// The hub took the tree as it was at `change`.
    pub(crate) fn took(&mut self, change: u64) {
        self.taken = self.taken.max(change);
        let (done, waiting) = std::mem::take(&mut self.writes)
            .into_iter()
            .partition(|(c, _)| *c <= change);
        self.writes = waiting;
        for (_, done) in done {
            let _ = done.send(());
        }
    }

    /// The hub did not take a call: every call waiting on it answers now,
    /// and those after at once, until it answers again.
    pub(crate) fn lost(&mut self) {
        self.reachable = false;
        for (_, done) in self.writes.drain(..) {
            let _ = done.send(());
        }
    }

    /// The hub answers again.
    pub(crate) fn answers(&mut self) {
        self.reachable = true;
    }

    /// Joins the kept tree read, `entry`, to what is kept. A tree in a
    /// shape this build does not know is never read; one read before is
    /// not read again. An older build's process is plain, and in `root`.
    pub(crate) fn read(&mut self, entry: Option<&Entry>, root: &Folder) -> Joined {
        let TreeState::Unread { ended, found } = &self.tree else {
            return Joined::default();
        };
        let (ended, found) = (ended.clone(), found.clone());
        let read = match entry {
            None => Kept::default(),
            Some(entry) => match read(entry, root) {
                Some(read) => read,
                None => {
                    self.tree = TreeState::Foreign { found };
                    return Joined::default();
                }
            },
        };
        let mut placed = Vec::new();
        let mut held: Vec<(Path, Record)> = self.kept.clone().into_iter().collect();
        for (path, record) in &mut held {
            if let Some(kept) = read.get(path).filter(|_| found.contains(path))
                && (kept.kind, &kept.folder) != (record.kind, &record.folder)
            {
                record.kind = kept.kind;
                record.folder = kept.folder.clone();
                placed.push((path.clone(), record.clone()));
            }
        }
        let (merged, saved) = merge(&held, read.clone(), &ended);
        let differs = merged != Kept::of(read.0);
        self.kept = merged.0.into_iter().collect();
        self.tree = TreeState::Read;
        // What was read is what the hub holds; only a difference is due.
        self.taken = self.changes;
        if differs {
            self.changed();
        }
        let saved = saved
            .into_iter()
            .filter_map(|p| self.kept.get(&p).map(|r| (p, r.clone())))
            .collect();
        Joined { saved, placed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Path {
        Path::parse(text).unwrap()
    }

    fn root() -> Folder {
        Folder::parse("/root").unwrap()
    }

    /// What is kept of a plain process running `command`, in the root.
    fn r(command: Command) -> Record {
        Record {
            command,
            kind: Kind::Plain,
            folder: root(),
        }
    }

    fn entry(version: u64, shape: Value, kept: &Kept) -> Entry {
        Entry {
            version,
            shape,
            value: serde_json::to_value(kept).unwrap(),
        }
    }

    #[test]
    fn merge_held_wins() {
        let held = [(p("/a"), r(Command::new("new")))];
        let kept = Kept::of([
            (p("/a"), r(Command::new("old"))),
            (p("/b"), r(Command::new("b"))),
        ]);
        let (merged, saved) = merge(&held, kept, &[]);
        assert_eq!(
            merged,
            Kept::of([
                (p("/a"), r(Command::new("new"))),
                (p("/b"), r(Command::new("b")))
            ])
        );
        assert_eq!(saved, [p("/b")]);
    }

    #[test]
    fn merge_drops_ended() {
        let held = [(p("/w/new"), r(Command::new("new")))];
        let kept = Kept::of([
            (p("/w"), r(Command::new("w"))),
            (p("/w/old"), r(Command::new("old"))),
            (p("/wx"), r(Command::new("wx"))),
        ]);
        let (merged, saved) = merge(&held, kept, &[p("/w")]);
        assert_eq!(
            merged,
            Kept::of([
                (p("/w/new"), r(Command::new("new"))),
                (p("/wx"), r(Command::new("wx"))),
            ])
        );
        assert_eq!(saved, [p("/wx")]);
    }

    #[test]
    fn read_unknown_shape_is_none() {
        let kept = Kept::of([(p("/a"), r(Command::new("a")))]);
        let newer = serde_json::json!({ "title": "a shape of a newer build" });
        assert_eq!(read(&entry(1, newer, &kept), &root()), None);
    }

    #[test]
    fn read_known_shape_at_another_version() {
        let kept = Kept::of([(p("/a"), r(Command::new("a").arg("x")))]);
        assert_eq!(read(&entry(7, shape(), &kept), &root()), Some(kept));
    }

    /// The tree the writer would send next, and its change.
    fn due(keeping: &mut Keeping) -> Option<(u64, Kept)> {
        match keeping.step() {
            Step::Write(change, kept) => Some((change, kept)),
            _ => None,
        }
    }

    #[test]
    fn the_writer_sends_only_the_latest_change() {
        let mut keeping = Keeping::default();
        assert!(keeping.read(None, &root()).saved.is_empty());
        assert_eq!(due(&mut keeping), None);
        let (a, b, c) = (
            r(Command::new("a")),
            r(Command::new("b")),
            r(Command::new("c")),
        );

        keeping.keep(&p("/a"), &a);
        let first = Kept::of([(p("/a"), a.clone())]);
        assert_eq!(due(&mut keeping), Some((1, first)));
        // Two changes while the first is being sent.
        keeping.keep(&p("/b"), &b);
        let mut second = keeping.written().unwrap();
        keeping.keep(&p("/c"), &c);
        keeping.took(1);
        assert_eq!(second.try_recv(), Ok(None), "a later change answered early");
        let all = Kept::of([(p("/a"), a), (p("/b"), b), (p("/c"), c)]);
        assert_eq!(due(&mut keeping), Some((3, all)));
        keeping.took(3);
        assert_eq!(second.try_recv(), Ok(Some(())));
        assert_eq!(due(&mut keeping), None);
    }

    #[test]
    fn an_older_entry_reads_as_plain_in_the_root() {
        let older = Entry {
            version: 1,
            shape: older_shape(),
            value: serde_json::json!([{ "path": "/a/b", "command": { "argv": ["a"], "env": [] } }]),
        };
        assert_eq!(
            read(&older, &root()),
            Some(Kept::of([(p("/a/b"), r(Command::new("a")))]))
        );
    }

    #[test]
    fn a_found_holder_takes_its_kind_and_folder_from_the_tree() {
        let session = Record {
            kind: Kind::Session,
            folder: Folder::parse("/work").unwrap(),
            ..r(Command::new("agent"))
        };
        let mut keeping = Keeping::default();
        keeping.keep(&p("/found"), &r(Command::new("agent")));
        keeping.found(&p("/found"));
        keeping.keep(&p("/started"), &r(Command::new("new")));
        keeping.found(&p("/started"));
        keeping.started(&p("/started"));
        assert!(keeping.unplaced(&p("/found")));
        assert!(!keeping.unplaced(&p("/started")));

        let tree = Kept::of([
            (p("/found"), session.clone()),
            (p("/started"), session.clone()),
        ]);
        let joined = keeping.read(Some(&entry(1, shape(), &tree)), &root());
        assert_eq!(joined.placed, [(p("/found"), session.clone())]);
        assert_eq!(keeping.kept(&p("/found")), Some(&session));
        assert_eq!(keeping.kept(&p("/started")), Some(&r(Command::new("new"))));
    }

    #[test]
    fn kept_is_what_a_process_needs_again() {
        let kept = Kept::of([(p("/a"), r(Command::new("a").env("K", "V")))]);
        assert_eq!(
            serde_json::to_value(&kept).unwrap(),
            serde_json::json!([{
                "path": "/a",
                "command": { "argv": ["a"], "env": [["K", "V"]] },
                "kind": "Plain",
                "folder": "/root",
            }])
        );
    }
}
