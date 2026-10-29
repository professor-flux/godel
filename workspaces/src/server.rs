//! The server: keeps the tree and alone decides whether a process exists,
//! runs or ends. It holds no process; it reaches each through its holder.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use crate::access::{Reach, check};
use crate::wire::{self, Call, Conn, Info, Note};
use crate::{
    Caller, Command, Config, Error, Event, Failed, Output, Path, Process, Refused, Size, Status,
    Stream, id, scope,
};

/// Outputs passed on to an attach's caller ahead of its reading; the
/// holder decides when a viewer has fallen behind.
const VIEWER_QUEUE: usize = 16;

/// Changes a watch may fall behind by before its stream ends.
const WATCH_QUEUE: usize = 1024;

/// How long a new holder has to start listening.
const HOLDER_START: Duration = Duration::from_secs(10);

/// How long a holder that has closed its connections has to release its
/// lock before it is taken to still run.
const LOCK_RELEASE: Duration = Duration::from_secs(1);

/// How often an unreadable holder's lock is tried, to learn of its death.
const UNREADABLE_POLL: Duration = Duration::from_secs(1);

/// The workspace tree, served by the one server that runs. Cloning it
/// shares it.
#[derive(Clone)]
pub struct Workspaces {
    inner: Arc<Inner>,
}

impl fmt::Debug for Workspaces {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Workspaces")
            .field("root", &self.inner.config.root)
            .finish_non_exhaustive()
    }
}

struct Inner {
    config: Config,
    state: Mutex<State>,
    /// Bumped whenever a claim is settled, for ends waiting on starts.
    settled: watch::Sender<u64>,
    /// The server lock, held while this server runs.
    _lock: std::fs::File,
}

#[derive(Default)]
struct State {
    entries: BTreeMap<Path, Entry>,
    /// The paths ends are removing, and those whose end failed, which stay
    /// ending until a repeat end finishes them.
    ends: Vec<(Path, watch::Receiver<Removal>)>,
    watchers: Vec<Watcher>,
    next: u64,
}

enum Entry {
    /// A start, or the cleanup of a dead holder, is under way; a start at an
    /// exited process's path still shows that process until it settles.
    Claimed(Option<Process>),
    Held(Held),
}

#[derive(Clone)]
struct Held {
    id: String,
    /// Which following of the holder this is; a follower that is not the
    /// current one stops.
    generation: u64,
    /// None when the holder runs but speaks what this server cannot read:
    /// its process runs on, out of reach, until an end removes it.
    process: Option<Process>,
}

/// How an end stands.
#[derive(Clone)]
enum Removal {
    Removing,
    Done(Result<(), Failed>),
}

/// What a holder's files and socket say about it.
enum Found {
    /// No process holds its lock.
    Dead,
    /// It runs but has run no command, or an end told it it is ending.
    Unheld,
    /// It holds `process`; `conn` follows its changes from before `process`
    /// was read.
    Holding(Process, Conn),
    /// It runs at the path its lock file records, but cannot be read.
    Unreadable(Path),
}

struct Watcher {
    path: Path,
    events: mpsc::Sender<Event>,
}

impl State {
    /// Records `id` as holding `path` in a new generation, and returns it.
    fn hold(&mut self, path: &Path, id: String, process: Option<Process>) -> u64 {
        let generation = self.next;
        self.next += 1;
        self.entries.insert(
            path.clone(),
            Entry::Held(Held {
                id,
                generation,
                process,
            }),
        );
        generation
    }

    fn ending(&self, path: &Path) -> bool {
        self.ends.iter().any(|(end, _)| path.is_at_or_below(end))
    }

    fn held(&self, path: &Path) -> Option<&Held> {
        match self.entries.get(path) {
            Some(Entry::Held(held)) => Some(held),
            _ => None,
        }
    }

    /// The process at `path` and its holder.
    fn process(&self, path: &Path) -> Result<(&Held, &Process), Error> {
        let held = self.held(path).ok_or(Refused::Unknown)?;
        let process = held.process.as_ref().ok_or_else(unreadable)?;
        Ok((held, process))
    }

    fn is_current(&self, path: &Path, generation: u64) -> bool {
        self.held(path).is_some_and(|h| h.generation == generation)
    }

