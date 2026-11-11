//! The daemon's guards, against a real socket and an in-memory store.

mod support;

use std::time::Duration;

use mux::View;
use serde_json::{Map, Value, json};
use support::{Memory, client, start};
use wire::{Fault, Kind};
use wire_rpc_socket::{Error, Stream};

fn params(v: Value) -> Map<String, Value> {
    v.as_object().expect("an object").clone()
}

/// The tabs of an answered view.
fn tabs(answer: &Value) -> Vec<String> {
    let view: View = serde_json::from_value(answer.clone()).expect("a view");
    view.paths().into_iter().map(ToString::to_string).collect()
}

/// The next stream item as tabs.
async fn next_tabs(stream: &mut Stream) -> Option<Vec<String>> {
    let item = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("in time")?;
    Some(tabs(&item.expect("an item")))
}

/// Whether nothing arrives for a while.
async fn quiet(stream: &mut Stream) -> bool {
    tokio::time::timeout(Duration::from_millis(150), stream.next())
        .await
        .is_err()
}

#[tokio::test]
async fn views_survive_a_restart() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    c.call("open", params(json!({"name": "main", "tab": "/a"})))
        .await
        .expect("opens");
    drop(c);
    drop(served);

    let served = start(&memory);
    let mut c = client(&served, "/").await;
    let view = c
        .call("view", params(json!({"name": "main"})))
        .await
        .expect("views");
    assert_eq!(tabs(&view), ["/a"]);
}

#[tokio::test]
async fn the_topic_holds_the_view_after_each_call() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    let arrangement = json!({
        "tiled": {"Pane": "/b/x"},
        "floating": [{"path": "/b/f", "row": 1, "col": 2, "rows": 3, "cols": 4}],
        "hidden": ["/b/h"],
    });
    for (method, tab, more) in [
        ("open", "/a", json!({})),
        ("open", "/b", json!({})),
        ("arrange", "/b", json!({"arrangement": arrangement})),
        ("close", "/a", json!({})),
    ] {
        let mut call = params(json!({"name": "main", "tab": tab}));
        call.extend(params(more));
        let answer = c.call(method, call).await.expect("answers");
        let (name, saved) = memory.last_save().expect("saved");
        assert_eq!(name.as_str(), "main");
        let saved = serde_json::to_value(saved).expect("json");
        assert_eq!(saved, answer);
        if method == "arrange" {
            // The arrangement sent is what the answer and the saved value hold.
            for value in [&answer, &saved] {
                let held = value["tabs"]
                    .as_array()
                    .and_then(|tabs| tabs.iter().find(|t| t["path"] == tab))
                    .map(|t| t["arrangement"].clone());
                assert_eq!(held, Some(arrangement.clone()));
            }
        }
    }
}

#[tokio::test]
async fn a_call_that_changes_nothing_saves_and_sends_nothing() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    let open = || params(json!({"name": "main", "tab": "/a"}));
    c.call("open", open()).await.expect("opens");
    let mut watcher = client(&served, "/")
        .await
        .stream("watch", params(json!({"name": "main"})))
        .await
        .expect("watches");
    assert_eq!(next_tabs(&mut watcher).await.expect("first"), ["/a"]);

    let again = c.call("open", open()).await.expect("opens again");
    assert_eq!(tabs(&again), ["/a"]);
    assert_eq!(memory.saves(), 1, "an open of a tab in the view saved");
    assert!(quiet(&mut watcher).await, "a watcher saw no change");
}

/// A `view` or a `watch` of a name never saved answers no tabs and saves
/// nothing.
#[tokio::test]
async fn a_view_of_a_name_never_saved_saves_nothing() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    let answer = c
        .call("view", params(json!({"name": "main"})))
        .await
        .expect("views");
    assert!(tabs(&answer).is_empty(), "{answer}");
    let mut watcher = client(&served, "/")
        .await
        .stream("watch", params(json!({"name": "other"})))
        .await
        .expect("watches");
    assert_eq!(
        next_tabs(&mut watcher).await.expect("first"),
        Vec::<String>::new()
    );
    // Again, now answered from the view the daemon holds.
    for name in ["main", "other"] {
        let answer = c
            .call("view", params(json!({"name": name})))
            .await
            .expect("views");
        assert!(tabs(&answer).is_empty(), "{answer}");
        let mut again = client(&served, "/")
            .await
            .stream("watch", params(json!({"name": name})))
            .await
            .expect("watches");
        let first = next_tabs(&mut again).await.expect("first");
        assert!(first.is_empty(), "{first:?}");
    }
    assert_eq!(memory.saves(), 0, "a view or a watch saved");
}

/// A `view` or a `watch` of a saved name, loaded by a daemon started again
/// and then answered from the view it holds, saves nothing.
#[tokio::test]
async fn a_view_of_a_saved_name_saves_nothing() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    for name in ["main", "other"] {
        c.call("open", params(json!({"name": name, "tab": "/a"})))
            .await
            .expect("opens");
    }
    drop(c);
    drop(served);

    // `view` loads `main` and `watch` loads `other`; then each is answered
    // from the view the daemon holds.
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    for (first, second) in [("main", "other"), ("other", "main")] {
        let answer = c
            .call("view", params(json!({"name": first})))
            .await
            .expect("views");
        assert_eq!(tabs(&answer), ["/a"]);
        let mut watcher = client(&served, "/")
            .await
            .stream("watch", params(json!({"name": second})))
            .await
            .expect("watches");
        assert_eq!(next_tabs(&mut watcher).await.expect("first"), ["/a"]);
    }
    assert_eq!(memory.saves(), 2, "a view or a watch saved");
}

