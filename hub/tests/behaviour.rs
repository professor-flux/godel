//! The rules of `hub/docs/design.md` §3 that no guarantee test pins.

#![allow(clippy::unwrap_used)]

mod common;

use std::num::NonZeroU64;

use common::*;
use hub::{Event, Hub, Path, Refused, Seq, Span, Version};
use serde_json::json;

fn v(n: u64) -> Version {
    Version(NonZeroU64::new(n).unwrap())
}

#[tokio::test]
async fn declare_makes_versions_and_sends_only_new_ones() {
    let (_dir, hub) = hub();
    let c = p("/w/p");
    let t = p("/w/p/t");
    let mut sub = hub.subscribe(&c, &p("/w"), None).unwrap();
    until_live(&mut sub).await;

    assert_eq!(hub.declare(&c, &t, state(int())).unwrap(), v(1));
    let [
        Event::Declared {
            topic,
            version,
            schema,
            ..
        },
    ] = &take(&mut sub, 1).await[..]
    else {
        panic!("not one Declared");
    };
    assert_eq!((topic, *version, schema), (&t, v(1), &state(int())));

    let before = dump(&hub).await;
    assert_eq!(hub.declare(&c, &t, state(int())).unwrap(), v(1));
    assert!(
        quiet(&mut sub).await,
        "a declare of the current shape sent an event"
    );
    assert_eq!(dump(&hub).await, before);

    assert_eq!(hub.declare(&c, &t, state(string())).unwrap(), v(2));
    assert!(matches!(
        &take(&mut sub, 1).await[..],
        [Event::Declared { .. }]
    ));
    // Back to the first shape is a new version, not the old one.
    assert_eq!(hub.declare(&c, &t, state(int())).unwrap(), v(3));
}

#[test]
fn bad_shapes_are_refused() {
    let (_dir, hub) = hub();
    let c = p("/w/p");
    for shape in [
        json!(3),
        json!({ "type": "nope" }),
        json!({ "minimum": "a" }),
        // The hub never fetches a schema from elsewhere.
        json!({ "$ref": "https://example.com/schema.json" }),
    ] {
        let r = hub.declare(&c, &p("/w/p/t"), state(shape.clone()));
        assert_eq!(refused(r), Refused::BadShape, "{shape}");
    }
    assert_eq!(refused(hub.latest(&c, &p("/w/p/t"))), Refused::Undeclared);
    hub.declare(&c, &p("/w/p/t"), state(json!(true))).unwrap();
}

#[test]
fn refusals_come_in_the_order_of_the_checks() {
    let (_dir, hub) = hub();
    let c = p("/w/p");
    let (k, s, none) = (p("/w/p/k"), p("/w/p/s"), p("/w/p/none"));
    hub.declare(&c, &k, state(int())).unwrap();
    hub.declare(&c, &s, series(int())).unwrap();

    assert_eq!(
        refused(hub.declare(&c, &k, series(json!(3)))),
        Refused::KindFixed
    );
    assert_eq!(
        refused(hub.publish(&c, &none, json!("x"))),
        Refused::Undeclared
    );
    assert_eq!(refused(hub.publish(&c, &k, json!("x"))), Refused::Mismatch);
    assert_eq!(refused(hub.schema(&c, &none, v(1))), Refused::Undeclared);
    assert_eq!(refused(hub.schema(&c, &k, v(2))), Refused::Undeclared);
    assert_eq!(refused(hub.latest(&c, &none)), Refused::Undeclared);
    assert_eq!(refused(hub.range(&c, &none, ALL_TIME)), Refused::Undeclared);
    assert_eq!(refused(hub.range(&c, &k, ALL_TIME)), Refused::WrongKind);
    assert_eq!(
        refused(hub.subscribe(&c, &p("/w"), Some(Seq(u64::MAX)))),
        Refused::Ahead
    );
}

