//! The daemon: keeps the tree and alone decides whether a process exists,
//! runs or ends. It holds no process; it reaches each through its holder.

use core::time::Duration;
use std::collections::{BTreeMap, btree_map};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use futures::channel::{mpsc, oneshot};
use futures::future::{BoxFuture, Either, select};
use futures::stream::BoxStream;
use futures::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use wire::{Bytes, Path};

use crate::access::{Kinds, Known, Reach, check, check_control, check_make, check_start};
use crate::calls::{self, Info, Out, ResizeParams, RunParams, SendParams, WireProcess};
use crate::kept::{self, Keeping, Node, Record, Shelf, Step};
use crate::ports::{
    Entry as KeptEntry, Found, HolderConn, Holders, Ids, Published, Reached, Scope, Tree,
};
use crate::tasks::{Tasks, tasks, yield_now};
use crate::{
    Caller, Command, DaemonConfig, Error, Event, Failed, Folder, Identity, Kind, Label, Output,
    Process, Project, Refused, Size, Slot, Status, Stream,
};

/// Outputs passed on to an attach's caller ahead of its reading; the
/// holder decides when a viewer has fallen behind.
const VIEWER_QUEUE: usize = 16;

/// Changes a watch may fall behind by before its stream ends.
const WATCH_QUEUE: usize = 1024;

/// How long a new holder has to start answering.
const HOLDER_START: Duration = Duration::from_secs(10);

/// How long a holder has to answer a call.
const HOLDER_CALL: Duration = Duration::from_secs(3);

/// How long where the tree is kept has to take a read or a write.
const TREE_CALL: Duration = Duration::from_secs(3);

/// How long after a holder's scope did not stop it is stopped again, if its
/// holder has died by then.
const STOP_AGAIN: Duration = Duration::from_secs(5);

/// How many draws a make or start takes at most to find an id no node has:
/// past it, the `ids` port gives what is not random.
const DRAWS: usize = 16;

/// The tree of projects, sessions and processes, served by the one daemon
/// that runs, its holders' cgroups in `S`, its holders reached through `H`,
/// the tree kept in `T`, ids drawn from `I`. Cloning it shares it.
pub struct Daemon<S, H, T, I> {
    inner: Arc<Inner<S, H, T, I>>,
}

impl<S, H, T, I> Clone for Daemon<S, H, T, I> {
    fn clone(&self) -> Self {
        Daemon {
            inner: self.inner.clone(),
        }
    }
}

impl<S, H, T, I> fmt::Debug for Daemon<S, H, T, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Daemon")
            .field("root", &self.inner.config.root)
            .finish_non_exhaustive()
    }
}

struct Inner<S, H, T, I> {
    scope: S,
    ids: I,
    /// Holds the one-daemon lock for as long as this daemon runs.
    holders: H,
    /// Shared with the writer, which outlives the daemon only while it
    /// waits on the hub.
    tree: Arc<T>,
    config: DaemonConfig,
    state: Mutex<State>,
    /// The work that runs beside the calls.
    tasks: Tasks,
}

#[derive(Default)]
struct State {
    entries: BTreeMap<Path, Entry>,
    /// The paths ends are removing, and those whose end failed, which stay
    /// ending until a repeat end finishes them.
    ends: Vec<End>,
    watchers: Vec<Watcher>,
    /// Ends waiting for the claims below them to settle.
    settling: Vec<oneshot::Sender<()>>,
    /// What is kept, and how far the hub has taken it.
    keeping: Keeping,
    next: u64,
}

enum Entry {
    /// A start or run, or the cleanup of a dead holder, is under way; until
    /// it settles, the path shows the process it held before, if one, and
    /// its label is claimed.
    Claimed(Option<Process>, Label),
    Held(Held),
    /// A process no holder holds, kept with its command until a run gives
    /// it a holder, or an end removes it.
    Saved(Record),
    /// A project: it holds no process of its own.
    Project(Shelf),
}

/// The record of the saved process at `path`.
fn saved(path: &Path, record: &Record) -> Process {
    Process {
        path: path.clone(),
        label: record.label.clone(),
        command: record.command.clone(),
        status: Status::Saved,
        kind: record.kind,
        folder: record.folder.clone(),
    }
}

/// What a start asks for: a command of a kind, labelled, below a parent.
struct Asked {
    parent: Path,
    label: Label,
    command: Command,
    kind: Kind,
    folder: Option<Folder>,
}

/// Draws ids until one below `parent` is a path no node has, is kept at, or
/// an end is removing, or failed, at or below, then gives `claim` the state
/// and that path, under one lock, so that what `claim` checks still holds
/// when it claims.
async fn loop_drawn<S, H, T, I: Ids, R>(
    inner: &Inner<S, H, T, I>,
    parent: &Path,
    mut claim: impl FnMut(&mut State, &Path) -> Result<R, Error>,
) -> Result<R, Error> {
    for _ in 0..DRAWS {
        let bytes = inner.ids.draw().await?;
        let Some(id) = crate::id::of(&bytes) else {
            continue;
        };
        let path = parent.child(id);
        let mut state = inner.state();
        if state.is_made(&path) {
            continue;
        }
        return claim(&mut state, &path);
    }
    Err(Failed(format!("{DRAWS} draws gave no id that no node has")).into())
}

/// What a path held when a start or run claimed it.
enum Before {
    Nothing,
    /// A process that has exited, whose holder runs on.
    Exited(Held),
    /// A saved process.
    Saved(Record),
}

impl Before {
    /// What is kept at the path, if a process was there.
    fn kept(&self) -> Option<Record> {
        match self {
            Before::Nothing => None,
            Before::Exited(held) => held.process().map(Record::of),
            Before::Saved(record) => Some(record.clone()),
        }
    }

    /// The process the path shows while it is claimed.
    fn shown(&self, path: &Path) -> Option<Process> {
        match self {
            Before::Nothing => None,
            Before::Exited(held) => held.process().cloned(),
            Before::Saved(record) => Some(saved(path, record)),
        }
    }
}

#[derive(Clone)]
struct Held {
    id: Slot,
    /// Which following of the holder this is; a follower that is not the
    /// current one stops.
    generation: u64,
    /// None when the holder runs but is of another version, or did not
    /// answer: its process runs on, out of reach, until an end removes it.
    reading: Option<Reading>,
}

/// A holder this daemon reads: what it holds, and how to call it.
#[derive(Clone)]
struct Reading {
    process: Process,
    conn: Arc<dyn HolderConn>,
}

impl Held {
    fn process(&self) -> Option<&Process> {
        self.reading.as_ref().map(|r| &r.process)
    }
}

/// A holder's changes, from its `subscribe`.
type Changes = BoxStream<'static, Result<Value, Failed>>;

/// What a holder found by its slot holds.
enum Look {
    /// No process holds its lock.
    Dead,
    /// It runs but has run no command.
    Unheld,
    /// An end told it it is ending, of the process at this path, if it
    /// says or its lock file records one.
    Ending(Option<Path>),
    /// It runs at this path, but cannot be read: it is of another version,
    /// or did not say what it holds in time.
    Other(Path),
    /// It holds a process; its changes follow from before it was read.
    Holding(Reading, Changes),
}

/// An end of the processes at or below `path`.
struct End {
    path: Path,
    /// Tells this end from others at the same path.
    id: u64,
    removal: Removal,
}

