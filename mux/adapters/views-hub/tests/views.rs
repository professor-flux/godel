//! `HubViews` against a stand-in hub.

mod support;

use std::time::Duration;

use mux::{Arrangement, Change, Failed, Float, Kept, Name, Split, View, Views, Weight, apply};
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

/// Loads the view `x`, and checks that the load wrote nothing: no call but
/// `latest` and `schema`.
async fn load(views: &HubViews, hub: &Hub) -> Result<Kept, Failed> {
    let written = hub.writes();
    let kept = views.load(&name("x")).await;
    assert_eq!(hub.writes(), written, "a load wrote");
    kept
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
    assert_eq!(load(&views, &hub).await, Ok(Kept::Found(view)));
}

/// A load only reads: it declares no topic, and no new version of one, so a
/// view asked for by a name never saved leaves the hub as it was.
#[tokio::test]
async fn a_load_declares_nothing() {
    let hub = Hub::start();
    let views = views(&hub);
    assert_eq!(load(&views, &hub).await, Ok(Kept::Empty));
    assert_eq!((hub.declares(), hub.versions("/:mux-x")), (0, 0));
    let view = opened(&["/a"]);
    views.save(&name("x"), &view).await.expect("saves");
    assert_eq!(hub.versions("/:mux-x"), 1);
    hub.declare_newer("/:mux-x");
    let declared = hub.declares();
    assert_eq!(load(&views, &hub).await, Ok(Kept::Found(view)));
    assert_eq!((hub.declares(), hub.versions("/:mux-x")), (declared, 2));
}

/// A topic removed between the two reads of a load, so its entry's version
/// answers `Undeclared`, is a view never saved.
#[tokio::test]
async fn a_topic_removed_during_a_load_is_empty() {
    let hub = Hub::start();
    let views = views(&hub);
    views
        .save(&name("x"), &opened(&["/a"]))
        .await
        .expect("saves");
    hub.refuse("schema", "Undeclared");
    assert_eq!(load(&views, &hub).await, Ok(Kept::Empty));
    assert_eq!(hub.declares(), 1, "the load declared");
}

/// Only `Undeclared` reads as nothing kept; any other refusal, of either
/// read, fails the load, which declares nothing.
#[tokio::test]
async fn another_refusal_fails_a_load() {
    let hub = Hub::start();
    let store = views(&hub);
    hub.refuse("latest", "OutOfReach");
    let refused = load(&store, &hub).await;
    assert!(matches!(refused, Err(Failed(_))), "{refused:?}");
    assert_eq!(hub.declares(), 0, "the load declared");

    let hub = Hub::start();
    let store = views(&hub);
    store
        .save(&name("x"), &opened(&["/a"]))
        .await
        .expect("saves");
    hub.refuse("schema", "OutOfReach");
    let refused = load(&store, &hub).await;
    assert!(matches!(refused, Err(Failed(_))), "{refused:?}");
    assert_eq!(hub.declares(), 1, "the load declared");
}

/// A topic declared but never published to, as a save whose publish failed
/// leaves it, is a view never saved.
#[tokio::test]
async fn a_declared_topic_with_no_entry_is_empty() {
    let hub = Hub::start();
    let views = views(&hub);
    hub.refuse("publish", "OutOfReach");
    assert!(views.save(&name("x"), &opened(&["/a"])).await.is_err());
    assert_eq!(hub.versions("/:mux-x"), 1);
    assert_eq!(load(&views, &hub).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn a_view_never_saved_is_empty() {
    let hub = Hub::start();
    assert_eq!(load(&views(&hub), &hub).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn a_saved_view_with_a_repeated_tab_is_empty() {
    let hub = Hub::start();
    let views = views(&hub);
    views.save(&name("x"), &View::empty()).await.expect("saves");
    hub.publish(
        "/:mux-x",
        json!({"tabs": [{"path": "/a", "arrangement": null}, {"path": "/a", "arrangement": null}]}),
    );
    assert_eq!(load(&views, &hub).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn an_unknown_shape_is_empty() {
    // Rejected by its version's schema; its value would not decode either.
    let hub = Hub::start();
    let views = views(&hub);
    views
        .save(&name("x"), &opened(&["/a"]))
        .await
        .expect("saves");
    hub.declare_newer("/:mux-x");
    hub.publish("/:mux-x", json!({"tabs": ["/a"]}));
    assert_eq!(load(&views, &hub).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn an_arranged_view_survives_a_save() {
    let hub = Hub::start();
    let views = views(&hub);
    let pane = |text| Split::Pane(Path::parse(text).expect("a path"));
    let arrangement = Arrangement {
        tiled: Some(Split::Across(vec![
            (Weight::MIN, pane("/a/x")),
            (Weight::MIN, pane("/a/y")),
        ])),
        floating: vec![Float {
            path: Path::parse("/a/f").expect("a path"),
            row: 1,
            col: 2,
            rows: Weight::MIN,
            cols: Weight::MIN,
        }],
        hidden: vec![Path::parse("/a/h").expect("a path")],
    };
    let tab = Path::parse("/a").expect("a path");
    let view = apply(
        &opened(&["/a"]),
        &Path::root(),
        &Change::Arrange(tab, Some(arrangement)),
    )
    .expect("arranges");
    views.save(&name("x"), &view).await.expect("saves");
    assert_eq!(load(&views, &hub).await, Ok(Kept::Found(view)));
}

#[tokio::test]
async fn an_old_view_shape_is_empty() {
    // An entry kept under the shape from before a tab held an arrangement.
    let hub = Hub::start();
    let views = views(&hub);
    hub.declare_newer("/:mux-x");
    hub.publish("/:mux-x", json!({"tabs": ["/a"]}));
    assert_eq!(load(&views, &hub).await, Ok(Kept::Empty));
}

#[tokio::test]
async fn a_view_under_a_version_of_another_shape_is_empty() {
    // A value that decodes today, kept under a version of another shape:
    // only that version's schema says it is not ours.
    let hub = Hub::start();
    let views = views(&hub);
    hub.declare_newer("/:mux-x");
    hub.publish(
        "/:mux-x",
        json!({"tabs": [{"path": "/a", "arrangement": null}]}),
    );
    assert_eq!(load(&views, &hub).await, Ok(Kept::Empty));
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
    assert_eq!(load(&views, &hub).await, Ok(Kept::Found(view)));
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
    assert_eq!(load(&views, &hub).await, Ok(Kept::Found(view)));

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
