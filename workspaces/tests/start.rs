//! One process per path, whether runs race for it, and one node per label
//! among siblings, whether makes or starts race for it.

mod support;

use support::*;
use workspaces::{Error, Event, Refused, Status};

#[tokio::test]
async fn concurrent_runs_give_one() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (path, holder, _) = start_held(&ws, &user(), "one").await;
    let mut watch = Watch::open(&ws, &user(), &path).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&path, Status::Saved)).await;

    // Runs of a saved process race for its path.
    let runs: Vec<_> = (0..16)
        .map(|_| {
            let ws = ws.clone();
            let path = path.clone();
            tokio::spawn(async move { ws.rerun(&user(), &path).await })
        })
        .collect();
    let mut ran = 0;
    for run in runs {
        match run.await.unwrap() {
            Ok(process) => {
                assert_eq!(process.status, Status::Running);
                ran += 1;
            }
            Err(Error::Refused(Refused::Exists)) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
    assert_eq!(ran, 1);
    assert_eq!(fx.scopes(), 1);
}

#[tokio::test]
async fn concurrent_same_label_starts_give_one() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    for parent in [user(), project] {
        let starts: Vec<_> = (0..16)
            .map(|_| {
                let (ws, parent) = (ws.clone(), parent.clone());
                tokio::spawn(async move { ws.start(&user(), &parent, "one", sh(HELD), None).await })
            })
            .collect();
        let mut started = Vec::new();
        for start in starts {
            match start.await.unwrap() {
                Ok(process) => started.push(process.path),
                Err(Error::Refused(Refused::Taken)) => {}
                Err(other) => panic!("{other:?}"),
            }
        }
        assert_eq!(started.len(), 1, "{started:?}");
        // Once it runs, the label is a sibling's.
        let again = ws.start(&user(), &parent, "one", sh(HELD), None).await;
        assert_eq!(again, Err(Error::Refused(Refused::Taken)));
    }
    assert_eq!(fx.scopes(), 2);
}

#[tokio::test]
async fn concurrent_same_label_makes_give_one() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let makes: Vec<_> = (0..16)
        .map(|_| {
            let ws = ws.clone();
            tokio::spawn(async move { ws.make(&user(), label("godel"), ws.root.clone()).await })
        })
        .collect();
    let mut made = 0;
    for make in makes {
        match make.await.unwrap() {
            Ok(_) => made += 1,
            Err(Error::Refused(Refused::Taken)) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
    assert_eq!(made, 1);
    // A plain process directly under `/` is `/`'s child too.
    let plain = ws.start(&user(), &user(), "godel", sh(HELD), None).await;
    assert_eq!(plain, Err(Error::Refused(Refused::Taken)));
}

#[tokio::test]
async fn a_made_path_is_drawn() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    ws.ids.script("project1");
    let project = ws.project("godel").await;
    assert_eq!(project, p("/project1"));

    // A draw that gives a path a node has is drawn again.
    ws.ids.script("process1");
    let first = ws.start(&user(), &project, "board", sh(HELD), None).await;
    assert_eq!(first.unwrap().path, p("/project1/process1"));
    ws.ids.script("process1");
    ws.ids.script("process2");
    let draws = ws.ids.draws();
    let second = ws.start(&user(), &project, "other", sh(HELD), None).await;
    assert_eq!(second.unwrap().path, p("/project1/process2"));
    assert_eq!(ws.ids.draws(), draws + 2);
    ws.ids.script("project1");
    ws.ids.script("project2");
    let made = ws.make(&user(), label("3b1b"), ws.root.clone()).await;
    assert_eq!(made.unwrap().path, p("/project2"));

    // A random draw is eight of the alphabet.
    let drawn = ws.start(&user(), &user(), "global", sh(HELD), None).await;
    let drawn = drawn.unwrap().path;
    let id = drawn.segments()[0].as_str();
    assert_eq!(drawn.segments().len(), 1);
    assert_eq!(id.len(), 8);
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    );
}

#[tokio::test]
async fn a_rename_keeps_the_path() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let project = ws.project("godel").await;
    let session = ws
        .session(
            &project,
            "main",
            sh("echo before; read x; echo after $x; exec sleep 1000"),
        )
        .await;
    let path = session.path.clone();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text("before").await;
    let mut watch = Watch::open(&ws, &user(), &project).await;
    watch.until_live().await;

    ws.rename(&user(), &path, label("godel-main"))
        .await
        .unwrap();
    watch
        .until(|e| matches!(e, Event::Changed(p) if p.path == path && p.label.as_str() == "godel-main"))
        .await;
    ws.rename(&user(), &project, label("godel 2"))
        .await
        .unwrap();
    watch
        .until(|e| matches!(e, Event::Project(p) if p.path == project && p.label.as_str() == "godel 2"))
        .await;

    // The same process runs on, and the same viewer still reads it.
    ws.send(&user(), &path, b"x\n").await.unwrap();
    view.until_text("after x").await;
    let mut now = Watch::open(&ws, &user(), &path).await;
    now.until_live().await;
    let shown = now.processes();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].path, path);
    assert_eq!(shown[0].status, Status::Running);
    assert_eq!(shown[0].label.as_str(), "godel-main");
    assert_eq!(shown[0].command, session.command);

    // What is kept carries the labels.
    let kept = tree.value().unwrap();
    assert!(kept.to_string().contains("godel-main"), "{kept}");
    assert!(kept.to_string().contains("godel 2"), "{kept}");
}

#[tokio::test]
async fn a_rename_to_a_siblings_label_is_taken() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    let main = ws.session(&project, "main", sh(HELD)).await.path;
    let mux = ws.session(&project, "mux", sh(HELD)).await.path;
    let elsewhere = ws.project("3b1b").await;
    let renamed = ws.rename(&user(), &mux, label("main")).await;
    assert_eq!(renamed, Err(Error::Refused(Refused::Taken)));
    // A label is a sibling's only among siblings, and its own is no other's.
    ws.rename(&user(), &main, label("main")).await.unwrap();
    ws.session(&elsewhere, "main", sh(HELD)).await;
    let renamed = ws.rename(&user(), &elsewhere, label("godel")).await;
    assert_eq!(renamed, Err(Error::Refused(Refused::Taken)));
}

#[tokio::test]
async fn run_takes_a_new_command() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = ws.start(&user(), &user(), "x", sh("echo one"), None).await;
    let path = path.unwrap().path;
    View::attach(&ws, &user(), &path).await.to_end().await;

    let ran = ws
        .run(&user(), &path, Some(sh("echo two")), None)
        .await
        .unwrap();
    assert_eq!(ran.command, sh("echo two"));
    let view = View::attach(&ws, &user(), &path).await;
    view.to_end().await;
    assert!(view.contents().contains("two"), "{}", view.contents());

    // The command given is kept: a run without one runs it again.
    let again = ws.rerun(&user(), &path).await.unwrap();
    assert_eq!(again.command, sh("echo two"));
    assert_eq!(again.label.as_str(), "x");
}

#[tokio::test]
async fn a_draw_that_never_gives_a_new_id_fails() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    ws.ids.script("taken000");
    ws.project("godel").await;
    for _ in 0..16 {
        ws.ids.script("taken000");
    }
    let made = ws.make(&user(), label("3b1b"), ws.root.clone()).await;
    assert!(matches!(made, Err(Error::Failed(_))), "{made:?}");
    // The next draw is random again, and gives a new id.
    ws.make(&user(), label("3b1b"), ws.root.clone())
        .await
        .unwrap();
}
