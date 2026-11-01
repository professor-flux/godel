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

use crate::access::{Reach, check};
use crate::calls::{self, Info, Out, ResizeParams, RunParams, SendParams, WireProcess};
use crate::kept::{self, Keeping, Record, Step};
use crate::ports::{
    Entry as KeptEntry, Found, HolderConn, Holders, Published, Reached, Scope, Tree,
};
use crate::tasks::{Tasks, tasks, yield_now};
use crate::{
    Caller, Command, DaemonConfig, Error, Event, Failed, Folder, Kind, Output, Process, Refused,
    Size, Slot, Status, Stream,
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

/// The tree of sessions and processes, served by the one daemon that runs, its holders'
/// cgroups in `S`, its holders reached through `H`, the tree kept in `T`.
/// Cloning it shares it.
pub struct Daemon<S, H, T> {
    inner: Arc<Inner<S, H, T>>,
}

impl<S, H, T> Clone for Daemon<S, H, T> {
    fn clone(&self) -> Self {
        Daemon {
            inner: self.inner.clone(),
        }
    }
}

impl<S, H, T> fmt::Debug for Daemon<S, H, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Daemon")
            .field("root", &self.inner.config.root)
            .finish_non_exhaustive()
    }
}

struct Inner<S, H, T> {
    scope: S,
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
    /// it settles, the path shows the process it held before, if one.
    Claimed(Option<Process>),
    Held(Held),
    /// A process no holder holds, kept with its command until a start or
    /// run gives it a holder, or an end removes it.
    Saved(Record),
}

/// The record of the saved process at `path`.
fn saved(path: &Path, record: &Record) -> Process {
    Process {
        path: path.clone(),
        command: record.command.clone(),
        status: Status::Saved,
        kind: record.kind,
        folder: record.folder.clone(),
    }
}

/// What a start or run asks for: a command of a kind, or what is kept at
/// its path.
enum Asked {
    Start {
        command: Command,
        kind: Kind,
        folder: Option<Folder>,
    },
    Run,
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
            Error::Failed(Failed("the kept tree is not yet read".to_owned()))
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
            Some(Entry::Claimed(Some(_))) => Err(Refused::Unknown.into()),
            Some(Entry::Claimed(None)) | None => Err(self.unknown()),
        }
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

