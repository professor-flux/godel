//! What every seam test shares: a fixture with its own folders and its own
//! holder scopes, stopped when the fixture drops, even on a panic; the test
//! binary re-run as a holder or a daemon, which serves its calls on a socket;
//! and a viewer with its own screen and a watch, which call over that socket.

// Each test binary uses only some of these helpers.
#![allow(dead_code)]
// Test code: a failed step is a failed test. Clippy's own test exemption
// does not reach a module's helpers outside `#[test]` functions.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;
use wire::{Build, Path};
use wire_rpc_socket::Client;
use workspaces::calls::HOLDER_BUILD;
use workspaces::ports::{DRAW, Found, HOLDER_ENV, Holders, NoTree, Tree};
use workspaces::{
    Caller, Code, Command, Daemon, DaemonConfig, Event, Failed, Folder, Holder, Kind, Label,
    Output, Process, Size, Slot, Status,
};
use workspaces_holders_socket::{HolderSocket, HolderSockets};
use workspaces_ids_urandom::Urandom;
use workspaces_screen_vt100::Vt100;
use workspaces_terminal_pty::UnixPty;

#[cfg_attr(target_os = "linux", path = "scope_linux.rs")]
#[cfg_attr(target_os = "macos", path = "scope_macos.rs")]
mod scope;
mod tree;
pub use scope::Scopes;
#[allow(unused_imports)]
pub use tree::*;

pub const WAIT: Duration = Duration::from_secs(20);

/// 30 MB of text, more than every queue between a holder and a viewer
/// holds, which keeps the holder drawing for seconds, its output always
/// ready; after each megabyte the process writes how many it has written to
/// `flood.mb` in its folder, which [`Fixture::flooded`] reads in the root
/// folder. Its text ends with `DONE.`, and the process then sleeps.
pub const FLOOD: &str = "printf start.; i=0; while [ $i -lt 30 ]; do \
                         head -c 1000000 /dev/zero | tr '\\0' x; i=$((i+1)); echo $i > flood.mb; \
                         done; echo; echo DONE.; exec sleep 1000";

/// The build a test daemon serves its calls as.
pub const BUILD: &str = "workspaces-test";

const SERVE: &str = "GODEL_TEST_SERVE";

/// Runs this binary as a holder of another version, at the files it names.
const OLD_HOLDER: &str = "GODEL_TEST_OLD_HOLDER";

/// Runs this binary as a holder of this version that answers nothing but
/// `build`, at the files it names.
const STALLED_HOLDER: &str = "GODEL_TEST_STALLED_HOLDER";

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Not a test: the entry point when this binary is re-run as a holder or a
/// daemon. Run normally, it does nothing.
#[test]
fn role() {
    let files = std::env::var_os(HOLDER_ENV).map(std::path::PathBuf::from);
    if let Some((slot, runtime_dir)) = files.as_deref().and_then(Slot::from_files) {
        let side = HolderSocket::new(runtime_dir);
        let (_holder, held) = Holder::<_, Vt100, _>::new(slot, UnixPty, side);
        let result = runtime().block_on(held);
        std::process::exit(i32::from(result.is_err()));
    }
    if let Ok(spec) = std::env::var(SERVE) {
        runtime().block_on(serve(spec));
    }
    if let Some(files) = std::env::var_os(OLD_HOLDER) {
        old_holder(files.into(), false);
    }
    if let Some(files) = std::env::var_os(STALLED_HOLDER) {
        old_holder(files.into(), true);
    }
}

/// A holder as another version would be: it holds `/old` with a process,
/// records the path in its lock file, and answers `build` as `holder-0`;
/// or, `stalled`, a holder of this version that answers `build` and then
/// nothing.
fn old_holder(files: std::path::PathBuf, stalled: bool) {
    use std::io::Write;
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(files.with_extension("lock"))
        .unwrap();
    lock.lock().unwrap();
    (&lock).write_all(b"/old").unwrap();
    let process = std::process::Command::new("sleep")
        .arg("1000")
        .spawn()
        .unwrap();
    std::fs::write(files.with_extension("pid"), process.id().to_string()).unwrap();
    std::fs::write(
        files.with_extension("holder"),
        std::process::id().to_string(),
    )
    .unwrap();
    let mut process = process;
    std::thread::spawn(move || process.wait());
    let listener = std::os::unix::net::UnixListener::bind(files.with_extension("sock")).unwrap();
    for conn in listener.incoming().map_while(Result::ok) {
        std::thread::spawn(move || answer_build_only(conn, stalled));
    }
}

