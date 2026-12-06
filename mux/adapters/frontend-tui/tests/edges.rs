//! The frontend's edges against stand-in mux and workspaces daemons on
//! `wire-rpc-socket`, each serving its part's own `describe()`, so every call
//! the frontend makes is checked against that part's contract: keys reach
//! `send`, also while a slow `end` runs, a start and a run reach workspaces,
//! as do a project's make, a session's start in its project and a rename, a
//! lost attach or one that sends a wrong item is made again, one ended by a
//! refusal is that refusal, what a dropped stream sent is dropped, a call
//! after workspaces restarts reaches the new daemon, an arrange reaches the
//! mux, a session done unseen has its report asked of the hub, every input
//! reaches `step` just after a `Tick`, a `latest` met by a hub of another
//! build says nothing, and a daemon of another build ends the frontend saying
//! why. The agents a new session may run are looked up on `PATH` here too.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use mux_frontend_tui::run::{Daemons, Serials, agents_on, edges, edges_seen, list, real};
use mux_frontend_tui::{Held, Input, Op, Reply, TermSize, start};
use serde_json::{Map, Value, json};
use tokio::net::UnixListener;
use tokio::sync::{mpsc, oneshot};
use wire::{Build, Bytes, Describe, Fault, Path};
use wire_rpc_socket::{Answer, Handler, serve};
use workspaces::Folder;

/// The build the frontend runs.
const BUILD: &str = "test-1";
/// How long the stand-in workspaces' `end` takes to answer.
const END_TAKES: Duration = Duration::from_secs(2);

/// Every call a stand-in answered, and the senders of the streams it holds open.
#[derive(Default)]
struct Record {
    calls: Vec<(String, Map<String, Value>)>,
    /// Who made each call, in order, where a stand-in keeps it.
    callers: Vec<Path>,
    attaches: Vec<mpsc::Sender<Result<Value, Fault>>>,
    watches: Vec<mpsc::Sender<Result<Value, Fault>>>,
}

type Shared = Arc<Mutex<Record>>;

/// A stream that sends `items` and stays open while its sender is kept.
fn stream(items: Vec<Value>) -> (mpsc::Sender<Result<Value, Fault>>, Answer) {
    let (tx, rx) = mpsc::channel(16);
    for item in items {
        let _ = tx.try_send(Ok(item));
    }
    (tx, Answer::Stream(rx))
}

struct Mux {
    describe: Describe,
    record: Shared,
}

impl Handler for Mux {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        _caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        let mut record = self.record.lock().expect("not poisoned");
        record.calls.push((method.into(), params));
        let view = json!({"tabs": [{"path": "/"}, {"path": "/g"}]});
        if method == "watch" {
            let (tx, answer) = stream(vec![view]);
            record.watches.push(tx);
            return Ok(answer);
        }
        Ok(Answer::Value(view))
    }
}

struct Workspaces {
    describe: Describe,
    record: Shared,
}

impl Handler for Workspaces {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        _caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        if method == "end" {
            self.record
                .lock()
                .expect("not poisoned")
                .calls
                .push((method.into(), params));
            // As workspaces' end does, waiting out a process's grace.
            tokio::time::sleep(END_TAKES).await;
            return Ok(Answer::Value(Value::Null));
        }
        let mut record = self.record.lock().expect("not poisoned");
        record.calls.push((method.into(), params.clone()));
        match method {
            "watch" => {
                let g = json!({"Project": {"path": "/g", "label": "godel", "folder": "/repo"}});
                let a = json!({"Changed": {
                    "path": "/a",
                    "label": "a",
                    "command": {"argv": ["sh"], "env": []},
                    "status": "Running",
                    "kind": "Plain",
                    "folder": "/work",
                }});
                let (tx, answer) = stream(vec![g, a, json!("Live")]);
                record.watches.push(tx);
                Ok(answer)
            }
            "attach" => {
                let size = json!({"rows": 22, "cols": 80});
                let screen = json!({"Screen": [size, Bytes(b"$ ".to_vec())]});
                let (tx, answer) = stream(vec![screen]);
                record.attaches.push(tx);
                Ok(answer)
            }
            // As workspaces does, at a path drawn below the parent.
            "start" => {
                let parent = params["parent"].as_str().unwrap_or("/");
                let path = format!("{}/d1", parent.trim_end_matches('/'));
                let folder = params.get("folder").cloned().unwrap_or(json!("/work"));
                Ok(Answer::Value(json!({
                    "path": path,
                    "label": params["label"],
                    "command": params["command"],
                    "status": "Running",
                    "kind": params["kind"],
                    "folder": folder,
                })))
            }
            "make" => Ok(Answer::Value(json!({
                "path": "/p1",
                "label": params["label"],
                "folder": params["folder"],
            }))),
            _ => Ok(Answer::Value(Value::Null)),
        }
    }
}

/// A stand-in hub, whose subscription sends a status and `Live`, then stays
/// open, and which takes every `declare` and `publish`.
struct Hub {
    describe: Describe,
    record: Shared,
}

