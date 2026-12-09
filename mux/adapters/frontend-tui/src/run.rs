//! The frontend's edges: `run` turns what the user's terminal and the daemons
//! send into `Input`s for `step`, and carries out the `Effect`s it asks for.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{self, Event};
use crossterm::terminal::{self, BeginSynchronizedUpdate, EndSynchronizedUpdate};
use crossterm::{execute, queue};
use inbox::ItemId;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use wire::{Build, Bytes, Fault, Path, Topic};
use wire_rpc_socket::{Client, Error, socket_path};
use workspaces::{Folder, Size};

use crate::logic::draw::draw;
use crate::logic::model::{Agent, Effect, Held, Input, LISTED, Model, Op, Reply, TermSize};
use crate::logic::step::{start, step};
use crate::terminal::{Restore, copy, install_panic_hook, notify};

/// The shortest time between two frames.
const FRAME: Duration = Duration::from_millis(16);
/// How many inputs from the daemons wait for `step` before their senders do.
const WAITING: usize = 1024;

/// The frontend of view `name`, on this terminal, until the user quits or a
/// daemon of another build answers; `Err` says why it could not go on.
pub async fn run(name: String, build: Build) -> Result<(), String> {
    let godel_path_set = std::env::var_os("GODEL_PATH").is_some();
    let size = terminal::size().map(|(cols, rows)| TermSize { rows, cols });
    // A refusal is said before the size is needed.
    let fallback = TermSize { rows: 24, cols: 80 };
    let opened = std::env::current_dir()
        .map_err(|e| format!("cannot read this folder: {e}"))
        .and_then(|dir| {
            let text = dir.to_str().ok_or("this folder's name is not text")?;
            Folder::parse(text).map_err(|e| e.to_string())
        })?;
    let (model, effects) = start(
        &name,
        godel_path_set,
        *size.as_ref().unwrap_or(&fallback),
        opened,
    )?;
    let model = model
        .with_user_home(std::env::var("HOME").ok())
        .with_agents_found(agents_on(std::env::var_os("PATH").as_deref()));
    size.map_err(|e| format!("cannot read the terminal's size: {e}"))?;
    let daemons = Daemons {
        mux: socket_path("mux").map_err(|e| e.to_string())?,
        workspaces: socket_path("workspaces").map_err(|e| e.to_string())?,
        hub: socket_path("hub").map_err(|e| e.to_string())?,
    };
    let hook = install_panic_hook();
    let given = |e: io::Error| format!("cannot take the terminal: {e}");
    let mut restore = Restore::enter(io::stdout()).map_err(given)?;
    restore.raw().map_err(given)?;
    let (keys, events) = mpsc::channel(64);
    // crossterm reads the terminal blocking; a thread of its own does, until
    // the frontend exits and the process with it.
    std::thread::spawn(move || {
        while let Ok(event) = event::read() {
            if keys.blocking_send(event).is_err() {
                return;
            }
        }
    });
    let ran = edges(model, effects, daemons, build, events, io::stdout()).await;
    drop(restore);
    drop(hook);
    ran
}

