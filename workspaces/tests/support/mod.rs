//! What every seam test shares: a fixture with its own folders and its own
//! systemd slice, stopped when the fixture drops, even on a panic; the test
//! binary re-run as a holder or a daemon, which serves its calls on a socket;
//! and a viewer with its own screen and a watch, which call over that socket.

// Each test binary uses only some of these helpers.
#![allow(dead_code)]
// Test code: a failed step is a failed test. Clippy's own test exemption
// does not reach a module's helpers outside `#[test]` functions.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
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
use workspaces::ports::{Found, HOLDER_ENV, Holders, NoTree, Tree};
use workspaces::{
    Caller, Code, Command, Daemon, DaemonConfig, Event, Failed, Holder, Output, Size, Slot, Status,
};
use workspaces_holders_socket::{HolderSocket, HolderSockets};
use workspaces_scope_systemd::{ScopeConfig, SystemdScopes};
use workspaces_screen_vt100::Vt100;
use workspaces_terminal_pty::UnixPty;

mod tree;
#[allow(unused_imports)]
pub use tree::*;

pub const WAIT: Duration = Duration::from_secs(20);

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
/// says `ready`, and runs until its scope is stopped.
async fn serve(spec: String) {
    let spec: serde_json::Value = serde_json::from_str(&spec).unwrap();
    let text = |key: &str| spec[key].as_str().unwrap().to_owned();
    let config = config(text("runtime").into(), text("root").into());
    let scope = scopes(&config.runtime_dir, text("slice"));
    let holders = HolderSockets::new(config.runtime_dir.clone());
    let ws = open(config, scope, holders).await.unwrap();
    let mut argv = spec["argv"].as_array().unwrap().iter();
    let mut command = Command::new(argv.next().unwrap().as_str().unwrap());
    for arg in argv {
        command = command.arg(arg.as_str().unwrap());
    }
    ws.start(&user(), &p(&text("path")), command, None)
        .await
        .unwrap();
    println!("ready");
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
    scope: SystemdScopes,
    holders: HolderSockets,
) -> Result<Ws, Failed> {
    open_with(config, scope, holders, NoTree).await
}

