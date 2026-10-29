//! End takes the subtree; a lost holder ends its program.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use support::*;
use workspaces::{Error, Event, Refused};

fn refused<T: std::fmt::Debug>(result: Result<T, Error>) -> Refused {
    match result {
        Err(Error::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn end_removes_the_subtree() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    for path in ["/e", "/e/a", "/e/a/b", "/f", "/ef"] {
        ws.start(&user(), &p(path), sh("exec sleep 1000"), None)
            .await
            .unwrap();
    }
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    // Two ends of one path: whichever waits on the other returns only once
    // the path is gone.
    let ends: Vec<_> = (0..2)
        .map(|_| {
            let ws = ws.clone();
            tokio::spawn(async move {
                ws.end(&user(), &p("/e")).await.unwrap();
                ws.attach(&user(), &p("/e/a/b")).await.err()
            })
        })
        .collect();
    for end in ends {
        assert_eq!(
            end.await.unwrap(),
            Some(Error::Refused(Refused::Unknown)),
            "an end returned before the path was gone"
        );
    }
    for path in ["/e", "/e/a", "/e/a/b"] {
        assert_eq!(
            refused(ws.attach(&user(), &p(path)).await),
            Refused::Unknown,
            "{path}"
        );
        let ended = Event::Ended(p(path));
        if !watch.events.contains(&ended) {
            watch.until(|e| *e == ended).await;
        }
    }
    for path in ["/f", "/ef"] {
        assert!(ws.attach(&user(), &p(path)).await.is_ok(), "{path}");
    }
    assert_eq!(fx.scopes(), 2);
    assert_eq!(refused(ws.end(&user(), &p("/e")).await), Refused::Unknown);

    // Starts racing an end: none started before the end returns survives it.
    ws.start(&user(), &p("/g/0"), sh("exec sleep 1000"), None)
        .await
        .unwrap();
    let ended = Arc::new(AtomicBool::new(false));
    let starts: Vec<_> = (1..12)
        .map(|i| {
            let (ws, ended) = (ws.clone(), ended.clone());
            tokio::spawn(async move {
                let path = p(&format!("/g/{i}"));
                let result = ws.start(&user(), &path, sh("exec sleep 1000"), None).await;
                (path, result, ended.load(Ordering::SeqCst))
            })
        })
        .collect();
    ws.end(&user(), &p("/g")).await.unwrap();
    ended.store(true, Ordering::SeqCst);
    let mut left = 0;
    for start in starts {
        let (path, result, after) = start.await.unwrap();
        match result {
            Ok(_) if after => left += 1,
            Ok(_) => assert_eq!(
                refused(ws.attach(&user(), &path).await),
                Refused::Unknown,
                "{path} outlived the end"
            ),
            Err(Error::Refused(Refused::Ending)) => {}
            Err(other) => panic!("{path}: {other:?}"),
        }
    }
    assert_eq!(fx.scopes(), 2 + left, "a holder outlived the end");
}

#[tokio::test]
async fn end_kills_descendants() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/k");
    let script = "setsid sleep 1000 & echo \"pid=$!.\"; exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text(".").await;
    let pid = number(&view.contents(), "pid=");
    assert!(alive(pid));
    ws.end(&user(), &path).await.unwrap();
    assert!(gone(pid).await, "{pid} outlived the end");
}

#[tokio::test]
async fn holder_death_ends_its_program() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/h");
    // The program ignores the hangup its terminal's close sends, so only its
    // holder's scope stopping ends it.
    let script = "trap '' HUP; echo \"holder=$PPID. program=$$.\"; exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text("program=").await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let (holder, program) = (
        number(&view.contents(), "holder="),
        number(&view.contents(), "program="),
    );
    let mut watch = Watch::open(&ws, &user(), &path).await;
    watch.until_live().await;

    let killed = std::process::Command::new("kill")
        .args(["-KILL", &holder.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());

    let ended = Event::Ended(path.clone());
    watch.until(|e| *e == ended).await;
    assert!(gone(program).await, "the program outlived its holder");
    assert_eq!(refused(ws.attach(&user(), &path).await), Refused::Unknown);
    assert_eq!(fx.scopes(), 0);
}

#[tokio::test]
async fn end_takes_a_frozen_holder() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/frozen");
    let script = "trap '' HUP; echo \"holder=$PPID. program=$$.\"; exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let (holder, program) = (
        number(&view.contents(), "holder="),
        number(&view.contents(), "program="),
    );
    drop(view);
    let stopped = std::process::Command::new("kill")
        .args(["-STOP", &holder.to_string()])
        .status()
        .unwrap();
    assert!(stopped.success());

    tokio::time::timeout(WAIT, ws.end(&user(), &path))
        .await
        .expect("an end waited on a frozen holder")
        .unwrap();
    assert!(gone(program).await, "the program outlived the end");
    assert_eq!(refused(ws.attach(&user(), &path).await), Refused::Unknown);
}