/// The agents, by the word `godel bridge` takes, that `path`, a `PATH`,
/// holds: an executable file of that name in one of its absolute folders.
/// One not absolute, as an empty one is, names a folder by where the view
/// runs, so it is skipped.
#[doc(hidden)]
pub fn agents_on(path: Option<&OsStr>) -> BTreeSet<&'static str> {
    let folders: Vec<PathBuf> = path
        .map(|p| {
            std::env::split_paths(p)
                .filter(|f| f.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    let runs = |file: PathBuf| {
        std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    (Agent::all().into_iter())
        .map(Agent::name)
        .filter(|name| folders.iter().any(|folder| runs(folder.join(name))))
        .collect()
}

/// `dir` as the disk spells it: each last part the same as the real
/// path's but for case takes the real path's case, so a folder typed in
/// another case on a disk that ignores case is stored as the disk has it.
/// The parts from the last link on, which the real path resolves, stay as
/// given, and so does all of `dir` when it cannot be resolved or the result
/// is not the same folder.
#[doc(hidden)]
pub fn real(dir: &std::path::Path) -> PathBuf {
    let Ok(resolved) = std::fs::canonicalize(dir) else {
        return dir.to_path_buf();
    };
    let given: Vec<_> = dir.components().collect();
    let found: Vec<_> = resolved.components().collect();
    let same = |a: &std::path::Component, b: &std::path::Component| {
        let (a, b) = (a.as_os_str(), b.as_os_str());
        a == b
            || matches!((a.to_str(), b.to_str()), (Some(a), Some(b)) if a.to_lowercase() == b.to_lowercase())
    };
    let shared = (given.iter().rev())
        .zip(found.iter().rev())
        .take_while(|(a, b)| !matches!(a, std::path::Component::RootDir) && same(a, b))
        .count();
    let mut cased: PathBuf = given[..given.len() - shared].iter().collect();
    cased.extend(&found[found.len() - shared..]);
    if cased != dir && std::fs::canonicalize(&cased).is_ok_and(|c| c == resolved) {
        cased
    } else {
        dir.to_path_buf()
    }
}

/// The names of the folders in `dir` that start with `start`, case
/// ignored, sorted, at most [`LISTED`], hidden ones only when `start` starts
/// with `.`; none when `dir` is not a folder that can be read. A name is
/// checked before the entry is, and the cut comes after both, so a folder
/// past it is listed by a longer start. A link to a folder is a folder.
#[doc(hidden)]
pub fn list(dir: &std::path::Path, start: &str) -> Option<Vec<String>> {
    let hidden = start.starts_with('.');
    let start = start.to_lowercase();
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok().map(|n| (entry, n)))
        .filter(|(_, name)| {
            name.to_lowercase().starts_with(&start) && (hidden || !name.starts_with('.'))
        })
        .filter(|(entry, _)| entry.path().is_dir())
        .map(|(_, name)| name)
        .collect();
    names.sort();
    names.truncate(LISTED);
    Some(names)
}

/// The sockets of the daemons the frontend calls.
#[doc(hidden)]
pub struct Daemons {
    /// The mux daemon's.
    pub mux: PathBuf,
    /// Workspaces' daemon's.
    pub workspaces: PathBuf,
    /// The hub's daemon's.
    pub hub: PathBuf,
}

/// The loop of [`run`], from what `start` gave, reading the terminal's
/// `events` and drawing to `out`; tests pass their own daemons and keys.
#[doc(hidden)]
pub async fn edges<W: Write>(
    model: Model,
    effects: Vec<Effect>,
    daemons: Daemons,
    build: Build,
    events: mpsc::Receiver<Event>,
    out: W,
) -> Result<(), String> {
    edges_seen(model, effects, daemons, build, events, out, |_| {}).await
}

/// As [`edges`], handing `seen` each input before `step` takes it, so a test
/// sees what reaches `step` and in what order.
#[doc(hidden)]
pub async fn edges_seen<W: Write>(
    mut model: Model,
    effects: Vec<Effect>,
    daemons: Daemons,
    build: Build,
    mut events: mpsc::Receiver<Event>,
    out: W,
    mut seen: impl FnMut(&Input),
) -> Result<(), String> {
    // Which notification the user's terminal takes; see `notify`.
    let term = std::env::var("TERM").unwrap_or_default();
    // The time a `Tick` brings, in milliseconds since the epoch: an item's
    // age and a send's time are read from it. The epoch is read once and
    // counted on from the start, so the clock never goes back.
    let began = Instant::now();
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let now = move || u64::try_from((epoch + began.elapsed()).as_millis()).unwrap_or(u64::MAX);
    let (inputs_tx, mut inputs) = mpsc::channel::<Arrived>(WAITING);
    let mut calls = Calls::new(daemons, build, model.name().to_string(), inputs_tx);
    let drew = |e: io::Error| format!("cannot draw: {e}");
    let mut size = model.size;
    let viewport = Viewport::Fixed(rect(size));
    let mut terminal =
        Terminal::with_options(CrosstermBackend::new(out), TerminalOptions { viewport })
            .map_err(drew)?;
    // Ticks due now, which `step` takes before anything else arrives.
    let mut ticks = VecDeque::new();
    let mut dirty = false;
    let mut drawn: Option<Instant> = None;
    let mut effects = effects;
    loop {
        for effect in effects.drain(..) {
            match effect {
                Effect::Call(op) => calls.call(op),
                Effect::Detach(path) => calls.drop_stream(&Held::Attach(path)),
                Effect::Draw => dirty = true,
                Effect::Wake(0) => ticks.push_back(Input::Tick(now())),
                Effect::Wake(ms) => calls.wake(ms, now),
                Effect::Copy(text) => copy(terminal.backend_mut(), &text).map_err(drew)?,
                Effect::Notify(text) => {
                    notify(terminal.backend_mut(), &term, &text).map_err(drew)?;
                }
                Effect::Open(link) => open(&link),
                Effect::Exit(why) => return why.map_or(Ok(()), Err),
                Effect::List { dir, start } => calls.list_folder(dir, start),
            }
        }
        if model.size != size {
            size = model.size;
            terminal.resize(rect(size)).map_err(drew)?;
        }
        let input = if let Some(tick) = ticks.pop_front() {
            tick
        } else {
            let due = drawn.map(|at| at + FRAME);
            if dirty && due.is_none_or(|due| due <= Instant::now()) {
                frame(&mut terminal, &model).map_err(drew)?;
                (model, effects) = step(model, Input::Drew);
                (dirty, drawn) = (false, Some(Instant::now()));
                continue;
            }
            let wait = due.unwrap_or_else(Instant::now);
            let input = tokio::select! {
                Some(arrived) = inputs.recv() => match calls.admit(arrived) {
                    Some(input) => input,
                    None => continue,
                },
                event = events.recv() => match event {
                    Some(event) => match from_terminal(event) {
                        Some(input) => input,
                        None => continue,
                    },
                    None => return Err("the terminal's input ended".into()),
                },
                () = tokio::time::sleep_until(wait.into()), if dirty => continue,
            };
            // The clock first, so whatever the input starts, a toast, a
            // flash or an age, is timed when it comes.
            if matches!(input, Input::Tick(_)) {
                input
            } else {
                ticks.push_back(input);
                Input::Tick(now())
            }
        };
        seen(&input);
        (model, effects) = step(model, input);
    }
}

/// Opens `link` with the system's opener, `open` on macOS and `xdg-open`
/// elsewhere, as its own process, which a thread waits on so it leaves
/// nothing behind; one that cannot start opens nothing.
fn open(link: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let started = std::process::Command::new(opener)
        .arg(link)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut child) = started {
        std::thread::spawn(move || child.wait());
    }
}

fn rect(size: TermSize) -> Rect {
    Rect::new(0, 0, size.cols, size.rows)
}

/// One frame, inside a synchronized update.
fn frame<W: Write>(terminal: &mut Terminal<CrosstermBackend<W>>, model: &Model) -> io::Result<()> {
    queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
    terminal.draw(|f| draw(model, f))?;
    execute!(terminal.backend_mut(), EndSynchronizedUpdate)
}

/// What `step` takes from the terminal; the rest it does not read.
fn from_terminal(event: Event) -> Option<Input> {
    match event {
        Event::Key(key) => Some(Input::Key(key)),
        Event::Mouse(mouse) => Some(Input::Mouse(mouse)),
        Event::Paste(text) => Some(Input::Paste(text)),
        Event::Resize(cols, rows) => Some(Input::Resized(TermSize { rows, cols })),
        _ => None,
    }
}

/// Which daemon a call goes to.
#[derive(Clone, Copy)]
enum Daemon {
    Mux,
    Workspaces,
    Hub,
}

/// A call as it goes on the wire: to which daemon, by which method, with
/// what, and the stream it holds when it is one.
struct Request {
    daemon: Daemon,
    method: &'static str,
    params: Map<String, Value>,
    holds: Option<Held>,
    /// A call made first on the same connection, the request made only once
    /// it answers.
    first: Option<(&'static str, Map<String, Value>)>,
}

fn params(value: Value) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(map) => Ok(map),
        other => Err(format!("its params are not an object: {other}")),
    }
}

