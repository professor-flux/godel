//! The kept tree: every project's path, label and folder, and every
//! process's path, label, command, kind and folder, as the `tree` port keeps
//! it, and how what is read back joins what the holders hold.

use std::collections::{BTreeMap, BTreeSet};

use futures::channel::oneshot;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wire::Path;

use crate::ports::Entry;
use crate::{Command, Folder, Identity, Kind, Label, Process, Project, Refused};

/// What is kept of one process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// What the user sees.
    pub label: Label,
    /// What it runs.
    pub command: Command,
    /// What it is in the tree.
    pub kind: Kind,
    /// Where it starts.
    pub folder: Folder,
    /// What names it to its agent, once the agent has said; only a session
    /// has one.
    pub identity: Option<Identity>,
    /// Whether its identity is the one it hands over, to the next session
    /// of its agent that starts in its folder.
    pub handing: bool,
}

impl Record {
    /// What is kept of `process`.
    pub(crate) fn of(process: &Process) -> Record {
        Record {
            label: process.label.clone(),
            command: process.command.clone(),
            kind: process.kind,
            folder: process.folder.clone(),
            identity: None,
            handing: false,
        }
    }
}

/// What is kept of one project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shelf {
    /// What the user sees.
    pub label: Label,
    /// Where what starts in it starts.
    pub folder: Folder,
}

impl Shelf {
    /// The project at `path` this keeps.
    pub(crate) fn project(&self, path: &Path) -> Project {
        Project {
            path: path.clone(),
            label: self.label.clone(),
            folder: self.folder.clone(),
        }
    }
}

/// What is kept at one path: a project or a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    /// A project.
    Project(Shelf),
    /// A process.
    Process(Record),
}

/// Every kept node, in the order of their paths. It is kept as
/// `[KeptNode]`, whose shape is pinned.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<KeptNode>", into = "Vec<KeptNode>")]
pub struct Kept(Vec<(Path, Node)>);

// The kept tree as the hub keeps it has types of its own, so the core's
// public types can change without changing its shape. Their schemas take
// their descriptions from doc comments, so these carry plain comments
// only: the shape is pinned by `kept_shape_is_pinned`.

// One kept node, a project or a process.
#[derive(Serialize, Deserialize, JsonSchema)]
enum KeptNode {
    Project(KeptProject),
    Process(KeptProcess),
}

// One kept project: its place in the tree, what the user sees, and where
// what starts in it starts. A path's own schema is wire's, so it is kept as
// a string, read back as a path.
#[derive(Serialize, Deserialize, JsonSchema)]
struct KeptProject {
    #[schemars(with = "String")]
    path: Path,
    label: String,
    folder: String,
}

// One kept process: its place in the tree, what the user sees, what it
// runs, what it is, where it starts, what names it to its agent, and
// whether that name is handed over.
#[derive(Serialize, Deserialize, JsonSchema)]
struct KeptProcess {
    #[schemars(with = "String")]
    path: Path,
    label: String,
    command: KeptCommand,
    kind: KeptKind,
    folder: String,
    identity: Option<KeptIdentity>,
    handing: bool,
}

// An agent's name and the id of its conversation.
#[derive(Serialize, Deserialize, JsonSchema)]
struct KeptIdentity {
    agent: String,
    id: String,
}

#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
enum KeptKind {
    Plain,
    Session,
}

// The shapes older builds kept a tree in: before processes had identities,
// before nodes had labels and projects existed, and before that, before
// processes had kinds and folders. Each keeps its type's name, which its
// schema's title is.
mod older {
    use super::{JsonSchema, KeptCommand, KeptKind, KeptProject, Path};
    use serde::{Deserialize, Serialize};

    pub(super) mod labelled {
        use super::{Deserialize, JsonSchema, KeptCommand, KeptKind, KeptProject, Path, Serialize};

        #[derive(Serialize, Deserialize, JsonSchema)]
        pub(crate) enum KeptNode {
            Project(KeptProject),
            Process(KeptProcess),
        }

        #[derive(Serialize, Deserialize, JsonSchema)]
        pub(crate) struct KeptProcess {
            #[schemars(with = "String")]
            pub(crate) path: Path,
            pub(crate) label: String,
            pub(crate) command: KeptCommand,
            pub(crate) kind: KeptKind,
            pub(crate) folder: String,
        }
    }

    pub(super) mod placed {
        use super::{Deserialize, JsonSchema, KeptCommand, KeptKind, Path, Serialize};

