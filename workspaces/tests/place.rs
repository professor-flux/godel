//! A process knows its place: the tree's levels, and where each runs.

mod support;

use support::*;
use workspaces::kept::{Kept, Record, shape};
use workspaces::{Command, Error, Event, Folder, Kind, Refused, Status};

fn folder(path: &std::path::Path) -> Folder {
    let path = path.to_str().expect("a folder is text");
    Folder::parse(path).expect("a folder is absolute")
}

fn refused<T: std::fmt::Debug>(result: Result<T, Error>) -> Refused {
    match result {
        Err(Error::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// `pwd` and `$GODEL_PATH`, written to files of `name`.
fn place(name: &str) -> Command {
    sh(&format!(
        "printf %s \"$GODEL_PATH\" > {name}.path; pwd > {name}.here; echo done > {name}.done"
    ))
}

#[tokio::test]
async fn process_runs_in_its_folder() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let work = fx.config.root.as_path().join("deep/project");

    let session = ws
        .start_as(
            &p("/s"),
            place("session"),
            Kind::Session,
            Some(folder(&work)),
        )
        .await
        .unwrap();
    assert_eq!(
        (session.kind, session.folder.clone()),
        (Kind::Session, folder(&work))
    );
    fx.file("deep/project/session.done", "done").await;
    let here = fx.file("deep/project/session.here", "\n").await;
    assert_eq!(here.trim_end(), work.to_str().unwrap());
    let path = fx.file("deep/project/session.path", "/s").await;
    assert_eq!(path, "/s");

    let inside = ws
        .start(&user(), &p("/s/prog"), place("prog"), None)
        .await
        .unwrap();
    assert_eq!(
        (inside.kind, inside.folder.clone()),
        (Kind::Plain, folder(&work))
    );
    fx.file("deep/project/prog.done", "done").await;
    let here = fx.file("deep/project/prog.here", "\n").await;
    assert_eq!(here.trim_end(), work.to_str().unwrap());
    let path = fx.file("deep/project/prog.path", "/s").await;
    assert_eq!(path, "/s/prog");

    ws.start(&user(), &p("/top"), place("top"), None)
        .await
        .unwrap();
    fx.file("top.done", "done").await;
    let top = fx.file("top.here", "\n").await;
    assert_eq!(top.trim_end(), fx.config.root.as_path().to_str().unwrap());

    // A session given no folder has the root.
    let plain = ws.session(&p("/bare"), sh("exec sleep 1000")).await;
    assert_eq!(plain.folder, fx.config.root.clone());
}

#[tokio::test]
async fn a_run_keeps_its_folder() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let work = fx.config.root.as_path().join("project");
    ws.start_as(
        &p("/s"),
        sh("pwd >> ran; echo done >> done"),
        Kind::Session,
        Some(folder(&work)),
    )
    .await
    .unwrap();
    fx.file("project/done", "done").await;
    ws.stop().await;
    fx.restart_machine();

    let ws = fx.open_with(tree).await;
    let again = ws.run(&user(), &p("/s"), None).await.unwrap();
    assert_eq!((again.kind, again.folder), (Kind::Session, folder(&work)));
    let ran = fx.file("project/done", "done\ndone").await;
    assert!(!ran.is_empty());
    let ran = fx.file("project/ran", "\n").await;
    assert!(
        ran.lines().all(|line| line == work.to_str().unwrap()),
        "{ran}"
    );
}

#[tokio::test]
async fn levels_are_refused_elsewhere() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let work = fx.config.root.as_path().join("made");
    ws.session(&p("/s"), sh("exec sleep 1000")).await;
    ws.start(&user(), &p("/plain"), sh("exec sleep 1000"), None)
        .await
        .unwrap();
    ws.start(&user(), &p("/s/inside"), sh("exec sleep 1000"), None)
        .await
        .unwrap();
    let scopes = fx.scopes();
    let there = |path: &str, kind, given: Option<Folder>| {
        let (ws, path) = (ws.clone(), p(path));
        async move { refused(ws.start_as(&path, Command::new("true"), kind, given).await) }
    };

    // A session sits directly under `/`.
    for path in ["/s/nested", "/plain/nested", "/nothing/nested"] {
        assert_eq!(
            there(path, Kind::Session, None).await,
            Refused::NotHere,
            "{path}"
        );
    }
    // A process sits under `/` or a session.
    for path in ["/plain/below", "/nothing/below", "/s/inside/below"] {
        assert_eq!(
            there(path, Kind::Plain, None).await,
            Refused::NotHere,
            "{path}"
        );
    }
    // Only a session is given a folder.
    for path in ["/given", "/s/given"] {
        let given = Some(folder(&work));
        assert_eq!(
            there(path, Kind::Plain, given).await,
            Refused::NotHere,
            "{path}"
        );
    }

    assert_eq!(fx.scopes(), scopes, "a refused start started a holder");
    assert!(!work.exists(), "a refused start made its folder");
    let mut now = Watch::open(&ws, &user(), &p("/")).await;
    now.until_live().await;
    assert_eq!(now.changed().len(), 3, "{:?}", now.events);
}