/// Answers each call on `conn` as a holder of version `holder-0` would:
/// `build` with its own, and every other call `BuildFirst`. A `stalled`
/// holder answers `build` as this version, and no other call.
fn answer_build_only(conn: std::os::unix::net::UnixStream, stalled: bool) {
    use std::io::Write;
    use wire::{Build, Fault, Message, Reply, Request};
    let mut writer = &conn;
    for line in BufReader::new(&conn).lines().map_while(Result::ok) {
        let Ok(Some(request)) = Request::read(&line) else {
            continue;
        };
        let reply = if request.method == wire::BUILD {
            let own = if stalled { HOLDER_BUILD } else { "holder-0" };
            let answer = Build(own.into()).answer(&Build(HOLDER_BUILD.into()));
            Reply::Result(request.id, serde_json::to_value(answer).unwrap())
        } else if stalled {
            continue;
        } else {
            let fault = Fault::refused("BuildFirst", "no call is served before build matched");
            Reply::Error(Some(request.id), fault)
        };
        let line = Message::Reply(reply).to_line() + "\n";
        if writer.write_all(line.as_bytes()).is_err() {
            return;
        }
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A daemon in this process: opens the tree, starts one process as the user,
/// says `ready` and its path, and runs until its scope is stopped.
async fn serve(spec: String) {
    let spec: serde_json::Value = serde_json::from_str(&spec).unwrap();
    let text = |key: &str| spec[key].as_str().unwrap().to_owned();
    let config = config(text("runtime").into(), text("root").into());
    let scope = scope::scopes(&config.runtime_dir, &text("slice"));
    let holders = HolderSockets::new(config.runtime_dir.clone());
    let ws = open(config, scope, holders).await.unwrap();
    let mut argv = spec["argv"].as_array().unwrap().iter();
    let mut command = Command::new(argv.next().unwrap().as_str().unwrap());
    for arg in argv {
        command = command.arg(arg.as_str().unwrap());
    }
    let label = text("label");
    let started = ws.start(&user(), &user(), &label, command, None).await;
    println!("ready {}", started.unwrap().path);
    std::future::pending::<()>().await;
}

fn config(runtime_dir: std::path::PathBuf, root: std::path::PathBuf) -> DaemonConfig {
    let root = root.to_str().expect("a root is text");
    let root = workspaces::Folder::parse(root).expect("a root is absolute");
    DaemonConfig { root, runtime_dir }
}

/// The daemon role: the core's daemon with its adapters and no kept tree,
/// its background run on this runtime, its calls served on a socket of its
/// own in the runtime directory.
pub async fn open(
    config: DaemonConfig,
    scope: Scopes,
    holders: HolderSockets,
) -> Result<Ws, Failed> {
    open_with(config, scope, holders, NoTree).await
}

/// The daemon role, keeping its tree in `tree`.
pub async fn open_with<T: Tree>(
    config: DaemonConfig,
    scope: Scopes,
    holders: HolderSockets,
    tree: T,
) -> Result<Ws<T>, Failed> {
    let socket = config.runtime_dir.join(format!(
        "workspaces-{}-{}.sock",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let (ids, root) = (Ids::default(), config.root.clone());
    let (daemon, background) = Daemon::open(config, scope, holders, tree, ids.clone()).await?;
    let background = tokio::spawn(background);
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let served = Arc::new(daemon.clone());
    let server = tokio::spawn(workspaces_rpc_socket::serve(listener, build(), served));
    let tasks = Arc::new([background.abort_handle(), server.abort_handle()]);
    Ok(Ws {
        daemon,
        socket,
        tasks,
        ids,
        root,
    })
}

/// Ids drawn from `/dev/urandom`, unless a test scripts the next draws.
#[derive(Clone, Default)]
pub struct Ids {
    scripted: Arc<Mutex<VecDeque<[u8; DRAW]>>>,
    draws: Arc<AtomicUsize>,
}

impl Ids {
    /// The next draw gives `id`, eight of `a‥z 0‥9`.
    pub fn script(&self, id: &str) {
        const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
        let mut bytes = [255; DRAW];
        for (at, c) in id.chars().enumerate() {
            bytes[at] = u8::try_from(ALPHABET.find(c).expect("an id's character")).unwrap();
        }
        self.scripted.lock().unwrap().push_back(bytes);
    }

    /// How many draws have been made.
    pub fn draws(&self) -> usize {
        self.draws.load(Ordering::Relaxed)
    }
}

impl workspaces::ports::Ids for Ids {
    async fn draw(&self) -> Result<[u8; DRAW], Failed> {
        self.draws.fetch_add(1, Ordering::Relaxed);
        let scripted = self.scripted.lock().unwrap().pop_front();
        match scripted {
            Some(bytes) => Ok(bytes),
            None => Urandom.draw().await,
        }
    }
}

pub fn label(text: &str) -> Label {
    Label::parse(text).unwrap()
}

fn build() -> Build {
    Build(BUILD.to_owned())
}

/// A daemon on holder scopes and holder sockets, called directly through
/// it, or over the socket it serves its calls on.
#[derive(Clone)]
pub struct Ws<T = NoTree> {
    daemon: Daemon<Scopes, HolderSockets, T, Ids>,
    socket: std::path::PathBuf,
    /// Its background and its server.
    tasks: Arc<[tokio::task::AbortHandle; 2]>,
    /// Where its ids come from.
    pub ids: Ids,
    /// Its root folder, which the projects it makes here have too.
    pub root: Folder,
}

impl<T> std::ops::Deref for Ws<T> {
    type Target = Daemon<Scopes, HolderSockets, T, Ids>;

    fn deref(&self) -> &Self::Target {
        &self.daemon
    }
}

impl<T: Tree> Ws<T> {
    /// Starts a plain process below `parent`, labelled `name`, as most
    /// tests want.
    pub async fn start(
        &self,
        caller: &Caller,
        parent: &Path,
        name: &str,
        command: Command,
        size: Option<Size>,
    ) -> Result<Process, workspaces::Error> {
        self.daemon
            .start(
                caller,
                parent,
                label(name),
                command,
                Kind::Plain,
                None,
                size,
            )
            .await
    }

    /// Starts a process of any kind below `parent`, as the user.
    pub async fn start_as(
        &self,
        parent: &Path,
        name: &str,
        command: Command,
        kind: Kind,
        folder: Option<Folder>,
    ) -> Result<Process, workspaces::Error> {
        self.daemon
            .start(&user(), parent, label(name), command, kind, folder, None)
            .await
    }

    /// Makes a project labelled `name`, in the root folder, and gives its
    /// path.
    pub async fn project(&self, name: &str) -> Path {
        let made = self
            .daemon
            .make(&user(), label(name), self.root.clone())
            .await;
        made.expect("a project is made").path
    }

    /// Starts `command` as a session below `project`, labelled `name`, in
    /// the project's folder.
    pub async fn session(&self, project: &Path, name: &str, command: Command) -> Process {
        self.start_as(project, name, command, Kind::Session, None)
            .await
            .expect("a session starts")
    }

    /// Runs the process at `path` again as `caller`, its kept command.
    pub async fn rerun(&self, caller: &Caller, path: &Path) -> Result<Process, workspaces::Error> {
        self.daemon.run(caller, path, None, None).await
    }

    /// Stops the daemon as its process stopping would, leaving its holders
    /// running: its background and server end, and its lock is let go
    /// with the last of it.
    pub async fn stop(self) {
        for task in self.tasks.iter() {
            task.abort();
        }
        while self.tasks.iter().any(|t| !t.is_finished()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// A connection to the daemon's socket, calling as `caller`.
    pub async fn client(&self, caller: &Caller) -> Client {
        Client::connect(&self.socket, &build(), caller.clone())
            .await
            .unwrap()
    }

    /// The stream `method` at `path`, called over the socket as `caller`.
    pub async fn stream(
        &self,
        caller: &Caller,
        method: &str,
        path: &Path,
    ) -> Result<wire_rpc_socket::Stream, wire_rpc_socket::Error> {
        let params = serde_json::json!({ "path": path });
        let params = params.as_object().unwrap().clone();
        self.client(caller).await.stream(method, params).await
    }
}

/// A stream's item as `T`, or the error that ended the stream.
pub fn item<T: DeserializeOwned>(
    item: Result<Value, wire_rpc_socket::Error>,
) -> Result<T, wire_rpc_socket::Error> {
    item.map(|value| serde_json::from_value(value).unwrap())
}

fn role_args() -> Vec<OsString> {
    [
        "--exact",
        "support::role",
        "--nocapture",
        "--test-threads",
        "1",
    ]
    .map(OsString::from)
    .to_vec()
}

pub fn p(text: &str) -> Path {
    Path::parse(text).unwrap()
}

pub fn user() -> Caller {
    Path::root()
}

pub fn sh(script: &str) -> Command {
    Command::new("sh").arg("-c").arg(script)
}

pub fn size(rows: u16, cols: u16) -> Size {
    Size::new(rows, cols).unwrap()
}

/// A tree of its own: folders in a temporary directory, holders in scopes
/// of their own.
pub struct Fixture {
    /// In [`tmp`], short enough for a holder's socket on every platform.
    pub dir: tempfile::TempDir,
    pub config: DaemonConfig,
    /// The slice of its holders on Linux; on macOS it names nothing.
    pub slice: String,
}

/// `/tmp` as the processes in it see it: on macOS, `/private/tmp`.
pub fn tmp() -> std::path::PathBuf {
    std::fs::canonicalize("/tmp").unwrap()
}

impl Fixture {
    pub fn new() -> Fixture {
        let dir = tempfile::Builder::new().tempdir_in(tmp()).unwrap();
        let slice = format!(
            "godeltest_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let config = config(dir.path().join("run"), dir.path().join("root"));
        Fixture { dir, config, slice }
    }

    /// The scopes holders start in.
    pub fn scope(&self) -> Scopes {
        scope::scopes(&self.config.runtime_dir, &self.slice)
    }

    /// The daemon's end of the holders.
    pub fn holders(&self) -> HolderSockets {
        HolderSockets::new(self.config.runtime_dir.clone())
    }

    pub async fn open(&self) -> Ws {
        self.open_with(NoTree).await
    }

    /// A daemon that keeps its tree in `tree`.
    pub async fn open_with<T: Tree>(&self, tree: T) -> Ws<T> {
        let open = open_with(self.config.clone(), self.scope(), self.holders(), tree);
        tokio::time::timeout(WAIT, open).await.unwrap().unwrap()
    }

    /// Stops every holder's scope, and empties the runtime directory, as
    /// the machine restarting does.
    pub fn restart_machine(&self) {
        self.restart_machine_keeping_files();
        std::fs::remove_dir_all(&self.config.runtime_dir).unwrap();
    }

    /// Stops every holder's scope, and leaves the runtime directory, as the
    /// machine restarting does where that directory outlives it.
    pub fn restart_machine_keeping_files(&self) {
        assert!(
            scope::stop_all(&self.config.runtime_dir, &self.slice),
            "a holder's scope did not stop"
        );
    }

    /// A daemon in a process and scope of its own that has started `argv`
    /// directly under `/`, labelled `name`; `env` is added to its
    /// environment.
    pub fn serve(&self, name: &str, argv: &[&str], env: &[(&str, &str)]) -> Served {
        let unit = format!(
            "{}-server-{}",
            self.slice,
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let spec = serde_json::json!({
            "runtime": self.config.runtime_dir,
            "root": self.config.root,
            "slice": self.slice,
            "label": name,
            "argv": argv,
        });
        let mut child = scope::command(&self.slice, &unit)
            .env(SERVE, spec.to_string())
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let stdout = child.stdout.take().unwrap();
        let (said, ready) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ready = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .find_map(|line| Some(p(line.split_once("ready ")?.1)));
            let _ = said.send(ready);
            child.wait()
        });
        let path = ready.recv_timeout(WAIT).ok().flatten();
        let path = path.expect("the daemon never said ready");
        Served { unit, pid, path }
    }

    /// A holder id no other fixture, in this run or another, uses.
    pub fn holder_id(&self) -> String {
        format!(
            "{:016x}{:016x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// The pid of the old holder named `id`.
    pub fn old_holder_pid(&self, id: &str) -> u32 {
        std::fs::read_to_string(self.holder_files(id).with_extension("holder"))
            .unwrap()
            .parse()
            .unwrap()
    }

    /// The files of a holder named `id`.
    pub fn holder_files(&self, id: &str) -> std::path::PathBuf {
        self.config.runtime_dir.join("holders").join(id)
    }

    /// Starts this binary as a holder named `id` in a scope as workspaces
    /// would, with `env` added, and waits until it listens.
    pub fn launch_holder(&self, id: &str, env: (&str, &std::path::Path)) {
        let files = self.holder_files(id);
        std::fs::create_dir_all(files.parent().unwrap()).unwrap();
        let child = scope::command(&self.slice, &format!("godel-{id}.scope"))
            .env(env.0, env.1)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        scope::holder_started(&self.config.runtime_dir, id, child.id());
        drop(child);
        let socket = files.with_extension("sock");
        let deadline = std::time::Instant::now() + WAIT;
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            assert!(
                std::time::Instant::now() < deadline,
                "the holder never listened"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Starts a holder of another version named `id`, holding `/old`, and
    /// returns its process's pid.
    pub fn launch_old_holder(&self, id: &str) -> u32 {
        let files = self.holder_files(id);
        self.launch_holder(id, (OLD_HOLDER, &files));
        std::fs::read_to_string(files.with_extension("pid"))
            .unwrap()
            .parse()
            .unwrap()
    }

    /// Starts a holder of this version named `id`, holding `/old`, that
    /// answers `build` and then nothing; returns its process's pid.
    pub fn launch_stalled_holder(&self, id: &str) -> u32 {
        let files = self.holder_files(id);
        self.launch_holder(id, (STALLED_HOLDER, &files));
        std::fs::read_to_string(files.with_extension("pid"))
            .unwrap()
            .parse()
            .unwrap()
    }

    /// Starts a holder named `id` that has run no command.
    pub fn launch_idle_holder(&self, id: &str) {
        let files = self.holder_files(id);
        self.launch_holder(id, (HOLDER_ENV, &files));
    }

    /// The one holder this fixture has files for.
    pub fn only_holder(&self) -> String {
        let locks: Vec<String> = std::fs::read_dir(self.config.runtime_dir.join("holders"))
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|f| f.extension().is_some_and(|e| e == "lock"))
            .map(|f| f.file_stem().unwrap().to_str().unwrap().to_owned())
            .collect();
        assert_eq!(locks.len(), 1, "{locks:?}");
        locks[0].clone()
    }

    /// Tells the holder `id` an end is removing it, as an end would before
    /// its daemon stopped.
    pub async fn tell_ending(&self, id: &str) {
        let slot = workspaces::Slot::parse(id).unwrap();
        let Found::Holding(conn) = self.holders().find(&slot, WAIT).await else {
            panic!("the holder {id} did not answer");
        };
        let ended = conn.call("ending", serde_json::Map::new(), WAIT).await;
        assert_eq!(ended, Ok(serde_json::Value::Null));
    }

    /// The names of the files holders are found by: lock files, sockets,
    /// and on macOS scope files.
    pub fn holder_files_left(&self) -> Vec<String> {
        let Ok(files) = std::fs::read_dir(self.config.runtime_dir.join("holders")) else {
            return Vec::new();
        };
        let mut left: Vec<String> = files
            .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        left
    }

    /// How many of this fixture's holder scopes run.
    pub fn scopes(&self) -> usize {
        scope::count(&self.config.runtime_dir, &self.slice)
    }

    /// Waits until the [`FLOOD`] at `path`, started in the root folder,
    /// shows `DONE.`, with a late attach at a time, so no reader has to keep
    /// up with it; each is a call the holder answers mid-flood. Each
    /// megabyte has half the wait, some sixty times what an idle machine
    /// takes to draw one, and the whole flood three waits: load only slows
    /// the drawing, while a process held back past either fails the test.
    pub async fn flooded<T: Tree>(&self, ws: &Ws<T>, path: &Path) {
        let written = || std::fs::read_to_string(self.config.root.as_path().join("flood.mb"));
        let began = tokio::time::Instant::now();
        let mut mb = "0".to_owned();
        let mut deadline = began + WAIT / 2;
        while !View::attach(ws, &user(), path)
            .await
            .contents()
            .contains("DONE.")
        {
            let now = tokio::time::Instant::now();
            if let Ok(written) = written()
                && !written.trim().is_empty()
                && written.trim() != mb
            {
                mb = written.trim().to_owned();
                deadline = now + WAIT / 2;
            }
            assert!(
                now < deadline && now < began + 3 * WAIT,
                "the process stalled after {mb} MB"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// A file in the root folder, once it holds `marker`.
    pub async fn file(&self, relative: &str, marker: &str) -> String {
        let path = self.config.root.as_path().join(relative);
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            if let Ok(text) = std::fs::read_to_string(&path)
                && text.contains(marker)
            {
                return text;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{} never held {marker:?}",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        scope::stop_all(&self.config.runtime_dir, &self.slice);
    }
}

/// A daemon running in its own scope.
pub struct Served {
    unit: String,
    pid: u32,
    /// Where the process it started is.
    pub path: Path,
}

impl Served {
    /// Stops it the way it is run: its whole scope.
    pub fn stop(&self) {
        scope::stop_daemon(&self.unit, self.pid);
    }
}

/// On Linux, the fixture's slice holds the daemon too; on macOS it is
/// stopped by itself.
#[cfg(target_os = "macos")]
impl Drop for Served {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An attach over the socket with a screen of its own, read as it comes, as
/// a viewer does.
pub struct View {
    seen: Arc<Mutex<Seen>>,
    reader: tokio::task::JoinHandle<()>,
}

/// What a view has read.
pub struct Seen {
    pub screen: vt100::Parser,
    pub exited: Option<Code>,
    pub ended: bool,
    /// The fault that ended the stream, if one did.
    pub fault: Option<wire_rpc_socket::Error>,
    /// Every byte after the screen, as text.
    pub after: String,
    /// The bytes of the first screen.
    pub first: Vec<u8>,
}

impl Seen {
    pub fn contents(&self) -> String {
        self.screen.screen().contents()
    }
}

impl View {
    /// Its screen is the size the stream says, and follows each resize.
    pub async fn attach<T: Tree>(ws: &Ws<T>, caller: &Caller, path: &Path) -> View {
        let mut stream = ws.stream(caller, "attach", path).await.unwrap();
        let first = tokio::time::timeout(WAIT, stream.next()).await.unwrap();
        let (screen, first) = match first.map(item::<Output>) {
            Some(Ok(Output::Screen(size, bytes))) => {
                let mut screen = vt100::Parser::new(size.rows(), size.cols(), 0);
                screen.process(&bytes);
                (screen, bytes)
            }
            other => panic!("an attach began with {other:?}"),
        };
        let seen = Arc::new(Mutex::new(Seen {
            screen,
            exited: None,
            ended: false,
            fault: None,
            after: String::new(),
            first,
        }));
        let reader = tokio::spawn({
            let seen = seen.clone();
            async move {
                loop {
                    let output = stream.next().await.map(item::<Output>);
                    let mut seen = seen.lock().unwrap();
                    let output = match output {
                        Some(Ok(output)) => Some(output),
                        Some(Err(fault)) => {
                            seen.fault = Some(fault);
                            None
                        }
                        None => None,
                    };
                    match output {
                        Some(Output::Bytes(bytes)) => {
                            seen.screen.process(&bytes);
                            seen.after.push_str(&String::from_utf8_lossy(&bytes));
                        }
                        Some(Output::Resized(size)) => {
                            seen.screen.set_size(size.rows(), size.cols());
                        }
                        Some(Output::Exited(code)) => seen.exited = Some(code),
                        Some(Output::Screen(..)) => panic!("a second screen"),
                        None => {
                            seen.ended = true;
                            return;
                        }
                    }
                }
            }
        });
        View { seen, reader }
    }

    pub fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap()
    }

    pub fn contents(&self) -> String {
        self.seen().contents()
    }

    /// Waits until what the view has read satisfies `done`.
    pub async fn until(&self, done: impl Fn(&Seen) -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            {
                let seen = self.seen();
                if done(&seen) {
                    return;
                }
                assert!(
                    !seen.ended,
                    "the stream ended, fault {:?}; screen:\n{}",
                    seen.fault,
                    seen.contents()
                );
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out; screen:\n{}",
                self.contents()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn until_text(&self, text: &str) {
        self.until(|v| v.contents().contains(text)).await;
    }

    /// Waits until the stream ends, with no fault.
    pub async fn to_end(&self) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !self.seen().ended {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the stream never ended"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let fault = &self.seen().fault;
        assert!(fault.is_none(), "the stream ended with {fault:?}");
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// A watch over the socket, and every event it has sent.
pub struct Watch {
    stream: wire_rpc_socket::Stream,
    pub events: Vec<Event>,
}

impl Watch {
    pub async fn open<T: Tree>(ws: &Ws<T>, caller: &Caller, path: &Path) -> Watch {
        Watch {
            stream: ws.stream(caller, "watch", path).await.unwrap(),
            events: Vec::new(),
        }
    }

    /// Reads until an event satisfies `done`.
    pub async fn until(&mut self, done: impl Fn(&Event) -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let next = tokio::time::timeout_at(deadline, self.stream.next()).await;
            match next.map(|next| next.map(item::<Event>)) {
                Ok(Some(Err(fault))) => {
                    panic!("the watch ended with {fault}; events: {:?}", self.events)
                }
                Ok(Some(Ok(event))) => {
                    let hit = done(&event);
                    self.events.push(event);
                    if hit {
                        return;
                    }
                }
                Ok(None) => panic!("the watch ended; events: {:?}", self.events),
                Err(_) => panic!("timed out; events: {:?}", self.events),
            }
        }
    }

    pub async fn until_live(&mut self) {
        self.until(|e| *e == Event::Live).await;
    }

    /// Each process a `Changed` sent so far, as the latest one sent shows
    /// it, in the order of their paths.
    pub fn processes(&self) -> Vec<Process> {
        let mut latest = std::collections::BTreeMap::new();
        for event in &self.events {
            if let Event::Changed(process) = event {
                latest.insert(process.path.clone(), process.clone());
            }
        }
        latest.into_values().collect()
    }

    /// The paths of every `Changed` sent so far.
    pub fn changed(&self) -> BTreeSet<Path> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Changed(process) => Some(process.path.clone()),
                _ => None,
            })
            .collect()
    }
}

/// Whether a process runs; a zombie does not.
#[cfg(target_os = "macos")]
pub fn alive(pid: u32) -> bool {
    std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|out| {
            out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().starts_with('Z')
        })
}

/// Whether a process runs; a zombie does not.
#[cfg(target_os = "linux")]
pub fn alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => !stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
        Err(_) => false,
    }
}

/// Waits up to `WAIT` for a process to stop running.
pub async fn gone(pid: u32) -> bool {
    let deadline = tokio::time::Instant::now() + WAIT;
    while tokio::time::Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// The number after `key=` on a screen.
pub fn number(contents: &str, key: &str) -> u32 {
    let start = contents.find(key).unwrap() + key.len();
    contents[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

/// Kills `pid` at once, as a holder dies.
pub fn kill(pid: u32) {
    scope::orphaning(pid);
    let killed = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    assert!(killed.success(), "{pid} could not be killed");
}

/// Whether an event is the process at `path` changed to `status`.
pub fn changed_to(path: &Path, status: Status) -> impl Fn(&Event) -> bool {
    let path = path.clone();
    move |e| matches!(e, Event::Changed(process) if process.path == path && process.status == status)
}

/// A script that says its holder's pid and its own, then sleeps; it
/// ignores the hangup its terminal's close sends, so only its holder's
/// scope stopping ends it.
pub const HELD: &str = "trap '' HUP; echo \"holder=$PPID. process=$$.\"; exec sleep 1000";

/// Starts `HELD` below `parent`, labelled `name`, and gives its path, its
/// holder's pid and its own.
pub async fn start_held<T: Tree>(ws: &Ws<T>, parent: &Path, name: &str) -> (Path, u32, u32) {
    let path = ws.start(&user(), parent, name, sh(HELD), None).await;
    let path = path.unwrap().path;
    let (holder, process) = held_pids(ws, &path).await;
    (path, holder, process)
}

/// Starts `HELD` as a session below `project`, labelled `name`, and gives
/// its path, its holder's pid and its own.
pub async fn session_held<T: Tree>(ws: &Ws<T>, project: &Path, name: &str) -> (Path, u32, u32) {
    let path = ws.session(project, name, sh(HELD)).await.path;
    let (holder, process) = held_pids(ws, &path).await;
    (path, holder, process)
}

pub async fn held_pids<T: Tree>(ws: &Ws<T>, path: &Path) -> (u32, u32) {
    let view = View::attach(ws, &user(), path).await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let contents = view.contents();
    (number(&contents, "holder="), number(&contents, "process="))
}