        #[derive(Serialize, Deserialize, JsonSchema)]
        pub(crate) struct KeptProcess {
            #[schemars(with = "String")]
            pub(crate) path: Path,
            pub(crate) command: KeptCommand,
            pub(crate) kind: KeptKind,
            pub(crate) folder: String,
        }
    }

    pub(super) mod oldest {
        use super::{Deserialize, JsonSchema, KeptCommand, Path, Serialize};

        #[derive(Serialize, Deserialize, JsonSchema)]
        pub(crate) struct KeptProcess {
            #[schemars(with = "String")]
            pub(crate) path: Path,
            pub(crate) command: KeptCommand,
        }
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

impl TryFrom<KeptCommand> for Command {
    type Error = &'static str;

    fn try_from(kept: KeptCommand) -> Result<Command, Self::Error> {
        let mut argv = kept.argv.into_iter();
        let program = argv
            .next()
            .ok_or("a kept command has at least one argument")?;
        Ok(Command {
            program,
            args: argv.collect(),
            env: kept.env,
        })
    }
}

impl From<Command> for KeptCommand {
    fn from(command: Command) -> KeptCommand {
        KeptCommand {
            argv: std::iter::once(command.program)
                .chain(command.args)
                .collect(),
            env: command.env,
        }
    }
}

impl From<older::labelled::KeptNode> for KeptNode {
    /// A node kept before processes had identities: it has none.
    fn from(node: older::labelled::KeptNode) -> KeptNode {
        match node {
            older::labelled::KeptNode::Project(p) => KeptNode::Project(p),
            older::labelled::KeptNode::Process(p) => KeptNode::Process(KeptProcess {
                path: p.path,
                label: p.label,
                command: p.command,
                kind: p.kind,
                folder: p.folder,
                identity: None,
                handing: false,
            }),
        }
    }
}

fn folder(text: String) -> Result<Folder, &'static str> {
    Folder::parse(text).map_err(|_| "a folder is absolute")
}

/// A kept label, read as it shows, so a tree kept under looser rules than
/// these stays readable.
fn label(text: &str) -> Label {
    Label::shown(text)
}

impl TryFrom<Vec<KeptNode>> for Kept {
    type Error = &'static str;

    fn try_from(nodes: Vec<KeptNode>) -> Result<Kept, Self::Error> {
        let nodes = nodes.into_iter().map(|node| match node {
            KeptNode::Project(p) => {
                let shelf = Shelf {
                    label: label(&p.label),
                    folder: folder(p.folder)?,
                };
                Ok((p.path, Node::Project(shelf)))
            }
            KeptNode::Process(p) => {
                let record = Record {
                    label: label(&p.label),
                    command: p.command.try_into()?,
                    kind: match p.kind {
                        KeptKind::Plain => Kind::Plain,
                        KeptKind::Session => Kind::Session,
                    },
                    folder: folder(p.folder)?,
                    // An identity that is no identity is read as none.
                    identity: p.identity.and_then(|i| Identity::new(&i.agent, &i.id)),
                    handing: p.handing,
                };
                Ok((p.path, Node::Process(record)))
            }
        });
        Ok(Kept::of(nodes.collect::<Result<Vec<_>, Self::Error>>()?))
    }
}

impl From<Kept> for Vec<KeptNode> {
    fn from(kept: Kept) -> Vec<KeptNode> {
        kept.0
            .into_iter()
            .map(|(path, node)| match node {
                Node::Project(shelf) => KeptNode::Project(KeptProject {
                    path,
                    label: shelf.label.into(),
                    folder: shelf.folder.into(),
                }),
                Node::Process(record) => KeptNode::Process(KeptProcess {
                    path,
                    label: record.label.into(),
                    command: record.command.into(),
                    kind: match record.kind {
                        Kind::Plain => KeptKind::Plain,
                        Kind::Session => KeptKind::Session,
                    },
                    folder: record.folder.into(),
                    identity: record.identity.map(|i| KeptIdentity {
                        agent: i.agent().to_owned(),
                        id: i.id().to_owned(),
                    }),
                    handing: record.handing,
                }),
            })
            .collect()
    }
}

impl Kept {
    /// The tree of `nodes`, one per path, a later one winning.
    pub fn of(nodes: impl IntoIterator<Item = (Path, Node)>) -> Kept {
        let by_path: BTreeMap<Path, Node> = nodes.into_iter().collect();
        Kept(by_path.into_iter().collect())
    }

