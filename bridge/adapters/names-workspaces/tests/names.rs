//! `WorkspacesNames` against workspaces' own call description, on a stand-in
//! server that records callers and can hang.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bridge::{Named, Names as _, Place, Session, Sibling};
use bridge_names_workspaces::{DEADLINE, IDENTITY_DEADLINE, WorkspacesNames};
use serde_json::{Map, Value, json};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use wire::{Build, Describe, Fault, Path};
use wire_rpc_socket::{Answer, Handler, serve};

const BUILD: &str = "test-1";

#[derive(Default)]
struct Seen {
    /// Each watch, as its caller and the path watched.
    watches: Vec<(String, String)>,
    /// Each identity call, as its method, its caller and its params.
    identities: Vec<(String, String, Value)>,
}

struct Calls {
    describe: Describe,
    /// What each watch sends before it stays open.
    events: Vec<Value>,
    seen: Arc<Mutex<Seen>>,
    silent: Arc<AtomicBool>,
}

impl Handler for Calls {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        if self.silent.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        if ["own", "hand", "take", "whose"].contains(&method) {
            self.seen.lock().unwrap().identities.push((
                method.to_owned(),
                caller.to_string(),
                Value::Object(params.clone()),
            ));
            let id = params
                .get("identity")
                .and_then(|identity| identity["id"].as_str())
                .unwrap_or("");
            return match (method, id) {
                (_, "bad") => Err(Fault::bad_params("not an identity")),
                ("whose", "known") | ("take", _) => Ok(Answer::Value(json!("/p1/s1"))),
                _ => Ok(Answer::Value(Value::Null)),
            };
        }
        if method != "watch" {
            return Err(Fault::refused("Unknown", method));
        }
        let path = params["path"].as_str().unwrap_or("").to_owned();
        self.seen
            .lock()
            .unwrap()
            .watches
            .push((caller.to_string(), path));
        let (tx, rx) = mpsc::channel(self.events.len() + 1);
        for event in &self.events {
            tx.try_send(Ok(event.clone())).unwrap();
        }
        // A watch stays open after Live, as workspaces' does; one that never
        // sends Live ends.
        if self.events.contains(&json!("Live")) {
            tokio::spawn(async move {
                tx.closed().await;
            });
        }
        Ok(Answer::Stream(rx))
    }
}