impl Handler for Hub {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        let mut record = self.record.lock().expect("not poisoned");
        record.calls.push((method.into(), params));
        record.callers.push(caller);
        if method == "latest" {
            return Ok(Answer::Value(json!({
                "seq": 4, "time": 0, "version": 1, "value": {"summary": "added retry"},
            })));
        }
        if method != "subscribe" {
            return Ok(Answer::Value(json!({})));
        }
        let status = json!({"Published": {
            "topic": {"owner": "/g/s", "name": "status"},
            "entry": {"seq": 3, "time": 0, "version": 1, "value": {"state": "idle"}},
        }});
        let (tx, answer) = stream(vec![status, json!({"Live": 3})]);
        record.watches.push(tx);
        Ok(answer)
    }
}

/// A daemon served on a runtime of its own, on a thread of its own, so that
/// stopping it, by dropping this, closes every connection it holds, as a
/// daemon's exit does.
struct Apart {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn apart<H: Handler>(socket: &PathBuf, build: Build, handler: H) -> Apart {
    let listener = std::os::unix::net::UnixListener::bind(socket).expect("binds");
    listener.set_nonblocking(true).expect("does not block");
    let (stop, stopped) = oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async move {
            let listener = UnixListener::from_std(listener).expect("a listener");
            tokio::select! {
                () = serve(listener, build, Arc::new(handler)) => {}
                _ = stopped => {}
            }
        });
    });
    Apart {
        stop: Some(stop),
        thread: Some(thread),
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Stand-in mux and workspaces daemons serving as `build`; workspaces is
/// served apart, so a test can restart it.
struct Stand {
    daemons: Daemons,
    build: Build,
    mux: Shared,
    workspaces: Shared,
    hub: Shared,
    serving: Option<Apart>,
    _dir: tempfile::TempDir,
}

fn workspaces_on(socket: &PathBuf, build: &Build, record: &Shared) -> Apart {
    let handler = Workspaces {
        describe: workspaces::calls::describe(),
        record: Arc::clone(record),
    };
    apart(socket, build.clone(), handler)
}

fn stand_in(build: &str) -> Stand {
    let dir = tempfile::tempdir().expect("a dir");
    let daemons = Daemons {
        mux: dir.path().join("mux.sock"),
        workspaces: dir.path().join("workspaces.sock"),
        hub: dir.path().join("hub.sock"),
    };
    let (mux, workspaces, hub) = (Shared::default(), Shared::default(), Shared::default());
    let build = Build(build.into());
    tokio::spawn(serve(
        UnixListener::bind(&daemons.mux).expect("binds"),
        build.clone(),
        Arc::new(Mux {
            describe: mux::describe(),
            record: Arc::clone(&mux),
        }),
    ));
    tokio::spawn(serve(
        UnixListener::bind(&daemons.hub).expect("binds"),
        build.clone(),
        Arc::new(Hub {
            describe: hub::describe(),
            record: Arc::clone(&hub),
        }),
    ));
    let serving = Some(workspaces_on(&daemons.workspaces, &build, &workspaces));
    Stand {
        daemons,
        build,
        mux,
        workspaces,
        hub,
        serving,
        _dir: dir,
    }
}

impl Stand {
    /// Stops the stand-in workspaces and serves it again on its socket,
    /// recording to the same record.
    fn restart_workspaces(&mut self) {
        drop(self.serving.take());
        std::fs::remove_file(&self.daemons.workspaces).expect("the socket is removed");
        let socket = &self.daemons.workspaces;
        self.serving = Some(workspaces_on(socket, &self.build, &self.workspaces));
    }
}

/// A writer whose bytes a test reads.
#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("not poisoned")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Written {
    fn len(&self) -> usize {
        self.0.lock().expect("not poisoned").len()
    }

    /// What was written from byte `from` on, as text.
    fn since(&self, from: usize) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("not poisoned")[from..]).into_owned()
    }
}

/// Starts the frontend of view `main` on the stand-ins; keys go in through
/// the sender.
fn frontend(
    stand: &Stand,
) -> (
    tokio::task::JoinHandle<Result<(), String>>,
    mpsc::Sender<Event>,
) {
    frontend_to(stand, std::io::sink())
}

/// As [`frontend`], drawing to `out`.
fn frontend_to<W: Write + Send + 'static>(
    stand: &Stand,
    out: W,
) -> (
    tokio::task::JoinHandle<Result<(), String>>,
    mpsc::Sender<Event>,
) {
    let (model, effects) = start(
        "main",
        false,
        TermSize { rows: 24, cols: 80 },
        Folder::parse("/work").expect("a folder"),
    )
    .expect("starts");
    let (keys, events) = mpsc::channel(8);
    let daemons = Daemons {
        mux: stand.daemons.mux.clone(),
        workspaces: stand.daemons.workspaces.clone(),
        hub: stand.daemons.hub.clone(),
    };
    let running = tokio::spawn(edges(
        model,
        effects,
        daemons,
        Build(BUILD.into()),
        events,
        out,
    ));
    (running, keys)
}

/// What reached `step`, in order.
type Seen = Arc<Mutex<Vec<Input>>>;

/// As [`frontend`], keeping each input that reaches `step`.
fn frontend_seen(
    stand: &Stand,
) -> (
    tokio::task::JoinHandle<Result<(), String>>,
    mpsc::Sender<Event>,
    Seen,
) {
    frontend_seen_to(stand, std::io::sink())
}

