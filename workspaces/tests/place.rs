//! A process knows its place: the tree's levels, and where each runs.

mod support;

use support::*;
use workspaces::kept::{Kept, Node, Record, Shelf, older_shapes, shape};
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

const EXITED: Status = Status::Exited(workspaces::Code::Exit(0));

#[tokio::test]
async fn process_runs_in_its_folder() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let root = fx.config.root.as_path().to_owned();
    let mine = root.join("mine");
    let work = root.join("deep/work");

    // A project's folder is made by the first process that starts in it.
    let made = ws.make(&user(), label("godel"), folder(&mine)).await;
    let project = made.unwrap().path;
    assert!(!mine.exists(), "a make made its folder");
    let board = ws
        .start(&user(), &project, "board", place("board"), None)
        .await;
    let board = board.unwrap();
    assert_eq!((board.kind, board.folder), (Kind::Plain, folder(&mine)));
    fx.file("mine/board.done", "done").await;
    let here = fx.file("mine/board.here", "\n").await;
    assert_eq!(here.trim_end(), mine.to_str().unwrap());

    // A session runs in the folder it is given, and its processes there.
    let session = ws
        .start_as(
            &project,
            "s",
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
    fx.file("deep/work/session.done", "done").await;
    let here = fx.file("deep/work/session.here", "\n").await;
    assert_eq!(here.trim_end(), work.to_str().unwrap());
    let path = fx.file("deep/work/session.path", "/").await;
    assert_eq!(path, session.path.to_string());

    let inside = ws
        .start(&user(), &session.path, "prog", place("prog"), None)
        .await
        .unwrap();
    assert_eq!(
        (inside.kind, inside.folder.clone()),
        (Kind::Plain, folder(&work))
    );
    fx.file("deep/work/prog.done", "done").await;
    let here = fx.file("deep/work/prog.here", "\n").await;
    assert_eq!(here.trim_end(), work.to_str().unwrap());
    let path = fx.file("deep/work/prog.path", "/").await;
    assert_eq!(path, inside.path.to_string());

    ws.start(&user(), &user(), "top", place("top"), None)
        .await
        .unwrap();
    fx.file("top.done", "done").await;
    let top = fx.file("top.here", "\n").await;
    assert_eq!(top.trim_end(), root.to_str().unwrap());

    // A session given no folder has its project's.
    let bare = ws.session(&project, "bare", sh("exec sleep 1000")).await;
    assert_eq!(bare.folder, folder(&mine));
}

#[tokio::test]
async fn a_run_keeps_its_folder() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let work = fx.config.root.as_path().join("project");
    let project = ws.project("godel").await;
    let session = ws
        .start_as(
            &project,
            "s",
            sh("pwd >> ran; echo done >> done"),
            Kind::Session,
            Some(folder(&work)),
        )
        .await
        .unwrap()
        .path;
    fx.file("project/done", "done").await;
    ws.stop().await;
    fx.restart_machine();

    let ws = fx.open_with(tree).await;
    let again = ws.rerun(&user(), &session).await.unwrap();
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
    let project = ws.project("godel").await;
    let session = ws.session(&project, "s", sh("exec sleep 1000")).await.path;
    let board = ws
        .start(&user(), &project, "board", sh("exec sleep 1000"), None)
        .await;
    let board = board.unwrap().path;
    let plain = ws
        .start(&user(), &user(), "plain", sh("exec sleep 1000"), None)
        .await;
    let plain = plain.unwrap().path;
    let inside = ws
        .start(&user(), &session, "inside", sh("exec sleep 1000"), None)
        .await;
    let inside = inside.unwrap().path;
    let scopes = fx.scopes();
    let nothing = p("/nothing0");
    let there = |parent: &wire::Path, kind, given: Option<Folder>| {
        let (ws, parent) = (ws.clone(), parent.clone());
        async move {
            refused(
                ws.start_as(&parent, "new", Command::new("true"), kind, given)
                    .await,
            )
        }
    };

    // A session sits directly in a project.
    for parent in [&user(), &session, &plain, &board, &inside, &nothing] {
        assert_eq!(
            there(parent, Kind::Session, None).await,
            Refused::NotHere,
            "{parent}"
        );
    }
    // A plain process sits under `/`, a project or a session.
    for parent in [&plain, &board, &inside, &nothing] {
        assert_eq!(
            there(parent, Kind::Plain, None).await,
            Refused::NotHere,
            "{parent}"
        );
    }
    // Only a session is given a folder.
    for parent in [&user(), &project, &session] {
        let given = Some(folder(&work));
        assert_eq!(
            there(parent, Kind::Plain, given).await,
            Refused::NotHere,
            "{parent}"
        );
    }

    assert_eq!(fx.scopes(), scopes, "a refused start started a holder");
    assert!(!work.exists(), "a refused start made its folder");
    let mut now = Watch::open(&ws, &user(), &user()).await;
    now.until_live().await;
    assert_eq!(now.changed().len(), 4, "{:?}", now.events);
}