    /// What is kept at `path`.
    fn get(&self, path: &Path) -> Option<&Node> {
        self.0.iter().find(|(p, _)| p == path).map(|(_, n)| n)
    }
}

/// The JSON Schema of [`Kept`], the shape its topic is declared with.
pub fn shape() -> Value {
    wire::schema_of::<Vec<KeptNode>>()
}

/// The JSON Schemas of the shapes older builds kept a tree in, the oldest
/// first.
pub fn older_shapes() -> [Value; 3] {
    [
        wire::schema_of::<Vec<older::oldest::KeptProcess>>(),
        wire::schema_of::<Vec<older::placed::KeptProcess>>(),
        wire::schema_of::<Vec<older::labelled::KeptNode>>(),
    ]
}

/// The label of a node an older build kept, which had none: its path's
/// last segment.
fn named(path: &Path) -> String {
    let last = path.segments().last().map_or("?", |s| s.as_str());
    Label::shown(last).into()
}

/// The tree an entry keeps, if its shape is `shape()` or an older build's,
/// compared as JSON, and its value is of it. An older build's node is a
/// process labelled by its last segment; the oldest's is plain, and in
/// `root`.
fn read(entry: &Entry, root: &Folder) -> Option<Kept> {
    if entry.shape == shape() {
        return serde_json::from_value(entry.value.clone()).ok();
    }
    let [oldest, placed, labelled] = older_shapes();
    if entry.shape == labelled {
        let nodes: Vec<older::labelled::KeptNode> =
            serde_json::from_value(entry.value.clone()).ok()?;
        let nodes = nodes.into_iter().map(KeptNode::from).collect::<Vec<_>>();
        return Kept::try_from(nodes).ok();
    }
    let processes: Vec<older::placed::KeptProcess> = if entry.shape == placed {
        serde_json::from_value(entry.value.clone()).ok()?
    } else if entry.shape == oldest {
        let oldest: Vec<older::oldest::KeptProcess> =
            serde_json::from_value(entry.value.clone()).ok()?;
        oldest
            .into_iter()
            .map(|p| older::placed::KeptProcess {
                path: p.path,
                command: p.command,
                kind: KeptKind::Plain,
                folder: root.clone().into(),
            })
            .collect()
    } else {
        return None;
    };
    let nodes = processes.into_iter().map(|p| {
        KeptNode::Process(KeptProcess {
            label: named(&p.path),
            path: p.path,
            command: p.command,
            kind: p.kind,
            folder: p.folder,
            identity: None,
            handing: false,
        })
    });
    Kept::try_from(nodes.collect::<Vec<_>>()).ok()
}

/// What is kept once the tree read back joins what is held: a `held`
/// record wins at its path, a `kept` one at or below an `ended` path is
/// dropped, and every other kept one is saved. Gives the tree and the paths
/// saved.
fn merge(held: &[(Path, Node)], kept: Kept, ended: &[Path]) -> (Kept, Vec<Path>) {
    let is_held = |path: &Path| held.iter().any(|(p, _)| p == path);
    let saved: Vec<(Path, Node)> = Kept::of(kept.0)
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
    kept: BTreeMap<Path, Node>,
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
    /// Each project it keeps, and each process it saves, which no holder
    /// holds.
    pub(crate) saved: Vec<(Path, Node)>,
    /// Each process a holder holds whose label, kind or folder it gave.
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

    /// The process kept at `path`.
    pub(crate) fn kept(&self, path: &Path) -> Option<&Record> {
        match self.kept.get(path) {
            Some(Node::Process(record)) => Some(record),
            _ => None,
        }
    }

    /// Whether anything is kept at `path`.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        self.kept.contains_key(path)
    }

    /// The latest change made.
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// Keeps the process `record` at `path`, with the identity and handing
    /// already kept there: only [`Keeping::own`], [`Keeping::hand`] and
    /// [`Keeping::take`] change those.
    pub(crate) fn keep(&mut self, path: &Path, record: &Record) {
        let mut record = record.clone();
        if let Some(kept) = self.kept(path) {
            record.identity.clone_from(&kept.identity);
            record.handing = kept.handing;
        }
        self.keep_node(path, Node::Process(record));
    }

    /// The path of the session `identity` names.
    pub(crate) fn whose(&self, identity: &Identity) -> Option<Path> {
        self.kept.iter().find_map(|(path, node)| match node {
            Node::Process(record) if record.identity.as_ref() == Some(identity) => {
                Some(path.clone())
            }
            _ => None,
        })
    }