/// As [`frontend_seen`], drawing to `out`.
fn frontend_seen_to<W: Write + Send + 'static>(
    stand: &Stand,
    out: W,
) -> (
    tokio::task::JoinHandle<Result<(), String>>,
    mpsc::Sender<Event>,
    Seen,
) {
    let (model, effects) = start(
        "main",
        false,
        TermSize { rows: 24, cols: 80 },
        Folder::parse("/work").expect("a folder"),
    )
    .expect("starts");
    let (keys, events) = mpsc::channel(8);
    let daemons = Daemons {
        mux: stand.daemons.mux.clone(),
        workspaces: stand.daemons.workspaces.clone(),
        hub: stand.daemons.hub.clone(),
    };
    let seen = Seen::default();
    let kept = Arc::clone(&seen);
    let running = tokio::spawn(edges_seen(
        model,
        effects,
        daemons,
        Build(BUILD.into()),
        events,
        out,
        move |input: &Input| kept.lock().expect("not poisoned").push(input.clone()),
    ));
    (running, keys, seen)
}

/// The hub's status watch, of the watches its `subscribe`s hold, one each
/// in the order made: the one that names `status`.
fn status_watch(hub: &Shared) -> mpsc::Sender<Result<Value, Fault>> {
    let record = hub.lock().expect("not poisoned");
    let at = (record.calls.iter())
        .filter(|(m, _)| m == "subscribe")
        .position(|(_, p)| p.get("name") == Some(&json!("status")))
        .expect("a status watch");
    record.watches[at].clone()
}

fn count(record: &Shared, method: &str) -> usize {
    let record = record.lock().expect("not poisoned");
    record.calls.iter().filter(|(m, _)| m == method).count()
}

/// Waits until `done` holds, for at most `within`.
async fn until(within: Duration, done: impl Fn() -> bool) -> bool {
    let began = Instant::now();
    while began.elapsed() < within {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    done()
}

#[tokio::test]
async fn a_typed_key_reaches_send() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);

    let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
    keys.send(Event::Key(x))
        .await
        .expect("the frontend reads keys");
    let sent = || {
        let record = ws.lock().expect("not poisoned");
        record.calls.iter().any(|(m, p)| {
            m == "send" && p["path"] == "/a" && p["bytes"] == json!(Bytes(b"x".to_vec()))
        })
    };
    assert!(until(Duration::from_secs(5), sent).await, "no send of x");
    assert!(count(&stand.mux, "watch") >= 1);
    let resize = first(ws, "resize").await.expect("a resize");
    assert_eq!(resize["path"], "/a");
}

/// The status watch is the hub's `subscribe`, made as `/` with no owner, so
/// it covers every session, and passes the hub's own `describe()`.
#[tokio::test]
async fn the_status_watch_reaches_the_hub() {
    let stand = stand_in(BUILD);
    let (_running, _keys) = frontend(&stand);
    let hub = &stand.hub;
    // The status watch and the inbox's.
    assert!(until(Duration::from_secs(5), || count(hub, "subscribe") == 2).await);
    let record = hub.lock().expect("not poisoned");
    let mut named: Vec<Option<&Value>> = Vec::new();
    for (_, params) in &record.calls {
        assert!(params.get("owner").is_none(), "{params:?}");
        named.push(params.get("name"));
    }
    named.sort_by_key(|name| name.is_some());
    // Only `status` topics for the one; every topic for the inbox's.
    assert_eq!(named, vec![None, Some(&json!("status"))]);
    assert!(
        record.callers.iter().all(Path::is_root),
        "{:?}",
        record.callers
    );
}

