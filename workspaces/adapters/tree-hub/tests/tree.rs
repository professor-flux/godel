//! The `tree` port as the hub fills it, against a stand-in hub.

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{BUILD, Hub, Wedged};
use wire::Build;
use workspaces::ports::{Entry, Published, Reached, Tree};
use workspaces_tree_hub::{AGAIN, HubTree};

const WITHIN: Duration = Duration::from_secs(3);

/// Past which a call that should have given up has hung.
const HUNG: Duration = Duration::from_secs(10);

fn tree(hub: &Hub) -> HubTree {
    at(&hub.socket)
}

fn at(socket: &Path) -> HubTree {
    HubTree::new(socket.to_owned(), Build(BUILD.into()))
}

fn shape() -> Value {
    workspaces::kept::shape()
}

fn kept() -> Value {
    json!([{"path": "/a", "command": {"argv": ["sh"], "env": []}}])
}

/// Each of the port's calls on `tree`, within `within`, is `Unreachable`,
/// and none hangs.
async fn every_call_is_unreachable(tree: &HubTree, within: Duration) {
    let calls = async {
        assert_eq!(tree.latest(within).await, Reached::Unreachable);
        assert_eq!(tree.declare(&shape(), within).await, Reached::Unreachable);
        assert_eq!(tree.publish(&kept(), within).await, Reached::Unreachable);
    };
    tokio::time::timeout(HUNG, calls)
        .await
        .expect("a call hung past its deadline");
}

/// `answers` on `tree` has not resolved after a few of its tries.
async fn never_answers(tree: &HubTree) {
    let answered = tokio::time::timeout(AGAIN * 3, tree.answers()).await;
    assert!(answered.is_err(), "answered a hub it cannot reach");
}

#[tokio::test]
async fn a_tree_is_read_as_it_was_kept() {
    let hub = Hub::start();
    let tree = tree(&hub);
    assert_eq!(tree.declare(&shape(), WITHIN).await, Reached::Yes(1));
    let taken = Reached::Yes(Published::Taken);
    assert_eq!(tree.publish(&kept(), WITHIN).await, taken);
    let read = tree.latest(WITHIN).await;
    let expected = Entry {
        version: 1,
        shape: shape(),
        value: kept(),
    };
    assert_eq!(read, Reached::Yes(Some(expected)));
}

#[tokio::test]
async fn a_topic_never_declared_reads_none() {
    let hub = Hub::start();
    assert_eq!(tree(&hub).latest(WITHIN).await, Reached::Yes(None));
}

#[tokio::test]
async fn a_declared_topic_with_no_entry_reads_none() {
    let hub = Hub::start();
    let tree = tree(&hub);
    assert_eq!(tree.declare(&shape(), WITHIN).await, Reached::Yes(1));
    assert_eq!(tree.latest(WITHIN).await, Reached::Yes(None));
}

#[tokio::test]
async fn a_failed_read_is_unreachable_not_none() {
    for method in ["latest", "schema"] {
        let hub = Hub::start();
        let tree = tree(&hub);
        tree.declare(&shape(), WITHIN).await;
        tree.publish(&kept(), WITHIN).await;
        hub.fail(method);
        assert_eq!(tree.latest(WITHIN).await, Reached::Unreachable, "{method}");
    }
}

#[tokio::test]
async fn a_refused_read_is_unreachable_not_none() {
    for method in ["latest", "schema"] {
        let hub = Hub::start();
        let tree = tree(&hub);
        tree.declare(&shape(), WITHIN).await;
        tree.publish(&kept(), WITHIN).await;
        hub.refuse(method);
        assert_eq!(tree.latest(WITHIN).await, Reached::Unreachable, "{method}");
    }
}

#[tokio::test]
async fn the_kept_topic_is_a_state() {
    let hub = Hub::start();
    tree(&hub).declare(&shape(), WITHIN).await;
    let declared = hub.declared("/:workspaces", 1);
    assert_eq!(declared, json!({"kind": "State", "shape": shape()}));
}

#[tokio::test]
async fn an_entry_reads_with_the_shape_it_was_written_under() {
    let hub = Hub::start();
    let tree = tree(&hub);
    let older = json!({"type": "array"});
    assert_eq!(tree.declare(&older, WITHIN).await, Reached::Yes(1));
    let taken = Reached::Yes(Published::Taken);
    assert_eq!(tree.publish(&kept(), WITHIN).await, taken);
    assert_eq!(tree.declare(&older, WITHIN).await, Reached::Yes(1));
    assert_eq!(tree.declare(&shape(), WITHIN).await, Reached::Yes(2));
    let Reached::Yes(Some(entry)) = tree.latest(WITHIN).await else {
        panic!("the entry is read");
    };
    assert_eq!((entry.version, entry.shape), (1, older));
}