#[tokio::test]
async fn a_failed_save_changes_nothing() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    c.call("open", params(json!({"name": "main", "tab": "/a"})))
        .await
        .expect("opens");
    let mut watcher = client(&served, "/")
        .await
        .stream("watch", params(json!({"name": "main"})))
        .await
        .expect("watches");
    assert_eq!(next_tabs(&mut watcher).await.expect("first"), ["/a"]);

    memory.fail(true);
    let failed = c
        .call("open", params(json!({"name": "main", "tab": "/b"})))
        .await;
    assert!(
        matches!(failed, Err(Error::Fault(Fault::Failed(_)))),
        "{failed:?}"
    );
    assert!(quiet(&mut watcher).await, "a watcher saw the failed change");
    memory.fail(false);
    let view = c
        .call("view", params(json!({"name": "main"})))
        .await
        .expect("views");
    assert_eq!(tabs(&view), ["/a"]);
}

#[tokio::test]
async fn a_failed_load_answers_failed_then_loads_again() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    memory.fail(true);
    let failed = c.call("view", params(json!({"name": "main"}))).await;
    assert!(
        matches!(failed, Err(Error::Fault(Fault::Failed(_)))),
        "{failed:?}"
    );
    memory.fail(false);
    let view = c
        .call("view", params(json!({"name": "main"})))
        .await
        .expect("views");
    assert!(tabs(&view).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_opens_all_land() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut calls = Vec::new();
    for i in 0..20 {
        let mut c = client(&served, "/").await;
        calls.push(tokio::spawn(async move {
            let tab = format!("/w{i}");
            c.call("open", params(json!({"name": "main", "tab": tab})))
                .await
                .expect("opens");
        }));
    }
    for call in calls {
        call.await.expect("joins");
    }
    let view = client(&served, "/")
        .await
        .call("view", params(json!({"name": "main"})))
        .await
        .expect("views");
    let mut got = tabs(&view);
    got.sort();
    let mut want: Vec<_> = (0..20).map(|i| format!("/w{i}")).collect();
    want.sort();
    assert_eq!(got, want);
}

#[tokio::test]
async fn watch_sees_every_change() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut watcher = client(&served, "/")
        .await
        .stream("watch", params(json!({"name": "main"})))
        .await
        .expect("watches");
    let mut c = client(&served, "/").await;
    for tab in ["/a", "/b"] {
        c.call("open", params(json!({"name": "main", "tab": tab})))
            .await
            .expect("opens");
    }
    assert!(next_tabs(&mut watcher).await.expect("first").is_empty());
    assert_eq!(next_tabs(&mut watcher).await.expect("second"), ["/a"]);
    assert_eq!(next_tabs(&mut watcher).await.expect("third"), ["/a", "/b"]);
}

#[tokio::test]
async fn slow_watcher_is_dropped() {
    let memory = Memory::default();
    let served = start(&memory);
    // Tabs so long that a few unread views fill the socket, so the stream
    // stops taking views from its channel.
    let mut c = client(&served, "/").await;
    for big in ["a", "b"] {
        let tab = format!("/{}", big.repeat(1_000_000));
        c.call("open", params(json!({"name": "main", "tab": tab})))
            .await
            .expect("opens");
    }
    let mut watcher = client(&served, "/")
        .await
        .stream("watch", params(json!({"name": "main"})))
        .await
        .expect("watches");
    for i in 0..64 {
        let method = if i % 2 == 0 { "open" } else { "close" };
        c.call(method, params(json!({"name": "main", "tab": "/s"})))
            .await
            .expect("answers");
    }
    let mut seen = Vec::new();
    while let Some(tabs) = next_tabs(&mut watcher).await {
        seen.push(tabs.len());
        assert!(seen.len() <= 20, "the stream did not end");
    }
    // Each view differs from the one before by the one change.
    for (i, len) in seen.iter().enumerate() {
        assert_eq!(*len, 2 + i % 2, "a view was skipped at {i}");
    }
}

#[tokio::test]
async fn answers_are_seen_by_the_caller() {
    let memory = Memory::default();
    let served = start(&memory);
    client(&served, "/")
        .await
        .call("open", params(json!({"name": "main", "tab": "/y"})))
        .await
        .expect("opens");
    let mut watcher = client(&served, "/x/agent")
        .await
        .stream("watch", params(json!({"name": "main"})))
        .await
        .expect("watches");
    let answer = client(&served, "/x/agent")
        .await
        .call("open", params(json!({"name": "main", "tab": "/x/agent"})))
        .await
        .expect("opens");
    assert_eq!(tabs(&answer), ["/x/agent"]);
    assert!(next_tabs(&mut watcher).await.expect("first").is_empty());
    assert_eq!(next_tabs(&mut watcher).await.expect("second"), ["/x/agent"]);
}

#[tokio::test]
async fn a_refusal_is_named_and_changes_nothing() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/x/agent").await;
    let refused = c
        .call("open", params(json!({"name": "main", "tab": "/y"})))
        .await;
    match refused {
        Err(Error::Fault(Fault::Refused { name, .. })) => assert_eq!(name, "OutOfReach"),
        other => panic!("{other:?}"),
    }
    assert!(memory.last_save().is_none());
}

#[tokio::test]
async fn a_bad_name_is_bad_params() {
    let memory = Memory::default();
    let served = start(&memory);
    let mut c = client(&served, "/").await;
    let bad = c.call("view", params(json!({"name": "a/b"}))).await;
    assert!(
        matches!(bad, Err(Error::Fault(Fault::Malformed(Kind::BadParams, _)))),
        "{bad:?}"
    );
}