/// A publish of the inbox declares its topic as the inbox does, then
/// publishes, both as `/`, the user, on the hub's socket.
#[tokio::test]
async fn a_publish_reaches_the_hub_as_the_user() {
    let stand = stand_in(BUILD);
    let (model, mut effects) = start(
        "main",
        false,
        TermSize { rows: 24, cols: 80 },
        Folder::parse("/work").expect("a folder"),
    )
    .expect("starts");
    let id = inbox::ItemId::parse("tg-1-901").expect("an id");
    let intake = Path::parse("/inbox").expect("a path");
    let (topic, schema) = inbox::declares_intake(&intake, &id);
    effects.push(mux_frontend_tui::Effect::Call(
        mux_frontend_tui::Op::Publish {
            topic: topic.clone(),
            value: json!({"dismissed": {}}),
            then: Vec::new(),
        },
    ));
    let (_keys, events) = mpsc::channel(8);
    let daemons = Daemons {
        mux: stand.daemons.mux.clone(),
        workspaces: stand.daemons.workspaces.clone(),
        hub: stand.daemons.hub.clone(),
    };
    let _running = tokio::spawn(edges(
        model,
        effects,
        daemons,
        Build(BUILD.into()),
        events,
        std::io::sink(),
    ));
    let hub = &stand.hub;
    assert!(until(Duration::from_secs(5), || count(hub, "publish") == 1).await);
    let record = hub.lock().expect("not poisoned");
    let asked: Vec<(&str, &Path)> = record
        .calls
        .iter()
        .zip(&record.callers)
        .filter(|((m, _), _)| m != "subscribe")
        .map(|((m, _), caller)| (m.as_str(), caller))
        .collect();
    assert_eq!(
        asked,
        vec![("declare", &Path::root()), ("publish", &Path::root())]
    );
    let params = |method: &str| {
        record
            .calls
            .iter()
            .find(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .expect("the call")
    };
    let at = |p: &Map<String, Value>| (p["owner"].clone(), p["name"].clone());
    let want = (json!(topic.owner), json!(topic.name));
    assert_eq!(at(&params("declare")), want);
    assert_eq!(params("declare")["schema"], schema);
    assert_eq!(at(&params("publish")), want);
    assert_eq!(params("publish")["value"], json!({"dismissed": {}}));
}

/// Every input but a `Tick` reaches `step` with a `Tick` just before it, so
/// what it starts, a toast, a flash or an age, is timed when it comes: a hub
/// event, a key, the tree's and the view's events and the answers alike.
#[tokio::test]
async fn every_input_reaches_the_step_just_after_a_tick() {
    let stand = stand_in(BUILD);
    let (_running, keys, seen) = frontend_seen(&stand);
    let hub = &stand.hub;
    let heard = || {
        let seen = seen.lock().expect("not poisoned");
        seen.iter()
            .any(|i| matches!(i, Input::Heard(hub::Event::Live(_))))
    };
    assert!(until(Duration::from_secs(5), heard).await);
    // The status watch and, as it may come later, the inbox's.
    assert!((1..=2).contains(&count(hub, "subscribe")));
    let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
    keys.send(Event::Key(x))
        .await
        .expect("the frontend reads keys");
    let keyed = || {
        let seen = seen.lock().expect("not poisoned");
        seen.iter().any(|i| matches!(i, Input::Key(_)))
    };
    assert!(until(Duration::from_secs(5), keyed).await);
    let seen = seen.lock().expect("not poisoned").clone();
    for kind in ["Heard", "Key", "Watched", "Viewed", "Answer"] {
        assert!(
            seen.iter().any(|i| format!("{i:?}").starts_with(kind)),
            "no {kind}: {seen:#?}"
        );
    }
    for (at, input) in seen.iter().enumerate() {
        if matches!(input, Input::Tick(_)) {
            continue;
        }
        let before = at.checked_sub(1).map(|b| &seen[b]);
        assert!(
            matches!(before, Some(Input::Tick(_))),
            "{input:?} came after {before:?}"
        );
    }
}

/// A session that turns done unseen has its latest report asked of the hub,
/// as `latest` of its `report`, by the hub's own contract.
#[tokio::test]
async fn a_done_unseen_asks_the_hub_for_its_report() {
    let stand = stand_in(BUILD);
    let (_running, _keys) = frontend(&stand);
    let (ws, hub) = (&stand.workspaces, &stand.hub);
    // The status watch and the inbox's.
    assert!(until(Duration::from_secs(5), || count(hub, "subscribe") == 2).await);
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    // The tree shows `/g/s` running, in the tab not shown.
    let s = json!({"Changed": {
        "path": "/g/s",
        "label": "s",
        "command": {"argv": ["godel", "bridge", "claude"], "env": []},
        "status": "Running",
        "kind": "Session",
        "folder": "/repo",
    }});
    let tree = ws.lock().expect("not poisoned").watches[0].clone();
    tree.send(Ok(s)).await.expect("the tree watch is held");
    let done = json!({"Published": {
        "topic": {"owner": "/g/s", "name": "status"},
        "entry": {"seq": 5, "time": 1, "version": 1, "value": {"state": "done"}},
    }});
    let statuses = status_watch(hub);
    statuses
        .send(Ok(done))
        .await
        .expect("the status watch is held");
    assert!(until(Duration::from_secs(5), || count(hub, "latest") == 1).await);
    let record = hub.lock().expect("not poisoned");
    let (_, params) = record
        .calls
        .iter()
        .find(|(m, _)| m == "latest")
        .expect("a latest");
    assert_eq!(params.get("name"), Some(&json!("report")), "{params:?}");
    assert_eq!(params.get("owner"), Some(&json!("/g/s")), "{params:?}");
}

/// A `latest` that meets a hub of another build, as one restarted since the
/// subscription began, ends nothing and says nothing at the foot.
#[tokio::test]
async fn a_latest_answered_by_a_hub_of_another_build_says_nothing() {
    let stand = stand_in(BUILD);
    let written = Written::default();
    let (running, _keys, seen) = frontend_seen_to(&stand, written.clone());
    let (ws, hub) = (&stand.workspaces, &stand.hub);
    // The status watch and the inbox's.
    assert!(until(Duration::from_secs(5), || count(hub, "subscribe") == 2).await);
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let s = json!({"Changed": {
        "path": "/g/s",
        "label": "s",
        "command": {"argv": ["godel", "bridge", "claude"], "env": []},
        "status": "Running",
        "kind": "Session",
        "folder": "/repo",
    }});
    let tree = ws.lock().expect("not poisoned").watches[0].clone();
    tree.send(Ok(s)).await.expect("the tree watch is held");
    // The hub's socket now answers as another build; the subscription made
    // before keeps its own connection.
    std::fs::remove_file(&stand.daemons.hub).expect("the socket is removed");
    let other = Shared::default();
    tokio::spawn(serve(
        UnixListener::bind(&stand.daemons.hub).expect("binds"),
        Build("another build".into()),
        Arc::new(Hub {
            describe: hub::describe(),
            record: Arc::clone(&other),
        }),
    ));
    let from = written.len();
    let done = json!({"Published": {
        "topic": {"owner": "/g/s", "name": "status"},
        "entry": {"seq": 5, "time": 1, "version": 1, "value": {"state": "done"}},
    }});
    let statuses = status_watch(hub);
    statuses
        .send(Ok(done))
        .await
        .expect("the status watch is held");
    let answered = || {
        let seen = seen.lock().expect("not poisoned");
        seen.iter()
            .any(|i| matches!(i, Input::Answer(Op::LatestReport(_), Reply::Mismatched)))
    };
    assert!(until(Duration::from_secs(5), answered).await);
    // A frame after it, and the view still up.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!running.is_finished(), "the view ended");
    assert_eq!(count(hub, "latest"), 0);
    assert_eq!(count(&other, "latest"), 0);
    let drawn = written.since(from);
    for word in ["build", "report", "hub", "failed"] {
        assert!(!drawn.contains(word), "{word} at the foot: {drawn:?}");
    }
}

/// A hub of another build does not end the view; the status watch is made again.
#[tokio::test]
async fn a_hub_of_another_build_does_not_end_the_view() {
    let mut stand = stand_in(BUILD);
    let other = stand.daemons.hub.with_file_name("other.sock");
    tokio::spawn(serve(
        UnixListener::bind(&other).expect("binds"),
        Build("another build".into()),
        Arc::new(Hub {
            describe: hub::describe(),
            record: Shared::default(),
        }),
    ));
    stand.daemons.hub = other;
    let (running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
    keys.send(Event::Key(x))
        .await
        .expect("the frontend reads keys");
    assert!(until(Duration::from_secs(5), || sent(ws, b"x")).await);
    assert!(!running.is_finished(), "the view ended");
}

/// With no hub to reach, the view still works: keys still reach `send`.
#[tokio::test]
async fn the_view_works_without_the_hub() {
    let mut stand = stand_in(BUILD);
    stand.daemons.hub = stand.daemons.hub.with_file_name("none.sock");
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
    keys.send(Event::Key(x))
        .await
        .expect("the frontend reads keys");
    assert!(until(Duration::from_secs(5), || sent(ws, b"x")).await);
}

fn press(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn sent(record: &Shared, bytes: &[u8]) -> bool {
    let record = record.lock().expect("not poisoned");
    record
        .calls
        .iter()
        .any(|(m, p)| m == "send" && p["bytes"] == json!(Bytes(bytes.to_vec())))
}

#[tokio::test]
async fn a_slow_end_does_not_hold_up_typing() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);

    let none = KeyModifiers::NONE;
    for key in [
        press(KeyCode::Char(' '), KeyModifiers::CONTROL),
        press(KeyCode::Char('e'), none),
        press(KeyCode::Char('y'), none),
    ] {
        keys.send(key).await.expect("the frontend reads keys");
    }
    assert!(until(Duration::from_secs(5), || count(ws, "end") == 1).await);
    keys.send(press(KeyCode::Char('x'), none))
        .await
        .expect("the frontend reads keys");
    assert!(
        until(Duration::from_millis(500), || sent(ws, b"x")).await,
        "a key typed while end runs waits for it"
    );
}

#[tokio::test]
async fn an_ended_attach_is_made_again() {
    let stand = stand_in(BUILD);
    let (_running, _keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);

    // Ending the stand-in's attach stream ends the frontend's attach.
    ws.lock().expect("not poisoned").attaches.clear();
    assert!(
        until(Duration::from_secs(1), || count(ws, "attach") == 2).await,
        "no new attach within 1 s"
    );
}

/// Sends `item` on the stand-in's first attach stream.
async fn on_the_attach(ws: &Shared, item: Result<Value, Fault>) {
    let attach = ws.lock().expect("not poisoned").attaches[0].clone();
    attach.send(item).await.expect("the attach is open");
}

/// An attach the stand-in ends with `NotRunning` is that refusal: the pane is
/// saved, so it is not made again and takes no keys.
#[tokio::test]
async fn an_attach_ended_by_a_refusal_is_that_refusal() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);

    let refused = Fault::Refused {
        name: "NotRunning".into(),
        text: "it is saved".into(),
    };
    on_the_attach(ws, Err(refused)).await;
    assert!(
        !until(Duration::from_secs(1), || count(ws, "attach") > 1).await,
        "the refused attach was taken as lost"
    );
    keys.send(press(KeyCode::Char('x'), KeyModifiers::NONE))
        .await
        .expect("the frontend reads keys");
    assert!(
        !until(Duration::from_millis(500), || sent(ws, b"x")).await,
        "a saved pane took a key"
    );
}