/// How an end stands.
enum Removal {
    /// It is removing; each repeat end that came meanwhile waits on it.
    Removing(Vec<oneshot::Sender<Result<(), Failed>>>),
    /// It failed; its path stays ending until a repeat end finishes it.
    Failed,
}

struct Watcher {
    path: Path,
    events: mpsc::Sender<Event>,
    /// Ends its stream with a failure, once it has fallen behind.
    fail: Option<oneshot::Sender<Failed>>,
}

/// A node's kind as the tree keeps it, never as a holder found before the
/// read shows it, which is plain in the root until the read places it.
/// A kind once known never changes, so what a call checks under one lock
/// still holds when it acts under the next.
impl Kinds for State {
    fn known(&self, path: &Path) -> Known {
        if let Some(Entry::Project(_)) = self.entries.get(path) {
            return Known::Project;
        }
        if self.keeping.unplaced(path) {
            return Known::Unread;
        }
        match (self.keeping.kept(path), self.entries.get(path)) {
            (Some(record), _) => Known::Process(record.kind),
            (None, _) if self.keeping.is_read() => Known::Nothing,
            // A start under way keeps nothing until it settles; a holder
            // that cannot be read takes what the tree keeps for it.
            (None, Some(Entry::Claimed(..))) => Known::Nothing,
            (None, _) => Known::Unread,
        }
    }
}

impl State {
    /// A number no other generation or end has.
    fn fresh(&mut self) -> u64 {
        let next = self.next;
        self.next += 1;
        next
    }

    /// Records `id` as holding `path` in a new generation, and returns it.
    fn hold(&mut self, path: &Path, id: Slot, reading: Option<Reading>) -> u64 {
        let generation = self.fresh();
        self.entries.insert(
            path.clone(),
            Entry::Held(Held {
                id,
                generation,
                reading,
            }),
        );
        generation
    }

    /// No process is at a path: refused `Unknown` once the kept tree is
    /// read, and until then a failure, since the tree may keep one there.
    fn unknown(&self) -> Error {
        if self.keeping.is_read() {
            Refused::Unknown.into()
        } else {
            Failed::unread().into()
        }
    }

    fn ending(&self, path: &Path) -> bool {
        self.ends.iter().any(|end| path.is_at_or_below(&end.path))
    }

    fn held(&self, path: &Path) -> Option<&Held> {
        match self.entries.get(path) {
            Some(Entry::Held(held)) => Some(held),
            _ => None,
        }
    }

    /// The process at `path`, read from its holder; a saved one has none,
    /// so it is not running.
    fn process(&self, path: &Path) -> Result<&Reading, Error> {
        match self.entries.get(path) {
            Some(Entry::Held(held)) => held.reading.as_ref().ok_or_else(unreadable),
            Some(Entry::Saved(_)) => Err(Refused::NotRunning.into()),
            Some(Entry::Project(_)) => Err(Refused::NotHere.into()),
            // A start's claim is of a new path, whatever the tree keeps.
            Some(Entry::Claimed(..)) => Err(Refused::Unknown.into()),
            None => Err(self.unknown()),
        }
    }

    /// `OutOfReach` if the caller is a node inside a session, which is the
    /// session's alone to speak for; `NotHere` unless the node at `caller`
    /// is a session; a failure while the kept tree, which alone can say, is
    /// not read.
    fn check_session(&self, caller: &Caller) -> Result<(), Error> {
        if !caller.is_root() && self.known(&caller.parent()) == Known::Process(Kind::Session) {
            return Err(Refused::OutOfReach.into());
        }
        match self.known(caller) {
            _ if caller.is_root() => Err(Refused::NotHere.into()),
            Known::Process(Kind::Session) => Ok(()),
            Known::Unread => Err(Failed::unread().into()),
            _ => Err(Refused::NotHere.into()),
        }
    }

    /// The label of what is at `path`, if this daemon knows it.
    fn label(&self, path: &Path) -> Option<&Label> {
        match self.entries.get(path)? {
            Entry::Project(shelf) => Some(&shelf.label),
            Entry::Saved(record) => Some(&record.label),
            Entry::Claimed(_, label) => Some(label),
            Entry::Held(held) => match held.process() {
                Some(process) => Some(&process.label),
                None => self.keeping.kept(path).map(|record| &record.label),
            },
        }
    }

    /// Whether a child of `parent` other than `except` has `label`, or a
    /// start under way claims it.
    fn taken(&self, parent: &Path, label: &Label, except: Option<&Path>) -> bool {
        self.entries.keys().any(|path| {
            Some(path) != except
                && !path.is_root()
                && path.parent() == *parent
                && self.label(path) == Some(label)
        })
    }

    /// Whether a node is, or is kept, at `path`, or an end is removing, or
    /// failed, at or below it: what a failed end left there stays ending
    /// until a repeat end finishes it.
    fn is_made(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
            || self.keeping.holds(path)
            || self.ends.iter().any(|end| end.path.is_at_or_below(path))
    }

    fn is_current(&self, path: &Path, generation: u64) -> bool {
        self.held(path).is_some_and(|h| h.generation == generation)
    }

    /// Sends `event` to each watcher that covers its path, without
    /// waiting; a watcher that falls behind is dropped, ending its stream
    /// with a failure.
    fn broadcast(&mut self, event: Event) {
        let path = match &event {
            Event::Changed(process) => process.path.clone(),
            Event::Project(project) => project.path.clone(),
            Event::Ended(path) => path.clone(),
            Event::Live => return,
        };
        self.watchers.retain_mut(|w| {
            if !path.is_at_or_below(&w.path) {
                return !w.events.is_closed();
            }
            match w.events.try_send(event.clone()) {
                Ok(()) => true,
                Err(e) => {
                    if e.is_full()
                        && let Some(fail) = w.fail.take()
                    {
                        let _ = fail.send(behind());
                    }
                    false
                }
            }
        });
    }
}

fn stopped() -> Error {
    Error::Failed(Failed(
        "a call stopped: the daemon's background has gone".to_owned(),
    ))
}

/// An error as the failure that ends a stream.
fn failure(error: Error) -> Failed {
    match error {
        Error::Failed(failed) => failed,
        Error::Refused(why) => Failed(why.to_string()),
    }
}

fn behind() -> Failed {
    Failed(format!(
        "the watcher fell more than {WATCH_QUEUE} changes behind"
    ))
}

fn unreadable() -> Error {
    Error::Failed(Failed(
        "the process's holder is of another version, or did not answer".to_owned(),
    ))
}

/// The folder a start below `parent` runs in, once the tree's levels allow
/// it: `/` holds projects and plain processes, a project sessions and plain
/// processes, and a session in a project plain processes. A session's folder
/// is the one asked for, or its project's; a plain process's is its
/// parent's, or `root` directly under `/`.
fn place(
    state: &State,
    root: &Folder,
    parent: &Path,
    kind: Kind,
    folder: Option<&Folder>,
) -> Result<Folder, Error> {
    if kind == Kind::Plain && folder.is_some() {
        return Err(Refused::NotHere.into());
    }
    if parent.is_root() {
        return match kind {
            Kind::Plain => Ok(root.clone()),
            Kind::Session => Err(Refused::NotHere.into()),
        };
    }
    match state.entries.get(parent) {
        Some(Entry::Project(shelf)) => Ok(folder.unwrap_or(&shelf.folder).clone()),
        // Its parent's kind and folder are in the tree alone.
        _ if !state.keeping.is_read() => Err(state.unknown()),
        _ if kind == Kind::Session => Err(Refused::NotHere.into()),
        // A session being started or run may not be one once it settles.
        Some(Entry::Claimed(..)) => Err(Refused::NotHere.into()),
        // A session an older build kept directly under `/` holds nothing new.
        _ if parent.parent().is_root() => Err(Refused::NotHere.into()),
        _ => match state.keeping.kept(parent) {
            Some(record) if record.kind == Kind::Session => Ok(record.folder.clone()),
            _ => Err(Refused::NotHere.into()),
        },
    }
}