#[tokio::test]
async fn a_project_is_no_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    let run = ws.run(&user(), &project, Some(sh("true")), None).await;
    assert_eq!(refused(run), Refused::NotHere);
    assert_eq!(refused(ws.rerun(&user(), &project).await), Refused::NotHere);
    assert_eq!(
        refused(ws.attach(&user(), &project).await),
        Refused::NotHere
    );
    assert_eq!(
        refused(ws.send(&user(), &project, b"x").await),
        Refused::NotHere
    );
    let resized = ws.resize(&user(), &project, size(10, 10)).await;
    assert_eq!(refused(resized), Refused::NotHere);
    assert_eq!(fx.scopes(), 0, "a project has a holder");
    ws.end(&user(), &project).await.unwrap();
    assert_eq!(refused(ws.end(&user(), &project).await), Refused::Unknown);
}

/// A session an older build kept directly under `/` runs and ends as kept,
/// but nothing new starts in it.
#[tokio::test]
async fn an_old_level_session_holds_nothing_new() {
    let fx = Fixture::new();
    let root = fx.config.root.as_path().to_string_lossy();
    let [_, placed, _] = older_shapes();
    let older = serde_json::json!([
        { "path": "/main", "command": { "argv": ["sh", "-c", "exec sleep 1000"], "env": [] },
          "kind": "Session", "folder": root },
        { "path": "/main/board", "command": { "argv": ["true"], "env": [] },
          "kind": "Plain", "folder": root },
    ]);
    let tree = FakeTree::holding(2, placed, older);
    let ws = fx.open_with(tree.clone()).await;
    let (main, board) = (p("/main"), p("/main/board"));
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    let shown = watch.processes();
    let labels: Vec<_> = shown.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["main", "board"]);

    let below = ws
        .start(&user(), &main, "new", sh("exec sleep 1000"), None)
        .await;
    assert_eq!(refused(below), Refused::NotHere);
    let ran = ws.rerun(&user(), &main).await.unwrap();
    assert_eq!((ran.status, ran.kind), (Status::Running, Kind::Session));
    let below = ws
        .start(&user(), &main, "new", sh("exec sleep 1000"), None)
        .await;
    assert_eq!(refused(below), Refused::NotHere);
    ws.rerun(&user(), &board).await.unwrap();

    ws.end(&user(), &main).await.unwrap();
    watch.until(|e| *e == Event::Ended(main.clone())).await;
    watch.until(|e| *e == Event::Ended(board.clone())).await;
    assert_eq!(tree.value(), Some(serde_json::json!([])));
}

