//! The tree is kept: after each call that changes it, an outage loses no
//! kept start, an older tree is read and a newer one never overwritten,
//! and after the machine restarts every kept process is saved.

mod support;

use std::time::Duration;

use serde_json::Value;
use support::*;
use wire::Path;
use workspaces::kept::{Kept, Node, Record, Shelf, older_shapes, shape};
use workspaces::{Command, Error, Event, Folder, Kind, Refused, Status};

fn root(fx: &Fixture) -> Folder {
    let root = fx.config.root.as_path().to_str().expect("a root is text");
    Folder::parse(root).expect("a root is absolute")
}

/// The kept tree of plain `processes` in the root, each at its path with
/// its label, as the hub holds it.
fn kept(fx: &Fixture, processes: &[(&Path, &str, &Command)]) -> Value {
    let kept = Kept::of(processes.iter().map(|(path, name, c)| {
        let record = Record {
            label: label(name),
            command: (*c).clone(),
            kind: Kind::Plain,
            folder: root(fx),
            identity: None,
            handing: false,
        };
        ((*path).clone(), Node::Process(record))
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
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;

    let pa = ws.start(&user(), &user(), "a", a.clone(), None).await;
    let pa = pa.unwrap().path;
    assert_eq!(tree.value(), Some(kept(&fx, &[(&pa, "a", &a)])));
    let pb = ws.start(&user(), &user(), "b", b.clone(), None).await;
    let pb = pb.unwrap().path;
    let both = |b_label| {
        let mut two = [(&pa, "a", &a), (&pb, b_label, &b)];
        two.sort_by(|x, y| x.0.cmp(y.0));
        kept(&fx, &two)
    };
    assert_eq!(tree.value(), Some(both("b")));
    watch
        .until(|e| matches!(e, Event::Changed(p) if p.status == Status::Exited(workspaces::Code::Exit(0))))
        .await;
    ws.rerun(&user(), &pb).await.unwrap();
    assert_eq!(tree.value(), Some(both("b")));
    ws.rename(&user(), &pb, label("bee")).await.unwrap();
    assert_eq!(tree.value(), Some(both("bee")));
    ws.end(&user(), &pa).await.unwrap();
    assert_eq!(tree.value(), Some(kept(&fx, &[(&pb, "bee", &b)])));

    // A project is kept from its make to its end.
    let project = ws.project("godel").await;
    let shelf = Node::Project(Shelf {
        label: label("godel"),
        folder: root(&fx),
    });
    let mut with = vec![(project.clone(), shelf)];
    let b_record = Record {
        label: label("bee"),
        command: b.clone(),
        kind: Kind::Plain,
        folder: root(&fx),
        identity: None,
        handing: false,
    };
    with.push((pb.clone(), Node::Process(b_record)));
    assert_eq!(
        tree.value(),
        Some(serde_json::to_value(Kept::of(with)).unwrap())
    );
    ws.end(&user(), &project).await.unwrap();
    assert_eq!(tree.value(), Some(kept(&fx, &[(&pb, "bee", &b)])));
}

#[tokio::test]
async fn a_first_daemon_keeps_from_empty() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    assert_eq!(tree.calls(), [Call::Latest]);

    let a = sleeper("a");
    let pa = ws.start(&user(), &user(), "a", a.clone(), None).await;
    let pa = pa.unwrap().path;
    assert_eq!(
        tree.calls(),
        [
            Call::Latest,
            Call::Declare(shape()),
            Call::Publish(kept(&fx, &[(&pa, "a", &a)]))
        ]
    );
}

#[tokio::test]
async fn a_hub_that_forgot_the_topic_is_declared_again() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let (a, b) = (sleeper("a"), sleeper("b"));
    ws.ids.script("aaaaaaaa");
    ws.start(&user(), &user(), "a", a.clone(), None)
        .await
        .unwrap();
    let pa = p("/aaaaaaaa");
    until_kept(&tree, &kept(&fx, &[(&pa, "a", &a)])).await;

    tree.forget();
    ws.ids.script("bbbbbbbb");
    ws.start(&user(), &user(), "b", b.clone(), None)
        .await
        .unwrap();
    let pb = p("/bbbbbbbb");
    until_kept(&tree, &kept(&fx, &[(&pa, "a", &a), (&pb, "b", &b)])).await;
}

#[tokio::test]
async fn a_shape_declared_after_the_first_write_is_never_overwritten() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let a = sleeper("a");
    let pa = ws.start(&user(), &user(), "a", a.clone(), None).await;
    until_kept(&tree, &kept(&fx, &[(&pa.unwrap().path, "a", &a)])).await;

    // A shape the tree does not fit: it is an array.
    let newer = serde_json::json!({ "type": "object" });
    let value = serde_json::json!({ "processes": [] });
    tree.declared_over(newer, value.clone());
    let tried = tree.published().len();
    ws.start(&user(), &user(), "b", sleeper("b"), None)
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
    let po = p("/old");
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[(&po, "old", &old)]));
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;

    ws.ids.script("new00000");
    ws.start(&user(), &user(), "new", new.clone(), None)
        .await
        .unwrap();
    let pn = p("/new00000");
    let attach = ws.attach(&user(), &po).await;
    assert!(failed(&attach), "{attach:?}");
    let run = ws.rerun(&user(), &po).await;
    assert!(failed(&run), "{run:?}");
    assert_eq!(tree.value(), Some(kept(&fx, &[(&po, "old", &old)])));

    tree.set_unreachable(false);
    watch.until(changed_to(&po, Status::Saved)).await;
    until_kept(&tree, &kept(&fx, &[(&pn, "new", &new), (&po, "old", &old)])).await;
    let attach = ws.attach(&user(), &po).await;
    assert!(
        matches!(attach, Err(Error::Refused(Refused::NotRunning))),
        "{attach:?}"
    );
}