    /// Sends `event` to each watcher that covers its path, without
    /// waiting; a watcher that falls behind is dropped, ending its stream.
    fn broadcast(&mut self, event: Event) {
        let path = match &event {
            Event::Changed(process) => process.path.clone(),
            Event::Ended(path) => path.clone(),
            Event::Live => return,
        };
        self.watchers.retain(|w| {
            if path.is_at_or_below(&w.path) {
                w.events.try_send(event.clone()).is_ok()
            } else {
                !w.events.is_closed()
            }
        });
    }
}

fn failed(what: &'static str) -> impl Fn(std::io::Error) -> Error {
    move |e| Error::Failed(Failed::because(what, e))
}

fn stopped(e: tokio::task::JoinError) -> Error {
    Error::Failed(Failed::because("a call stopped", e))
}

fn unreadable() -> Error {
    Error::Failed(Failed(
        "the process's holder speaks what this server cannot read".to_owned(),
    ))
}

/// The folder of the workspace `workspace`.
fn folder(root: &std::path::Path, workspace: &Path) -> PathBuf {
    workspace
        .segments()
        .iter()
        .fold(root.to_path_buf(), |dir, s| dir.join(s.as_str()))
}

impl Workspaces {
    /// Opens the tree as its only server: waits until no other server runs,
    /// then rebuilds the tree from the holders it finds.
    pub async fn open(config: Config) -> Result<Workspaces, Failed> {
        let holders = config.runtime_dir.join("holders");
        std::fs::create_dir_all(&holders)
            .map_err(|e| Failed::because("could not make the runtime directory", e))?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(config.runtime_dir.join("server.lock"))
            .map_err(|e| Failed::because("could not open the server lock", e))?;
        let lock = tokio::task::spawn_blocking(move || lock.lock().map(|()| lock))
            .await
            .map_err(|e| Failed::because("could not wait for the server lock", e))?
            .map_err(|e| Failed::because("could not take the server lock", e))?;
        let inner = Arc::new(Inner {
            config,
            state: Mutex::new(State::default()),
            settled: watch::Sender::new(0),
            _lock: lock,
        });
        inner.rediscover(&holders).await?;
        Ok(Workspaces { inner })
    }

    /// Starts `command` at `path`, on a terminal of `size` or 24 by 80.
    pub async fn start(
        &self,
        caller: &Caller,
        path: &Path,
        command: Command,
        size: Option<Size>,
    ) -> Result<Process, Error> {
        check(Reach::Control, caller, path)?;
        let (inner, path) = (self.inner.clone(), path.clone());
        tokio::spawn(async move { inner.start(path, command, size.unwrap_or_default()).await })
            .await
            .map_err(stopped)?
    }

    /// Ends every process at or below `path`.
    pub async fn end(&self, caller: &Caller, path: &Path) -> Result<(), Error> {
        check(Reach::Control, caller, path)?;
        let (inner, path) = (self.inner.clone(), path.clone());
        tokio::spawn(async move { inner.end(path).await })
            .await
            .map_err(stopped)?
    }

    /// Queues `bytes` as input for the process at `path`.
    pub async fn send(&self, caller: &Caller, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        check(Reach::Input, caller, path)?;
        let held = self.inner.running(path)?;
        if bytes.len() > crate::holder::INPUT_LIMIT {
            return Err(Refused::NotReading.into());
        }
        let call = Call::Send {
            bytes: bytes.to_vec(),
        };
        wire::call::<()>(&self.inner.socket(&held.id), call)
            .await
            .map(|_| ())
    }

    /// Sets the size of the process's terminal and screen copy.
    pub async fn resize(&self, caller: &Caller, path: &Path, size: Size) -> Result<(), Error> {
        check(Reach::Input, caller, path)?;
        let held = self.inner.running(path)?;
        wire::call::<()>(&self.inner.socket(&held.id), Call::Resize { size })
            .await
            .map(|_| ())
    }