#[test]
fn publish_stamps_and_keeps_by_kind() {
    let (_dir, hub) = hub();
    let c = p("/w/p");
    let (k, s) = (p("/w/p/k"), p("/w/p/s"));
    hub.declare(&c, &k, state(int())).unwrap();
    hub.declare(&c, &s, series(int())).unwrap();
    assert_eq!(hub.latest(&c, &k).unwrap(), None);
    assert_eq!(hub.latest(&c, &s).unwrap(), None);

    let mut entries = Vec::new();
    for n in 0..5 {
        let a = hub.publish(&c, &k, json!(n)).unwrap();
        let b = hub.publish(&c, &s, json!(n)).unwrap();
        assert!(a.seq < b.seq);
        assert_eq!((a.value, a.version), (json!(n), v(1)));
        assert_eq!(hub.latest(&c, &k).unwrap().unwrap().value, json!(n));
        entries.push(b);
    }
    assert_eq!(hub.latest(&c, &s).unwrap().as_ref(), entries.last());
    assert_eq!(hub.range(&c, &s, ALL_TIME).unwrap(), entries);

    let span = Span {
        from: entries[1].time,
        to: entries[3].time,
    };
    let want: Vec<_> = entries
        .iter()
        .filter(|e| span.from <= e.time && e.time < span.to)
        .cloned()
        .collect();
    assert!(want.contains(&entries[1]) && !want.contains(&entries[3]));
    assert_eq!(hub.range(&c, &s, span).unwrap(), want);
}

#[tokio::test]
async fn a_fresh_view_holds_current_topics_and_state_entries() {
    let (_dir, hub) = hub();
    let c = p("/a/b");
    let (k, s) = (p("/a/b/k"), p("/a/b/s"));
    hub.declare(&c, &k, state(int())).unwrap();
    hub.declare(&c, &s, series(int())).unwrap();
    hub.publish(&c, &k, json!(1)).unwrap();
    let kept = hub.publish(&c, &k, json!(2)).unwrap();
    hub.publish(&c, &s, json!(1)).unwrap();
    let current = hub.declare(&c, &s, series(json!({}))).unwrap();
    hub.declare(&p("/a/bc"), &p("/a/bc/x"), state(int()))
        .unwrap();

    let mut sub = hub.subscribe(&c, &p("/a/b"), None).unwrap();
    let view = until_live(&mut sub).await;
    assert_rising(&view);
    let topics: Vec<_> = view.iter().filter_map(|e| e.topic().cloned()).collect();
    assert!(
        !topics.contains(&p("/a/bc/x")),
        "a path outside the subtree"
    );
    assert_eq!(published(&view, &k), vec![kept]);
    assert!(
        published(&view, &s).is_empty(),
        "a fresh view sends no series entries"
    );
    let s_versions: Vec<_> = view
        .iter()
        .filter_map(|e| match e {
            Event::Declared { topic, version, .. } if *topic == s => Some(*version),
            _ => None,
        })
        .collect();
    assert_eq!(s_versions, vec![current]);

    // A topic declared later appears when it is.
    hub.declare(&c, &p("/a/b/later"), state(int())).unwrap();
    hub.declare(&p("/a/bc"), &p("/a/bc/y"), state(int()))
        .unwrap();
    let [Event::Declared { topic, .. }] = &take(&mut sub, 1).await[..] else {
        panic!("not one Declared");
    };
    assert_eq!(topic, &p("/a/b/later"));
    assert!(quiet(&mut sub).await, "an event from outside the subtree");
}

#[tokio::test]
async fn a_reopened_store_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    let c = p("/w/p");
    let t = p("/w/p/t");
    let (held, last) = {
        let hub = Hub::open(&file).unwrap();
        hub.declare(&c, &t, series(int())).unwrap();
        let last = hub.publish(&c, &t, json!(1)).unwrap();
        (dump(&hub).await, last)
    };
    let hub = Hub::open(&file).unwrap();
    assert_eq!(dump(&hub).await, held);
    assert_eq!(hub.declare(&c, &t, series(int())).unwrap(), v(1));
    assert!(hub.publish(&c, &t, json!(2)).unwrap().seq > last.seq);
    hub.subscribe(&Path::root(), &Path::root(), Some(last.seq))
        .unwrap();
}