/// An attach item not of an attach's shape ends it as failed, so it is made
/// again.
#[tokio::test]
async fn an_attach_sending_what_it_does_not_send_is_made_again() {
    let stand = stand_in(BUILD);
    let (_running, _keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);

    on_the_attach(ws, Ok(json!("not an output"))).await;
    assert!(
        until(Duration::from_secs(1), || count(ws, "attach") == 2).await,
        "no new attach within 1 s"
    );
}

#[tokio::test]
async fn a_daemon_of_another_build_ends_the_frontend_saying_why() {
    let stand = stand_in("other");
    let (running, _keys) = frontend(&stand);
    let ended = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("the frontend ends")
        .expect("it does not panic");
    let why = ended.expect_err("an error");
    assert!(why.contains("restart"), "{why}");
}

/// Once workspaces is stopped and served again, and the frontend's watch of
/// it is made again, the next key reaches the new daemon: no call goes on a
/// connection to the stopped one, and none fails.
#[tokio::test]
async fn a_call_after_a_restart_reaches_the_new_daemon() {
    let mut stand = stand_in(BUILD);
    let written = Written::default();
    let (_running, keys) = frontend_to(&stand, written.clone());
    let ws = Arc::clone(&stand.workspaces);
    assert!(until(Duration::from_secs(5), || count(&ws, "attach") == 1).await);
    let key = |c| press(KeyCode::Char(c), KeyModifiers::NONE);
    keys.send(key('x')).await.expect("the frontend reads keys");
    assert!(until(Duration::from_secs(5), || sent(&ws, b"x")).await);

    let restarted = written.len();
    stand.restart_workspaces();
    let made_again = || count(&ws, "watch") == 2 && count(&ws, "attach") == 2;
    assert!(
        until(Duration::from_secs(5), made_again).await,
        "the watch and the attach are made again"
    );
    keys.send(key('y')).await.expect("the frontend reads keys");
    assert!(
        until(Duration::from_secs(2), || sent(&ws, b"y")).await,
        "the key after the restart was lost"
    );
    let shown = written.since(restarted);
    assert!(!shown.contains("failed"), "a call failed: {shown:?}");
}

