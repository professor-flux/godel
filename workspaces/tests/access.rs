//! Access follows the tree.

mod support;

use support::*;
use workspaces::{Command, Error, Folder, Kind, Refused};

fn refused(result: Result<impl std::fmt::Debug, Error>) -> Refused {
    match result {
        Err(Error::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// The label the process at `path` has now.
async fn label_of(ws: &Ws, path: &wire::Path) -> String {
    let mut watch = Watch::open(ws, &user(), path).await;
    watch.until_live().await;
    let shown = watch.processes();
    shown[0].label.as_str().to_owned()
}

#[tokio::test]
async fn access() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    // A project with two sessions, and two processes in the first.
    let project = ws.project("p").await;
    let a = ws.session(&project, "a", Command::new("cat")).await.path;
    let x = ws.session(&project, "x", Command::new("cat")).await.path;
    let b = ws.start(&user(), &a, "b", Command::new("cat"), None).await;
    let b = b.unwrap().path;
    let bc = ws.start(&user(), &a, "bc", Command::new("cat"), None).await;
    let bc = bc.unwrap().path;

    // control: start reaches what is made below the caller or itself; run,
    // end and rename reach a path below the caller.
    let c = ws.start(&a, &a, "c", Command::new("cat"), None).await;
    let c = c.unwrap().path;
    for parent in [project.clone(), x.clone(), user()] {
        let why = refused(ws.start(&a, &parent, "y", Command::new("cat"), None).await);
        assert_eq!(why, Refused::OutOfReach, "start below {parent} as {a}");
    }
    for path in [&a, &x, &project] {
        let why = refused(ws.run(&a, path, None, None).await);
        assert_eq!(why, Refused::OutOfReach, "run {path} as {a}");
        let why = refused(ws.rename(&a, path, label("renamed")).await);
        assert_eq!(why, Refused::OutOfReach, "rename {path} as {a}");
    }
    // Run reaches as start does: c is in reach, and running.
    assert_eq!(refused(ws.run(&a, &c, None, None).await), Refused::Exists);
    assert_eq!(refused(ws.end(&x, &a).await), Refused::OutOfReach);
    assert_eq!(refused(ws.end(&b, &bc).await), Refused::OutOfReach);
    // A session renames a process below it; the user renames anything.
    ws.rename(&a, &c, label("c2")).await.unwrap();
    assert_eq!(label_of(&ws, &c).await, "c2");
    for (path, name) in [(&project, "p2"), (&a, "a2"), (&x, "x2"), (&b, "b2")] {
        ws.rename(&user(), path, label(name)).await.unwrap();
    }
    assert_eq!(label_of(&ws, &a).await, "a2");
    ws.rename(&user(), &a, label("a")).await.unwrap();
    ws.rename(&user(), &x, label("x")).await.unwrap();

    // make is the user's alone: a project is made directly under `/`.
    for caller in [&a, &c, &project] {
        let why = refused(ws.make(caller, label("q"), ws.root.clone()).await);
        assert_eq!(why, Refused::OutOfReach, "make as {caller}");
    }
    ws.make(&user(), label("q"), ws.root.clone()).await.unwrap();

    // view: attach and watch reach a path at or below the caller's workspace.
    for (caller, path) in [(&a, &x), (&b, &bc), (&b, &a)] {
        assert!(
            ws.attach(caller, path).await.is_ok(),
            "{caller} views {path}"
        );
    }
    let deep = p(&format!("{b}/c"));
    assert_eq!(refused(ws.attach(&deep, &bc).await), Refused::OutOfReach);
    assert_eq!(refused(ws.watch(&deep, &a).await), Refused::OutOfReach);
    assert_eq!(refused(ws.watch(&a, &user()).await), Refused::OutOfReach);
    assert!(ws.watch(&a, &project).await.is_ok());

    // input: send and resize reach the caller itself.
    ws.send(&a, &a, b"").await.unwrap();
    ws.resize(&a, &a, size(10, 40)).await.unwrap();
    for (caller, path) in [(&a, &b), (&b, &a), (&bc, &b)] {
        let why = refused(ws.send(caller, path, b"zzz\n").await);
        assert_eq!(why, Refused::OutOfReach, "send {path} as {caller}");
        let why = refused(ws.resize(caller, path, size(5, 5)).await);
        assert_eq!(why, Refused::OutOfReach, "resize {path} as {caller}");
    }

    // The user reaches every path with every call, but run, end and rename
    // at /, where no node is; a session goes only in a project.
    ws.send(&user(), &b, b"ok\n").await.unwrap();
    ws.resize(&user(), &b, size(24, 80)).await.unwrap();
    let session = ws
        .start_as(&user(), "s", Command::new("cat"), Kind::Session, None)
        .await;
    assert_eq!(refused(session), Refused::NotHere);
    let user_run = ws.run(&user(), &user(), None, None).await;
    assert_eq!(refused(user_run), Refused::OutOfReach);
    assert_eq!(refused(ws.end(&user(), &user()).await), Refused::OutOfReach);
    let user_rename = ws.rename(&user(), &user(), label("root")).await;
    assert_eq!(refused(user_rename), Refused::OutOfReach);

    // A refused call changes nothing: no process is ended, renamed or
    // started, no project made, no folder made, no holder started.
    let scopes = fx.scopes();
    let folder = fx.config.root.as_path().join("q");
    let folder = Folder::parse(folder.to_str().unwrap()).unwrap();
    assert_eq!(refused(ws.end(&x, &a).await), Refused::OutOfReach);
    ws.send(&user(), &a, b"").await.unwrap();
    let started = (*ws).start(
        &a,
        &project,
        label("q"),
        Command::new("cat"),
        Kind::Session,
        Some(folder.clone()),
        None,
    );
    assert_eq!(refused(started.await), Refused::OutOfReach);
    let why = refused(ws.make(&a, label("r"), folder).await);
    assert_eq!(why, Refused::OutOfReach);
    let why = refused(ws.rename(&a, &x, label("nope")).await);
    assert_eq!(why, Refused::OutOfReach);
    assert_eq!(label_of(&ws, &x).await, "x");
    assert_eq!(
        refused(ws.run(&a, &x, None, None).await),
        Refused::OutOfReach
    );
    assert_eq!(
        refused(ws.run(&user(), &x, None, None).await),
        Refused::Exists
    );
    let again = ws.start_as(&project, "x", Command::new("cat"), Kind::Session, None);
    assert_eq!(refused(again.await), Refused::Taken);
    let why = refused(ws.make(&user(), label("q"), ws.root.clone()).await);
    assert_eq!(why, Refused::Taken);
    assert!(
        !fx.config.root.as_path().join("q").exists(),
        "a refused start made a folder"
    );
    assert_eq!(
        fx.scopes(),
        scopes,
        "a refused call started or stopped a holder"
    );
    let view = View::attach(&ws, &user(), &b).await;
    view.until_text("ok").await;
    assert!(!view.contents().contains("zzz"), "{}", view.contents());
    let below_x = p(&format!("{x}/y"));
    assert_eq!(
        refused(ws.attach(&user(), &below_x).await),
        Refused::Unknown
    );
    assert!(ws.attach(&user(), &a).await.is_ok());

    // Checks run in order: reach before existence.
    let nope = p("/nope");
    assert_eq!(refused(ws.send(&a, &nope, b"").await), Refused::OutOfReach);
    assert_eq!(refused(ws.end(&a, &nope).await), Refused::OutOfReach);
    assert_eq!(
        refused(ws.run(&a, &nope, None, None).await),
        Refused::OutOfReach
    );
    let why = refused(ws.rename(&a, &nope, label("n")).await);
    assert_eq!(why, Refused::OutOfReach);
    let why = refused(ws.run(&user(), &nope, None, None).await);
    assert_eq!(why, Refused::Unknown);
    assert_eq!(
        refused(ws.send(&user(), &nope, b"").await),
        Refused::Unknown
    );
    let why = refused(ws.resize(&user(), &nope, size(1, 1)).await);
    assert_eq!(why, Refused::Unknown);
    assert_eq!(refused(ws.end(&user(), &nope).await), Refused::Unknown);
    let why = refused(ws.rename(&user(), &nope, label("n")).await);
    assert_eq!(why, Refused::Unknown);
    let why = refused(ws.rename(&user(), &a, label("x")).await);
    assert_eq!(why, Refused::Taken);

    // A control call that is in reach works.
    ws.end(&a, &b).await.unwrap();
    assert_eq!(refused(ws.attach(&user(), &b).await), Refused::Unknown);
}