struct Stand {
    socket: PathBuf,
    seen: Arc<Mutex<Seen>>,
    silent: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

impl Stand {
    async fn start(events: Vec<Value>) -> Stand {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("workspaces.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let silent = Arc::new(AtomicBool::new(false));
        let calls = Calls {
            describe: workspaces::calls::describe(),
            events,
            seen: Arc::clone(&seen),
            silent: Arc::clone(&silent),
        };
        tokio::spawn(serve(listener, Build(BUILD.into()), Arc::new(calls)));
        Stand {
            socket,
            seen,
            silent,
            _dir: dir,
        }
    }

    fn names(&self) -> WorkspacesNames {
        WorkspacesNames::new(self.socket.clone(), Build(BUILD.into()))
    }
}

fn session(path: &str) -> Session {
    Session::new(Path::parse(path).unwrap()).unwrap()
}

fn project(path: &str, label: &str) -> Value {
    json!({"Project": {"path": path, "label": label, "folder": "/tmp"}})
}

fn process(path: &str, label: &str) -> Value {
    node(path, label, "Session", json!("Running"))
}

fn node(path: &str, label: &str, kind: &str, status: Value) -> Value {
    json!({"Changed": {
        "path": path,
        "label": label,
        "command": {"argv": ["godel", "bridge", "claude"], "env": []},
        "status": status,
        "kind": kind,
        "folder": format!("/work{path}"),
    }})
}

/// What workspaces names the session, as the hook reads it.
async fn named(stand: &Stand, at: &str) -> Result<Option<Named>, bridge::Failed> {
    let place = stand.names().place(&session(at)).await?;
    Ok(place.map(|place| place.named))
}

#[tokio::test]
async fn a_session_is_named_by_its_label_and_its_projects() {
    let stand = Stand::start(vec![
        project("/p1", "godel"),
        process("/p1/s0", "church-mux"),
        process("/p1/s1", "main"),
        json!("Live"),
        process("/p1/s1", "renamed after Live"),
    ])
    .await;
    let named = named(&stand, "/p1/s1").await.unwrap();
    assert_eq!(
        named,
        Some(Named {
            label: "main".into(),
            project: Some("godel".into())
        })
    );
}

#[tokio::test]
async fn a_session_is_placed_with_its_folder_and_the_sessions_beside_it() {
    let stand = Stand::start(vec![
        project("/p1", "godel"),
        process("/p1/s0", "church-mux"),
        process("/p1/s1", "main"),
        node("/p1/s2", "docs", "Session", json!({"Exited": {"Exit": 0}})),
        node("/p1/s3", "kept", "Session", json!("Saved")),
        node("/p1/d0", "board", "Plain", json!("Running")),
        process("/p1/s0/x", "below a sibling"),
        process("/p1/s1/y", "below itself"),
        process("/p1/s9", "gone"),
        json!({"Ended": "/p1/s9"}),
        json!("Live"),
    ])
    .await;
    let place = stand.names().place(&session("/p1/s1")).await.unwrap();
    let Some(Place {
        named,
        folder,
        mut siblings,
    }) = place
    else {
        panic!("placed");
    };
    assert_eq!(named.label, "main");
    assert_eq!(folder, "/work/p1/s1");
    siblings.sort_by(|a, b| a.label.cmp(&b.label));
    let sibling = |at: &str, label: &str, running: bool| Sibling {
        session: session(at),
        label: label.into(),
        running,
    };
    assert_eq!(
        siblings,
        [
            sibling("/p1/s0", "church-mux", true),
            sibling("/p1/s2", "docs", false),
            sibling("/p1/s3", "kept", false),
        ]
    );
}

#[tokio::test]
async fn the_parent_is_watched_as_the_session() {
    let stand = Stand::start(vec![json!("Live")]).await;
    let _ = named(&stand, "/p1/s1").await;
    assert_eq!(
        stand.seen.lock().unwrap().watches,
        [("/p1/s1".to_owned(), "/p1".to_owned())]
    );
}

#[tokio::test]
async fn a_session_kept_under_the_root_has_no_project() {
    let stand = Stand::start(vec![
        process("/godel", "godel-main"),
        process("/godel/x", "x"),
        json!("Live"),
    ])
    .await;
    let named = named(&stand, "/godel").await.unwrap();
    assert_eq!(
        named,
        Some(Named {
            label: "godel-main".into(),
            project: None
        })
    );
}

#[tokio::test]
async fn a_session_workspaces_does_not_list_is_not_named() {
    let stand = Stand::start(vec![
        project("/p1", "godel"),
        process("/p1/s1", "main"),
        json!({"Ended": "/p1/s1"}),
        json!("Live"),
    ])
    .await;
    assert_eq!(named(&stand, "/p1/s1").await, Ok(None));
    assert_eq!(named(&stand, "/p1/s9").await, Ok(None));
}

#[tokio::test]
async fn a_watch_that_ends_before_live_fails_the_read() {
    let stand = Stand::start(vec![process("/p1/s1", "main")]).await;
    assert!(named(&stand, "/p1/s1").await.is_err());
}

#[tokio::test]
async fn an_unknown_event_fails_the_read() {
    let stand = Stand::start(vec![json!({"Moved": "/p1"}), json!("Live")]).await;
    assert!(named(&stand, "/p1/s1").await.is_err());
}

#[tokio::test]
async fn a_hung_workspaces_ends_the_read() {
    let stand = Stand::start(vec![json!("Live")]).await;
    stand.silent.store(true, Ordering::SeqCst);
    let began = Instant::now();
    let mut names = stand.names();
    let session = session("/p1/s1");
    let read = names.place(&session);
    let named = tokio::time::timeout(DEADLINE + Duration::from_secs(1), read).await;
    assert!(named.expect("the read ends at its deadline").is_err());
    assert!(began.elapsed() >= DEADLINE);
}

#[tokio::test]
async fn no_workspaces_is_a_failed_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut names = WorkspacesNames::new(dir.path().join("none.sock"), Build(BUILD.into()));
    assert!(names.place(&session("/p1/s1")).await.is_err());
}

fn pair(agent: &str, id: &str) -> (String, String) {
    (agent.to_owned(), id.to_owned())
}

#[tokio::test]
async fn whose_asks_as_the_root_for_each_pair() {
    let stand = Stand::start(vec![]).await;
    let pairs = [
        pair("claude", "known"),
        pair("codex", "other"),
        pair("pi", "bad"),
    ];
    let found = stand.names().whose(&pairs).await.unwrap();
    let session = Path::parse("/p1/s1").unwrap();
    assert_eq!(
        found,
        vec![
            (pairs[0].clone(), Some(session)),
            (pairs[1].clone(), None),
            // An id workspaces cannot read is no session's.
            (pairs[2].clone(), None),
        ]
    );
    let seen = stand.seen.lock().unwrap();
    let asked: Vec<_> = seen
        .identities
        .iter()
        .map(|(method, caller, params)| (method.as_str(), caller.as_str(), params.clone()))
        .collect();
    assert_eq!(
        asked[0],
        (
            "whose",
            "/",
            json!({"identity": {"agent": "claude", "id": "known"}})
        )
    );
    assert_eq!(asked.len(), 3);
}

#[tokio::test]
async fn no_pair_asks_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let names = WorkspacesNames::new(dir.path().join("none.sock"), Build(BUILD.into()));
    assert_eq!(names.whose(&[]).await.unwrap(), vec![]);
    assert!(names.whose(&[pair("claude", "x")]).await.is_err());
}

