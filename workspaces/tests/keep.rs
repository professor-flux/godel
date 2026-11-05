//! The tree is kept: after each call that changes it, an outage loses no
//! kept start, an older tree is read and a newer one never overwritten,
//! and after the machine restarts every kept process is saved.

mod support;

use std::time::Duration;

use serde_json::Value;
use support::*;
use workspaces::kept::{Kept, Record, older_shape, shape};
use workspaces::{Command, Error, Event, Folder, Kind, Refused, Status};

/// The kept tree of `processes`, as the hub holds it.
fn kept(fx: &Fixture, processes: &[(&str, &Command)]) -> Value {
    let root = fx.config.root.as_path().to_str().expect("a root is text");
    let root = Folder::parse(root).expect("a root is absolute");
    let kept = Kept::of(processes.iter().map(|(path, c)| {
        let record = Record {
            command: (*c).clone(),
            kind: Kind::Plain,
            folder: root.clone(),
        };
        (p(path), record)
    }));
    serde_json::to_value(kept).expect("a kept tree is a value")
}

fn sleeper(marker: &str) -> Command {
    Command::new("sleep").arg("1000").env("MARKER", marker)
}

fn failed<T: std::fmt::Debug>(result: &Result<T, Error>) -> bool {
    matches!(result, Err(Error::Failed(_)))
}

/// Waits until the fake holds `value`.
async fn until_kept(tree: &FakeTree, value: &Value) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while tree.value().as_ref() != Some(value) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the fake holds {:?}, not {value}",
            tree.value()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn the_tree_is_kept_after_each_call() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    tree.set_delay(Duration::from_millis(300));
    let ws = fx.open_with(tree.clone()).await;
    let (a, b) = (sleeper("a"), Command::new("true"));
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    ws.start(&user(), &p("/a"), a.clone(), None).await.unwrap();
    assert_eq!(tree.value(), Some(kept(&fx, &[("/a", &a)])));
    ws.start(&user(), &p("/b"), b.clone(), None).await.unwrap();
    assert_eq!(tree.value(), Some(kept(&fx, &[("/a", &a), ("/b", &b)])));
    watch
        .until(|e| matches!(e, Event::Changed(p) if p.status == Status::Exited(workspaces::Code::Exit(0))))
        .await;
    ws.run(&user(), &p("/b"), None).await.unwrap();
    assert_eq!(tree.value(), Some(kept(&fx, &[("/a", &a), ("/b", &b)])));
    ws.end(&user(), &p("/a")).await.unwrap();
    assert_eq!(tree.value(), Some(kept(&fx, &[("/b", &b)])));
}

#[tokio::test]
async fn a_first_daemon_keeps_from_empty() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    assert_eq!(tree.calls(), [Call::Latest]);

    let a = sleeper("a");
    ws.start(&user(), &p("/a"), a.clone(), None).await.unwrap();
    assert_eq!(
        tree.calls(),
        [
            Call::Latest,
            Call::Declare(shape()),
            Call::Publish(kept(&fx, &[("/a", &a)]))
        ]
    );
}

#[tokio::test]
async fn a_hub_that_forgot_the_topic_is_declared_again() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let (a, b) = (sleeper("a"), sleeper("b"));
    ws.start(&user(), &p("/a"), a.clone(), None).await.unwrap();
    until_kept(&tree, &kept(&fx, &[("/a", &a)])).await;

    tree.forget();
    ws.start(&user(), &p("/b"), b.clone(), None).await.unwrap();
    until_kept(&tree, &kept(&fx, &[("/a", &a), ("/b", &b)])).await;
}