/// Calls `method` on a holder, within the holder-call deadline.
async fn ask<T: DeserializeOwned>(
    conn: &dyn HolderConn,
    method: &str,
    params: Map<String, Value>,
) -> Result<T, Error> {
    let value = conn
        .call(method, params, HOLDER_CALL)
        .await
        .map_err(calls::error)?;
    calls::decode(value)
}

/// Subscribes to a holder's changes.
async fn subscribe(conn: &dyn HolderConn) -> Result<Changes, Error> {
    conn.stream(calls::SUBSCRIBE, Map::new(), HOLDER_CALL)
        .await
        .map_err(calls::error)
}

impl<S: Scope, H: Holders, T: Tree, I: Ids> Daemon<S, H, T, I> {
    /// Opens the tree as its only daemon: waits until no other daemon runs,
    /// rebuilds the tree from the holders it finds, then reads the kept
    /// tree. Gives the daemon and its background, the work beside its
    /// calls, which the runtime runs beside the server.
    pub async fn open(
        config: DaemonConfig,
        scope: S,
        holders: H,
        tree: T,
        ids: I,
    ) -> Result<
        (
            Daemon<S, H, T, I>,
            impl Future<Output = ()> + Send + 'static,
        ),
        Failed,
    > {
        holders.lock_daemon().await?;
        let (tasks, background) = tasks();
        let inner = Arc::new(Inner {
            scope,
            ids,
            holders,
            tree: Arc::new(tree),
            config,
            state: Mutex::new(State::default()),
            tasks,
        });
        inner.rediscover().await?;
        match inner.tree.latest(TREE_CALL).await {
            Reached::Yes(entry) => inner.read(entry.as_ref()),
            Reached::Unreachable => inner.state().keeping.lost(),
        }
        let writer = write(Arc::downgrade(&inner), inner.tree.clone());
        inner.tasks.spawn(writer);
        Ok((Daemon { inner }, background))
    }

    /// Makes a project directly under `/`, labelled `label`, its folder
    /// `folder`, at a path drawn here.
    pub async fn make(
        &self,
        caller: &Caller,
        label: Label,
        folder: Folder,
    ) -> Result<Project, Error> {
        check_make(caller)?;
        let shelf = Shelf { label, folder };
        let (project, written) = loop_drawn(&self.inner, &Path::root(), |state, path| {
            if state.taken(&Path::root(), &shelf.label, None) {
                return Err(Refused::Taken.into());
            }
            let project = shelf.project(path);
            state
                .entries
                .insert(path.clone(), Entry::Project(shelf.clone()));
            state.keeping.keep_shelf(path, &shelf);
            state.broadcast(Event::Project(project.clone()));
            Ok((project, state.keeping.written()))
        })
        .await?;
        // It answers once the hub has taken what it kept.
        if let Some(written) = written {
            let _ = written.await;
        }
        Ok(project)
    }