#[tokio::test]
async fn own_and_hand_are_made_as_the_session_and_take_as_the_root() {
    let stand = Stand::start(vec![]).await;
    let names = stand.names();
    let at = session("/p1/s1");
    names.own(&at, "codex", "th").await.unwrap();
    names.hand(&at).await.unwrap();
    let took = names.take("codex", "th2", "/work").await.unwrap();
    assert_eq!(took, Some(Path::parse("/p1/s1").unwrap()));
    assert!(names.own(&at, "codex", "bad").await.is_err());
    let seen = stand.seen.lock().unwrap();
    let identity = |id: &str| json!({"agent": "codex", "id": id});
    assert_eq!(
        seen.identities[..3],
        [
            (
                "own".into(),
                "/p1/s1".into(),
                json!({"identity": identity("th")})
            ),
            ("hand".into(), "/p1/s1".into(), json!({})),
            (
                "take".into(),
                "/".into(),
                json!({"identity": identity("th2"), "folder": "/work"})
            ),
        ]
    );
}

#[tokio::test]
async fn a_hung_workspaces_ends_an_identity_call() {
    let stand = Stand::start(vec![]).await;
    stand.silent.store(true, Ordering::SeqCst);
    let began = Instant::now();
    let names = stand.names();
    let pairs = [pair("claude", "known")];
    let asked = names.whose(&pairs);
    let found = tokio::time::timeout(IDENTITY_DEADLINE + Duration::from_secs(1), asked).await;
    assert!(found.expect("the call ends at its deadline").is_err());
    assert!(began.elapsed() >= IDENTITY_DEADLINE);
    let at = session("/p1/s1");
    let owned = names.own(&at, "claude", "x");
    let owned = tokio::time::timeout(IDENTITY_DEADLINE + Duration::from_secs(1), owned).await;
    assert!(owned.expect("the call ends at its deadline").is_err());
}