#[tokio::test]
async fn a_process_cannot_replace_what_holds_others() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let session = p("/s");
    ws.session(&session, sh("read x")).await;
    ws.start(&user(), &p("/s/inside"), sh("exec sleep 1000"), None)
        .await
        .unwrap();
    let mut watch = Watch::open(&ws, &user(), &session).await;
    ws.send(&user(), &session, b"\n").await.unwrap();
    let exited = Status::Exited(workspaces::Code::Exit(0));
    watch.until(changed_to(&session, exited)).await;

    let start = ws
        .start(&user(), &session, Command::new("true"), None)
        .await;
    assert_eq!(refused(start), Refused::NotHere);
    ws.session(&session, sh("exec sleep 1000")).await;
}

#[tokio::test]
async fn a_start_below_a_session_before_the_read_fails() {
    let fx = Fixture::new();
    let root = fx.config.root.clone();
    let session = Record {
        command: Command::new("agent"),
        kind: Kind::Session,
        folder: root,
    };
    let value = serde_json::to_value(Kept::of([(p("/s"), session)])).unwrap();
    let tree = FakeTree::holding(1, shape(), value);
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;

    let below = ws
        .start(&user(), &p("/s/inside"), sh("exec sleep 1000"), None)
        .await;
    assert!(matches!(below, Err(Error::Failed(_))), "{below:?}");
    assert_eq!(fx.scopes(), 0, "a start below an unread tree ran");
    // Directly under `/` a start needs no record.
    ws.start(&user(), &p("/top"), sh("exec sleep 1000"), None)
        .await
        .unwrap();

    tree.set_unreachable(false);
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until(changed_to(&p("/s"), Status::Saved)).await;
    ws.start(&user(), &p("/s/inside"), sh("exec sleep 1000"), None)
        .await
        .unwrap();
}

/// A daemon that starts finds a session's holder, which knows no kind: the
/// tree gives it, and watchers hear. Until then it cannot be run.
#[tokio::test]
async fn a_found_session_takes_its_kind_from_the_tree() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let work = fx.config.root.as_path().join("project");
    ws.start_as(&p("/s"), sh("true"), Kind::Session, Some(folder(&work)))
        .await
        .unwrap();
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    let exited = Status::Exited(workspaces::Code::Exit(0));
    watch.until(changed_to(&p("/s"), exited)).await;
    drop(watch);
    ws.stop().await;

    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    let run = ws.run(&user(), &p("/s"), None).await;
    assert!(matches!(run, Err(Error::Failed(_))), "{run:?}");

    tree.set_unreachable(false);
    let found = move |e: &Event| {
        matches!(e, Event::Changed(process) if process.kind == Kind::Session
            && process.folder == folder(&work))
    };
    watch.until(found).await;
    ws.start(&user(), &p("/s/inside"), sh("exec sleep 1000"), None)
        .await
        .unwrap();
}

/// A found session whose holder dies before the read is saved as the tree
/// keeps it, not as the plain process it showed.
#[tokio::test]
async fn a_found_session_that_dies_before_the_read_stays_a_session() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let work = fx.config.root.as_path().join("project");
    ws.start_as(&p("/s"), sh(HELD), Kind::Session, Some(folder(&work)))
        .await
        .unwrap();
    let view = View::attach(&ws, &user(), &p("/s")).await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let holder = number(&view.contents(), "holder=");
    ws.stop().await;

    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&p("/s"), Status::Saved)).await;

    tree.set_unreachable(false);
    let session = folder(&work);
    let told = move |e: &Event| {
        matches!(e, Event::Changed(process) if process.kind == Kind::Session
            && process.status == Status::Saved && process.folder == session)
    };
    watch.until(told).await;
    let run = ws.run(&user(), &p("/s"), None).await.unwrap();
    assert_eq!((run.kind, run.folder), (Kind::Session, folder(&work)));
}

