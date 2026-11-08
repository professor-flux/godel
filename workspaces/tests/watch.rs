//! Watch has no gap; a watcher that falls behind is dropped; a watch shows
//! the projects at or below its path.

mod support;

use support::*;
use workspaces::{Event, Project, Status};

#[tokio::test]
async fn watch_has_no_gap() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let count = 24;
    let project = ws.project("godel").await;
    let w = ws.session(&project, "w", sh("exec sleep 1000")).await.path;
    let starter = {
        let (ws, w) = (ws.clone(), w.clone());
        tokio::spawn(async move {
            let mut started = Vec::new();
            for i in 0..count {
                let name = i.to_string();
                let process = ws
                    .start(&user(), &w, &name, sh("exec sleep 1000"), None)
                    .await;
                started.push(process.unwrap().path);
            }
            started
        })
    };
    ws.start(&user(), &user(), "other", sh("exec sleep 1000"), None)
        .await
        .unwrap();

    // A watch opened every few milliseconds while the starts run, so many
    // open as a start's change is made.
    let mut watches = Vec::new();
    while !starter.is_finished() {
        watches.push(Watch::open(&ws, &user(), &w).await);
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
    let started = starter.await.unwrap();
    assert!(watches.len() > 20, "the watches did not race the starts");

    let expected: std::collections::BTreeSet<_> =
        started.iter().cloned().chain([w.clone()]).collect();
    for watch in &mut watches {
        watch.until_live().await;
        while watch.changed().len() < expected.len() {
            watch.until(|_| true).await;
        }
        assert_eq!(watch.changed(), expected);
    }

    let watch = &mut watches[0];
    ws.end(&user(), &started[0]).await.unwrap();
    watch
        .until(|e| *e == Event::Ended(started[0].clone()))
        .await;
}

#[tokio::test]
async fn slow_watcher_is_dropped() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let mut slow = ws.watch(&user(), &p("/")).await.unwrap();
    let mut pace = Watch::open(&ws, &user(), &p("/")).await;
    pace.until_live().await;

    // Each start and exit is a change; far more than a watch may fall
    // behind by, made while the slow watcher reads none.
    let exited = |e: &Event| {
        matches!(e,
        Event::Changed(process) if matches!(process.status, Status::Exited(_)))
    };
    let starts = 1200;
    let path = ws.start(&user(), &user(), "churn", sh("true"), None).await;
    let path = path.unwrap().path;
    pace.until(exited).await;
    for _ in 1..starts {
        ws.run(&user(), &path, Some(sh("true")), None)
            .await
            .unwrap();
        pace.until(exited).await;
    }

    let mut received = 0;
    let mut failed = None;
    let drained = tokio::time::timeout(WAIT, async {
        while let Some(event) = slow.next().await {
            match event {
                Ok(_) => received += 1,
                Err(e) => failed = Some(e),
            }
        }
    })
    .await;
    assert!(drained.is_ok(), "the slow watcher's stream never ended");
    assert!(received < 2 * starts, "the slow watcher got every change");
    assert!(
        failed.is_some(),
        "the slow watcher's stream ended with no failure"
    );
    assert!(
        pace.events.len() > 2 * starts,
        "the reading watcher was dropped"
    );
}

/// The projects a watch's events show, as each was last sent.
fn projects(events: &[Event]) -> Vec<Project> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Project(project) => Some(project.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn watch_reports_projects() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let godel = ws.project("godel").await;
    let other = ws.project("3b1b").await;
    let session = ws.session(&godel, "main", sh("exec sleep 1000")).await.path;

    // A watch at `/` shows each project before `Live`.
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch.until_live().await;
    let mut shown: Vec<_> = projects(&watch.events)
        .into_iter()
        .map(|project| (project.path, project.label.as_str().to_owned()))
        .collect();
    shown.sort();
    let mut expected = vec![
        (godel.clone(), "godel".to_owned()),
        (other, "3b1b".to_owned()),
    ];
    expected.sort();
    assert_eq!(shown, expected);
    assert!(watch.changed().contains(&session));

    // A make, a rename and an end of a project each show as they happen.
    let made = ws.make(&user(), label("new"), ws.root.clone()).await;
    let made = made.unwrap();
    let is_made = |label: &'static str| {
        let path = made.path.clone();
        move |e: &Event| matches!(e, Event::Project(p) if p.path == path && p.label.as_str() == label)
    };
    watch.until(is_made("new")).await;
    ws.rename(&user(), &made.path, label("renamed"))
        .await
        .unwrap();
    watch.until(is_made("renamed")).await;
    ws.end(&user(), &made.path).await.unwrap();
    watch.until(|e| *e == Event::Ended(made.path.clone())).await;
    let after = watch
        .events
        .iter()
        .rposition(|e| *e == Event::Live)
        .unwrap();
    let since: Vec<_> = projects(&watch.events[after..])
        .into_iter()
        .map(|project| (project.path, project.label.as_str().to_owned()))
        .collect();
    assert_eq!(
        since,
        [
            (made.path.clone(), "new".to_owned()),
            (made.path.clone(), "renamed".to_owned())
        ]
    );

    // A watch at a session in a project shows the session, not its project,
    // nor a change to it.
    let mut inside = Watch::open(&ws, &user(), &session).await;
    inside.until_live().await;
    ws.rename(&user(), &godel, label("godel 2")).await.unwrap();
    let below = ws
        .start(&user(), &session, "board", sh("exec sleep 1000"), None)
        .await;
    let below = below.unwrap().path;
    inside.until(changed_to(&below, Status::Running)).await;
    assert_eq!(projects(&inside.events), []);
    let paths = inside.changed();
    assert_eq!(paths, [session, below].into_iter().collect());
}