    /// Starts `command` below `parent`, labelled `label`, at a path drawn
    /// here, on a terminal of `size` or 24 by 80.
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        &self,
        caller: &Caller,
        parent: &Path,
        label: Label,
        command: Command,
        kind: Kind,
        folder: Option<Folder>,
        size: Option<Size>,
    ) -> Result<Process, Error> {
        check_start(caller, parent, kind, &*self.inner.state())?;
        let inner = self.inner.clone();
        let asked = Asked {
            parent: parent.clone(),
            label,
            command,
            kind,
            folder,
        };
        let start = inner.start(asked, size.unwrap_or_default());
        // In the background, so a caller that goes leaves no claim behind.
        let started = self.inner.tasks.run(start);
        started.await.unwrap_or_else(|| Err(stopped()))
    }

    /// Starts the process at `path` again, which is saved or has exited:
    /// `command`, kept in place of its own, or else its kept command, on a
    /// terminal of `size` or 24 by 80.
    pub async fn run(
        &self,
        caller: &Caller,
        path: &Path,
        command: Option<Command>,
        size: Option<Size>,
    ) -> Result<Process, Error> {
        check_control(caller, path, &*self.inner.state())?;
        let (inner, path) = (self.inner.clone(), path.clone());
        let run = inner.run_again(path, command, size.unwrap_or_default());
        // In the background, so a caller that goes leaves no claim behind.
        let ran = self.inner.tasks.run(run);
        ran.await.unwrap_or_else(|| Err(stopped()))
    }

    /// Labels what is at `path` `label`, a project or a process, changing
    /// nothing else.
    pub async fn rename(&self, caller: &Caller, path: &Path, label: Label) -> Result<(), Error> {
        check_control(caller, path, &*self.inner.state())?;
        let written = {
            let mut state = self.inner.state();
            let state = &mut *state;
            let parent = path.parent();
            match state.entries.get(path) {
                None => return Err(state.unknown()),
                Some(Entry::Claimed(..)) => return Err(Refused::Unknown.into()),
                // A sibling's label, or its own, may be in the tree alone,
                // which is not yet read.
                Some(_) if !state.keeping.is_read() => return Err(state.unknown()),
                Some(Entry::Held(held)) if held.reading.is_none() => return Err(unreadable()),
                Some(_) => {}
            }
            if state.taken(&parent, &label, Some(path)) {
                return Err(Refused::Taken.into());
            }
            let event = match state.entries.get_mut(path) {
                None | Some(Entry::Claimed(..)) => return Err(state.unknown()),
                Some(Entry::Held(held)) => {
                    let reading = held.reading.as_mut().ok_or_else(unreadable)?;
                    reading.process.label = label;
                    state.keeping.keep(path, &Record::of(&reading.process));
                    Event::Changed(reading.process.clone())
                }
                Some(Entry::Saved(record)) => {
                    record.label = label;
                    state.keeping.keep(path, record);
                    Event::Changed(saved(path, record))
                }
                Some(Entry::Project(shelf)) => {
                    shelf.label = label;
                    state.keeping.keep_shelf(path, shelf);
                    Event::Project(shelf.project(path))
                }
            };
            state.broadcast(event);
            state.keeping.written()
        };
        // It answers once the hub has taken what it kept.
        if let Some(written) = written {
            let _ = written.await;
        }
        Ok(())
    }

    /// Names the session `caller` is `identity`, in place of the one it had:
    /// `NotHere` unless the caller is a session, `Taken` if another node has
    /// the identity.
    pub async fn own(&self, caller: &Caller, identity: Identity) -> Result<(), Error> {
        let written = {
            let mut state = self.inner.state();
            state.check_session(caller)?;
            state.keeping.own(caller, identity)?;
            state.keeping.written()
        };
        // It answers once the hub has taken what it kept.
        if let Some(written) = written {
            let _ = written.await;
        }
        Ok(())
    }

    /// Marks the identity of the session `caller` as handed over, for the
    /// next session of its agent in its folder to take: `NotHere` unless
    /// the caller is a session with an identity.
    pub async fn hand(&self, caller: &Caller) -> Result<(), Error> {
        let written = {
            let mut state = self.inner.state();
            state.check_session(caller)?;
            state.keeping.hand(caller)?;
            state.keeping.written()
        };
        if let Some(written) = written {
            let _ = written.await;
        }
        Ok(())
    }

    /// Names `identity` the one session handing over an identity of its
    /// agent in `folder`, which hands over no more, and gives its path;
    /// none if no session does, or more than one. `Taken` if another node
    /// has `identity`.
    pub async fn take(&self, identity: Identity, folder: &Folder) -> Result<Option<Path>, Error> {
        let (taken, written) = {
            let mut state = self.inner.state();
            if !state.keeping.is_read() {
                return Err(Failed::unread().into());
            }
            let taken = state.keeping.take(identity, folder)?;
            (taken, state.keeping.written())
        };
        if let Some(written) = written {
            let _ = written.await;
        }
        Ok(taken)
    }

    /// Names the session `from` names `identity` in its place, while that
    /// session's process runs, and gives its path; none where no session has
    /// `from` or its process does not run. One answer under one lock, so of
    /// two swaps from one identity exactly one names the session. `Taken` if
    /// another node has `identity`.
    pub async fn swap(&self, from: Identity, identity: Identity) -> Result<Option<Path>, Error> {
        let (swapped, written) = {
            let mut state = self.inner.state();
            if !state.keeping.is_read() {
                return Err(Failed::unread().into());
            }
            let Some(path) = state.keeping.whose(&from) else {
                return Ok(None);
            };
            let runs = state
                .process(&path)
                .is_ok_and(|reading| reading.process.status == Status::Running);
            if !runs {
                return Ok(None);
            }
            state.keeping.own(&path, identity)?;
            (Some(path), state.keeping.written())
        };
        if let Some(written) = written {
            let _ = written.await;
        }
        Ok(swapped)
    }

    /// The path of the session `identity` names, if one is.
    pub fn whose(&self, identity: &Identity) -> Option<Path> {
        self.inner.state().keeping.whose(identity)
    }

    /// Ends every node at or below `path`, processes and projects alike.
    pub async fn end(&self, caller: &Caller, path: &Path) -> Result<(), Error> {
        check_control(caller, path, &*self.inner.state())?;
        let ended = self.inner.tasks.run(self.inner.clone().end(path.clone()));
        ended.await.unwrap_or_else(|| Err(stopped()))
    }

    /// Queues `bytes` as input for the process at `path`.
    pub async fn send(&self, caller: &Caller, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        check(Reach::Input, caller, path)?;
        let conn = self.inner.running(path)?;
        if bytes.len() > crate::term::INPUT_LIMIT {
            return Err(Refused::NotReading.into());
        }
        let params = calls::params(SendParams {
            bytes: Bytes(bytes.to_vec()),
        });
        ask(&*conn, calls::SEND, params).await
    }

    /// Sets the size of the process's terminal and screen copy.
    pub async fn resize(&self, caller: &Caller, path: &Path, size: Size) -> Result<(), Error> {
        check(Reach::Input, caller, path)?;
        let conn = self.inner.running(path)?;
        let params = calls::params(ResizeParams { size: size.into() });
        ask(&*conn, calls::RESIZE, params).await
    }

    /// The process's screen, then each output, then `Exited`.
    pub async fn attach(&self, caller: &Caller, path: &Path) -> Result<Stream<Output>, Error> {
        check(Reach::View, caller, path)?;
        let conn = self.inner.state().process(path)?.conn.clone();
        let mut items = conn
            .stream(calls::ATTACH, Map::new(), HOLDER_CALL)
            .await
            .map_err(calls::error)?;
        let (mut outputs, stream) = mpsc::channel(VIEWER_QUEUE);
        let (stream, mut filling) = Stream::of(stream);
        self.inner.tasks.spawn(async move {
            loop {
                // A caller that drops its stream lets the holder go now.
                let item = match select(items.next(), &mut filling.dropped).await {
                    Either::Left((item, _)) => item,
                    Either::Right(_) => return,
                };
                // The holder ends its stream with a failure when the viewer
                // falls behind, and with none when it goes.
                let Some(item) = item else {
                    return;
                };
                let decoded = |v| {
                    calls::decode::<Out>(v)
                        .and_then(Out::output)
                        .map_err(failure)
                };
                let output = match item.and_then(decoded) {
                    Ok(output) => output,
                    Err(failed) => {
                        let _ = filling.fail.send(failed);
                        return;
                    }
                };
                let last = matches!(output, Output::Exited(_));
                if outputs.send(output).await.is_err() || last {
                    return;
                }
                // A process that writes without pause, read by a viewer that
                // keeps up, leaves the other tasks their turn.
                yield_now().await;
            }
        });
        Ok(stream)
    }

    /// Every project and process at or below `path` as it is now, `Live`,
    /// then each change as it happens.
    pub async fn watch(&self, caller: &Caller, path: &Path) -> Result<Stream<Event>, Error> {
        check(Reach::View, caller, path)?;
        // What exists and the registration are taken under one lock, so no
        // change falls between them.
        let mut state = self.inner.state();
        let now: Vec<Event> = state
            .entries
            .iter()
            .filter(|(p, _)| p.is_at_or_below(path))
            .filter_map(|(p, e)| match e {
                Entry::Held(held) => held.process().cloned().map(Event::Changed),
                Entry::Claimed(shown, _) => shown.clone().map(Event::Changed),
                Entry::Saved(record) => Some(Event::Changed(saved(p, record))),
                Entry::Project(shelf) => Some(Event::Project(shelf.project(p))),
            })
            .collect();
        // A channel holds one item more than its buffer for its one sender:
        // room for what exists, `Live`, and `WATCH_QUEUE` changes.
        let (mut events, stream) = mpsc::channel(now.len() + WATCH_QUEUE);
        for event in now {
            let _ = events.try_send(event);
        }
        let _ = events.try_send(Event::Live);
        let (stream, filling) = Stream::of(stream);
        state.watchers.retain(|w| !w.events.is_closed());
        state.watchers.push(Watcher {
            path: path.clone(),
            events,
            fail: Some(filling.fail),
        });
        Ok(stream)
    }
}

impl<S, H, T, I> Inner<S, H, T, I> {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<S: Scope, H: Holders, T: Tree, I: Ids> Inner<S, H, T, I> {
    /// Wakes each end waiting for a claim to settle, to look again.
    fn settle(&self) {
        let settling = std::mem::take(&mut self.state().settling);
        for end in settling {
            let _ = end.send(());
        }
    }

    fn running(&self, path: &Path) -> Result<Arc<dyn HolderConn>, Error> {
        let state = self.state();
        let reading = state.process(path)?;
        if reading.process.status != Status::Running {
            return Err(Refused::NotRunning.into());
        }
        Ok(reading.conn.clone())
    }