#[tokio::test]
async fn a_shape_declared_after_the_first_write_is_never_overwritten() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let a = sleeper("a");
    ws.start(&user(), &p("/a"), a.clone(), None).await.unwrap();
    until_kept(&tree, &kept(&fx, &[("/a", &a)])).await;

    // A shape the tree does not fit: it is an array.
    let newer = serde_json::json!({ "type": "object" });
    let value = serde_json::json!({ "processes": [] });
    tree.declared_over(newer, value.clone());
    let tried = tree.published().len();
    ws.start(&user(), &p("/b"), sleeper("b"), None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(tree.published().len() > tried, "{:?}", tree.calls());
    let declares = tree
        .calls()
        .into_iter()
        .filter(|c| matches!(c, Call::Declare(_)));
    assert_eq!(declares.count(), 1, "{:?}", tree.calls());
    assert_eq!(tree.value(), Some(value));
}

#[tokio::test]
async fn an_outage_loses_no_kept_start() {
    let fx = Fixture::new();
    let (old, new) = (sleeper("old"), sleeper("new"));
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[("/old", &old)]));
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    ws.start(&user(), &p("/new"), new.clone(), None)
        .await
        .unwrap();
    let attach = ws.attach(&user(), &p("/old")).await;
    assert!(failed(&attach), "{attach:?}");
    let run = ws.run(&user(), &p("/old"), None).await;
    assert!(failed(&run), "{run:?}");
    assert_eq!(tree.value(), Some(kept(&fx, &[("/old", &old)])));

    tree.set_unreachable(false);
    watch.until(changed_to(&p("/old"), Status::Saved)).await;
    until_kept(&tree, &kept(&fx, &[("/new", &new), ("/old", &old)])).await;
    let attach = ws.attach(&user(), &p("/old")).await;
    assert!(
        matches!(attach, Err(Error::Refused(Refused::NotRunning))),
        "{attach:?}"
    );
}

#[tokio::test]
async fn an_end_before_the_read_removes_the_kept() {
    let fx = Fixture::new();
    let (old, keep) = (sleeper("old"), sleeper("keep"));
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[("/w/old", &old), ("/keep", &keep)]));
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    ws.start(&user(), &p("/w"), sleeper("new"), None)
        .await
        .unwrap();
    ws.end(&user(), &p("/w")).await.unwrap();
    // Nothing is held below it, and the tree that might keep it is unread.
    let end = ws.end(&user(), &p("/keep")).await;
    assert!(failed(&end), "{end:?}");

    tree.set_unreachable(false);
    watch.until(changed_to(&p("/keep"), Status::Saved)).await;
    until_kept(&tree, &kept(&fx, &[("/keep", &keep)])).await;
    let attach = ws.attach(&user(), &p("/w/old")).await;
    assert!(
        matches!(attach, Err(Error::Refused(Refused::Unknown))),
        "{attach:?}"
    );
    assert!(
        !watch.changed().contains(&p("/w/old")),
        "{:?}",
        watch.events
    );
}

/// An end its holder was told of, cut short by the daemon stopping, is
/// finished by the next daemon: nothing kept for it comes back saved.
#[tokio::test]
async fn a_told_end_drops_what_is_kept() {
    let fx = Fixture::new();
    let (told, keep) = (Command::new("sleep").arg("1000"), sleeper("keep"));
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[("/told", &told), ("/keep", &keep)]));
    let daemon = fx.serve("/told", &["sleep", "1000"], &[]);
    daemon.stop();
    fx.tell_ending(&fx.only_holder()).await;

    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    assert!(!watch.changed().contains(&p("/told")), "{:?}", watch.events);
    let attach = ws.attach(&user(), &p("/told")).await;
    assert!(
        matches!(attach, Err(Error::Refused(Refused::Unknown))),
        "{attach:?}"
    );
    until_kept(&tree, &kept(&fx, &[("/keep", &keep)])).await;
    assert_eq!(
        fx.scopes(),
        0,
        "an end its holder was told of was not finished"
    );
}

#[tokio::test]
async fn a_start_before_the_read_wins() {
    let fx = Fixture::new();
    let (before, after) = (sleeper("before"), sleeper("after"));
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[("/a", &before)]));
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;

    let started = ws
        .start(&user(), &p("/a"), after.clone(), None)
        .await
        .unwrap();
    assert_eq!(started.status, Status::Running);

    tree.set_unreachable(false);
    until_kept(&tree, &kept(&fx, &[("/a", &after)])).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    assert_eq!(watch.events, [Event::Changed(started), Event::Live]);
}