#[tokio::test]
async fn a_start_below_a_session_before_the_read_fails() {
    let fx = Fixture::new();
    let root = fx.config.root.clone();
    let (project, session) = (p("/project1"), p("/project1/session1"));
    let kept = Kept::of([
        (
            project.clone(),
            Node::Project(Shelf {
                label: label("godel"),
                folder: root.clone(),
            }),
        ),
        (
            session.clone(),
            Node::Process(Record {
                label: label("main"),
                command: Command::new("agent"),
                kind: Kind::Session,
                folder: root,
                identity: None,
                handing: false,
            }),
        ),
    ]);
    let value = serde_json::to_value(kept).unwrap();
    let tree = FakeTree::holding(1, shape(), value);
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;

    let below = ws
        .start(&user(), &session, "x", sh("exec sleep 1000"), None)
        .await;
    assert!(matches!(below, Err(Error::Failed(_))), "{below:?}");
    let beside = ws
        .start_as(&project, "y", sh("exec sleep 1000"), Kind::Session, None)
        .await;
    assert!(matches!(beside, Err(Error::Failed(_))), "{beside:?}");
    assert_eq!(fx.scopes(), 0, "a start below an unread tree ran");
    // Directly under `/` a start needs no record.
    ws.start(&user(), &user(), "top", sh("exec sleep 1000"), None)
        .await
        .unwrap();

    tree.set_unreachable(false);
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until(changed_to(&session, Status::Saved)).await;
    ws.start(&user(), &session, "x", sh("exec sleep 1000"), None)
        .await
        .unwrap();
    ws.session(&project, "y", sh("exec sleep 1000")).await;
}

/// A daemon that starts finds a session's holder, which knows no label,
/// kind or folder: the tree gives them, and watchers hear. Until then it
/// cannot be run or renamed.
#[tokio::test]
async fn a_found_session_takes_its_kind_from_the_tree() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let work = fx.config.root.as_path().join("project");
    let project = ws.project("godel").await;
    let session = ws
        .start_as(
            &project,
            "main",
            sh("true"),
            Kind::Session,
            Some(folder(&work)),
        )
        .await
        .unwrap()
        .path;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until(changed_to(&session, EXITED)).await;
    drop(watch);
    ws.stop().await;

    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    let run = ws.rerun(&user(), &session).await;
    assert!(matches!(run, Err(Error::Failed(_))), "{run:?}");
    let renamed = ws.rename(&user(), &session, label("other")).await;
    assert!(matches!(renamed, Err(Error::Failed(_))), "{renamed:?}");

    tree.set_unreachable(false);
    let found = move |e: &Event| {
        matches!(e, Event::Changed(process) if process.kind == Kind::Session
            && process.folder == folder(&work) && process.label.as_str() == "main")
    };
    watch.until(found).await;
    ws.start(&user(), &session, "inside", sh("exec sleep 1000"), None)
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
    let project = ws.project("godel").await;
    let session = ws
        .start_as(
            &project,
            "main",
            sh(HELD),
            Kind::Session,
            Some(folder(&work)),
        )
        .await
        .unwrap()
        .path;
    let (holder, _) = held_pids(&ws, &session).await;
    ws.stop().await;

    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&session, Status::Saved)).await;
    // Its label is in the tree alone, so it cannot be renamed yet.
    let renamed = ws.rename(&user(), &session, label("other")).await;
    assert!(matches!(renamed, Err(Error::Failed(_))), "{renamed:?}");

    tree.set_unreachable(false);
    let kept = folder(&work);
    let told = move |e: &Event| {
        matches!(e, Event::Changed(process) if process.kind == Kind::Session
            && process.status == Status::Saved && process.folder == kept
            && process.label.as_str() == "main")
    };
    watch.until(told).await;
    let run = ws.rerun(&user(), &session).await.unwrap();
    assert_eq!((run.kind, run.folder), (Kind::Session, folder(&work)));
}

