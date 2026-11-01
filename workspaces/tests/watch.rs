//! Watch has no gap; a watcher that falls behind is dropped.

mod support;

use support::*;
use workspaces::{Event, Status};

#[tokio::test]
async fn watch_has_no_gap() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let count = 24;
    ws.session(&p("/w"), sh("exec sleep 1000")).await;
    let starter = {
        let ws = ws.clone();
        tokio::spawn(async move {
            for i in 0..count {
                let path = p(&format!("/w/{i}"));
                ws.start(&user(), &path, sh("exec sleep 1000"), None)
                    .await
                    .unwrap();
            }
        })
    };
    ws.start(&user(), &p("/other"), sh("exec sleep 1000"), None)
        .await
        .unwrap();

    // A watch opened every few milliseconds while the starts run, so many
    // open as a start's change is made.
    let mut watches = Vec::new();
    while !starter.is_finished() {
        watches.push(Watch::open(&ws, &user(), &p("/w")).await);
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
    starter.await.unwrap();
    assert!(watches.len() > 20, "the watches did not race the starts");

    let expected: std::collections::BTreeSet<_> = (0..count)
        .map(|i| p(&format!("/w/{i}")))
        .chain([p("/w")])
        .collect();
    for watch in &mut watches {
        watch.until_live().await;
        while watch.changed().len() < expected.len() {
            watch.until(|_| true).await;
        }
        assert_eq!(watch.changed(), expected);
    }

    let watch = &mut watches[0];
    ws.end(&user(), &p("/w/0")).await.unwrap();
    watch.until(|e| *e == Event::Ended(p("/w/0"))).await;
}

#[tokio::test]
async fn slow_watcher_is_dropped() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/churn");
    let mut slow = ws.watch(&user(), &p("/")).await.unwrap();
    let mut pace = Watch::open(&ws, &user(), &p("/")).await;
    pace.until_live().await;

    // Each start and exit is a change; far more than a watch may fall
    // behind by, made while the slow watcher reads none.
    let starts = 1200;
    for _ in 0..starts {
        ws.start(&user(), &path, sh("true"), None).await.unwrap();
        pace.until(|e| {
            matches!(e,
            Event::Changed(process) if matches!(process.status, Status::Exited(_)))
        })
        .await;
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