/// A start before the read gives its path a kind and folder, which the
/// tree does not then take back, even over a holder the daemon found.
#[tokio::test]
async fn a_start_over_a_found_process_keeps_its_own_kind() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let session = p("/s");
    ws.session(&session, sh("true")).await;
    let mut watch = Watch::open(&ws, &user(), &session).await;
    let exited = Status::Exited(workspaces::Code::Exit(0));
    watch.until(changed_to(&session, exited)).await;
    drop(watch);
    ws.stop().await;

    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let after = sleeper("after");
    ws.start(&user(), &session, after.clone(), None)
        .await
        .unwrap();
    tree.set_unreachable(false);
    until_kept(&tree, &kept(&fx, &[("/s", &after)])).await;
}

/// A tree in a shape this build does not know gives no kind or folder, so
/// a found process that has exited is not run as something it may not be.
#[tokio::test]
async fn a_found_process_under_a_newer_tree_is_not_run() {
    let fx = Fixture::new();
    let first = FakeTree::new();
    let ws = fx.open_with(first).await;
    let session = p("/s");
    ws.session(&session, sh("true")).await;
    let mut watch = Watch::open(&ws, &user(), &session).await;
    let exited = Status::Exited(workspaces::Code::Exit(0));
    watch.until(changed_to(&session, exited)).await;
    drop(watch);
    ws.stop().await;

    let newer = serde_json::json!({ "title": "a shape of a newer build" });
    let tree = FakeTree::holding(1, newer, serde_json::json!([]));
    let ws = fx.open_with(tree).await;
    let run = ws.run(&user(), &session, None).await;
    assert!(failed(&run), "{run:?}");
}

#[tokio::test]
async fn the_writer_sends_only_the_latest() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    tree.set_delay(Duration::from_millis(200));
    let ws = fx.open_with(tree.clone()).await;

    let paths: Vec<String> = (0..50).map(|i| format!("/p{i:02}")).collect();
    let (me, at): (_, Vec<_>) = (user(), paths.iter().map(|path| p(path)).collect());
    let command = sleeper("many");
    let starts = at
        .iter()
        .map(|path| ws.start(&me, path, command.clone(), None));
    for started in futures::future::join_all(starts).await {
        started.unwrap();
    }

    let all: Vec<(&str, &Command)> = paths.iter().map(|path| (path.as_str(), &command)).collect();
    let published = tree.published();
    assert_eq!(published.last(), Some(&kept(&fx, &all)));
    // Only starts were made, so an older tree never lands after a newer one.
    for (older, newer) in published.iter().zip(published.iter().skip(1)) {
        let (older, newer) = (older.as_array().unwrap(), newer.as_array().unwrap());
        assert!(
            older.iter().all(|p| newer.contains(p)),
            "{older:?} was published before {newer:?}"
        );
    }
    assert!(
        published.len() < paths.len(),
        "{} publishes for {} starts",
        published.len(),
        paths.len()
    );
}

#[tokio::test]
async fn an_older_kept_shape_is_read() {
    let fx = Fixture::new();
    let (old, new) = (sleeper("old"), sleeper("new"));
    let older = serde_json::json!([{
        "path": "/old",
        "command": { "argv": ["sleep", "1000"], "env": [["MARKER", "old"]] },
    }]);
    let tree = FakeTree::holding(3, older_shape(), older);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    assert!(
        watch.events.iter().any(|e| matches!(e,
            Event::Changed(process) if process.path == p("/old")
                && process.status == Status::Saved
                && process.command == old
                && process.kind == Kind::Plain
                && process.folder == fx.config.root)),
        "{:?}",
        watch.events
    );

    ws.start(&user(), &p("/new"), new.clone(), None)
        .await
        .unwrap();
    assert_eq!(
        tree.value(),
        Some(kept(&fx, &[("/new", &new), ("/old", &old)]))
    );
}