/// The params of the stand-in's first `method` call, once one is made.
async fn first(record: &Shared, method: &str) -> Option<Map<String, Value>> {
    until(Duration::from_secs(5), || count(record, method) >= 1).await;
    let record = record.lock().expect("not poisoned");
    record
        .calls
        .iter()
        .find(|(m, _)| m == method)
        .map(|(_, p)| p.clone())
}

/// A run of a saved pane and a typed start reach workspaces, past its
/// contract's checks, at the size of the pane's area.
#[tokio::test]
async fn a_run_and_a_start_reach_workspaces() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let refused = Fault::Refused {
        name: "NotRunning".into(),
        text: "it is saved".into(),
    };
    on_the_attach(ws, Err(refused)).await;

    let (none, enter) = (
        KeyModifiers::NONE,
        press(KeyCode::Enter, KeyModifiers::NONE),
    );
    let ctrl_space = || press(KeyCode::Char(' '), KeyModifiers::CONTROL);
    // The pane is saved once the refusal arrives, which no call shows: ask
    // for the run until it is made.
    let began = Instant::now();
    while count(ws, "run") == 0 && began.elapsed() < Duration::from_secs(5) {
        for key in [ctrl_space(), press(KeyCode::Char('r'), none)] {
            keys.send(key).await.expect("the frontend reads keys");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut typed = vec![ctrl_space(), press(KeyCode::Char('s'), none)];
    typed.extend("b sh -i".chars().map(|c| press(KeyCode::Char(c), none)));
    typed.push(enter);
    for key in typed {
        keys.send(key).await.expect("the frontend reads keys");
    }

    let run = first(ws, "run").await.expect("a run");
    assert_eq!(run["path"], "/a");
    assert_eq!(run["size"], json!({"rows": 22, "cols": 56}));
    let start = first(ws, "start").await.expect("a start");
    assert_eq!(start["parent"], "/");
    assert_eq!(start["label"], "b");
    assert_eq!(start["command"], json!({"argv": ["sh", "-i"], "env": []}));
    assert!(start.contains_key("size"), "{start:?}");
    assert_eq!(start["kind"], "Plain");
    assert!(!start.contains_key("folder"), "{start:?}");
}

#[tokio::test]
async fn a_session_reaches_workspaces() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let none = KeyModifiers::NONE;
    let ctrl_space = || press(KeyCode::Char(' '), KeyModifiers::CONTROL);
    // To the project's tab, then a session in it, its form as it opens.
    let typed = [
        ctrl_space(),
        press(KeyCode::Char('t'), none),
        ctrl_space(),
        press(KeyCode::Char('a'), none),
        press(KeyCode::Enter, none),
    ];
    for key in typed {
        keys.send(key).await.expect("the frontend reads keys");
    }
    let start = first(ws, "start").await.expect("a start");
    assert_eq!(start["parent"], "/g");
    assert_eq!(start["label"], "claude-1");
    assert_eq!(
        start["command"],
        json!({"argv": ["godel", "bridge", "claude"], "env": []})
    );
    assert_eq!(start["kind"], "Session");
    assert_eq!(start["folder"], "/repo", "the project's folder");
}