/// A start or run that fails, here on a folder it cannot make, leaves the
/// path as it was: nothing where nothing was, and an exited process where
/// one was.
#[tokio::test]
async fn a_failed_start_leaves_the_path_as_it_was() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    let unmakeable = Folder::parse("/proc/nope/x").expect("a folder is absolute");
    let start = ws
        .start_as(
            &project,
            "s",
            Command::new("true"),
            Kind::Session,
            Some(unmakeable),
        )
        .await;
    assert!(matches!(start, Err(Error::Failed(_))), "{start:?}");
    let mut now = Watch::open(&ws, &user(), &project).await;
    now.until_live().await;
    assert!(now.changed().is_empty(), "{:?}", now.events);
    assert_eq!(fx.scopes(), 0);
    assert_eq!(fx.holder_files_left(), Vec::<String>::new());
    // Its label is free again.
    let work = fx.config.root.as_path().join("work");
    let session = ws
        .start_as(
            &project,
            "s",
            sh("true"),
            Kind::Session,
            Some(folder(&work)),
        )
        .await
        .unwrap()
        .path;
    let mut watch = Watch::open(&ws, &user(), &session).await;
    watch.until(changed_to(&session, EXITED)).await;

    // A folder that is a file cannot be made.
    std::fs::remove_dir_all(&work).unwrap();
    std::fs::write(&work, "not a folder").unwrap();
    let run = ws.run(&user(), &session, Some(sh("echo new")), None).await;
    assert!(matches!(run, Err(Error::Failed(_))), "{run:?}");
    drop(watch);
    let mut watch = Watch::open(&ws, &user(), &session).await;
    watch.until(changed_to(&session, EXITED)).await;
    std::fs::remove_file(&work).unwrap();
    let run = ws.rerun(&user(), &session).await.unwrap();
    assert_eq!(run.command, sh("true"));
    assert_eq!(run.folder, folder(&work));
}

/// A start below a session is refused while a run of it is under way, so
/// nothing starts below what may not be a session once it settles.
#[tokio::test]
async fn a_start_below_a_session_being_run_is_refused() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    // A saved session, whose run starts a holder, which takes a while.
    let (session, holder, _) = session_held(&ws, &project, "s").await;
    let mut watch = Watch::open(&ws, &user(), &session).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&session, Status::Saved)).await;

    let running = tokio::spawn({
        let (ws, session) = (ws.clone(), session.clone());
        async move { ws.rerun(&user(), &session).await }
    });
    // An attach is refused `Unknown` once the run has claimed the path.
    loop {
        tokio::task::yield_now().await;
        match ws.attach(&user(), &session).await.map(drop) {
            Err(Error::Refused(Refused::NotRunning)) => continue,
            Err(Error::Refused(Refused::Unknown)) => break,
            other => panic!("the run settled unseen: {other:?}"),
        }
    }
    let start = ws.start(&user(), &session, "inside", sh(HELD), None).await;
    assert_eq!(refused(start), Refused::NotHere);
    running.await.unwrap().unwrap();
    ws.start(&user(), &session, "inside", sh(HELD), None)
        .await
        .unwrap();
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
    let daemon = fx.serve("n", &["sh", "-c", "env > env.txt; echo end > end"], &env);
    fx.file("end", "end").await;
    let text = std::fs::read_to_string(fx.config.root.as_path().join("env.txt")).unwrap();
    let vars: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('=')).collect();
    let get = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    for name in NESTING {
        assert_eq!(get(name), None, "{name} reached the process");
    }
    assert_eq!(get("CLAUDE_CODE_FOO"), Some("kept"));
    assert_eq!(get("GODEL_PATH"), Some(daemon.path.to_string().as_str()));
    assert_eq!(get("TERM"), Some("xterm-256color"));
    // The variable that marks a holder is the holder's own, not the process's.
    assert_eq!(get("GODEL_WORKSPACES_HOLDER"), None);
}

#[tokio::test]
async fn command_variables_reach_a_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let command = sh("printf %s \"$GREETING\" > greeting").env("GREETING", "hello");
    ws.start(&user(), &user(), "v", command, None)
        .await
        .unwrap();
    assert_eq!(fx.file("greeting", "hello").await, "hello");
}
