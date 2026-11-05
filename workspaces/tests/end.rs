//! End takes the subtree; a lost holder saves its process.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use support::*;
use workspaces::{Error, Event, Refused, Status};

fn refused<T: std::fmt::Debug>(result: Result<T, Error>) -> Refused {
    match result {
        Err(Error::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// Whether the process `pid` has stopped on a signal.
fn is_stopped(pid: u32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&out.stdout).trim().starts_with('T')
}

#[tokio::test]
async fn end_removes_the_subtree() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    for path in ["/e", "/f", "/ef"] {
        ws.session(&p(path), sh("exec sleep 1000")).await;
    }
    for path in ["/e/a", "/e/b"] {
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
                ws.attach(&user(), &p("/e/b")).await.err()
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
    for path in ["/e", "/e/a", "/e/b"] {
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
    ws.session(&p("/g"), sh("exec sleep 1000")).await;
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
            // Once the session has gone, nothing is here to start in.
            Err(Error::Refused(Refused::Ending | Refused::NotHere)) => {}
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
    // A child in a session of its own; perl, as macOS has no `setsid`.
    let script = "perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' sleep 1000 & \
                  echo \"pid=$!.\"; exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text(".").await;
    let pid = number(&view.contents(), "pid=");
    assert!(alive(pid));
    ws.end(&user(), &path).await.unwrap();
    assert!(gone(pid).await, "{pid} outlived the end");
}

#[tokio::test]
async fn holder_death_saves_its_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/h");
    let (holder, process) = start_held(&ws, &path).await;
    let mut watch = Watch::open(&ws, &user(), &path).await;
    watch.until_live().await;

    kill(holder);
    watch.until(changed_to(&path, Status::Saved)).await;
    assert!(
        !watch.events.contains(&Event::Ended(path.clone())),
        "{:?}",
        watch.events
    );
    // On macOS a process that ignores the hang-up, as `HELD` does, outlives
    // its holder's death: the workspaces design's Open assumptions.
    #[cfg(target_os = "linux")]
    assert!(gone(process).await, "the process outlived its holder");
    #[cfg(target_os = "macos")]
    let _ = process;
    assert_eq!(fx.scopes(), 0);
    let mut now = Watch::open(&ws, &user(), &path).await;
    now.until_live().await;
    assert!(
        now.events.iter().any(changed_to(&path, Status::Saved)),
        "{:?}",
        now.events
    );

    // A run brings it back: its kept command, in a holder of its own.
    let run = ws.run(&user(), &path, None).await.unwrap();
    assert_eq!(run.command, sh(HELD));
    assert_eq!(run.status, Status::Running);
    watch.until(changed_to(&path, Status::Running)).await;
    let view = View::attach(&ws, &user(), &path).await;
    view.until(|v| v.contents().matches('.').count() >= 2).await;
    let again = number(&view.contents(), "process=");
    assert_ne!(again, process);
    assert!(alive(again));
    assert_eq!(fx.scopes(), 1);
}

#[tokio::test]
async fn end_removes_a_saved_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/s");
    let (holder, _) = start_held(&ws, &path).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&path, Status::Saved)).await;

    ws.end(&user(), &path).await.unwrap();
    watch.until(|e| *e == Event::Ended(path.clone())).await;
    assert_eq!(refused(ws.attach(&user(), &path).await), Refused::Unknown);
    assert_eq!(
        refused(ws.run(&user(), &path, None).await),
        Refused::Unknown
    );
    assert_eq!(refused(ws.end(&user(), &path).await), Refused::Unknown);
    let mut now = Watch::open(&ws, &user(), &p("/")).await;
    now.until_live().await;
    assert!(now.changed().is_empty(), "{:?}", now.events);
    assert_eq!(fx.scopes(), 0);
}

#[tokio::test]
async fn end_takes_a_frozen_holder() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/frozen");
    let (holder, process) = session_held(&ws, &path).await;
    // A saved process below it, which a run would start again.
    let below = p("/frozen/saved");
    let mut watch = Watch::open(&ws, &user(), &below).await;
    let (below_holder, _) = start_held(&ws, &below).await;
    kill(below_holder);
    watch.until(changed_to(&below, Status::Saved)).await;
    let stopped = std::process::Command::new("kill")
        .args(["-STOP", &holder.to_string()])
        .status()
        .unwrap();
    assert!(stopped.success());
    // The signal reaches one thread; until that thread runs, the holder's
    // others answer.
    let frozen_by = tokio::time::Instant::now() + WAIT;
    while !is_stopped(holder) {
        assert!(
            tokio::time::Instant::now() < frozen_by,
            "the holder never stopped"
        );
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }

    let end = tokio::spawn({
        let (ws, path) = (ws.clone(), path.clone());
        async move { tokio::time::timeout(WAIT, ws.end(&user(), &path)).await }
    });
    // While the end waits on the frozen holder, the path is ending: what
    // starts or runs below it is refused, ahead of whether it exists. A run
    // where nothing is, refused `Unknown` until the end claims the path,
    // shows when it has; a run of the saved process would start it.
    let none = p("/frozen/none");
    let deadline = tokio::time::Instant::now() + WAIT;
    while refused(ws.run(&user(), &none, None).await) != Refused::Ending {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the end never claimed its path"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!end.is_finished(), "the end did not wait on its holder");
    assert_eq!(
        refused(ws.run(&user(), &below, None).await),
        Refused::Ending
    );
    let start = ws.start(&user(), &none, sh("true"), None).await;
    assert_eq!(refused(start), Refused::Ending);

    end.await
        .unwrap()
        .expect("an end waited on a frozen holder")
        .unwrap();
    assert!(gone(process).await, "the process outlived the end");
    assert_eq!(refused(ws.attach(&user(), &path).await), Refused::Unknown);
    assert_eq!(refused(ws.attach(&user(), &below).await), Refused::Unknown);
    watch.until(|e| *e == Event::Ended(below.clone())).await;
    assert_eq!(fx.scopes(), 0);
}