/// `value` with `size` as its `size`, when there is one; with none, the call
/// takes workspaces' default.
fn sized(mut value: Value, size: Option<Size>) -> Value {
    if let (Some(size), Value::Object(map)) = (size, &mut value) {
        map.insert("size".into(), json!(size));
    }
    value
}

/// The wire form of `op` on view `name`: the mux's and workspaces' methods
/// and params, by their designs; `Err` says why it has none.
fn request(op: &Op, name: &str) -> Result<Request, String> {
    let mut first = None;
    let (daemon, method, value, holds) = match op {
        Op::WatchView => (
            Daemon::Mux,
            "watch",
            json!({"name": name}),
            Some(Held::View),
        ),
        Op::Open(tab) => {
            let value = json!({"name": name, "tab": tab.to_string()});
            (Daemon::Mux, "open", value, None)
        }
        Op::Close(tab) => {
            let value = json!({"name": name, "tab": tab.to_string()});
            (Daemon::Mux, "close", value, None)
        }
        Op::Arrange(tab, arrangement) => {
            let tab = tab.to_string();
            let value = json!({"name": name, "tab": tab, "arrangement": arrangement});
            (Daemon::Mux, "arrange", value, None)
        }
        Op::WatchTree => {
            let value = json!({"path": Path::root().to_string()});
            (Daemon::Workspaces, "watch", value, Some(Held::Tree))
        }
        // No owner is the caller, `/`, so it covers every session's `status`.
        Op::WatchStatus => (
            Daemon::Hub,
            "subscribe",
            json!({"name": "status"}),
            Some(Held::Status),
        ),
        // No owner and no name: every topic below `/`, of which `step`
        // keeps the inbox's.
        Op::WatchInbox => (Daemon::Hub, "subscribe", json!({}), Some(Held::Inbox)),
        Op::Publish { topic, value, .. } => {
            let schema = declared(topic)?;
            let at = json!({"owner": topic.owner, "name": topic.name});
            let mut declare = params(at.clone())?;
            declare.insert("schema".into(), schema);
            first = Some(("declare", declare));
            let mut publish = params(at)?;
            publish.insert("value".into(), value.clone());
            (Daemon::Hub, "publish", Value::Object(publish), None)
        }
        Op::Make { label, folder } => {
            let value = json!({"label": label, "folder": folder});
            (Daemon::Workspaces, "make", value, None)
        }
        Op::Start {
            parent,
            label,
            command,
            kind,
            folder,
            size,
        } => {
            let mut value = json!({
                "parent": parent.to_string(),
                "label": label,
                "command": command,
                "kind": kind,
            });
            if let Some(folder) = folder {
                value["folder"] = json!(folder);
            }
            (Daemon::Workspaces, "start", sized(value, *size), None)
        }
        Op::Run { path, size } => {
            let value = json!({"path": path.to_string()});
            (Daemon::Workspaces, "run", sized(value, *size), None)
        }
        Op::Rename { path, label } => {
            let value = json!({"path": path.to_string(), "label": label});
            (Daemon::Workspaces, "rename", value, None)
        }
        Op::End(path) => (
            Daemon::Workspaces,
            "end",
            json!({"path": path.to_string()}),
            None,
        ),
        Op::Send { path, bytes } => {
            let bytes = serde_json::to_value(Bytes(bytes.clone()))
                .map_err(|e| format!("its bytes are not JSON: {e}"))?;
            let value = json!({"path": path.to_string(), "bytes": bytes});
            (Daemon::Workspaces, "send", value, None)
        }
        Op::Resize { path, size } => {
            let value = json!({"path": path.to_string(), "size": size});
            (Daemon::Workspaces, "resize", value, None)
        }
        // As the hub's own `latest`: the topic's name and its owner.
        Op::LatestReport(path) => {
            let value = json!({"name": "report", "owner": path.to_string()});
            (Daemon::Hub, "latest", value, None)
        }
        Op::Attach(path) => {
            let value = json!({"path": path.to_string()});
            (
                Daemon::Workspaces,
                "attach",
                value,
                Some(Held::Attach(path.clone())),
            )
        }
    };
    Ok(Request {
        daemon,
        method,
        params: params(value)?,
        holds,
        first,
    })
}