/// A project made by its keys reaches workspaces' `make`, past its
/// contract's checks, and its tab opens at the path the make drew.
#[tokio::test]
async fn a_project_reaches_workspaces() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let none = KeyModifiers::NONE;
    let mut typed = vec![
        press(KeyCode::Char(' '), KeyModifiers::CONTROL),
        press(KeyCode::Char('w'), none),
    ];
    // To its name, which follows the folder picked, `work`, and named anew.
    typed.push(press(KeyCode::Tab, none));
    typed.extend((0.."work".len()).map(|_| press(KeyCode::Backspace, none)));
    typed.extend("my work".chars().map(|c| press(KeyCode::Char(c), none)));
    typed.push(press(KeyCode::Enter, none));
    for key in typed {
        keys.send(key).await.expect("the frontend reads keys");
    }
    let make = first(ws, "make").await.expect("a make");
    assert_eq!(make["label"], "my work");
    assert_eq!(make["folder"], "/work", "the folder godel was opened from");
    let mux = &stand.mux;
    assert!(until(Duration::from_secs(5), || count(mux, "open") >= 1).await);
    let open = first(mux, "open").await.expect("an open");
    assert_eq!(open["tab"], "/p1");
}

/// A rename of the process in focus reaches workspaces' `rename`, past its
/// contract's checks, with the label typed after the one it had.
#[tokio::test]
async fn a_rename_reaches_workspaces() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let none = KeyModifiers::NONE;
    let typed = [
        press(KeyCode::Char(' '), KeyModifiers::CONTROL),
        press(KeyCode::Char('l'), none),
        press(KeyCode::Char('x'), none),
        press(KeyCode::Enter, none),
    ];
    for key in typed {
        keys.send(key).await.expect("the frontend reads keys");
    }
    let rename = first(ws, "rename").await.expect("a rename");
    assert_eq!(rename["path"], "/a");
    assert_eq!(rename["label"], "ax");
}

/// An arrangement and the default each reach the mux, in the order made, past
/// its contract's checks.
#[tokio::test]
async fn an_arrange_reaches_the_mux() {
    let stand = stand_in(BUILD);
    let (_running, keys) = frontend(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let none = KeyModifiers::NONE;
    for key in [
        press(KeyCode::Char(' '), KeyModifiers::CONTROL),
        press(KeyCode::Char('m'), none),
        press(KeyCode::Char('h'), none),
        press(KeyCode::Char('d'), none),
    ] {
        keys.send(key).await.expect("the frontend reads keys");
    }
    let mux = &stand.mux;
    assert!(until(Duration::from_secs(5), || count(mux, "arrange") == 2).await);
    let record = mux.lock().expect("not poisoned");
    let mut arranges = record.calls.iter().filter(|(m, _)| m == "arrange");
    let (_, first) = arranges.next().expect("a first arrange");
    assert_eq!(first["name"], "main");
    assert_eq!(first["tab"], "/");
    assert_eq!(first["arrangement"]["hidden"], json!(["/a"]));
    let (_, second) = arranges.next().expect("a second arrange");
    assert_eq!(second.get("arrangement"), Some(&Value::Null));
}

/// What a held stream sent before it was dropped, or before one made again
/// at the same path replaced it, is not admitted, so it never reaches `step`
/// as the new stream's; what came from no stream always is.
#[test]
fn an_old_streams_items_are_dropped() {
    let mut serials = Serials::default();
    let attach = Held::Attach(Path::parse("/a").expect("a path"));
    let from = |held: &Held, serial| Some((held.clone(), serial));
    let old = serials.begin(&attach);
    assert!(serials.admit(from(&attach, old).as_ref()));
    let new = serials.begin(&attach);
    assert!(
        !serials.admit(from(&attach, old).as_ref()),
        "a replaced stream's item"
    );
    assert!(serials.admit(from(&attach, new).as_ref()));
    let tree = serials.begin(&Held::Tree);
    assert!(
        serials.admit(from(&attach, new).as_ref()),
        "another stream is apart"
    );
    serials.end(&attach);
    assert!(
        !serials.admit(from(&attach, new).as_ref()),
        "a dropped stream's item"
    );
    assert!(serials.admit(from(&Held::Tree, tree).as_ref()));
    assert!(serials.admit(None), "an input from no stream");
}

/// An agent is found when a folder of `PATH` holds an executable file of its
/// name: not a file that does not run, nor a folder, nor a name in no folder
/// of it.
#[test]
fn agents_are_found_on_the_path() {
    use std::os::unix::fs::PermissionsExt;
    let (one, two) = (
        tempfile::tempdir().expect("a dir"),
        tempfile::tempdir().expect("a dir"),
    );
    let file = |dir: &tempfile::TempDir, name: &str, mode: u32| {
        let at = dir.path().join(name);
        std::fs::write(&at, "#!/bin/sh\n").expect("written");
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(mode)).expect("set");
    };
    file(&one, "claude", 0o755);
    file(&one, "pi", 0o644);
    std::fs::create_dir(one.path().join("opencode")).expect("a folder");
    file(&two, "codex", 0o700);
    let path = std::env::join_paths([one.path(), two.path()]).expect("a PATH");
    let found: Vec<&str> = agents_on(Some(&path)).into_iter().collect();
    assert_eq!(found, vec!["claude", "codex"]);
    assert!(
        agents_on(Some(&std::env::join_paths([one.path()]).expect("a PATH"))).contains("claude")
    );
    assert!(agents_on(None).is_empty());
    // A folder of `PATH` not absolute, as an empty one is, names the folder
    // the view runs in, so it is skipped.
    let here = tempfile::tempdir_in(".").expect("a dir here");
    file(&here, "claude", 0o755);
    let name = here.path().file_name().expect("a name");
    let relative = std::env::join_paths([std::path::Path::new(name)]).expect("a PATH");
    assert!(agents_on(Some(&relative)).is_empty());
    let absolute = std::env::join_paths([here.path()]).expect("a PATH");
    assert!(agents_on(Some(&absolute)).contains("claude"));
}