    /// The process's screen, then each output, then `Exited`.
    pub async fn attach(&self, caller: &Caller, path: &Path) -> Result<Stream<Output>, Error> {
        check(Reach::View, caller, path)?;
        let held = self.inner.state().process(path)?.0.clone();
        let (_, mut conn) = wire::call::<()>(&self.inner.socket(&held.id), Call::Attach).await?;
        let (outputs, stream) = mpsc::channel(VIEWER_QUEUE);
        tokio::spawn(async move {
            loop {
                // A caller that drops its stream lets the holder go now.
                let note = tokio::select! {
                    note = conn.next_note() => note,
                    () = outputs.closed() => return,
                };
                let Ok(Some(Note::Output(out))) = note else {
                    return;
                };
                let output = Output::from(out);
                let last = matches!(output, Output::Exited(_));
                if outputs.send(output).await.is_err() || last {
                    return;
                }
            }
        });
        Ok(Stream(stream))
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
            .filter_map(|(_, e)| match e {
                Entry::Held(held) => held.process.clone(),
                Entry::Claimed(shown) => shown.clone(),
            })
            .collect();
        let (events, stream) = mpsc::channel(now.len() + 1 + WATCH_QUEUE);
        for process in now {
            let _ = events.try_send(Event::Changed(process));
        }
        let _ = events.try_send(Event::Live);
        state.watchers.retain(|w| !w.events.is_closed());
        state.watchers.push(Watcher {
            path: path.clone(),
            events,
        });
        Ok(Stream(stream))
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn files(&self, id: &str) -> PathBuf {
        self.config.runtime_dir.join("holders").join(id)
    }

    fn socket(&self, id: &str) -> PathBuf {
        self.files(id).with_extension("sock")
    }

    fn settle(&self) {
        self.settled.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn running(&self, path: &Path) -> Result<Held, Error> {
        let state = self.state();
        let (held, process) = state.process(path)?;
        if process.status != Status::Running {
            return Err(Refused::NotRunning.into());
        }
        Ok(held.clone())
    }

    async fn subscribe(&self, id: &str) -> Result<Conn, Error> {
        wire::call::<()>(&self.socket(id), Call::Subscribe)
            .await
            .map(|(_, conn)| conn)
    }

    /// Records the holder `id` as holding `process`, and follows its
    /// changes from `conn`, a subscription made before `process` was read,
    /// so no change is missed.
    fn adopt(self: &Arc<Self>, state: &mut State, id: String, process: Process, conn: Conn) {
        let path = process.path.clone();
        let generation = state.hold(&path, id, Some(process));
        tokio::spawn(follow(Arc::downgrade(self), path, generation, conn));
    }

    /// What `id`'s files and socket say about its holder. A holder that has
    /// just closed its connections may take a moment to release its lock,
    /// so a lock still held is tried again for up to `dying`.
    async fn find(&self, id: &str, dying: Duration) -> Result<Found, Failed> {
        let name = self.files(id).with_extension("lock");
        let deadline = tokio::time::Instant::now() + dying;
        loop {
            let lock = std::fs::File::open(&name)
                .map_err(|e| Failed::because("could not open a holder's lock", e))?;
            match lock.try_lock() {
                Ok(()) => return Ok(Found::Dead),
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(e)) => {
                    return Err(Failed::because("could not test a holder's lock", e));
                }
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if let Ok(conn) = self.subscribe(id).await
            && let Ok((info, _)) = wire::call::<Info>(&self.socket(id), Call::Info).await
        {
            return Ok(match info {
                Info {
                    process: Some(process),
                    ending: false,
                } => Found::Holding(process, conn),
                _ => Found::Unheld,
            });
        }
        // Not listening, or not readable: the record says whether it ran.
        let record = std::fs::read_to_string(&name)
            .map_err(|e| Failed::because("could not read a holder's lock", e))?;
        Ok(match Path::parse(&record) {
            Ok(path) => Found::Unreadable(path),
            Err(_) => Found::Unheld,
        })
    }

    /// Finds every holder again: stops the scopes of those that died, that
    /// never ran a command, or that an end had told it is ending; keeps the
    /// rest, those it cannot read out of reach.
    async fn rediscover(self: &Arc<Self>, holders: &std::path::Path) -> Result<(), Failed> {
        let dir = std::fs::read_dir(holders)
            .map_err(|e| Failed::because("could not read the holders", e))?;
        for file in dir.flatten() {
            let name = file.path();
            if name.extension().is_none_or(|e| e != "lock") {
                continue;
            }
            let Some(id) = name
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| id::is_holder_id(s))
                .map(str::to_owned)
            else {
                continue;
            };
            let found = match self.find(&id, Duration::ZERO).await {
                Ok(found) => found,
                Err(error) => {
                    tracing::warn!(%id, %error, "a holder's files could not be read");
                    continue;
                }
            };
            match found {
                Found::Holding(process, conn) => {
                    let mut state = self.state();
                    self.adopt(&mut state, id, process, conn);
                }
                Found::Unreadable(path) => {
                    tracing::warn!(%path, "a holder speaks what this server cannot read");
                    let generation = self.state().hold(&path, id.clone(), None);
                    self.follow_unreadable(path, id, generation);
                }
                Found::Dead | Found::Unheld => {
                    if let Err(error) = scope::stop(&id).await {
                        tracing::warn!(%id, %error, "a holder's scope did not stop");
                    }
                }
            }
        }
        Ok(())
    }

    async fn start(
        self: Arc<Self>,
        path: Path,
        command: Command,
        size: Size,
    ) -> Result<Process, Error> {
        let reuse = {
            let mut state = self.state();
            if state.ending(&path) {
                return Err(Refused::Ending.into());
            }
            let reuse = match state.entries.get(&path) {
                Some(Entry::Held(held))
                    if held
                        .process
                        .as_ref()
                        .is_some_and(|p| p.status != Status::Running) =>
                {
                    Some(held.clone())
                }
                Some(_) => return Err(Refused::Exists.into()),
                None => None,
            };
            let shown = reuse.as_ref().and_then(|held| held.process.clone());
            state.entries.insert(path.clone(), Entry::Claimed(shown));
            reuse
        };
        let id = reuse.as_ref().map_or_else(
            || id::holder_id(&self.config.runtime_dir, &path),
            |held| held.id.clone(),
        );
        let result = self.run(&path, &id, command, size, reuse.is_some()).await;
        let outcome = match result {
            // An end that began meanwhile removes it once this settles.
            Ok((process, conn)) => {
                let mut state = self.state();
                self.adopt(&mut state, id, process.clone(), conn);
                state.broadcast(Event::Changed(process.clone()));
                Ok(process)
            }
            Err(error) => {
                match reuse {
                    Some(held) => self.restore(&path, held).await,
                    None => match scope::stop(&id).await {
                        Ok(()) => {
                            self.state().entries.remove(&path);
                        }
                        Err(stop) => {
                            tracing::warn!(%id, error = %stop, "a failed start's scope did not stop");
                            let generation = self.state().hold(&path, id.clone(), None);
                            self.follow_unreadable(path.clone(), id, generation);
                        }
                    },
                }
                Err(error)
            }
        };
        self.settle();
        outcome
    }

    /// Makes the folder and runs `command` in the holder `id`, started now
    /// unless `reuse`.
    async fn run(
        &self,
        path: &Path,
        id: &str,
        command: Command,
        size: Size,
        reuse: bool,
    ) -> Result<(Process, Conn), Error> {
        let cwd = folder(&self.config.root, &path.parent());
        tokio::fs::create_dir_all(&cwd)
            .await
            .map_err(failed("could not make the workspace folder"))?;
        let conn = if reuse {
            self.subscribe(id).await?
        } else {
            self.launch(id).await?
        };
        let call = Call::Run {
            path: path.clone(),
            command,
            size,
            cwd,
        };
        let (process, _) = wire::call::<Process>(&self.socket(id), call).await?;
        Ok((process, conn))
    }

    /// Starts a holder in a new scope and subscribes to it once it listens.
    async fn launch(&self, id: &str) -> Result<Conn, Error> {
        // A scope left by a start a stopping server cut short.
        scope::stop(id).await?;
        let mut child = scope::launch(&self.config, id, &self.files(id))?;
        let deadline = tokio::time::Instant::now() + HOLDER_START;
        let conn = loop {
            match self.subscribe(id).await {
                Ok(conn) => break conn,
                Err(error) => {
                    if let Ok(Some(status)) = child.try_wait() {
                        return Err(Failed(format!("the holder exited: {status}")).into());
                    }
                    if tokio::time::Instant::now() > deadline {
                        return Err(error);
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        };
        tokio::spawn(async move { child.wait().await });
        Ok(conn)
    }

    /// After a start at an exited process's path fails, records what its
    /// holder now holds, which may be the new command if only the reply was
    /// lost; if the holder is gone, cleans it up.
    async fn restore(self: &Arc<Self>, path: &Path, held: Held) {
        match self.find(&held.id, Duration::ZERO).await {
            Ok(Found::Holding(process, conn)) if process.path == *path => {
                let mut state = self.state();
                let changed = held.process.as_ref() != Some(&process);
                self.adopt(&mut state, held.id, process.clone(), conn);
                if changed {
                    state.broadcast(Event::Changed(process));
                }
            }
            Ok(Found::Unreadable(found)) if found == *path => {
                let generation = self.state().hold(path, held.id.clone(), None);
                self.follow_unreadable(path.clone(), held.id, generation);
            }
            _ => self.remove_holder(path, held.id).await,
        }
    }

    /// Stops `id`'s scope and removes `path`, which is claimed, sending
    /// `Ended`; if the scope will not stop, keeps the holder out of reach,
    /// for an end to stop again.
    async fn remove_holder(self: &Arc<Self>, path: &Path, id: String) {
        match scope::stop(&id).await {
            Ok(()) => {
                let mut state = self.state();
                if matches!(state.entries.get(path), Some(Entry::Claimed(_))) {
                    state.entries.remove(path);
                    state.broadcast(Event::Ended(path.clone()));
                }
            }
            Err(error) => {
                tracing::warn!(%path, %error, "a holder's scope did not stop");
                let generation = self.state().hold(path, id.clone(), None);
                self.follow_unreadable(path.clone(), id, generation);
            }
        }
    }

    /// Learns of an unreadable holder's death by trying its lock.
    fn follow_unreadable(self: &Arc<Self>, path: Path, id: String, generation: u64) {
        let inner = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(UNREADABLE_POLL).await;
                let Some(inner) = inner.upgrade() else {
                    return;
                };
                if !inner.state().is_current(&path, generation) {
                    return;
                }
                if let Ok(Found::Dead) = inner.find(&id, Duration::ZERO).await {
                    inner.holder_died(&path, generation).await;
                    return;
                }
            }
        });
    }

    async fn end(self: Arc<Self>, path: Path) -> Result<(), Error> {
        let (done, earlier) = {
            let mut state = self.state();
            let removing = |(end, removal): &&(Path, watch::Receiver<Removal>)| {
                path.is_at_or_below(end) && matches!(*removal.borrow(), Removal::Removing)
            };
            if let Some((_, removal)) = state.ends.iter().find(removing) {
                (None, Some(removal.clone()))
            } else if !state.entries.keys().any(|p| p.is_at_or_below(&path)) {
                return Err(Refused::Unknown.into());
            } else {
                // This end takes over the failed ends it covers.
                state.ends.retain(|(end, removal)| {
                    !(end.is_at_or_below(&path) && matches!(*removal.borrow(), Removal::Done(_)))
                });
                let (done, removal) = watch::channel(Removal::Removing);
                state.ends.push((path.clone(), removal));
                (Some(done), None)
            }
        };
        if let Some(mut earlier) = earlier {
            let removal = earlier
                .wait_for(|r| matches!(r, Removal::Done(_)))
                .await
                .map(|r| r.clone());
            return match removal {
                Ok(Removal::Done(result)) => result.map_err(Error::Failed),
                _ => Err(Failed("an end stopped".to_owned()).into()),
            };
        }
        let Some(done) = done else {
            return Ok(());
        };

        // Every claim below settles: a start finishes and is ended here.
        loop {
            let mut settled = self.settled.subscribe();
            let claimed = self
                .state()
                .entries
                .iter()
                .any(|(p, e)| matches!(e, Entry::Claimed(_)) && p.is_at_or_below(&path));
            if !claimed {
                break;
            }
            let _ = settled.changed().await;
        }

        let held: Vec<(Path, Held)> = self
            .state()
            .entries
            .iter()
            .filter(|(p, _)| p.is_at_or_below(&path))
            .filter_map(|(p, e)| match e {
                Entry::Held(held) => Some((p.clone(), held.clone())),
                Entry::Claimed(_) => None,
            })
            .collect();
        let mut stops = JoinSet::new();
        for (p, held) in held {
            let socket = self.socket(&held.id);
            stops.spawn(async move {
                let _ = wire::call::<()>(&socket, Call::Ending).await;
                let stopped = scope::stop(&held.id).await;
                (p, held.id, stopped)
            });
        }
        let mut removed = Vec::new();
        let mut failure = None;
        while let Some(stop) = stops.join_next().await {
            match stop {
                Ok((p, id, Ok(()))) => removed.push((p, id)),
                Ok((_, _, Err(e))) => failure = Some(e),
                Err(e) => failure = Some(Failed::because("a stop stopped", e)),
            }
        }
        {
            let mut state = self.state();
            // By holder, not by following: the scope is stopped, whichever
            // following of it is current.
            for (p, id) in removed {
                if state.held(&p).is_some_and(|h| h.id == id) {
                    state.entries.remove(&p);
                    state.broadcast(Event::Ended(p));
                }
            }
            // A failed end stays, so its path stays ending.
            if failure.is_none() {
                let mine = done.subscribe();
                state.ends.retain(|(_, d)| !d.same_channel(&mine));
            }
        }
        let result = failure.map_or(Ok(()), Err);
        let _ = done.send(Removal::Done(result.clone()));
        self.settle();
        result.map_err(Error::Failed)
    }

    /// A holder's subscription ended or could not be read: follows it again
    /// if it runs and can be read, keeps it out of reach if it runs but
    /// cannot, and otherwise treats it as dead.
    async fn lost(self: &Arc<Self>, path: &Path, generation: u64) {
        let Some(id) = self
            .state()
            .held(path)
            .filter(|h| h.generation == generation)
            .map(|h| h.id.clone())
        else {
            return;
        };
        match self.find(&id, LOCK_RELEASE).await {
            Ok(Found::Holding(process, conn)) if process.path == *path => {
                let mut state = self.state();
                if let Some(held) = state.held(path).filter(|h| h.generation == generation) {
                    let changed = held.process.as_ref() != Some(&process);
                    self.adopt(&mut state, id, process.clone(), conn);
                    if changed {
                        state.broadcast(Event::Changed(process));
                    }
                }
            }
            Ok(Found::Unreadable(found)) if found == *path => {
                let mut state = self.state();
                if let Some(Entry::Held(held)) = state.entries.get_mut(path)
                    && held.generation == generation
                {
                    tracing::warn!(%path, "a holder speaks what this server cannot read");
                    held.process = None;
                    drop(state);
                    self.follow_unreadable(path.clone(), id, generation);
                }
            }
            _ => self.holder_died(path, generation).await,
        }
    }

    /// A holder's subscription ended: unless an end is removing it, stops
    /// its scope, so its process ends with all it started, and removes it.
    async fn holder_died(self: &Arc<Self>, path: &Path, generation: u64) {
        let id = {
            let mut state = self.state();
            if !state.is_current(path, generation) || state.ending(path) {
                return;
            }
            let Some(Entry::Held(held)) = state.entries.insert(path.clone(), Entry::Claimed(None))
            else {
                return;
            };
            held.id
        };
        self.remove_holder(path, id).await;
        self.settle();
    }
}

/// Applies a holder's changes while this following is current.
async fn follow(inner: Weak<Inner>, path: Path, generation: u64, mut conn: Conn) {
    loop {
        let note = conn.next_note().await;
        let Some(inner) = inner.upgrade() else {
            return;
        };
        match note {
            Ok(Some(Note::Changed(process))) => {
                let mut state = inner.state();
                let Some(Entry::Held(held)) = state.entries.get_mut(&path) else {
                    return;
                };
                if held.generation != generation {
                    return;
                }
                if held.process.as_ref() != Some(&process) {
                    held.process = Some(process.clone());
                    state.broadcast(Event::Changed(process));
                }
            }
            Ok(Some(Note::Output(_))) => {}
            Ok(None) | Err(_) => {
                inner.lost(&path, generation).await;
                return;
            }
        }
    }
}