/// The schema the inbox declares `topic` with, `intake/<item>`'s or
/// `inbox/<item>`'s.
fn declared(topic: &Topic) -> Result<Value, String> {
    let not_its = || format!("{} is no topic of the inbox", topic.name);
    let [family, id] = topic.name.segments() else {
        return Err(not_its());
    };
    let id = ItemId::parse(id.as_str()).ok_or_else(not_its)?;
    match family.as_str() {
        "intake" => Ok(inbox::declares_intake(&topic.owner, &id).1),
        "inbox" => Ok(inbox::declares_inbox(&topic.owner, &id).1),
        _ => Err(not_its()),
    }
}

/// What `step` is told when `op` has no value.
fn failure(op: Op, error: Error) -> Input {
    match error {
        // The view goes on without the hub; see `step`.
        Error::Mismatch(_) if is_hubs(&op) => Input::Answer(op, Reply::Mismatched),
        Error::Mismatch(_) => Input::Mismatched,
        Error::Fault(Fault::Refused { name, .. }) => Input::Answer(op, Reply::Refused(name)),
        other => Input::Answer(op, Reply::Failed(other.to_string())),
    }
}

/// Whether `op` is a call to the hub.
fn is_hubs(op: &Op) -> bool {
    matches!(
        op,
        Op::WatchStatus | Op::LatestReport(_) | Op::WatchInbox | Op::Publish { .. }
    )
}