    /// Joins the kept tree read, `entry`, to the tree: adds each kept
    /// project, saves each kept process no holder holds, and gives each
    /// found holder its label, kind and folder, sending `Project` or
    /// `Changed` for each.
    fn read(&self, entry: Option<&KeptEntry>) {
        let mut state = self.state();
        let joined = state.keeping.read(entry, &self.config.root);
        if !state.keeping.is_read() {
            tracing::warn!("the kept tree is in a shape this build does not know");
        }
        for (path, node) in joined.saved {
            // A holder this daemon cannot read holds it: it stays kept.
            if let btree_map::Entry::Vacant(vacant) = state.entries.entry(path) {
                let event = match node {
                    Node::Project(shelf) => {
                        let project = shelf.project(vacant.key());
                        vacant.insert(Entry::Project(shelf));
                        Event::Project(project)
                    }
                    Node::Process(record) => {
                        let process = self::saved(vacant.key(), &record);
                        vacant.insert(Entry::Saved(record));
                        Event::Changed(process)
                    }
                };
                state.broadcast(event);
            }
        }
        for (path, record) in joined.placed {
            let process = match state.entries.get_mut(&path) {
                Some(Entry::Held(held)) => held.reading.as_mut().map(|reading| {
                    reading.process.label = record.label;
                    reading.process.kind = record.kind;
                    reading.process.folder = record.folder;
                    reading.process.clone()
                }),
                // Its holder died before the read.
                Some(Entry::Saved(saved)) => {
                    *saved = record;
                    Some(self::saved(&path, saved))
                }
                // A start or run of it is under way, and shows it meanwhile.
                Some(Entry::Claimed(Some(shown), label)) => {
                    label.clone_from(&record.label);
                    shown.label = record.label;
                    shown.kind = record.kind;
                    shown.folder = record.folder;
                    Some(shown.clone())
                }
                _ => None,
            };
            if let Some(process) = process {
                state.broadcast(Event::Changed(process));
            }
        }
    }

    /// Records the holder `id` as holding what `reading` says, keeping its
    /// record, and follows its `changes`, subscribed before it was read,
    /// so none is missed.
    fn adopt(
        self: &Arc<Self>,
        state: &mut State,
        id: Slot,
        mut reading: Reading,
        changes: Changes,
    ) -> Process {
        let path = reading.process.path.clone();
        // What is kept there is current, where what the holder was read
        // with may be from before a rename or the read.
        if let Some(record) = state.keeping.kept(&path) {
            reading.process.label = record.label.clone();
            reading.process.kind = record.kind;
            reading.process.folder = record.folder.clone();
        }
        state.keeping.keep(&path, &Record::of(&reading.process));
        let process = reading.process.clone();
        let died = reading.conn.died();
        let generation = state.hold(&path, id, Some(reading));
        self.tasks.spawn(follow(
            Arc::downgrade(self),
            path,
            generation,
            changes,
            died,
        ));
        process
    }

    /// The label, kind and folder kept at `path`; what a holder not yet
    /// joined to the tree shows is a plain process in the root, labelled by
    /// its last segment.
    fn placed(&self, path: &Path) -> (Label, Kind, Folder) {
        match self.state().keeping.kept(path) {
            Some(r) => (r.label.clone(), r.kind, r.folder.clone()),
            None => {
                let last = path.segments().last().map_or("?", |s| s.as_str());
                (Label::shown(last), Kind::Plain, self.config.root.clone())
            }
        }
    }

    /// What `id`'s holder holds: it is found, subscribed to, then asked.
    async fn look(&self, id: &Slot) -> Look {
        let conn: Arc<dyn HolderConn> = match self.holders.find(id, HOLDER_CALL).await {
            Found::Dead => return Look::Dead,
            Found::Unheld => return Look::Unheld,
            Found::Other(path) => return Look::Other(path),
            Found::Holding(conn) => conn.into(),
        };
        // Not answering what it holds is as not answering its version: its
        // lock file says where it runs, if it has run a command.
        let silent = |conn: &dyn HolderConn| match conn.recorded() {
            Some(path) => Look::Other(path),
            None => Look::Unheld,
        };
        let Ok(changes) = subscribe(&*conn).await else {
            return silent(&*conn);
        };
        match ask(&*conn, calls::INFO, Map::new()).await {
            Ok(Info {
                process: Some(process),
                ending: false,
            }) => {
                let (label, kind, folder) = self.placed(&process.path);
                match process.process(label, kind, folder) {
                    Ok(process) => Look::Holding(Reading { process, conn }, changes),
                    Err(_) => silent(&*conn),
                }
            }
            Ok(Info {
                process,
                ending: true,
            }) => Look::Ending(process.map(|p| p.path).or_else(|| conn.recorded())),
            Ok(Info { process: None, .. }) => Look::Unheld,
            Err(_) => silent(&*conn),
        }
    }

    /// Finds every holder again: stops the scopes of those that died, that
    /// never ran a command, or that an end had told it is ending; keeps the
    /// rest, those it cannot read out of reach.
    async fn rediscover(self: &Arc<Self>) -> Result<(), Failed> {
        for id in self.holders.slots().await? {
            match self.look(&id).await {
                Look::Holding(reading, changes) => {
                    let mut state = self.state();
                    state.keeping.found(&reading.process.path);
                    self.adopt(&mut state, id, reading, changes);
                }
                Look::Other(path) => {
                    tracing::warn!(%path, "a holder is of another version, or did not answer");
                    let generation = self.state().hold(&path, id.clone(), None);
                    self.follow_other(path, id, generation, Duration::ZERO);
                }
                Look::Ending(path) => {
                    if let Err(error) = self.scope.stop(&id).await {
                        tracing::warn!(%id, %error, "a told end's scope did not stop");
                    } else {
                        self.forget(&id).await;
                        if let Some(path) = path {
                            // The end is finished: nothing kept for it is read back.
                            let mut state = self.state();
                            state.keeping.ended(&path);
                            state.keeping.unkeep(&path);
                        }
                    }
                }
                // Nothing is served yet, so no start races for its files.
                Look::Dead | Look::Unheld => match self.scope.stop(&id).await {
                    Ok(()) => self.forget(&id).await,
                    Err(error) => tracing::warn!(%id, %error, "a holder's scope did not stop"),
                },
            }
        }
        Ok(())
    }

    /// A start of what `asked` asks for, at a path drawn below its parent,
    /// in a holder started now.
    async fn start(self: Arc<Self>, asked: Asked, size: Size) -> Result<Process, Error> {
        let Asked {
            parent,
            label,
            command,
            kind,
            folder,
        } = asked;
        let (path, record) = loop_drawn(&self, &parent, |state, path| {
            let folder = place(state, &self.config.root, &parent, kind, folder.as_ref())?;
            if state.ending(path) {
                return Err(Refused::Ending.into());
            }
            if state.taken(&parent, &label, None) {
                return Err(Refused::Taken.into());
            }
            state
                .entries
                .insert(path.clone(), Entry::Claimed(None, label.clone()));
            let record = Record {
                label: label.clone(),
                command: command.clone(),
                kind,
                folder,
                identity: None,
                handing: false,
            };
            Ok((path.clone(), record))
        })
        .await?;
        self.settle_start(path, record, Before::Nothing, size).await
    }

    /// A run of the process at `path`, `command` in place of its kept one if
    /// given: through the holder of a process that has exited, or a holder
    /// started now.
    async fn run_again(
        self: Arc<Self>,
        path: Path,
        command: Option<Command>,
        size: Size,
    ) -> Result<Process, Error> {
        let (record, before) = {
            let mut state = self.state();
            if state.ending(&path) {
                return Err(Refused::Ending.into());
            }
            let before = match state.entries.get(&path) {
                None => return Err(state.unknown()),
                Some(Entry::Project(_)) => return Err(Refused::NotHere.into()),
                Some(Entry::Saved(record)) => Before::Saved(record.clone()),
                Some(Entry::Held(held))
                    if held.process().is_some_and(|p| p.status != Status::Running) =>
                {
                    Before::Exited(held.clone())
                }
                Some(_) => return Err(Refused::Exists.into()),
            };
            // Its label, kind and folder are not yet known.
            if state.keeping.unplaced(&path) {
                return Err(state.unknown());
            }
            let Some(mut record) = before.kept() else {
                return Err(state.unknown());
            };
            if let Some(command) = command {
                record.command = command;
            }
            let claimed = Entry::Claimed(before.shown(&path), record.label.clone());
            state.entries.insert(path.clone(), claimed);
            (record, before)
        };
        self.settle_start(path, record, before, size).await
    }

