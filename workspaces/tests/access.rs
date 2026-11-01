//! Access follows the tree.

mod support;

use support::*;
use workspaces::{Command, Error, Refused};

fn refused(result: Result<impl std::fmt::Debug, Error>) -> Refused {
    match result {
        Err(Error::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn access() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    for path in ["/a", "/x"] {
        ws.session(&p(path), Command::new("cat")).await;
    }
    for path in ["/a/b", "/a/bc"] {
        ws.start(&user(), &p(path), Command::new("cat"), None)
            .await
            .unwrap();
    }

    // control: start, run and end reach a path below the caller.
    let a = p("/a");
    ws.start(&a, &p("/a/c"), Command::new("cat"), None)
        .await
        .unwrap();
    for path in ["/a", "/b", "/x/y"] {
        let why = refused(ws.start(&a, &p(path), Command::new("cat"), None).await);
        assert_eq!(why, Refused::OutOfReach, "start {path} as /a");
        let why = refused(ws.run(&a, &p(path), None).await);
        assert_eq!(why, Refused::OutOfReach, "run {path} as /a");
    }
    // Run reaches as start does: /a/c is in reach, and running.
    assert_eq!(refused(ws.run(&a, &p("/a/c"), None).await), Refused::Exists);
    assert_eq!(refused(ws.end(&p("/x"), &a).await), Refused::OutOfReach);
    assert_eq!(
        refused(ws.end(&p("/a/b"), &p("/a/bc")).await),
        Refused::OutOfReach
    );

    // view: attach and watch reach a path at or below the caller's workspace.
    for (caller, path) in [("/a", "/x"), ("/a/b", "/a/bc"), ("/a/b", "/a")] {
        assert!(
            ws.attach(&p(caller), &p(path)).await.is_ok(),
            "{caller} views {path}"
        );
    }
    let deep = p("/a/b/c");
    assert_eq!(
        refused(ws.attach(&deep, &p("/a/bc")).await),
        Refused::OutOfReach
    );
    assert_eq!(refused(ws.watch(&deep, &p("/")).await), Refused::OutOfReach);
    assert!(ws.watch(&a, &p("/")).await.is_ok());

    // input: send and resize reach the caller itself.
    ws.send(&a, &a, b"").await.unwrap();
    ws.resize(&a, &a, size(10, 40)).await.unwrap();
    for (caller, path) in [("/a", "/a/b"), ("/a/b", "/a"), ("/a/bc", "/a/b")] {
        let why = refused(ws.send(&p(caller), &p(path), b"zzz\n").await);
        assert_eq!(why, Refused::OutOfReach, "send {path} as {caller}");
        let why = refused(ws.resize(&p(caller), &p(path), size(5, 5)).await);
        assert_eq!(why, Refused::OutOfReach, "resize {path} as {caller}");
    }

    // The user reaches every path with every call, but start, run and end at /,
    // where no process is.
    ws.send(&user(), &p("/a/b"), b"ok\n").await.unwrap();
    ws.resize(&user(), &p("/a/b"), size(24, 80)).await.unwrap();
    let why = refused(ws.start(&user(), &p("/"), Command::new("cat"), None).await);
    assert_eq!(why, Refused::OutOfReach);
    assert_eq!(
        refused(ws.run(&user(), &p("/"), None).await),
        Refused::OutOfReach
    );
    assert_eq!(refused(ws.end(&user(), &p("/")).await), Refused::OutOfReach);

    // A refused call changes nothing: no process is ended, no folder made,
    // no holder started.
    let scopes = fx.scopes();
    assert_eq!(refused(ws.end(&p("/x"), &a).await), Refused::OutOfReach);
    ws.send(&user(), &a, b"").await.unwrap();
    let why = refused(ws.start(&a, &p("/q/r"), Command::new("cat"), None).await);
    assert_eq!(why, Refused::OutOfReach);
    assert_eq!(
        refused(ws.run(&a, &p("/x"), None).await),
        Refused::OutOfReach
    );
    assert_eq!(
        refused(ws.run(&user(), &p("/x"), None).await),
        Refused::Exists
    );
    assert!(
        !fx.config.root.as_path().join("q").exists(),
        "a refused start made a folder"
    );
    assert_eq!(
        fx.scopes(),
        scopes,
        "a refused call started or stopped a holder"
    );
    let view = View::attach(&ws, &user(), &p("/a/b")).await;
    view.until_text("ok").await;
    assert!(!view.contents().contains("zzz"), "{}", view.contents());
    assert_eq!(
        refused(ws.attach(&user(), &p("/x/y")).await),
        Refused::Unknown
    );
    assert!(ws.attach(&user(), &p("/a")).await.is_ok());

    // Checks run in order: reach before existence.
    assert_eq!(
        refused(ws.send(&a, &p("/nope"), b"").await),
        Refused::OutOfReach
    );
    assert_eq!(refused(ws.end(&a, &p("/nope")).await), Refused::OutOfReach);
    assert_eq!(
        refused(ws.run(&a, &p("/nope"), None).await),
        Refused::OutOfReach
    );
    assert_eq!(
        refused(ws.run(&user(), &p("/nope"), None).await),
        Refused::Unknown
    );
    assert_eq!(
        refused(ws.send(&user(), &p("/nope"), b"").await),
        Refused::Unknown
    );
    assert_eq!(
        refused(ws.resize(&user(), &p("/nope"), size(1, 1)).await),
        Refused::Unknown
    );
    assert_eq!(
        refused(ws.end(&user(), &p("/nope")).await),
        Refused::Unknown
    );
    assert_eq!(
        refused(ws.start(&user(), &p("/a"), Command::new("cat"), None).await),
        Refused::Exists
    );

    // A control call that is in reach works.
    ws.end(&a, &p("/a/b")).await.unwrap();
    assert_eq!(
        refused(ws.attach(&user(), &p("/a/b")).await),
        Refused::Unknown
    );
}