/// What a held stream's item tells `step`, or why it is not what the stream
/// sends.
fn item(held: &Held, value: Value) -> Result<Input, serde_json::Error> {
    match held {
        Held::View => serde_json::from_value(value).map(Input::Viewed),
        Held::Tree => serde_json::from_value(value).map(Input::Watched),
        Held::Status => serde_json::from_value(value).map(Input::Heard),
        Held::Inbox => serde_json::from_value(value).map(Input::Inbox),
        Held::Attach(path) => {
            serde_json::from_value(value).map(|output| Input::Output(path.clone(), output))
        }
    }
}

/// What reaches the edges from the daemons: an input, and the held stream
/// it came from, by its serial, when it came from one.
struct Arrived {
    from: Option<(Held, u64)>,
    input: Input,
}

impl From<Input> for Arrived {
    fn from(input: Input) -> Arrived {
        Arrived { from: None, input }
    }
}

/// The serial of each held stream: a stream made again at the same path gets
/// a new one, so what an ended stream had already sent is told apart.
#[doc(hidden)]
#[derive(Default)]
pub struct Serials {
    next: u64,
    current: BTreeMap<Held, u64>,
}

impl Serials {
    /// A new stream of `held`: its serial, which is now the current one.
    pub fn begin(&mut self, held: &Held) -> u64 {
        self.next += 1;
        self.current.insert(held.clone(), self.next);
        self.next
    }

    /// The stream of `held` is dropped: none of it is current.
    pub fn end(&mut self, held: &Held) {
        self.current.remove(held);
    }

    /// Whether an input that came `from` a held stream, by its serial, or
    /// from none, reaches `step`: only one from no stream or a current one.
    pub fn admit(&self, from: Option<&(Held, u64)>) -> bool {
        from.is_none_or(|(held, serial)| self.current.get(held) == Some(serial))
    }
}

/// How many streams held to a daemon have ended, which its callers read to
/// tell that the daemon may have gone since they connected.
type Ends = Arc<AtomicU64>;