    /// Runs `record` at `path`, which a start or run has claimed: through
    /// the holder of a process that has exited, or a holder started now.
    async fn settle_start(
        self: Arc<Self>,
        path: Path,
        record: Record,
        before: Before,
        size: Size,
    ) -> Result<Process, Error> {
        let started = matches!(before, Before::Nothing);
        let (id, conn) = match &before {
            Before::Exited(held) => (
                held.id.clone(),
                held.reading.as_ref().map(|r| r.conn.clone()),
            ),
            Before::Nothing | Before::Saved(_) => (Slot::of(&self.config.runtime_dir, &path), None),
        };
        let result = self.run(&path, &id, record, size, conn).await;
        let outcome = match result {
            // An end that began meanwhile removes it once this settles.
            Ok((reading, changes)) => {
                let mut state = self.state();
                let changes_before = state.keeping.changes();
                if started {
                    state.keeping.started(&path);
                }
                let process = self.adopt(&mut state, id, reading, changes);
                state.broadcast(Event::Changed(process.clone()));
                let kept = state.keeping.changes() != changes_before;
                Ok((process, kept.then(|| state.keeping.written()).flatten()))
            }
            Err(error) => {
                match before {
                    Before::Exited(held) => self.restore(&path, held).await,
                    Before::Nothing | Before::Saved(_) => self.unclaim(&path, id).await,
                }
                Err(error)
            }
        };
        self.settle();
        let (process, written) = outcome?;
        // It answers once the hub has taken what it kept.
        if let Some(written) = written {
            let _ = written.await;
        }
        Ok(process)
    }

    /// Runs `record`'s command in the holder `id`, in its folder: through
    /// `reuse`, or one started now.
    async fn run(
        &self,
        path: &Path,
        id: &Slot,
        record: Record,
        size: Size,
        reuse: Option<Arc<dyn HolderConn>>,
    ) -> Result<(Reading, Changes), Error> {
        let conn = match reuse {
            Some(conn) => conn,
            None => self.launch(id).await?,
        };
        let changes = subscribe(&*conn).await?;
        let params = calls::params(RunParams {
            path: path.clone(),
            command: (&record.command).into(),
            size: size.into(),
            folder: record.folder.as_path().to_path_buf(),
        });
        let process = ask::<WireProcess>(&*conn, calls::RUN, params)
            .await?
            .process(record.label, record.kind, record.folder)?;
        Ok((Reading { process, conn }, changes))
    }

    /// Starts a holder in a new scope, and waits until it answers.
    async fn launch(&self, id: &Slot) -> Result<Arc<dyn HolderConn>, Error> {
        // A scope left by a start a stopping daemon cut short.
        self.scope.stop(id).await?;
        self.scope.launch(id).await?;
        let last = match self.holders.started(id, HOLDER_START, HOLDER_CALL).await {
            Found::Holding(conn) => return Ok(conn.into()),
            Found::Dead => "no process holds its lock".to_owned(),
            Found::Unheld => "it holds its lock but does not answer".to_owned(),
            Found::Other(path) => {
                format!("it records {path} but answers as another version, or not in time")
            }
        };
        Err(Failed(format!(
            "a new holder did not answer within {} s: {last}",
            HOLDER_START.as_secs()
        ))
        .into())
    }

    /// After a start or run that started a holder fails: stops its scope and
    /// puts back what the path keeps, nothing or a saved process; if the
    /// scope will not stop, keeps the holder out of reach, for an end to
    /// stop again.
    async fn unclaim(self: &Arc<Self>, path: &Path, id: Slot) {
        match self.scope.stop(&id).await {
            Ok(()) => {
                // Its path is claimed, so no run races for its files.
                self.forget(&id).await;
                let mut state = self.state();
                let shown = matches!(state.entries.get(path), Some(Entry::Claimed(Some(_), _)));
                match state.keeping.kept(path).cloned() {
                    Some(record) => {
                        let process = saved(path, &record);
                        state.entries.insert(path.clone(), Entry::Saved(record));
                        // The tree was read while it was claimed.
                        if !shown {
                            state.broadcast(Event::Changed(process));
                        }
                    }
                    None => {
                        state.entries.remove(path);
                    }
                }
            }
            Err(stop) => {
                tracing::warn!(%id, error = %stop, "a failed start's scope did not stop");
                let generation = self.state().hold(path, id.clone(), None);
                self.follow_other(path.clone(), id, generation, STOP_AGAIN);
            }
        }
    }

    /// After a start at an exited process's path fails, records what its
    /// holder now holds, which may be the new command if only the reply was
    /// lost; if the holder is gone, cleans it up.
    async fn restore(self: &Arc<Self>, path: &Path, held: Held) {
        match self.look(&held.id).await {
            Look::Holding(reading, changes) if reading.process.path == *path => {
                let mut state = self.state();
                let process = self.adopt(&mut state, held.id.clone(), reading, changes);
                // What adopting it left is sent, not what it was read as.
                if held.process() != Some(&process) {
                    state.broadcast(Event::Changed(process));
                }
            }
            Look::Other(found) if found == *path => {
                let generation = self.state().hold(path, held.id.clone(), None);
                self.follow_other(path.clone(), held.id, generation, Duration::ZERO);
            }
            _ => self.lose_holder(path, held.id).await,
        }
    }