#[tokio::test]
async fn every_call_is_the_users_on_the_kept_topic() {
    let hub = Hub::start();
    let tree = tree(&hub);
    tree.declare(&shape(), WITHIN).await;
    tree.publish(&kept(), WITHIN).await;
    tree.latest(WITHIN).await;
    let calls = hub.calls();
    let methods: Vec<&str> = calls.iter().map(|(m, _, _)| m.as_str()).collect();
    assert_eq!(methods, ["declare", "publish", "latest", "schema"]);
    for (method, caller, topic) in &calls {
        let made = (caller.as_str(), topic.as_str());
        assert_eq!(made, ("/", "/:workspaces"), "{method}");
    }
}

#[tokio::test]
async fn a_failed_or_refused_write_is_unreachable() {
    for method in ["declare", "publish"] {
        for refused in [false, true] {
            let hub = Hub::start();
            let tree = tree(&hub);
            tree.declare(&shape(), WITHIN).await;
            match refused {
                true => hub.refuse(method),
                false => hub.fail(method),
            }
            let answer = match method {
                "declare" => matches!(tree.declare(&shape(), WITHIN).await, Reached::Unreachable),
                _ => matches!(tree.publish(&kept(), WITHIN).await, Reached::Unreachable),
            };
            assert!(answer, "{method}, refused: {refused}");
        }
    }
}

#[tokio::test]
async fn a_publish_to_an_undeclared_topic_says_so() {
    let hub = Hub::start();
    let answer = tree(&hub).publish(&kept(), WITHIN).await;
    assert_eq!(answer, Reached::Yes(Published::Undeclared));
}

#[tokio::test]
async fn a_silent_hub_is_unreachable_within_the_deadline() {
    let hub = Hub::start();
    hub.hang(true);
    let within = Duration::from_millis(200);
    let began = Instant::now();
    every_call_is_unreachable(&tree(&hub), within).await;
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "{:?}",
        began.elapsed()
    );
}

#[tokio::test]
async fn a_wedged_hub_is_unreachable_within_the_deadline() {
    let hub = Wedged::start();
    let tree = at(&hub.socket);
    let within = Duration::from_millis(200);
    let began = Instant::now();
    every_call_is_unreachable(&tree, within).await;
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "{:?}",
        began.elapsed()
    );
    never_answers(&tree).await;
}

#[tokio::test]
async fn a_hub_of_another_build_is_unreachable() {
    let hub = Hub::start_as("test-2");
    let tree = tree(&hub);
    every_call_is_unreachable(&tree, WITHIN).await;
    never_answers(&tree).await;
}

#[tokio::test]
async fn answers_waits_before_it_tries() {
    let hub = Hub::start();
    let began = Instant::now();
    tokio::time::timeout(HUNG, tree(&hub).answers())
        .await
        .expect("answers a hub that answers");
    assert!(began.elapsed() >= AGAIN, "{:?}", began.elapsed());
}

#[tokio::test]
async fn answers_gives_up_on_a_try_that_hangs() {
    let mut hub = Hub::start();
    hub.stop();
    // What takes the connection never answers it, and outlives the socket's
    // being replaced, so only a bound on the try ends the wait.
    let wedged = std::os::unix::net::UnixListener::bind(&hub.socket).expect("binds");
    let waiting = tokio::spawn({
        let tree = tree(&hub);
        async move { tree.answers().await }
    });
    tokio::time::sleep(AGAIN * 2).await;
    hub.restart();
    tokio::time::timeout(AGAIN * 3, waiting)
        .await
        .expect("answers the hub that took over")
        .expect("the wait ran");
    drop(wedged);
}

#[tokio::test]
async fn answers_once_a_stopped_hub_is_back() {
    let mut hub = Hub::start();
    let tree = tree(&hub);
    tree.declare(&shape(), WITHIN).await;
    tree.publish(&kept(), WITHIN).await;
    hub.stop();
    assert_eq!(tree.latest(WITHIN).await, Reached::Unreachable);

    let waiting = tokio::spawn({
        let tree = tree.clone();
        async move { tree.answers().await }
    });
    tokio::time::sleep(AGAIN * 3).await;
    assert!(!waiting.is_finished(), "answered while the hub was down");

    hub.restart();
    tokio::time::timeout(AGAIN * 3, waiting)
        .await
        .expect("answers once the hub is back")
        .expect("the wait ran");
    let Reached::Yes(Some(entry)) = tree.latest(WITHIN).await else {
        panic!("the tree is read again");
    };
    assert_eq!(entry.value, kept());
}