/// The daemon role, keeping its tree in `tree`.
pub async fn open_with<T: Tree>(
    config: DaemonConfig,
    scope: SystemdScopes,
    holders: HolderSockets,
    tree: T,
) -> Result<Ws<T>, Failed> {
    let socket = config.runtime_dir.join(format!(
        "workspaces-{}-{}.sock",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let (daemon, background) = Daemon::open(config, scope, holders, tree).await?;
    let background = tokio::spawn(background);
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let served = Arc::new(daemon.clone());
    let server = tokio::spawn(workspaces_rpc_socket::serve(listener, build(), served));
    let tasks = Arc::new([background.abort_handle(), server.abort_handle()]);
    Ok(Ws {
        daemon,
        socket,
        tasks,
    })
}

fn build() -> Build {
    Build(BUILD.to_owned())
}

/// The systemd scopes that start this binary as a holder, in `slice`.
fn scopes(runtime_dir: &std::path::Path, slice: String) -> SystemdScopes {
    SystemdScopes::new(ScopeConfig {
        slice,
        holder_program: std::env::current_exe().unwrap(),
        holder_args: role_args(),
        runtime_dir: runtime_dir.to_owned(),
        grace: workspaces::GRACE,
    })
}

/// A daemon on systemd scopes and holder sockets, called directly through
/// it, or over the socket it serves its calls on.
#[derive(Clone)]
pub struct Ws<T = NoTree> {
    daemon: Daemon<SystemdScopes, HolderSockets, T>,
    socket: std::path::PathBuf,
    /// Its background and its server.
    tasks: Arc<[tokio::task::AbortHandle; 2]>,
}

impl<T> std::ops::Deref for Ws<T> {
    type Target = Daemon<SystemdScopes, HolderSockets, T>;

    fn deref(&self) -> &Self::Target {
        &self.daemon
    }
}

impl<T: Tree> Ws<T> {
    /// Starts a plain process, as most tests want.
    pub async fn start(
        &self,
        caller: &Caller,
        path: &Path,
        command: Command,
        size: Option<Size>,
    ) -> Result<workspaces::Process, workspaces::Error> {
        self.daemon
            .start(caller, path, command, workspaces::Kind::Plain, None, size)
            .await
    }

    /// Starts a process of any kind, as the user.
    pub async fn start_as(
        &self,
        path: &Path,
        command: Command,
        kind: workspaces::Kind,
        folder: Option<workspaces::Folder>,
    ) -> Result<workspaces::Process, workspaces::Error> {
        self.daemon
            .start(&user(), path, command, kind, folder, None)
            .await
    }

    /// Starts `command` as a session at `path`, in the root.
    pub async fn session(&self, path: &Path, command: Command) -> workspaces::Process {
        self.daemon
            .start(
                &user(),
                path,
                command,
                workspaces::Kind::Session,
                None,
                None,
            )
            .await
            .expect("a session starts")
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

/// A tree of its own: folders in a temporary directory, holders in a slice
/// of their own.
pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub config: DaemonConfig,
    pub slice: String,
}

impl Fixture {
    pub fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let slice = format!(
            "godeltest_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let config = config(dir.path().join("run"), dir.path().join("root"));
        Fixture { dir, config, slice }
    }

    /// The scopes holders start in.
    pub fn scope(&self) -> SystemdScopes {
        scopes(&self.config.runtime_dir, self.slice.clone())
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
        let status = std::process::Command::new("systemctl")
            .args(["--user", "stop"])
            .arg(format!("{}.slice", self.slice))
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::remove_dir_all(&self.config.runtime_dir).unwrap();
    }

    /// A daemon in a process and scope of its own that has started `argv`
    /// at `path`; `env` is added to its environment.
    pub fn serve(&self, path: &str, argv: &[&str], env: &[(&str, &str)]) -> Served {
        let unit = format!(
            "{}-server-{}",
            self.slice,
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let spec = serde_json::json!({
            "runtime": self.config.runtime_dir,
            "root": self.config.root,
            "slice": self.slice,
            "path": path,
            "argv": argv,
        });
        let mut child = std::process::Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect"])
            .arg(format!("--slice={}.slice", self.slice))
            .arg(format!("--unit={unit}"))
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args(role_args())
            .env(SERVE, spec.to_string())
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (said, ready) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ready = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .any(|line| line.ends_with("ready"));
            let _ = said.send(ready);
            child.wait()
        });
        assert_eq!(
            ready.recv_timeout(WAIT),
            Ok(true),
            "the daemon never said ready"
        );
        Served { unit }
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
        let child = std::process::Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect"])
            .arg(format!("--slice={}.slice", self.slice))
            .arg(format!("--unit=godel-{id}.scope"))
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args(role_args())
            .env(env.0, env.1)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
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

    /// How many holder scopes run in this fixture's slice.
    pub fn scopes(&self) -> usize {
        let out = std::process::Command::new("systemctl")
            .args([
                "--user",
                "list-units",
                "--plain",
                "--no-legend",
                "--state=active",
                "--type=scope",
            ])
            .output()
            .unwrap();
        let slice = format!("{}.slice", self.slice);
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|unit| unit.starts_with("godel-") && in_slice(unit, &slice))
            .count()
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

fn in_slice(unit: &str, slice: &str) -> bool {
    std::process::Command::new("systemctl")
        .args(["--user", "show", "-p", "Slice", "--value", unit])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim() == slice)
        .unwrap_or(false)
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "stop"])
            .arg(format!("{}.slice", self.slice))
            .status();
    }
}

/// A daemon running in its own scope.
pub struct Served {
    unit: String,
}

impl Served {
    /// Stops it the way it is run: its whole scope.
    pub fn stop(&self) {
        let status = std::process::Command::new("systemctl")
            .args(["--user", "stop"])
            .arg(format!("{}.scope", self.unit))
            .status()
            .unwrap();
        assert!(status.success());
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

/// Starts `HELD` at `path`, and gives its holder's pid and its own.
pub async fn start_held<T: Tree>(ws: &Ws<T>, path: &Path) -> (u32, u32) {
    ws.start(&user(), path, sh(HELD), None).await.unwrap();
    held_pids(ws, path).await
}

/// Starts `HELD` as a session at `path`, and gives its holder's pid and
/// its own.
pub async fn session_held<T: Tree>(ws: &Ws<T>, path: &Path) -> (u32, u32) {
    ws.session(path, sh(HELD)).await;
    held_pids(ws, path).await
}

async fn held_pids<T: Tree>(ws: &Ws<T>, path: &Path) -> (u32, u32) {
    let view = View::attach(ws, &user(), path).await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let contents = view.contents();
    (number(&contents, "holder="), number(&contents, "process="))
}