    /// Names the session kept at `path` `identity`, which it no longer
    /// hands over; `Taken` if another node has it.
    pub(crate) fn own(&mut self, path: &Path, identity: Identity) -> Result<(), Refused> {
        if self.whose(&identity).is_some_and(|owner| owner != *path) {
            return Err(Refused::Taken);
        }
        self.reidentify(path, |record| {
            record.identity = Some(identity);
            record.handing = false;
        });
        Ok(())
    }

    /// The session kept at `path` hands over its identity; `NotHere` if it
    /// has none.
    pub(crate) fn hand(&mut self, path: &Path) -> Result<(), Refused> {
        if self
            .kept(path)
            .is_none_or(|record| record.identity.is_none())
        {
            return Err(Refused::NotHere);
        }
        self.reidentify(path, |record| record.handing = true);
        Ok(())
    }

    /// The one session handing over an identity of `identity`'s agent in
    /// `folder` is named `identity` and hands over no more; none if there
    /// is no such session, or more than one. `Taken` if another node has
    /// `identity`.
    pub(crate) fn take(
        &mut self,
        identity: Identity,
        folder: &Folder,
    ) -> Result<Option<Path>, Refused> {
        let mut handing = self.kept.iter().filter_map(|(path, node)| match node {
            Node::Process(record)
                if record.handing
                    && record.kind == Kind::Session
                    && &record.folder == folder
                    && record
                        .identity
                        .as_ref()
                        .is_some_and(|own| own.agent() == identity.agent()) =>
            {
                Some(path.clone())
            }
            _ => None,
        });
        let (Some(path), None) = (handing.next(), handing.next()) else {
            return Ok(None);
        };
        self.own(&path, identity)?;
        Ok(Some(path))
    }

    /// Changes what is kept of the process at `path`, if it is.
    fn reidentify(&mut self, path: &Path, change: impl FnOnce(&mut Record)) {
        if let Some(Node::Process(record)) = self.kept.get(path) {
            let mut record = record.clone();
            change(&mut record);
            self.keep_node(path, Node::Process(record));
        }
    }

    /// Keeps the project `shelf` at `path`.
    pub(crate) fn keep_shelf(&mut self, path: &Path, shelf: &Shelf) {
        self.keep_node(path, Node::Project(shelf.clone()));
    }

    fn keep_node(&mut self, path: &Path, node: Node) {
        if self.kept.get(path) != Some(&node) {
            self.kept.insert(path.clone(), node);
            self.changed();
        }
    }

    /// A holder was found at `path` before the read.
    pub(crate) fn found(&mut self, path: &Path) {
        if let TreeState::Unread { found, .. } = &mut self.tree {
            found.insert(path.clone());
        }
    }