#[tokio::test]
async fn an_end_before_the_read_removes_the_kept() {
    let fx = Fixture::new();
    let (old, keep) = (sleeper("old"), sleeper("keep"));
    let (w, below, pk) = (p("/w0000000"), p("/w0000000/old"), p("/keep"));
    let tree = FakeTree::holding(
        1,
        shape(),
        kept(
            &fx,
            &[(&pk, "keep", &keep), (&w, "w", &old), (&below, "old", &old)],
        ),
    );
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;

    // A start before the read, its path one the unread tree keeps.
    ws.ids.script("w0000000");
    ws.start(&user(), &user(), "new", sleeper("new"), None)
        .await
        .unwrap();
    ws.end(&user(), &w).await.unwrap();
    // Nothing is held below it, and the tree that might keep it is unread.
    let end = ws.end(&user(), &pk).await;
    assert!(failed(&end), "{end:?}");

    tree.set_unreachable(false);
    watch.until(changed_to(&pk, Status::Saved)).await;
    until_kept(&tree, &kept(&fx, &[(&pk, "keep", &keep)])).await;
    let attach = ws.attach(&user(), &below).await;
    assert!(
        matches!(attach, Err(Error::Refused(Refused::Unknown))),
        "{attach:?}"
    );
    assert!(!watch.changed().contains(&below), "{:?}", watch.events);
}

/// An end its holder was told of, cut short by the daemon stopping, is
/// finished by the next daemon: nothing kept for it comes back saved.
#[tokio::test]
async fn a_told_end_drops_what_is_kept() {
    let fx = Fixture::new();
    let (told, keep) = (Command::new("sleep").arg("1000"), sleeper("keep"));
    let daemon = fx.serve("told", &["sleep", "1000"], &[]);
    daemon.stop();
    fx.tell_ending(&fx.only_holder()).await;
    let (pt, pk) = (daemon.path.clone(), p("/keep"));
    let tree = FakeTree::holding(
        1,
        shape(),
        kept(&fx, &[(&pk, "keep", &keep), (&pt, "told", &told)]),
    );

    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    assert!(!watch.changed().contains(&pt), "{:?}", watch.events);
    let attach = ws.attach(&user(), &pt).await;
    assert!(
        matches!(attach, Err(Error::Refused(Refused::Unknown))),
        "{attach:?}"
    );
    until_kept(&tree, &kept(&fx, &[(&pk, "keep", &keep)])).await;
    assert_eq!(
        fx.scopes(),
        0,
        "an end its holder was told of was not finished"
    );
}

