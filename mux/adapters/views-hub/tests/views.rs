//! `HubViews` against a stand-in hub.

mod support;

use std::time::Duration;

use mux::{Change, Failed, Kept, Name, View, Views, apply};
use mux_views_hub::HubViews;
use serde_json::json;
use support::hub::{BUILD, Hub};
use wire::{Build, Path};

fn name(text: &str) -> Name {
    Name::new(text).expect("a segment")
}

fn views(hub: &Hub) -> HubViews {
    HubViews::new(hub.socket.clone(), Build(BUILD.into()))
}

fn opened(tabs: &[&str]) -> View {
    let mut view = View::empty();
    for tab in tabs {
        let tab = Path::parse(tab).expect("a path");
        view = apply(&view, &Path::root(), &Change::Open(tab)).expect("opens");
    }
    view
}

#[tokio::test]
async fn load_after_save_gives_the_view() {
    let hub = Hub::start();
    let views = views(&hub);
    let view = opened(&["/a", "/b"]);
    views.save(&name("x"), &view).await.expect("saves");
    assert_eq!(views.load(&name("x")).await, Ok(Kept::Found(view)));
}

#[tokio::test]
async fn a_view_never_saved_is_empty() {
    let hub = Hub::start();
    assert_eq!(views(&hub).load(&name("x")).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn a_saved_view_with_a_repeated_tab_is_empty() {
    let hub = Hub::start();
    let views = views(&hub);
    views.save(&name("x"), &View::empty()).await.expect("saves");
    hub.publish("/mux-x", json!({"tabs": ["/a", "/a"]}));
    assert_eq!(views.load(&name("x")).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn an_unknown_shape_is_empty() {
    // Passes on the entry's version, not on its shape.
    let hub = Hub::start();
    let views = views(&hub);
    views
        .save(&name("x"), &opened(&["/a"]))
        .await
        .expect("saves");
    hub.declare_newer("/mux-x");
    hub.publish("/mux-x", json!({"tabs": ["/a"]}));
    assert_eq!(views.load(&name("x")).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn a_lost_hub_fails_then_reconnects() {
    let mut hub = Hub::start();
    let views = views(&hub);
    let view = opened(&["/a"]);
    views.save(&name("x"), &view).await.expect("saves");
    hub.stop();
    let lost = tokio::time::timeout(Duration::from_secs(2), views.load(&name("x")))
        .await
        .expect("answers within 2 s");
    assert!(matches!(lost, Err(Failed(_))), "{lost:?}");
    hub.restart();
    assert_eq!(views.load(&name("x")).await, Ok(Kept::Found(view)));
}

#[tokio::test]
async fn a_silent_hub_fails_then_reconnects() {
    let hub = Hub::start();
    let views = views(&hub);
    let view = opened(&["/a"]);
    views.save(&name("x"), &view).await.expect("saves");
    hub.hang(true);
    let silent = tokio::time::timeout(Duration::from_secs(3), views.load(&name("x")))
        .await
        .expect("answers within 3 s");
    assert!(matches!(silent, Err(Failed(_))), "{silent:?}");
    hub.hang(false);
    assert_eq!(views.load(&name("x")).await, Ok(Kept::Found(view)));

    // Calls on other views waiting behind a silent one fail within the same
    // bound, their wait for the connection included.
    hub.hang(true);
    let (nx, ny) = (name("x"), name("y"));
    let both = async { tokio::join!(views.load(&nx), views.load(&ny)) };
    let (x, y) = tokio::time::timeout(Duration::from_millis(3000), both)
        .await
        .expect("both answer within 3 s");
    assert!(matches!(x, Err(Failed(_))), "{x:?}");
    assert!(matches!(y, Err(Failed(_))), "{y:?}");
}