/// The calls in flight: callers each making their calls in order on one
/// connection, and one task per held stream, each on a connection of its own.
struct Calls {
    sockets: Daemons,
    /// The mux's streams that ended.
    mux_ends: Ends,
    /// Workspaces' streams that ended.
    workspaces_ends: Ends,
    /// The hub's streams that ended.
    hub_ends: Ends,
    build: Build,
    name: String,
    inputs: mpsc::Sender<Arrived>,
    mux: mpsc::UnboundedSender<(Op, Request)>,
    /// The hub's `latest`, `declare` and `publish`.
    hub: mpsc::UnboundedSender<(Op, Request)>,
    /// Workspaces' `send` and `resize`, which answer at once.
    workspaces: mpsc::UnboundedSender<(Op, Request)>,
    /// Workspaces' `make`, `start`, `run`, `rename` and `end`, which can take
    /// seconds, on a connection apart, so typing never waits for them.
    processes: mpsc::UnboundedSender<(Op, Request)>,
    held: BTreeMap<Held, AbortHandle>,
    serials: Serials,
}

impl Calls {
    fn new(sockets: Daemons, build: Build, name: String, inputs: mpsc::Sender<Arrived>) -> Calls {
        let (mux_ends, workspaces_ends, hub_ends) =
            (Ends::default(), Ends::default(), Ends::default());
        let caller = |socket: &PathBuf, ends: &Ends| {
            let (tx, rx) = mpsc::unbounded_channel();
            let to = (socket.clone(), Arc::clone(ends));
            tokio::spawn(caller(to, build.clone(), rx, inputs.clone()));
            tx
        };
        Calls {
            mux: caller(&sockets.mux, &mux_ends),
            hub: caller(&sockets.hub, &hub_ends),
            workspaces: caller(&sockets.workspaces, &workspaces_ends),
            processes: caller(&sockets.workspaces, &workspaces_ends),
            sockets,
            mux_ends,
            workspaces_ends,
            hub_ends,
            build,
            name,
            inputs,
            held: BTreeMap::new(),
            serials: Serials::default(),
        }
    }

    /// The daemon's socket, and the count of its streams that ended.
    fn daemon(&self, daemon: Daemon) -> (PathBuf, Ends) {
        match daemon {
            Daemon::Mux => (self.sockets.mux.clone(), Arc::clone(&self.mux_ends)),
            Daemon::Workspaces => (
                self.sockets.workspaces.clone(),
                Arc::clone(&self.workspaces_ends),
            ),
            Daemon::Hub => (self.sockets.hub.clone(), Arc::clone(&self.hub_ends)),
        }
    }

    fn call(&mut self, op: Op) {
        let request = match request(&op, &self.name) {
            Ok(request) => request,
            Err(why) => {
                let inputs = self.inputs.clone();
                tokio::spawn(async move {
                    let _ = inputs
                        .send(Input::Answer(op, Reply::Failed(why)).into())
                        .await;
                });
                return;
            }
        };
        let Some(held) = request.holds.clone() else {
            let caller = match (request.daemon, &op) {
                (Daemon::Mux, _) => &self.mux,
                (Daemon::Hub, _) => &self.hub,
                (
                    Daemon::Workspaces,
                    Op::Make { .. }
                    | Op::Start { .. }
                    | Op::Run { .. }
                    | Op::Rename { .. }
                    | Op::End(_),
                ) => &self.processes,
                (Daemon::Workspaces, _) => &self.workspaces,
            };
            // The caller ends only with the frontend.
            let _ = caller.send((op, request));
            return;
        };
        self.drop_stream(&held);
        let serial = self.serials.begin(&held);
        let task = tokio::spawn(hold(
            self.daemon(request.daemon),
            self.build.clone(),
            op,
            request,
            (held.clone(), serial),
            self.inputs.clone(),
        ));
        self.held.insert(held, task.abort_handle());
    }

    /// Ends a held stream; dropping it closes its connection, and what it
    /// had already sent is dropped as it arrives.
    fn drop_stream(&mut self, held: &Held) {
        self.serials.end(held);
        if let Some(task) = self.held.remove(held) {
            task.abort();
        }
    }

    /// The input of `arrived`, unless it came from a stream since dropped.
    fn admit(&self, arrived: Arrived) -> Option<Input> {
        let admitted = self.serials.admit(arrived.from.as_ref());
        admitted.then_some(arrived.input)
    }