/// A start directly under `/` before the read runs, and is kept with what
/// the tree held once it is read.
#[tokio::test]
async fn a_start_before_the_read_runs() {
    let fx = Fixture::new();
    let (before, after) = (sleeper("before"), sleeper("after"));
    let pa = p("/a");
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[(&pa, "a", &before)]));
    tree.set_unreachable(true);
    let ws = fx.open_with(tree.clone()).await;

    ws.ids.script("b0000000");
    let started = ws
        .start(&user(), &user(), "b", after.clone(), None)
        .await
        .unwrap();
    assert_eq!(started.status, Status::Running);
    let pb = p("/b0000000");
    assert_eq!(started.path, pb);
    // A make runs too, and a rename fails until the read, since a sibling's
    // label may be in the tree alone.
    ws.ids.script("c0000000");
    let project = ws.project("godel").await;
    let renamed = ws.rename(&user(), &project, label("a")).await;
    assert!(failed(&renamed), "{renamed:?}");

    tree.set_unreachable(false);
    let shelf = Node::Project(Shelf {
        label: label("godel"),
        folder: root(&fx),
    });
    let record = |name: &str, command: &Command| {
        Node::Process(Record {
            label: label(name),
            command: command.clone(),
            kind: Kind::Plain,
            folder: root(&fx),
            identity: None,
            handing: false,
        })
    };
    let all = Kept::of([
        (pa.clone(), record("a", &before)),
        (pb.clone(), record("b", &after)),
        (project.clone(), shelf),
    ]);
    until_kept(&tree, &serde_json::to_value(all).unwrap()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    let shown: Vec<_> = watch
        .processes()
        .into_iter()
        .map(|p| (p.path, p.status))
        .collect();
    assert_eq!(shown, [(pa, Status::Saved), (pb, Status::Running)]);
}

/// A tree in a shape this build does not know gives no kind or folder, so
/// a found process that has exited is not run as something it may not be.
#[tokio::test]
async fn a_found_process_under_a_newer_tree_is_not_run() {
    let fx = Fixture::new();
    let first = FakeTree::new();
    let ws = fx.open_with(first).await;
    let project = ws.project("godel").await;
    let session = ws.session(&project, "s", sh("true")).await.path;
    let mut watch = Watch::open(&ws, &user(), &session).await;
    let exited = Status::Exited(workspaces::Code::Exit(0));
    watch.until(changed_to(&session, exited)).await;
    drop(watch);
    ws.stop().await;

    let newer = serde_json::json!({ "title": "a shape of a newer build" });
    let tree = FakeTree::holding(1, newer, serde_json::json!([]));
    let ws = fx.open_with(tree).await;
    let run = ws.rerun(&user(), &session).await;
    assert!(failed(&run), "{run:?}");
}

#[tokio::test]
async fn the_writer_sends_only_the_latest() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    tree.set_delay(Duration::from_millis(200));
    let ws = fx.open_with(tree.clone()).await;

    let names: Vec<String> = (0..50).map(|i| format!("p{i:02}")).collect();
    let me = user();
    let command = sleeper("many");
    let starts = names
        .iter()
        .map(|name| ws.start(&me, &me, name, command.clone(), None));
    let mut all = Vec::new();
    for (started, name) in futures::future::join_all(starts)
        .await
        .into_iter()
        .zip(&names)
    {
        all.push((started.unwrap().path, name.as_str()));
    }
    all.sort();
    let all: Vec<(&Path, &str, &Command)> = all.iter().map(|(p, n)| (p, *n, &command)).collect();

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
        published.len() < names.len(),
        "{} publishes for {} starts",
        published.len(),
        names.len()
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
    let [oldest, _, _] = older_shapes();
    let tree = FakeTree::holding(3, oldest, older);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    let po = p("/old");
    assert!(
        watch.events.iter().any(|e| matches!(e,
            Event::Changed(process) if process.path == po
                && process.label.as_str() == "old"
                && process.status == Status::Saved
                && process.command == old
                && process.kind == Kind::Plain
                && process.folder == fx.config.root)),
        "{:?}",
        watch.events
    );

    ws.ids.script("new00000");
    ws.start(&user(), &user(), "new", new.clone(), None)
        .await
        .unwrap();
    let pn = p("/new00000");
    assert_eq!(
        tree.value(),
        Some(kept(&fx, &[(&pn, "new", &new), (&po, "old", &old)]))
    );
}