    /// Stops the scope of `id`, whose holder is gone, and saves the process
    /// at `path`, which is claimed, with the command kept there, sending
    /// `Changed`; with none kept, removes it, sending `Ended`. If the scope
    /// will not stop, keeps the holder out of reach, for an end to stop
    /// again.
    async fn lose_holder(self: &Arc<Self>, path: &Path, id: Slot) {
        match self.scope.stop(&id).await {
            Ok(()) => {
                // Its path is claimed while it is lost, so no run races for
                // its files.
                self.forget(&id).await;
                let mut state = self.state();
                if matches!(state.entries.get(path), Some(Entry::Claimed(..))) {
                    match state.keeping.kept(path).cloned() {
                        Some(record) => {
                            let process = saved(path, &record);
                            state.entries.insert(path.clone(), Entry::Saved(record));
                            state.broadcast(Event::Changed(process));
                        }
                        None => {
                            state.entries.remove(path);
                            state.broadcast(Event::Ended(path.clone()));
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%path, %error, "a holder's scope did not stop");
                let generation = self.state().hold(path, id.clone(), None);
                // Its holder may be dead already: it waits, not to spin.
                self.follow_other(path.clone(), id, generation, STOP_AGAIN);
            }
        }
    }

    /// Removes the files of `id`'s holder, whose scope is stopped; one left
    /// behind costs only a scope stop when a daemon starts.
    async fn forget(&self, id: &Slot) {
        if let Err(error) = self.holders.forget(id).await {
            tracing::warn!(%id, %error, "a holder's files were not removed");
        }
    }

    /// Learns of the death of a holder it cannot read by its lock, not
    /// before `after`.
    fn follow_other(self: &Arc<Self>, path: Path, id: Slot, generation: u64, after: Duration) {
        let gone = self.holders.follow_other(&id, after);
        let inner = Arc::downgrade(self);
        self.tasks.spawn(async move {
            gone.await;
            if let Some(inner) = inner.upgrade() {
                inner.holder_died(&path, generation).await;
            }
        });
    }

    async fn end(self: Arc<Self>, path: Path) -> Result<(), Error> {
        let (mine, earlier) = {
            let mut state = self.state();
            let removing = state
                .ends
                .iter_mut()
                .find_map(|end| match &mut end.removal {
                    Removal::Removing(waiting) if path.is_at_or_below(&end.path) => Some(waiting),
                    _ => None,
                });
            if let Some(waiting) = removing {
                let (done, removal) = oneshot::channel();
                waiting.push(done);
                (None, Some(removal))
            } else if !state.entries.keys().any(|p| p.is_at_or_below(&path)) {
                return Err(state.unknown());
            } else {
                state.keeping.ended(&path);
                // This end takes over the failed ends it covers.
                state.ends.retain(|end| {
                    !(end.path.is_at_or_below(&path) && matches!(end.removal, Removal::Failed))
                });
                let id = state.fresh();
                state.ends.push(End {
                    path: path.clone(),
                    id,
                    removal: Removal::Removing(Vec::new()),
                });
                (Some(id), None)
            }
        };
        if let Some(earlier) = earlier {
            return match earlier.await {
                Ok(result) => result.map_err(Error::Failed),
                Err(_) => Err(Failed("an end stopped".to_owned()).into()),
            };
        }
        let Some(mine) = mine else {
            return Ok(());
        };

        // Every claim below settles: a start finishes and is ended here.
        loop {
            let settled = {
                let mut state = self.state();
                let claimed = state
                    .entries
                    .iter()
                    .any(|(p, e)| matches!(e, Entry::Claimed(..)) && p.is_at_or_below(&path));
                if !claimed {
                    break;
                }
                let (settling, settled) = oneshot::channel();
                state.settling.push(settling);
                settled
            };
            let _ = settled.await;
        }

        let held: Vec<(Path, Held)> = self
            .state()
            .entries
            .iter()
            .filter(|(p, _)| p.is_at_or_below(&path))
            .filter_map(|(p, e)| match e {
                Entry::Held(held) => Some((p.clone(), held.clone())),
                Entry::Claimed(..) | Entry::Saved(_) | Entry::Project(_) => None,
            })
            .collect();
        let stops = held.into_iter().map(|(p, held)| {
            let inner = self.clone();
            async move {
                // A holder of another version cannot be told; its scope is
                // stopped all the same, as is one that does not answer.
                if let Some(reading) = &held.reading {
                    let _ = reading
                        .conn
                        .call(calls::ENDING, Map::new(), HOLDER_CALL)
                        .await;
                }
                let stopped = inner.scope.stop(&held.id).await;
                if stopped.is_ok() {
                    inner.forget(&held.id).await;
                }
                (p, held.id, stopped)
            }
        });
        let mut removed = Vec::new();
        let mut failure = None;
        for stop in futures::future::join_all(stops).await {
            match stop {
                (p, id, Ok(())) => removed.push((p, id)),
                (_, _, Err(e)) => failure = Some(e),
            }
        }
        // A saved process's scope was stopped when its holder died, unless a
        // stop when a daemon started failed: stopped again here, its files
        // with it.
        let saved: Vec<Path> = self
            .state()
            .entries
            .iter()
            .filter(|(p, e)| matches!(e, Entry::Saved(_)) && p.is_at_or_below(&path))
            .map(|(p, _)| p.clone())
            .collect();
        let stops = saved.into_iter().map(|p| {
            let inner = self.clone();
            async move {
                let slot = Slot::of(&inner.config.runtime_dir, &p);
                let stopped = inner.scope.stop(&slot).await;
                if stopped.is_ok() {
                    inner.forget(&slot).await;
                }
                (p, stopped)
            }
        });
        let mut stopped = Vec::new();
        for stop in futures::future::join_all(stops).await {
            match stop {
                (p, Ok(())) => stopped.push(p),
                (_, Err(e)) => failure = Some(e),
            }
        }
        let (waiting, written) = {
            let mut state = self.state();
            for p in stopped {
                if matches!(state.entries.get(&p), Some(Entry::Saved(_))) {
                    state.entries.remove(&p);
                    state.keeping.unkeep(&p);
                    state.broadcast(Event::Ended(p));
                }
            }
            // By holder, not by following: the scope is stopped, whichever
            // following of it is current.
            for (p, id) in removed {
                if state.held(&p).is_some_and(|h| h.id == id) {
                    state.entries.remove(&p);
                    state.keeping.unkeep(&p);
                    state.broadcast(Event::Ended(p));
                }
            }
            // A project goes once nothing is left below it.
            let projects: Vec<Path> = state
                .entries
                .iter()
                .filter(|(p, e)| matches!(e, Entry::Project(_)) && p.is_at_or_below(&path))
                .map(|(p, _)| p.clone())
                .collect();
            for p in projects {
                if !state.entries.keys().any(|below| below.is_below(&p)) {
                    state.entries.remove(&p);
                    state.keeping.unkeep(&p);
                    state.broadcast(Event::Ended(p));
                }
            }
            let at = state.ends.iter().position(|end| end.id == mine);
            let end = at.map(|at| match &failure {
                // A failed end stays, so its path stays ending.
                Some(_) => std::mem::replace(&mut state.ends[at].removal, Removal::Failed),
                None => state.ends.remove(at).removal,
            });
            let waiting = match end {
                Some(Removal::Removing(waiting)) => waiting,
                _ => Vec::new(),
            };
            (waiting, state.keeping.written())
        };
        // It answers once the hub has taken what it removed.
        if let Some(written) = written {
            let _ = written.await;
        }
        let result = failure.map_or(Ok(()), Err);
        for repeat in waiting {
            let _ = repeat.send(result.clone());
        }
        self.settle();
        result.map_err(Error::Failed)
    }

    /// A holder's subscription ended or could not be read, or it died:
    /// follows it again if it runs and can be read, keeps it out of reach
    /// if it runs but cannot, and otherwise treats it as dead.
    async fn lost(self: &Arc<Self>, path: &Path, generation: u64) {
        let Some(id) = self
            .state()
            .held(path)
            .filter(|h| h.generation == generation)
            .map(|h| h.id.clone())
        else {
            return;
        };
        match self.look(&id).await {
            Look::Holding(reading, changes) if reading.process.path == *path => {
                let mut state = self.state();
                if let Some(held) = state.held(path).filter(|h| h.generation == generation) {
                    let before = held.process().cloned();
                    // What adopting it left is sent, not what it was read as.
                    let process = self.adopt(&mut state, id, reading, changes);
                    if before.as_ref() != Some(&process) {
                        state.broadcast(Event::Changed(process));
                    }
                }
            }
            Look::Other(found) if found == *path => self.out_of_reach(path, id, generation),
            _ => self.holder_died(path, generation).await,
        }
    }

    /// Keeps a holder it no longer reads out of reach, until it dies.
    fn out_of_reach(self: &Arc<Self>, path: &Path, id: Slot, generation: u64) {
        let mut state = self.state();
        if let Some(Entry::Held(held)) = state.entries.get_mut(path)
            && held.generation == generation
        {
            tracing::warn!(%path, "a holder is of another version, or did not answer");
            held.reading = None;
            drop(state);
            self.follow_other(path.clone(), id, generation, Duration::ZERO);
        }
    }

    /// A holder died: unless an end is removing it, stops its scope, so its
    /// process ends with all it started, and saves the process with the
    /// command kept at its path. With none kept, as for a holder it could
    /// not read whose path the tree does not keep, its process is removed.
    async fn holder_died(self: &Arc<Self>, path: &Path, generation: u64) {
        let id = {
            let mut state = self.state();
            if !state.is_current(path, generation) || state.ending(path) {
                return;
            }
            let Some(held) = state.held(path) else {
                return;
            };
            let (id, shown) = (held.id.clone(), held.process().cloned());
            let label = match state.label(path) {
                Some(label) => label.clone(),
                None => Label::shown(path.segments().last().map_or("?", |s| s.as_str())),
            };
            state
                .entries
                .insert(path.clone(), Entry::Claimed(shown, label));
            id
        };
        self.lose_holder(path, id).await;
        self.settle();
    }
}

/// The one writer of the kept tree: reads it once the hub answers, then
/// sends the tree as it is whenever a change is due, declaring `Kept`
/// before its first write and again once the hub answers that it has no
/// such topic. A call the hub does not take leaves it unreachable until it
/// answers again. It holds the daemon only between
/// its waits.
async fn write<S: Scope, H: Holders, T: Tree, I: Ids>(
    inner: Weak<Inner<S, H, T, I>>,
    tree: Arc<T>,
) {
    let mut declared = false;
    loop {
        let step = match inner.upgrade() {
            Some(inner) => inner.state().keeping.step(),
            None => return,
        };
        let reached = match step {
            Step::Stop => return,
            Step::Wait(woken) => {
                if woken.await.is_err() {
                    return;
                }
                continue;
            }
            Step::Answers => {
                tree.answers().await;
                let Some(inner) = inner.upgrade() else {
                    return;
                };
                inner.state().keeping.answers();
                continue;
            }
            Step::Read => match tree.latest(TREE_CALL).await {
                Reached::Yes(entry) => {
                    let Some(inner) = inner.upgrade() else {
                        return;
                    };
                    inner.read(entry.as_ref());
                    continue;
                }
                Reached::Unreachable => Reached::Unreachable,
            },
            Step::Write(change, kept) => {
                let Ok(value) = serde_json::to_value(&kept) else {
                    tracing::error!("the kept tree could not be made a value");
                    // No call waits on a writer that has gone.
                    if let Some(inner) = inner.upgrade() {
                        inner.state().keeping.lost();
                    }
                    return;
                };
                if !declared {
                    match tree.declare(&kept::shape(), TREE_CALL).await {
                        Reached::Yes(_) => declared = true,
                        Reached::Unreachable => {}
                    }
                }
                let published = match declared {
                    true => tree.publish(&value, TREE_CALL).await,
                    false => Reached::Unreachable,
                };
                match published {
                    Reached::Yes(Published::Taken) => Reached::Yes(change),
                    // Only this loss declares again: after any other, a
                    // declare could make a new version over a shape another
                    // writer has declared since.
                    Reached::Yes(Published::Undeclared) => {
                        declared = false;
                        Reached::Unreachable
                    }
                    Reached::Unreachable => Reached::Unreachable,
                }
            }
        };
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let mut state = inner.state();
        match reached {
            Reached::Yes(change) => state.keeping.took(change),
            Reached::Unreachable => {
                tracing::warn!("the hub did not take the kept tree");
                state.keeping.lost();
            }
        }
    }
}

/// Applies a holder's changes while this following is current, until its
/// changes end or it dies.
async fn follow<S: Scope, H: Holders, T: Tree, I: Ids>(
    inner: Weak<Inner<S, H, T, I>>,
    path: Path,
    generation: u64,
    mut changes: Changes,
    mut died: BoxFuture<'static, ()>,
) {
    loop {
        let change = match select(changes.next(), &mut died).await {
            Either::Left((change, _)) => change,
            Either::Right(((), _)) => None,
        };
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let (label, kind, folder) = inner.placed(&path);
        let process = change
            .map(|c| c.map(|v| calls::decode::<WireProcess>(v)?.process(label, kind, folder)));
        let Some(Ok(Ok(process))) = process else {
            inner.lost(&path, generation).await;
            return;
        };
        let mut state = inner.state();
        let Some(Entry::Held(held)) = state.entries.get_mut(&path) else {
            return;
        };
        if held.generation != generation {
            return;
        }
        let Some(reading) = held.reading.as_mut() else {
            return;
        };
        // A holder knows only the command and status: the label, kind and
        // folder are the daemon's as they are now, which a rename or the
        // read may have changed since `placed` was asked.
        let mut process = process;
        process.label = reading.process.label.clone();
        process.kind = reading.process.kind;
        process.folder = reading.process.folder.clone();
        if reading.process != process {
            reading.process = process.clone();
            state.broadcast(Event::Changed(process));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Path {
        Path::parse(text).unwrap()
    }

    /// A path a failed end left ending, or one with such a path below it,
    /// is made, so a draw that gives it draws again; a path below one is
    /// not, so a start there is refused `Ending`.
    #[test]
    fn what_an_end_left_is_made() {
        let mut state = State::default();
        state.ends.push(End {
            path: p("/a/b"),
            id: 0,
            removal: Removal::Failed,
        });
        assert!(state.is_made(&p("/a/b")));
        assert!(state.is_made(&p("/a")));
        assert!(!state.is_made(&p("/a/c")));
        assert!(!state.is_made(&p("/a/b/c")));
        assert!(state.ending(&p("/a/b/c")));
    }

    /// What the tree knows of a node: a project, a process's kept kind
    /// once it is placed, nothing at a start under way, and until the read,
    /// what it alone may keep.
    #[test]
    fn what_the_tree_knows_of_a_node() {
        let mut state = State::default();
        let root = Folder::parse("/tmp").unwrap();
        let shelf = Shelf {
            label: Label::parse("p").unwrap(),
            folder: root.clone(),
        };
        let record = |kind| Record {
            label: Label::parse("r").unwrap(),
            command: Command::new("cat"),
            kind,
            folder: root.clone(),
            identity: None,
            handing: false,
        };
        state.entries.insert(p("/p"), Entry::Project(shelf));
        state.keeping.keep(&p("/p/b"), &record(Kind::Plain));
        state.keeping.found(&p("/p/s"));
        state.keeping.keep(&p("/p/s"), &record(Kind::Session));
        let claimed = Entry::Claimed(None, Label::parse("c").unwrap());
        state.entries.insert(p("/p/c"), claimed);
        let unreadable = Held {
            id: Slot::of(std::path::Path::new("/run"), &p("/p/o")),
            generation: 0,
            reading: None,
        };
        state.entries.insert(p("/p/o"), Entry::Held(unreadable));
        assert_eq!(state.known(&p("/p")), Known::Project);
        assert_eq!(state.known(&p("/p/b")), Known::Process(Kind::Plain));
        assert_eq!(state.known(&p("/p/s")), Known::Unread);
        assert_eq!(state.known(&p("/p/c")), Known::Nothing);
        assert_eq!(state.known(&p("/p/z")), Known::Unread);
        assert_eq!(state.known(&p("/p/o")), Known::Unread);
        state.keeping.read(None, &root);
        assert_eq!(state.known(&p("/p/s")), Known::Process(Kind::Session));
        assert_eq!(state.known(&p("/p/c")), Known::Nothing);
        assert_eq!(state.known(&p("/p/z")), Known::Nothing);
        assert_eq!(state.known(&p("/p/o")), Known::Nothing);
    }
}
