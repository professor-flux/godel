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
    let project = ws.project("godel").await;
    let mut sessions = Vec::new();
    for name in ["e", "f", "ef"] {
        let session = ws.session(&project, name, sh("exec sleep 1000")).await;
        sessions.push(session.path);
    }
    let [e, f, ef] = <[_; 3]>::try_from(sessions).unwrap();
    let mut below = Vec::new();
    for name in ["a", "b"] {
        let start = ws
            .start(&user(), &e, name, sh("exec sleep 1000"), None)
            .await;
        below.push(start.unwrap().path);
    }
    let b = below[1].clone();
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    // Two ends of one path: whichever waits on the other returns only once
    // the path is gone.
    let ends: Vec<_> = (0..2)
        .map(|_| {
            let (ws, e, b) = (ws.clone(), e.clone(), b.clone());
            tokio::spawn(async move {
                ws.end(&user(), &e).await.unwrap();
                ws.attach(&user(), &b).await.err()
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
    for path in [&e, &below[0], &below[1]] {
        assert_eq!(
            refused(ws.attach(&user(), path).await),
            Refused::Unknown,
            "{path}"
        );
        let ended = Event::Ended(path.clone());
        if !watch.events.contains(&ended) {
            watch.until(|event| *event == ended).await;
        }
    }
    for path in [&f, &ef] {
        assert!(ws.attach(&user(), path).await.is_ok(), "{path}");
    }
    assert_eq!(fx.scopes(), 2);
    assert_eq!(refused(ws.end(&user(), &e).await), Refused::Unknown);

    // Starts racing an end: none started before the end returns survives it.
    let g = ws.session(&project, "g", sh("exec sleep 1000")).await.path;
    ws.start(&user(), &g, "0", sh("exec sleep 1000"), None)
        .await
        .unwrap();
    let ended = Arc::new(AtomicBool::new(false));
    let starts: Vec<_> = (1..12)
        .map(|i| {
            let (ws, g, ended) = (ws.clone(), g.clone(), ended.clone());
            tokio::spawn(async move {
                let name = i.to_string();
                let result = ws
                    .start(&user(), &g, &name, sh("exec sleep 1000"), None)
                    .await;
                (name, result, ended.load(Ordering::SeqCst))
            })
        })
        .collect();
    ws.end(&user(), &g).await.unwrap();
    ended.store(true, Ordering::SeqCst);
    let mut left = 0;
    for start in starts {
        let (name, result, after) = start.await.unwrap();
        match result {
            Ok(_) if after => left += 1,
            Ok(process) => assert_eq!(
                refused(ws.attach(&user(), &process.path).await),
                Refused::Unknown,
                "{name} outlived the end"
            ),
            // Once the session has gone, nothing is here to start in.
            Err(Error::Refused(Refused::Ending | Refused::NotHere)) => {}
            Err(other) => panic!("{name}: {other:?}"),
        }
    }
    assert_eq!(fx.scopes(), 2 + left, "a holder outlived the end");

    // An end of a project takes everything below it, then the project.
    let plain = ws
        .start(&user(), &project, "plain", sh("exec sleep 1000"), None)
        .await;
    let plain = plain.unwrap().path;
    let in_f = ws
        .start(&user(), &f, "in-f", sh("exec sleep 1000"), None)
        .await;
    let in_f = in_f.unwrap().path;
    ws.end(&user(), &project).await.unwrap();
    let ended = Event::Ended(project.clone());
    watch.until(|event| *event == ended).await;
    let at = |path: &wire::Path| {
        let ended = Event::Ended(path.clone());
        watch.events.iter().position(|event| *event == ended)
    };
    let last = at(&project).unwrap();
    for path in [&f, &ef, &plain, &in_f] {
        let ended = at(path).unwrap_or_else(|| panic!("{path}: {:?}", watch.events));
        assert!(ended < last, "{path} ended after its project");
    }
    for path in [&project, &f, &ef, &plain, &in_f] {
        assert_eq!(
            refused(ws.attach(&user(), path).await),
            Refused::Unknown,
            "{path}"
        );
    }
    assert_eq!(refused(ws.end(&user(), &project).await), Refused::Unknown);
    let mut now = Watch::open(&ws, &user(), &p("/")).await;
    now.until_live().await;
    assert_eq!(now.events, [Event::Live]);
    assert_eq!(fx.scopes(), 0, "a holder outlived the end");
}

#[tokio::test]
async fn end_kills_descendants() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    // A child in a session of its own; perl, as macOS has no `setsid`.
    let script = "perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' sleep 1000 & \
                  echo \"pid=$!.\"; exec sleep 1000";
    let started = ws.start(&user(), &user(), "k", sh(script), None).await;
    let path = started.unwrap().path;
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
    let (path, holder, process) = start_held(&ws, &user(), "h").await;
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
    let run = ws.rerun(&user(), &path).await.unwrap();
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
    let (path, holder, _) = start_held(&ws, &user(), "s").await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&path, Status::Saved)).await;

    ws.end(&user(), &path).await.unwrap();
    watch.until(|e| *e == Event::Ended(path.clone())).await;
    assert_eq!(refused(ws.attach(&user(), &path).await), Refused::Unknown);
    assert_eq!(refused(ws.rerun(&user(), &path).await), Refused::Unknown);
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
    let project = ws.project("godel").await;
    let (path, holder, process) = session_held(&ws, &project, "frozen").await;
    // A saved process below it, which a run would start again.
    let mut watch = Watch::open(&ws, &user(), &path).await;
    let (below, below_holder, _) = start_held(&ws, &path, "saved").await;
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
    let none = p(&format!("{path}/none"));
    let deadline = tokio::time::Instant::now() + WAIT;
    while refused(ws.rerun(&user(), &none).await) != Refused::Ending {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the end never claimed its path"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!end.is_finished(), "the end did not wait on its holder");
    assert_eq!(refused(ws.rerun(&user(), &below).await), Refused::Ending);
    let start = ws.start(&user(), &path, "none", sh("true"), None).await;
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

/// An end leaves none of the files of the holders it stopped, and a holder
/// that dies leaves none once its process is saved, so made ids never pile
/// files up; an end of a saved process removes any a failed stop left.
#[tokio::test]
async fn an_end_removes_the_holder_files() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (running, _, _) = start_held(&ws, &user(), "running").await;
    let (saved, holder, _) = start_held(&ws, &user(), "saved").await;
    let (kept, _, _) = start_held(&ws, &user(), "kept").await;
    let id = |path| workspaces::Slot::of(&fx.config.runtime_dir, path).to_string();
    let of = |path| {
        let id = id(path);
        fx.holder_files_left()
            .into_iter()
            .filter(|f| f.starts_with(&id))
            .collect::<Vec<_>>()
    };
    assert!(
        of(&saved).iter().any(|f| f.ends_with(".lock")),
        "{:?}",
        of(&saved)
    );
    let mut watch = Watch::open(&ws, &user(), &saved).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&saved, Status::Saved)).await;
    assert_eq!(
        of(&saved),
        Vec::<String>::new(),
        "a dead holder's files stayed"
    );
    // As a stop that failed when a daemon started would leave it.
    let slot = workspaces::Slot::of(&fx.config.runtime_dir, &saved);
    let lock = slot.files(&fx.config.runtime_dir).with_extension("lock");
    std::fs::write(&lock, saved.to_string()).unwrap();

    ws.end(&user(), &running).await.unwrap();
    ws.end(&user(), &saved).await.unwrap();
    let left = fx.holder_files_left();
    assert!(
        left.iter().all(|f| f.starts_with(&id(&kept))),
        "an end left {left:?}"
    );
    assert!(!left.is_empty(), "the files of what runs on went");
}
