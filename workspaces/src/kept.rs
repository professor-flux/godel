//! The kept tree: every process's path and command, as the `tree` port
//! keeps it, and how what is read back joins what the holders hold.

use std::collections::BTreeMap;

use futures::channel::oneshot;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wire::Path;

use crate::Command;
use crate::ports::Entry;

/// Every kept process's path and command, in the order of their paths. It
/// is kept as `[KeptProcess]`, whose shape is pinned.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<KeptProcess>", into = "Vec<KeptProcess>")]
pub struct Kept(Vec<(Path, Command)>);

// The kept tree as the hub keeps it has types of its own, so the core's
// public types can change without changing its shape. Their schemas take
// their descriptions from doc comments, so these carry plain comments
// only: the shape is pinned by `kept_shape_is_pinned`.

// One kept process: its place in the tree and what it runs. A path's own
// schema is wire's, so it is kept as a string, read back as a path.
#[derive(Serialize, Deserialize, JsonSchema)]
struct KeptProcess {
    #[schemars(with = "String")]
    path: Path,
    command: KeptCommand,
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
            Ok((p.path, command))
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
            .map(|(path, command)| KeptProcess {
                path,
                command: KeptCommand {
                    argv: std::iter::once(command.program)
                        .chain(command.args)
                        .collect(),
                    env: command.env,
                },
            })
            .collect()
    }
}

impl Kept {
    /// The tree of `processes`, one per path, a later one winning.
    pub fn of(processes: impl IntoIterator<Item = (Path, Command)>) -> Kept {
        let by_path: BTreeMap<Path, Command> = processes.into_iter().collect();
        Kept(by_path.into_iter().collect())
    }
}

/// The JSON Schema of [`Kept`], the shape its topic is declared with.
pub fn shape() -> Value {
    wire::schema_of::<Vec<KeptProcess>>()
}

/// The shapes this build reads as its own: `shape()`, and each an older
/// build kept a tree in. A shape that changes is added here, read as it
/// was kept; none has yet.
fn known() -> [Value; 1] {
    [shape()]
}

/// The tree an entry keeps, if its shape is one this build knows, compared
/// as JSON, and its value is of it.
fn read(entry: &Entry) -> Option<Kept> {
    if !known().contains(&entry.shape) {
        return None;
    }
    serde_json::from_value(entry.value.clone()).ok()
}

/// What is kept once the tree read back joins what is held: a `held`
/// command wins at its path, a `kept` one at or below an `ended` path is
/// dropped, and every other kept one is saved. Gives the tree and the paths
/// saved.
fn merge(held: &[(Path, Command)], kept: Kept, ended: &[Path]) -> (Kept, Vec<Path>) {
    let is_held = |path: &Path| held.iter().any(|(p, _)| p == path);
    let saved: Vec<(Path, Command)> = Kept::of(kept.0)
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
    /// Not yet: the hub has not answered. Nothing is written, and the paths
    /// ends removed meanwhile are dropped from what is read.
    Unread { ended: Vec<Path> },
    /// It is read, and each change is written.
    Read,
    /// It is in a shape this build does not know, so it is never read,
    /// declared over or written.
    Foreign,
}

/// What the daemon keeps, and how far the hub has taken it: each change
/// counts one, and the one writer sends the latest.
#[derive(Debug)]
pub(crate) struct Keeping {
    tree: TreeState,
    kept: BTreeMap<Path, Command>,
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
            tree: TreeState::Unread { ended: Vec::new() },
            kept: BTreeMap::new(),
            changes: 0,
            taken: 0,
            reachable: true,
            wake: None,
            writes: Vec::new(),
        }
    }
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

    /// The command kept at `path`.
    pub(crate) fn kept(&self, path: &Path) -> Option<&Command> {
        self.kept.get(path)
    }

    /// The latest change made.
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// Keeps `command` at `path`.
    pub(crate) fn keep(&mut self, path: &Path, command: &Command) {
        if self.kept.get(path) != Some(command) {
            self.kept.insert(path.clone(), command.clone());
            self.changed();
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
        if let TreeState::Unread { ended } = &mut self.tree {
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
            TreeState::Foreign => Step::Stop,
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

    /// Joins the kept tree read, `entry`, to what is kept: gives each
    /// process it saves, which no holder holds. A tree in a shape this
    /// build does not know is never read; one read before is not read
    /// again.
    pub(crate) fn read(&mut self, entry: Option<&Entry>) -> Vec<(Path, Command)> {
        let TreeState::Unread { ended } = &self.tree else {
            return Vec::new();
        };
        let ended = ended.clone();
        let read = match entry {
            None => Kept::default(),
            Some(entry) => match read(entry) {
                Some(read) => read,
                None => {
                    self.tree = TreeState::Foreign;
                    return Vec::new();
                }
            },
        };
        let held: Vec<(Path, Command)> = self.kept.clone().into_iter().collect();
        let (merged, saved) = merge(&held, read.clone(), &ended);
        let differs = merged != Kept::of(read.0);
        self.kept = merged.0.into_iter().collect();
        self.tree = TreeState::Read;
        // What was read is what the hub holds; only a difference is due.
        self.taken = self.changes;
        if differs {
            self.changed();
        }
        saved
            .into_iter()
            .filter_map(|p| self.kept.get(&p).map(|c| (p, c.clone())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Path {
        Path::parse(text).unwrap()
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
        let held = [(p("/a"), Command::new("new"))];
        let kept = Kept::of([(p("/a"), Command::new("old")), (p("/b"), Command::new("b"))]);
        let (merged, saved) = merge(&held, kept, &[]);
        assert_eq!(
            merged,
            Kept::of([(p("/a"), Command::new("new")), (p("/b"), Command::new("b"))])
        );
        assert_eq!(saved, [p("/b")]);
    }

    #[test]
    fn merge_drops_ended() {
        let held = [(p("/w/new"), Command::new("new"))];
        let kept = Kept::of([
            (p("/w"), Command::new("w")),
            (p("/w/old"), Command::new("old")),
            (p("/wx"), Command::new("wx")),
        ]);
        let (merged, saved) = merge(&held, kept, &[p("/w")]);
        assert_eq!(
            merged,
            Kept::of([
                (p("/w/new"), Command::new("new")),
                (p("/wx"), Command::new("wx")),
            ])
        );
        assert_eq!(saved, [p("/wx")]);
    }

    #[test]
    fn read_unknown_shape_is_none() {
        let kept = Kept::of([(p("/a"), Command::new("a"))]);
        let newer = serde_json::json!({ "title": "a shape of a newer build" });
        assert_eq!(read(&entry(1, newer, &kept)), None);
    }

    #[test]
    fn read_known_shape_at_another_version() {
        let kept = Kept::of([(p("/a"), Command::new("a").arg("x"))]);
        assert_eq!(read(&entry(7, shape(), &kept)), Some(kept));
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
        assert!(keeping.read(None).is_empty());
        assert_eq!(due(&mut keeping), None);
        let (a, b, c) = (Command::new("a"), Command::new("b"), Command::new("c"));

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
    fn kept_is_paths_and_commands() {
        let kept = Kept::of([(p("/a"), Command::new("a").env("K", "V"))]);
        assert_eq!(
            serde_json::to_value(&kept).unwrap(),
            serde_json::json!([{ "path": "/a", "command": { "argv": ["a"], "env": [["K", "V"]] } }])
        );
    }
}