    /// A start gave `path` its label, kind and folder: what the read holds
    /// there gives none of them.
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
    /// not read again. The oldest build's process is plain, and in `root`.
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
        let mut held: Vec<(Path, Node)> = self.kept.clone().into_iter().collect();
        for (path, node) in &mut held {
            if let Node::Process(record) = node
                && let Some(Node::Process(kept)) = read.get(path).filter(|_| found.contains(path))
                && (
                    &kept.label,
                    kept.kind,
                    &kept.folder,
                    &kept.identity,
                    kept.handing,
                ) != (
                    &record.label,
                    record.kind,
                    &record.folder,
                    &record.identity,
                    record.handing,
                )
            {
                record.label = kept.label.clone();
                record.kind = kept.kind;
                record.folder = kept.folder.clone();
                record.identity.clone_from(&kept.identity);
                record.handing = kept.handing;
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

    fn l(text: &str) -> Label {
        Label::parse(text).unwrap()
    }

    /// What is kept of a plain process running `command`, in the root.
    fn r(command: Command) -> Record {
        Record {
            label: l(command.program()),
            command,
            kind: Kind::Plain,
            folder: root(),
            identity: None,
            handing: false,
        }
    }

    fn n(command: Command) -> Node {
        Node::Process(r(command))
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
        let held = [(p("/a"), n(Command::new("new")))];
        let kept = Kept::of([
            (p("/a"), n(Command::new("old"))),
            (p("/b"), n(Command::new("b"))),
        ]);
        let (merged, saved) = merge(&held, kept, &[]);
        assert_eq!(
            merged,
            Kept::of([
                (p("/a"), n(Command::new("new"))),
                (p("/b"), n(Command::new("b")))
            ])
        );
        assert_eq!(saved, [p("/b")]);
    }

    #[test]
    fn merge_drops_ended() {
        let held = [(p("/w/new"), n(Command::new("new")))];
        let kept = Kept::of([
            (p("/w"), n(Command::new("w"))),
            (p("/w/old"), n(Command::new("old"))),
            (p("/wx"), n(Command::new("wx"))),
        ]);
        let (merged, saved) = merge(&held, kept, &[p("/w")]);
        assert_eq!(
            merged,
            Kept::of([
                (p("/w/new"), n(Command::new("new"))),
                (p("/wx"), n(Command::new("wx"))),
            ])
        );
        assert_eq!(saved, [p("/wx")]);
    }

    #[test]
    fn read_unknown_shape_is_none() {
        let kept = Kept::of([(p("/a"), n(Command::new("a")))]);
        let newer = serde_json::json!({ "title": "a shape of a newer build" });
        assert_eq!(read(&entry(1, newer, &kept), &root()), None);
    }

    #[test]
    fn read_known_shape_at_another_version() {
        let project = Node::Project(Shelf {
            label: l("godel"),
            folder: Folder::parse("/repos/godel").unwrap(),
        });
        let kept = Kept::of([(p("/a"), n(Command::new("a").arg("x"))), (p("/p"), project)]);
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
        let first = Kept::of([(p("/a"), Node::Process(a.clone()))]);
        assert_eq!(due(&mut keeping), Some((1, first)));
        // Two changes while the first is being sent.
        keeping.keep(&p("/b"), &b);
        let mut second = keeping.written().unwrap();
        keeping.keep(&p("/c"), &c);
        keeping.took(1);
        assert_eq!(second.try_recv(), Ok(None), "a later change answered early");
        let all = Kept::of([
            (p("/a"), Node::Process(a)),
            (p("/b"), Node::Process(b)),
            (p("/c"), Node::Process(c)),
        ]);
        assert_eq!(due(&mut keeping), Some((3, all)));
        keeping.took(3);
        assert_eq!(second.try_recv(), Ok(Some(())));
        assert_eq!(due(&mut keeping), None);
    }

    #[test]
    fn the_oldest_entry_reads_as_plain_in_the_root() {
        let [oldest, _, _] = older_shapes();
        let older = Entry {
            version: 1,
            shape: oldest,
            value: serde_json::json!([{ "path": "/a/b", "command": { "argv": ["a"], "env": [] } }]),
        };
        let mut b = r(Command::new("a"));
        b.label = l("b");
        assert_eq!(
            read(&older, &root()),
            Some(Kept::of([(p("/a/b"), Node::Process(b))]))
        );
    }

    #[test]
    fn an_entry_without_labels_takes_each_from_its_last_segment() {
        let [_, placed, _] = older_shapes();
        let older = Entry {
            version: 2,
            shape: placed,
            value: serde_json::json!([
                { "path": "/godel-main", "command": { "argv": ["claude"], "env": [] },
                  "kind": "Session", "folder": "/repos/godel" },
                { "path": "/godel-main/board", "command": { "argv": ["board"], "env": [] },
                  "kind": "Plain", "folder": "/repos/godel" },
            ]),
        };
        let kept = read(&older, &root()).unwrap();
        let labels: Vec<_> = kept
            .0
            .iter()
            .map(|(_, node)| match node {
                Node::Process(record) => record.label.as_str().to_owned(),
                Node::Project(_) => unreachable!("an older build kept no project"),
            })
            .collect();
        assert_eq!(labels, ["godel-main", "board"]);
        let Node::Process(main) = &kept.0[0].1 else {
            unreachable!()
        };
        assert_eq!(main.kind, Kind::Session);
        assert_eq!(main.folder, Folder::parse("/repos/godel").unwrap());
    }

    #[test]
    fn an_entry_without_identities_reads_as_having_none() {
        let [_, _, labelled] = older_shapes();
        let older = Entry {
            version: 3,
            shape: labelled,
            value: serde_json::json!([
                { "Project": { "path": "/p", "label": "godel", "folder": "/repos/godel" } },
                { "Process": { "path": "/p/s", "label": "main",
                  "command": { "argv": ["claude"], "env": [] },
                  "kind": "Session", "folder": "/repos/godel" } },
            ]),
        };
        let kept = read(&older, &root()).unwrap();
        let [(_, Node::Project(_)), (_, Node::Process(session))] = kept.0.as_slice() else {
            panic!("{:?}", kept.0);
        };
        assert_eq!((&session.identity, session.handing), (&None, false));
        assert_eq!(session.label.as_str(), "main");
    }

    #[test]
    fn what_is_kept_again_keeps_the_identity() {
        let mut keeping = Keeping::default();
        assert!(keeping.read(None, &root()).saved.is_empty());
        let session = Record {
            kind: Kind::Session,
            ..r(Command::new("agent"))
        };
        keeping.keep(&p("/p/s"), &session);
        let identity = Identity::new("claude", "one").unwrap();
        keeping.own(&p("/p/s"), identity.clone()).unwrap();
        keeping.hand(&p("/p/s")).unwrap();
        // A record built from a holder knows neither.
        keeping.keep(&p("/p/s"), &session);
        let kept = keeping.kept(&p("/p/s")).unwrap();
        assert_eq!((&kept.identity, kept.handing), (&Some(identity), true));
        // It is kept as the agent's name and id, and whether it is handing.
        let value = serde_json::to_value(Kept::of([(p("/p/s"), Node::Process(kept.clone()))]));
        let value = value.unwrap();
        assert_eq!(
            value[0]["Process"]["identity"],
            serde_json::json!({ "agent": "claude", "id": "one" })
        );
        assert_eq!(value[0]["Process"]["handing"], serde_json::json!(true));
    }

    #[test]
    fn a_kept_identity_that_is_none_is_read_as_none() {
        let kept = Kept::try_from(vec![KeptNode::Process(KeptProcess {
            path: p("/a"),
            label: "a".to_owned(),
            command: Command::new("a").into(),
            kind: KeptKind::Session,
            folder: "/root".to_owned(),
            identity: Some(KeptIdentity {
                agent: "claude".to_owned(),
                id: "two words".to_owned(),
            }),
            handing: false,
        })])
        .expect("a kept tree is read");
        let [(_, Node::Process(record))] = kept.0.as_slice() else {
            panic!("{:?}", kept.0);
        };
        assert_eq!(record.identity, None);
    }

    #[test]
    fn a_segment_that_is_no_label_is_made_one() {
        let long = "x".repeat(80);
        assert_eq!(named(&p(&format!("/{long}"))), "x".repeat(64));
        assert_eq!(named(&p("/a\u{1b}b")), "a?b");
        assert_eq!(named(&p("/ \t")), "?");
    }

    /// A label kept under looser rules than these reads as it shows, so
    /// the tree it is in stays readable.
    #[test]
    fn a_kept_label_that_is_no_label_is_read_as_one() {
        let nodes = vec![KeptNode::Project(KeptProject {
            path: p("/a"),
            label: " main\u{200B} ".to_owned(),
            folder: "/work".to_owned(),
        })];
        let kept = Kept::try_from(nodes).expect("a kept tree is read");
        let [(_, Node::Project(shelf))] = kept.0.as_slice() else {
            panic!("{:?}", kept.0);
        };
        assert_eq!(shelf.label.as_str(), "main?");
    }

    #[test]
    fn a_found_holder_takes_its_label_kind_and_folder_from_the_tree() {
        let session = Record {
            label: l("main"),
            kind: Kind::Session,
            folder: Folder::parse("/work").unwrap(),
            identity: None,
            handing: false,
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
            (p("/found"), Node::Process(session.clone())),
            (p("/started"), Node::Process(session.clone())),
        ]);
        let joined = keeping.read(Some(&entry(1, shape(), &tree)), &root());
        assert_eq!(joined.placed, [(p("/found"), session.clone())]);
        assert_eq!(keeping.kept(&p("/found")), Some(&session));
        assert_eq!(keeping.kept(&p("/started")), Some(&r(Command::new("new"))));
    }

    #[test]
    fn kept_is_what_a_node_needs_again() {
        let project = Node::Project(Shelf {
            label: l("godel"),
            folder: Folder::parse("/repos/godel").unwrap(),
        });
        let kept = Kept::of([
            (p("/a"), n(Command::new("a").env("K", "V"))),
            (p("/p"), project),
        ]);
        assert_eq!(
            serde_json::to_value(&kept).unwrap(),
            serde_json::json!([
                { "Process": {
                    "path": "/a",
                    "label": "a",
                    "command": { "argv": ["a"], "env": [["K", "V"]] },
                    "kind": "Plain",
                    "folder": "/root",
                    "identity": null,
                    "handing": false,
                } },
                { "Project": { "path": "/p", "label": "godel", "folder": "/repos/godel" } },
            ])
        );
    }
}