    /// Lists `dir` on a thread that may block, and sends what it found.
    fn list_folder(&self, dir: PathBuf, start: String) {
        let inputs = self.inputs.clone();
        tokio::spawn(async move {
            let (at, from) = (dir.clone(), start.clone());
            let found = tokio::task::spawn_blocking(move || (real(&at), list(&at, &from))).await;
            let (real, entries) = match found {
                Ok((real, entries)) => (real, entries),
                Err(_) => (dir.clone(), None),
            };
            let listed = Input::Listed {
                dir,
                start,
                real,
                entries,
            };
            let _ = inputs.send(listed.into()).await;
        });
    }

    /// Sends a `Tick` `ms` from now.
    fn wake(&self, ms: u64, now: impl Fn() -> u64 + Send + 'static) {
        let inputs = self.inputs.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            let _ = inputs.send(Input::Tick(now()).into()).await;
        });
    }
}

impl Drop for Calls {
    fn drop(&mut self) {
        for task in self.held.values() {
            task.abort();
        }
    }
}

/// Makes one daemon's calls in the order asked, on one connection, made
/// again when lost, or when a stream held to the daemon ended since it was
/// made, as when the daemon restarts; a call is never made twice, since a
/// `send` made again could type its keys twice.
async fn caller(
    (socket, ends): (PathBuf, Ends),
    build: Build,
    mut asked: mpsc::UnboundedReceiver<(Op, Request)>,
    inputs: mpsc::Sender<Arrived>,
) {
    let mut client: Option<Client> = None;
    // The streams ended when the connection was made.
    let mut seen = 0;
    while let Some((op, request)) = asked.recv().await {
        let ended = ends.load(Ordering::SeqCst);
        let connected = match client.take() {
            Some(client) if ended == seen => Ok(client),
            _ => {
                seen = ended;
                Client::connect(&socket, &build, Path::root()).await
            }
        };
        let input = match connected {
            Ok(mut connected) => {
                let answered = match request.first {
                    Some((method, params)) => match connected.call(method, params).await {
                        Ok(_) => connected.call(request.method, request.params).await,
                        Err(error) => Err(error),
                    },
                    None => connected.call(request.method, request.params).await,
                };
                if !matches!(answered, Err(Error::Lost(_))) {
                    client = Some(connected);
                }
                match answered {
                    Ok(value) => Input::Answer(op, Reply::Value(value)),
                    Err(error) => failure(op, error),
                }
            }
            Err(error) => failure(op, error),
        };
        if inputs.send(input.into()).await.is_err() {
            return;
        }
    }
}

/// Holds one stream, on a connection of its own, sending each item it
/// sends, then the fault that ended it, or `Lost` when none did, each tagged
/// with the stream's serial; its end is counted in `ends` before it is sent.
async fn hold(
    (socket, ends): (PathBuf, Ends),
    build: Build,
    op: Op,
    request: Request,
    (held, serial): (Held, u64),
    inputs: mpsc::Sender<Arrived>,
) {
    let from = Some((held.clone(), serial));
    let tagged = |input| Arrived {
        from: from.clone(),
        input,
    };
    let ended = |input| {
        ends.fetch_add(1, Ordering::SeqCst);
        tagged(input)
    };
    let opened = match Client::connect(&socket, &build, Path::root()).await {
        Ok(client) => client.stream(request.method, request.params).await,
        Err(error) => Err(error),
    };
    let mut stream = match opened {
        Ok(stream) => stream,
        Err(error) => {
            let _ = inputs.send(ended(failure(op, error))).await;
            return;
        }
    };
    while let Some(next) = stream.next().await {
        let value = match next {
            Ok(value) => value,
            Err(error) => {
                let _ = inputs.send(ended(failure(op, error))).await;
                return;
            }
        };
        match item(&held, value) {
            Ok(input) => {
                if inputs.send(tagged(input)).await.is_err() {
                    return;
                }
            }
            // An item that is not what the stream sends ends it as a failed
            // one, saying why.
            Err(why) => {
                let why = format!("sent an item it does not send: {why}");
                let _ = inputs
                    .send(ended(Input::Answer(op, Reply::Failed(why))))
                    .await;
                return;
            }
        }
    }
    let _ = inputs.send(ended(Input::Lost(held))).await;
}