/// The folder a start at `path` runs in, once the tree's levels allow it:
/// `/` holds sessions and processes, and a session processes. A session's
/// folder is the one asked for, or `root`; a process's is its session's,
/// or `root` directly under `/`.
fn place(
    state: &State,
    root: &Folder,
    path: &Path,
    kind: Kind,
    folder: Option<&Folder>,
) -> Result<Folder, Error> {
    let parent = path.parent();
    let top = parent == Path::root();
    match kind {
        Kind::Session if !top => Err(Refused::NotHere.into()),
        Kind::Session => Ok(folder.unwrap_or(root).clone()),
        Kind::Plain if folder.is_some() => Err(Refused::NotHere.into()),
        Kind::Plain if top => Ok(root.clone()),
        // Its parent's kind and folder are in the tree alone.
        Kind::Plain if !state.keeping.is_read() => Err(state.unknown()),
        // A session being started or replaced may not be one once it settles.
        Kind::Plain if matches!(state.entries.get(&parent), Some(Entry::Claimed(_))) => {
            Err(Refused::NotHere.into())
        }
        Kind::Plain => match state.keeping.kept(&parent) {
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

impl<S: Scope, H: Holders, T: Tree> Daemon<S, H, T> {
    /// Opens the tree as its only daemon: waits until no other daemon runs,
    /// rebuilds the tree from the holders it finds, then reads the kept
    /// tree. Gives the daemon and its background, the work beside its
    /// calls, which the runtime runs beside the server.
    pub async fn open(
        config: DaemonConfig,
        scope: S,
        holders: H,
        tree: T,
    ) -> Result<(Daemon<S, H, T>, impl Future<Output = ()> + Send + 'static), Failed> {
        holders.lock_daemon().await?;
        let (tasks, background) = tasks();
        let inner = Arc::new(Inner {
            scope,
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

    /// Starts `command` at `path`, on a terminal of `size` or 24 by 80.
    pub async fn start(
        &self,
        caller: &Caller,
        path: &Path,
        command: Command,
        kind: Kind,
        folder: Option<Folder>,
        size: Option<Size>,
    ) -> Result<Process, Error> {
        check(Reach::Control, caller, path)?;
        let (inner, path) = (self.inner.clone(), path.clone());
        let asked = Asked::Start {
            command,
            kind,
            folder,
        };
        let start = inner.start(path, asked, size.unwrap_or_default());
        // In the background, so a caller that goes leaves no claim behind.
        let started = self.inner.tasks.run(start);
        started.await.unwrap_or_else(|| Err(stopped()))
    }

    /// Starts the kept command of the process at `path` again, which is
    /// saved or has exited, on a terminal of `size` or 24 by 80.
    pub async fn run(
        &self,
        caller: &Caller,
        path: &Path,
        size: Option<Size>,
    ) -> Result<Process, Error> {
        check(Reach::Control, caller, path)?;
        let (inner, path) = (self.inner.clone(), path.clone());
        let run = inner.start(path, Asked::Run, size.unwrap_or_default());
        // In the background, so a caller that goes leaves no claim behind.
        let ran = self.inner.tasks.run(run);
        ran.await.unwrap_or_else(|| Err(stopped()))
    }

    /// Ends every process at or below `path`.
    pub async fn end(&self, caller: &Caller, path: &Path) -> Result<(), Error> {
        check(Reach::Control, caller, path)?;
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

    /// Every process at or below `path` as it is now, `Live`, then each
    /// change as it happens.
    pub async fn watch(&self, caller: &Caller, path: &Path) -> Result<Stream<Event>, Error> {
        check(Reach::View, caller, path)?;
        // What exists and the registration are taken under one lock, so no
        // change falls between them.
        let mut state = self.inner.state();
        let now: Vec<Process> = state
            .entries
            .iter()
            .filter(|(p, _)| p.is_at_or_below(path))
            .filter_map(|(p, e)| match e {
                Entry::Held(held) => held.process().cloned(),
                Entry::Claimed(shown) => shown.clone(),
                Entry::Saved(record) => Some(saved(p, record)),
            })
            .collect();
        // A channel holds one item more than its buffer for its one sender:
        // room for what exists, `Live`, and `WATCH_QUEUE` changes.
        let (mut events, stream) = mpsc::channel(now.len() + WATCH_QUEUE);
        for process in now {
            let _ = events.try_send(Event::Changed(process));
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

impl<S: Scope, H: Holders, T: Tree> Inner<S, H, T> {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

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

    /// Joins the kept tree read, `entry`, to the tree: saves each kept
    /// process no holder holds, and gives each found holder its kind and
    /// folder, sending `Changed` for each.
    fn read(&self, entry: Option<&KeptEntry>) {
        let mut state = self.state();
        let joined = state.keeping.read(entry, &self.config.root);
        if !state.keeping.is_read() {
            tracing::warn!("the kept tree is in a shape this build does not know");
        }
        for (path, record) in joined.saved {
            // A holder this daemon cannot read holds it: it stays kept.
            if let btree_map::Entry::Vacant(vacant) = state.entries.entry(path) {
                let process = self::saved(vacant.key(), &record);
                vacant.insert(Entry::Saved(record));
                state.broadcast(Event::Changed(process));
            }
        }
        for (path, record) in joined.placed {
            let process = match state.entries.get_mut(&path) {
                Some(Entry::Held(held)) => held.reading.as_mut().map(|reading| {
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
                Some(Entry::Claimed(Some(shown))) => {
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
    fn adopt(self: &Arc<Self>, state: &mut State, id: Slot, reading: Reading, changes: Changes) {
        let path = reading.process.path.clone();
        state.keeping.keep(&path, &Record::of(&reading.process));
        let died = reading.conn.died();
        let generation = state.hold(&path, id, Some(reading));
        self.tasks.spawn(follow(
            Arc::downgrade(self),
            path,
            generation,
            changes,
            died,
        ));
    }

    /// The kind and folder kept at `path`; what a holder not yet joined to
    /// the tree shows is a plain process in the root.
    fn placed(&self, path: &Path) -> (Kind, Folder) {
        self.state()
            .keeping
            .kept(path)
            .map_or((Kind::Plain, self.config.root.clone()), |r| {
                (r.kind, r.folder.clone())
            })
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
                let (kind, folder) = self.placed(&process.path);
                match process.process(kind, folder) {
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
                    } else if let Some(path) = path {
                        // The end is finished: nothing kept for it is read back.
                        let mut state = self.state();
                        state.keeping.ended(&path);
                        state.keeping.unkeep(&path);
                    }
                }
                Look::Dead | Look::Unheld => {
                    if let Err(error) = self.scope.stop(&id).await {
                        tracing::warn!(%id, %error, "a holder's scope did not stop");
                    }
                }
            }
        }
        Ok(())
    }

    /// A start, or a run of the command kept at `path`: through the holder
    /// of a process that has exited, or a holder started now.
    async fn start(
        self: Arc<Self>,
        path: Path,
        asked: Asked,
        size: Size,
    ) -> Result<Process, Error> {
        let started = matches!(asked, Asked::Start { .. });
        let (record, before) = {
            let mut state = self.state();
            let new = match asked {
                Asked::Start {
                    command,
                    kind,
                    folder,
                } => {
                    let folder = place(&state, &self.config.root, &path, kind, folder.as_ref())?;
                    Some(Record {
                        command,
                        kind,
                        folder,
                    })
                }
                Asked::Run => None,
            };
            if state.ending(&path) {
                return Err(Refused::Ending.into());
            }
            let before = match state.entries.get(&path) {
                None => Before::Nothing,
                Some(Entry::Saved(record)) => Before::Saved(record.clone()),
                Some(Entry::Held(held))
                    if held.process().is_some_and(|p| p.status != Status::Running) =>
                {
                    Before::Exited(held.clone())
                }
                // A start's claim of a new path has no process yet.
                Some(Entry::Claimed(None)) if new.is_none() => {
                    return Err(state.unknown());
                }
                Some(_) => return Err(Refused::Exists.into()),
            };
            let record = match new {
                // A process holds nothing, so one cannot replace what holds
                // others.
                Some(new)
                    if new.kind == Kind::Plain
                        && state
                            .entries
                            .keys()
                            .any(|p| *p != path && p.is_at_or_below(&path)) =>
                {
                    return Err(Refused::NotHere.into());
                }
                Some(new) => new,
                // Its kind and folder are not yet known.
                None if state.keeping.unplaced(&path) => return Err(state.unknown()),
                None => match before.kept() {
                    Some(record) => record,
                    None => return Err(state.unknown()),
                },
            };
            state
                .entries
                .insert(path.clone(), Entry::Claimed(before.shown(&path)));
            (record, before)
        };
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
                let process = reading.process.clone();
                let mut state = self.state();
                let changes_before = state.keeping.changes();
                if started {
                    state.keeping.started(&path);
                }
                self.adopt(&mut state, id, reading, changes);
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
            .process(record.kind, record.folder)?;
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
                let mut state = self.state();
                let shown = matches!(state.entries.get(path), Some(Entry::Claimed(Some(_))));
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
                let process = reading.process.clone();
                let mut state = self.state();
                let changed = held.process() != Some(&process);
                self.adopt(&mut state, held.id, reading, changes);
                if changed {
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
                let mut state = self.state();
                if matches!(state.entries.get(path), Some(Entry::Claimed(_))) {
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
                    .any(|(p, e)| matches!(e, Entry::Claimed(_)) && p.is_at_or_below(&path));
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
                Entry::Claimed(_) | Entry::Saved(_) => None,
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
        let (waiting, written) = {
            let mut state = self.state();
            // A saved process has no holder to stop.
            let saved: Vec<Path> = state
                .entries
                .iter()
                .filter(|(p, e)| matches!(e, Entry::Saved(_)) && p.is_at_or_below(&path))
                .map(|(p, _)| p.clone())
                .collect();
            for p in saved {
                state.entries.remove(&p);
                state.keeping.unkeep(&p);
                state.broadcast(Event::Ended(p));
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
                let process = reading.process.clone();
                let mut state = self.state();
                if let Some(held) = state.held(path).filter(|h| h.generation == generation) {
                    let changed = held.process() != Some(&process);
                    self.adopt(&mut state, id, reading, changes);
                    if changed {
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
            state.entries.insert(path.clone(), Entry::Claimed(shown));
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
async fn write<S: Scope, H: Holders, T: Tree>(inner: Weak<Inner<S, H, T>>, tree: Arc<T>) {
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
async fn follow<S: Scope, H: Holders, T: Tree>(
    inner: Weak<Inner<S, H, T>>,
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
        let (kind, folder) = inner.placed(&path);
        let process =
            change.map(|c| c.map(|v| calls::decode::<WireProcess>(v)?.process(kind, folder)));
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
        if reading.process != process {
            reading.process = process.clone();
            state.broadcast(Event::Changed(process));
        }
    }
}