/// A tree kept before nodes had labels is read with each one's last
/// segment as its label, and kept again in the shape of this build.
#[tokio::test]
async fn an_unlabelled_kept_shape_is_read_with_labels() {
    let fx = Fixture::new();
    let root = fx.config.root.as_path().to_string_lossy().into_owned();
    let work = fx.config.root.as_path().join("work");
    let older = serde_json::json!([
        { "path": "/godel-main", "command": { "argv": ["agent"], "env": [] },
          "kind": "Session", "folder": work },
        { "path": "/godel-main/board", "command": { "argv": ["board"], "env": [] },
          "kind": "Plain", "folder": root },
    ]);
    let [_, placed, _] = older_shapes();
    let tree = FakeTree::holding(2, placed, older);
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    let shown: Vec<_> = watch
        .processes()
        .into_iter()
        .map(|p| (p.path.to_string(), p.label.as_str().to_owned(), p.kind))
        .collect();
    assert_eq!(
        shown,
        [
            (
                "/godel-main".to_owned(),
                "godel-main".to_owned(),
                Kind::Session
            ),
            (
                "/godel-main/board".to_owned(),
                "board".to_owned(),
                Kind::Plain
            ),
        ]
    );

    // The next write keeps the labels, in this build's shape.
    ws.rename(&user(), &p("/godel-main/board"), label("the board"))
        .await
        .unwrap();
    let declared = tree.held().declared.clone().map(|(_, shape)| shape);
    assert_eq!(declared, Some(shape()));
    let value = tree.value().unwrap().to_string();
    assert!(
        value.contains("\"godel-main\"") && value.contains("the board"),
        "{value}"
    );
}

#[tokio::test]
async fn a_newer_kept_shape_is_never_overwritten() {
    let fx = Fixture::new();
    let newer = serde_json::json!({ "title": "the tree as a newer build keeps it" });
    let value = serde_json::json!({ "processes": [] });
    let tree = FakeTree::holding(9, newer, value.clone());
    let ws = fx.open_with(tree.clone()).await;

    let pa = ws.start(&user(), &user(), "a", sleeper("a"), None).await;
    let pa = pa.unwrap().path;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(tree.calls(), [Call::Latest]);
    // It stays unread: what a path it does not hold keeps is not known.
    let run = ws.rerun(&user(), &p("/b")).await;
    assert!(failed(&run), "{run:?}");
    ws.end(&user(), &pa).await.unwrap();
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
    let po = p("/old");
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[(&po, "old", &old)]));
    let ws = fx.open_with(tree.clone()).await;

    ws.ids.script("new00000");
    ws.start(&user(), &user(), "new", new.clone(), None)
        .await
        .unwrap();
    let pn = p("/new00000");
    assert_eq!(
        tree.value(),
        Some(kept(&fx, &[(&pn, "new", &new), (&po, "old", &old)]))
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
    let po = p("/old");
    let tree = FakeTree::holding(1, shape(), kept(&fx, &[(&po, "old", &old)]));
    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;

    kill(fx.old_holder_pid(&id));
    watch
        .until(|e| {
            matches!(e,
            Event::Changed(process) if process.path == po
                && process.status == Status::Saved
                && process.command == old)
        })
        .await;
    assert!(
        !watch.events.contains(&Event::Ended(po.clone())),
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
    assert_eq!(tree.value(), Some(kept(&fx, &[(&po, "old", &old)])));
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
    let project = ws.project("godel").await;
    let (pa, _, a) = session_held(&ws, &project, "a").await;
    let (pb, _, b) = start_held(&ws, &pa, "b").await;
    ws.stop().await;
    fx.restart_machine();
    assert!(
        gone(a).await && gone(b).await,
        "a process outlived the restart"
    );

    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    assert!(
        watch
            .events
            .iter()
            .any(|e| matches!(e, Event::Project(p) if p.path == project)),
        "{:?}",
        watch.events
    );
    for path in [pa, pb] {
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