/// A start that fails, here on a folder it cannot make, leaves the path as
/// it was: nothing where nothing was, and an exited process where one was.
#[tokio::test]
async fn a_failed_start_leaves_the_path_as_it_was() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let session = p("/s");
    let unmakeable = || Some(Folder::parse("/proc/nope/x").expect("a folder is absolute"));
    let start = ws
        .start_as(&session, Command::new("true"), Kind::Session, unmakeable())
        .await;
    assert!(matches!(start, Err(Error::Failed(_))), "{start:?}");
    let run = ws.run(&user(), &session, None).await;
    assert_eq!(run.err(), Some(Error::Refused(Refused::Unknown)));

    ws.session(&session, sh("true")).await;
    let mut watch = Watch::open(&ws, &user(), &session).await;
    let exited = Status::Exited(workspaces::Code::Exit(0));
    watch.until(changed_to(&session, exited)).await;
    let start = ws
        .start_as(&session, Command::new("true"), Kind::Session, unmakeable())
        .await;
    assert!(matches!(start, Err(Error::Failed(_))), "{start:?}");
    drop(watch);
    let mut watch = Watch::open(&ws, &user(), &session).await;
    watch.until(changed_to(&session, exited)).await;
    let run = ws.run(&user(), &session, None).await.unwrap();
    assert_eq!(run.command, sh("true"));
    assert_eq!(run.folder, fx.config.root);
}

/// A start under way when the read lands, which then fails, leaves no
/// watcher with the plain process the path showed.
#[tokio::test]
async fn a_failed_start_during_the_read_tells_watchers() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let work = fx.config.root.as_path().join("project");
    ws.start_as(&p("/s"), sh(HELD), Kind::Session, Some(folder(&work)))
        .await
        .unwrap();
    let view = View::attach(&ws, &user(), &p("/s")).await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let holder = number(&view.contents(), "holder=");
    ws.stop().await;

    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&p("/s"), Status::Saved)).await;

    let unmakeable = Folder::parse("/proc/nope/x").expect("a folder is absolute");
    let failing = tokio::spawn({
        let ws = ws.clone();
        async move {
            ws.start_as(
                &p("/s"),
                Command::new("true"),
                Kind::Session,
                Some(unmakeable),
            )
            .await
        }
    });
    tokio::task::yield_now().await;
    tree.set_unreachable(false);
    let start = failing.await.unwrap();
    assert!(matches!(start, Err(Error::Failed(_))), "{start:?}");
    watch
        .until(|e| matches!(e, Event::Changed(process) if process.kind == Kind::Session))
        .await;
}

/// A start below a session is refused while another start replaces it, so
/// a process cannot replace what comes to hold one.
#[tokio::test]
async fn a_start_below_a_session_being_replaced_is_refused() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let session = p("/s");
    ws.session(&session, sh("true")).await;
    let mut watch = Watch::open(&ws, &user(), &session).await;
    let exited = Status::Exited(workspaces::Code::Exit(0));
    watch.until(changed_to(&session, exited)).await;

    let replacing = tokio::spawn({
        let (ws, session) = (ws.clone(), session.clone());
        async move {
            ws.start(&user(), &session, sh("exec sleep 1000"), None)
                .await
        }
    });
    let below = p("/s/inside");
    let start = loop {
        tokio::task::yield_now().await;
        let start = ws.start(&user(), &below, sh("exec sleep 1000"), None).await;
        match start {
            Err(Error::Refused(Refused::NotHere)) if !replacing.is_finished() => continue,
            other => break other,
        }
    };
    replacing.await.unwrap().unwrap();
    assert_eq!(refused(start), Refused::NotHere);
}

/// The variables that mark a terminal multiplexer or an agent session as a
/// process's parent.
const NESTING: &[&str] = &[
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_PANE_ID",
    "ZELLIJ_SESSION_NAME",
    "CLAUDECODE",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_EFFORT",
    "CLAUDE_JOB_DIR",
    "CLAUDE_PID",
];

#[tokio::test]
async fn no_nesting_variables_reach_a_process() {
    let fx = Fixture::new();
    let mut env: Vec<(&str, &str)> = NESTING.iter().map(|name| (*name, "set")).collect();
    env.push(("CLAUDE_CODE_FOO", "kept"));
    env.push(("TERM", "dumb"));
    let _daemon = fx.serve("/n", &["sh", "-c", "env > env.txt; echo end > end"], &env);
    fx.file("end", "end").await;
    let text = std::fs::read_to_string(fx.config.root.as_path().join("env.txt")).unwrap();
    let vars: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('=')).collect();
    let get = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    for name in NESTING {
        assert_eq!(get(name), None, "{name} reached the process");
    }
    assert_eq!(get("CLAUDE_CODE_FOO"), Some("kept"));
    assert_eq!(get("GODEL_PATH"), Some("/n"));
    assert_eq!(get("TERM"), Some("xterm-256color"));
    // The variable that marks a holder is the holder's own, not the process's.
    assert_eq!(get("GODEL_WORKSPACES_HOLDER"), None);
}

#[tokio::test]
async fn command_variables_reach_a_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let command = sh("printf %s \"$GREETING\" > greeting").env("GREETING", "hello");
    ws.start(&user(), &p("/v"), command, None).await.unwrap();
    assert_eq!(fx.file("greeting", "hello").await, "hello");
}