#[tokio::test]
async fn a_newer_kept_shape_is_never_overwritten() {
    let fx = Fixture::new();
    let newer = serde_json::json!({ "title": "the tree as a newer build keeps it" });
    let value = serde_json::json!({ "processes": [] });
    let tree = FakeTree::holding(9, newer, value.clone());
    let ws = fx.open_with(tree.clone()).await;

    ws.start(&user(), &p("/a"), sleeper("a"), None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(tree.calls(), [Call::Latest]);
    // It stays unread: what a path it does not hold keeps is not known.
    let run = ws.run(&user(), &p("/b"), None).await;
    assert!(failed(&run), "{run:?}");
    ws.end(&user(), &p("/a")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(tree.calls(), [Call::Latest]);
    assert_eq!(tree.value(), Some(value));
}

#[tokio::test]
async fn a_holder_of_another_version_stays_kept() {
    let fx = Fixture::new();
    fx.launch_old_holder(&fx.holder_id());
    let (old, new) = (
        sleeper("old").arg("as-the-old-build-ran-it"),
        sleeper("new"),
    );
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[("/old", &old)]));
    let ws = fx.open_with(tree.clone()).await;

    ws.start(&user(), &p("/new"), new.clone(), None)
        .await
        .unwrap();
    assert_eq!(
        tree.value(),
        Some(kept(&fx, &[("/new", &new), ("/old", &old)]))
    );
    let attach = ws.attach(&user(), &p("/old")).await;
    assert!(failed(&attach), "{attach:?}");
}

/// A holder this daemon cannot read, its own command in the kept tree,
/// dies: its process is saved with that command.
async fn an_unread_holder_dies(stalled: bool) {
    let fx = Fixture::new();
    let id = fx.holder_id();
    let pid = if stalled {
        fx.launch_stalled_holder(&id)
    } else {
        fx.launch_old_holder(&id)
    };
    let old = sleeper("old");
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[("/old", &old)]));
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    kill(fx.old_holder_pid(&id));
    watch
        .until(|e| {
            matches!(e,
            Event::Changed(process) if process.path == p("/old")
                && process.status == Status::Saved
                && process.command == old)
        })
        .await;
    assert!(
        !watch.events.contains(&Event::Ended(p("/old"))),
        "{:?}",
        watch.events
    );
    // On macOS a process its holder leaves behind outlives the holder's
    // death: the workspaces design's Open assumptions.
    #[cfg(target_os = "linux")]
    assert!(gone(pid).await, "the process outlived its holder");
    #[cfg(target_os = "macos")]
    let _ = pid;
    assert_eq!(fx.scopes(), 0);
    assert_eq!(tree.value(), Some(kept(&fx, &[("/old", &old)])));
}

#[tokio::test]
async fn a_holder_of_another_version_that_dies_is_saved() {
    an_unread_holder_dies(false).await;
}

#[tokio::test]
async fn a_holder_that_stopped_answering_and_dies_is_saved() {
    an_unread_holder_dies(true).await;
}

#[tokio::test]
async fn a_restart_runs_nothing() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let (_, a) = session_held(&ws, &p("/a")).await;
    let (_, b) = start_held(&ws, &p("/a/b")).await;
    ws.stop().await;
    fx.restart_machine();
    assert!(
        gone(a).await && gone(b).await,
        "a process outlived the restart"
    );

    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    for path in [p("/a"), p("/a/b")] {
        assert!(
            watch.events.iter().any(changed_to(&path, Status::Saved)),
            "{:?}",
            watch.events
        );
        let attach = ws.attach(&user(), &path).await;
        assert!(
            matches!(attach, Err(Error::Refused(Refused::NotRunning))),
            "{attach:?}"
        );
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fx.scopes(), 0, "a kept process ran again unasked");
}