/// A listing names the subfolders of a folder whose names start with the
/// part asked, sorted, not its files, nor its hidden folders unless that
/// part starts with `.`; a folder that cannot be read lists nothing, and a
/// listing holds at most 200, of those that start with the part asked.
#[test]
fn a_listing_names_subfolders_only() {
    let dir = tempfile::tempdir().expect("a dir");
    for name in ["beta", "alpha", ".hidden", "alto"] {
        std::fs::create_dir(dir.path().join(name)).expect("a folder");
    }
    std::fs::write(dir.path().join("file"), "x").expect("a file");
    std::fs::write(dir.path().join("also"), "x").expect("a file");
    let names = |v: &[&str]| Some(v.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(list(dir.path(), ""), names(&["alpha", "alto", "beta"]));
    assert_eq!(list(dir.path(), "al"), names(&["alpha", "alto"]));
    assert_eq!(list(dir.path(), "."), names(&[".hidden"]));
    assert_eq!(list(&dir.path().join("file"), ""), None);
    assert_eq!(list(&dir.path().join("gone"), ""), None);
    let many = tempfile::tempdir().expect("a dir");
    for n in 0..250 {
        std::fs::create_dir(many.path().join(format!("d{n:03}"))).expect("a folder");
    }
    let listed = list(many.path(), "").expect("a listing");
    assert_eq!((listed.len(), listed[0].as_str()), (200, "d000"));
    // Past the cut, by the part typed.
    assert_eq!(
        list(many.path(), "d24"),
        names(
            &(240..250)
                .map(|n| format!("d{n}"))
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
        )
    );
}

/// A listing's start ignores case, and the folder listed is answered as
/// the disk spells it: its last parts in the disk's case where a disk that
/// ignores case took the user's, its links kept as typed.
#[test]
fn a_listing_takes_the_disks_case() {
    let dir = tempfile::tempdir().expect("a dir");
    std::fs::create_dir_all(dir.path().join("Repos/godel")).expect("folders");
    std::fs::create_dir(dir.path().join("rest")).expect("a folder");
    let names = |v: &[&str]| Some(v.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(list(dir.path(), "re"), names(&["Repos", "rest"]));
    assert_eq!(list(dir.path(), "REP"), names(&["Repos"]));

    // The temporary folder may itself be under a link, as on macOS, where
    // `/var` is: that part is kept as given, as is a link of the user's.
    let at = dir.path().join("Repos/godel");
    assert_eq!(real(&at), at.clone());
    std::os::unix::fs::symlink(dir.path().join("Repos"), dir.path().join("link")).expect("a link");
    assert_eq!(
        real(&dir.path().join("link/godel")),
        dir.path().join("link/godel")
    );
    // A folder that cannot be read is as asked.
    assert_eq!(real(&dir.path().join("gone")), dir.path().join("gone"));

    let typed = dir.path().join("repos/GODEL");
    let ignores_case = typed.is_dir();
    let expected = if ignores_case { at } else { typed.clone() };
    assert_eq!(real(&typed), expected);
}

/// A folder typed in the form is listed by the edges, and the listing
/// reaches `step`.
#[tokio::test]
async fn a_listing_reaches_step() {
    let stand = stand_in(BUILD);
    let (_running, keys, seen) = frontend_seen(&stand);
    let ws = &stand.workspaces;
    assert!(until(Duration::from_secs(5), || count(ws, "attach") == 1).await);
    let dir = tempfile::tempdir().expect("a dir");
    std::fs::create_dir(dir.path().join("sub")).expect("a folder");
    let none = KeyModifiers::NONE;
    let ctrl_space = || press(KeyCode::Char(' '), KeyModifiers::CONTROL);
    let mut typed = vec![
        ctrl_space(),
        press(KeyCode::Char('t'), none),
        ctrl_space(),
        press(KeyCode::Char('a'), none),
        press(KeyCode::Tab, none),
    ];
    let text = format!("{}/", dir.path().display());
    typed.extend(text.chars().map(|c| press(KeyCode::Char(c), none)));
    for key in typed {
        keys.send(key).await.expect("the frontend reads keys");
    }
    let listed = || {
        seen.lock().expect("not poisoned").iter().any(|input| {
            matches!(input, Input::Listed { dir: at, entries: Some(e), .. }
                if at == dir.path() && e == &vec!["sub".to_string()])
        })
    };
    assert!(until(Duration::from_secs(5), listed).await);
}
