//! The rules of `hub/docs/design.md` §3 that no guarantee test pins.

#![allow(clippy::unwrap_used)]

mod common;

use std::num::NonZeroU64;

use common::*;
use hub::{Answered, End, Event, Hub, Path, Refused, Seq, Span, Time, Version};
use hub_datastore_sqlite::Sqlite;
use hub_live_tokio::{BOUND, Broadcast};
use serde_json::{Map, Value, json};
use wire::{Fault, Kind};

fn v(n: u64) -> Version {
    Version(NonZeroU64::new(n).unwrap())
}

#[tokio::test]
async fn declare_makes_versions_and_sends_only_new_ones() {
    let (_dir, hub) = sqlite_hub();
    let c = p("/w/p");
    let t = t("/w/p:t");
    let mut sub = hub.subscribe(&c, &p("/w"), None, None).unwrap();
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
    let (_dir, hub) = sqlite_hub();
    let c = p("/w/p");
    let t = t("/w/p:t");
    for shape in [
        json!(3),
        json!({ "type": "nope" }),
        json!({ "minimum": "a" }),
        // The hub never fetches a schema from elsewhere.
        json!({ "$ref": "https://example.com/schema.json" }),
    ] {
        let r = hub.declare(&c, &t, state(shape.clone()));
        assert_eq!(refused(r), Refused::BadShape, "{shape}");
    }
    assert_eq!(refused(hub.latest(&c, &t)), Refused::Undeclared);
    hub.declare(&c, &t, state(json!(true))).unwrap();
}

#[test]
fn refusals_come_in_the_order_of_the_checks() {
    let (_dir, hub) = sqlite_hub();
    let c = p("/w/p");
    let (k, s, none) = (t("/w/p:k"), t("/w/p:s"), t("/w/p:none"));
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
        refused(hub.subscribe(&c, &p("/w"), None, Some(Seq(u64::MAX)))),
        Refused::Ahead
    );
}

#[test]
fn publish_stamps_and_keeps_by_kind() {
    let (_dir, store) = sqlite();
    let clock = SetClock::at(-3);
    let hub = Hub::new(store, Broadcast::new(), clock.clone());
    let c = p("/w/p");
    let (k, s) = (t("/w/p:k"), t("/w/p:s"));
    hub.declare(&c, &k, state(int())).unwrap();
    hub.declare(&c, &s, series(int())).unwrap();
    assert_eq!(hub.latest(&c, &k).unwrap(), None);
    assert_eq!(hub.latest(&c, &s).unwrap(), None);

    let mut entries = Vec::new();
    for n in 0..5 {
        let a = hub.publish(&c, &k, json!(n)).unwrap();
        let b = hub.publish(&c, &s, json!(n)).unwrap();
        clock.advance(10);
        assert!(a.seq < b.seq);
        assert_eq!(b.time, Time(-3 + 10 * n));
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
    let (_dir, hub) = sqlite_hub();
    let c = p("/a/b");
    let (k, s) = (t("/a/b:k"), t("/a/b:s"));
    hub.declare(&c, &k, state(int())).unwrap();
    hub.declare(&c, &s, series(int())).unwrap();
    hub.publish(&c, &k, json!(1)).unwrap();
    let kept = hub.publish(&c, &k, json!(2)).unwrap();
    hub.publish(&c, &s, json!(1)).unwrap();
    let current = hub.declare(&c, &s, series(json!({}))).unwrap();
    hub.declare(&p("/a/bc"), &t("/a/bc:x"), state(int()))
        .unwrap();

    let mut sub = hub.subscribe(&c, &p("/a/b"), None, None).unwrap();
    let view = until_live(&mut sub).await;
    assert_rising(&view);
    let topics: Vec<_> = view.iter().filter_map(|e| e.topic().cloned()).collect();
    assert!(
        !topics.contains(&t("/a/bc:x")),
        "an owner outside the subtree"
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
    hub.declare(&c, &t("/a/b:later"), state(int())).unwrap();
    hub.declare(&p("/a/bc"), &t("/a/bc:y"), state(int()))
        .unwrap();
    let [Event::Declared { topic, .. }] = &take(&mut sub, 1).await[..] else {
        panic!("not one Declared");
    };
    assert_eq!(topic, &t("/a/b:later"));
    assert!(quiet(&mut sub).await, "an event from outside the subtree");
}

/// `remove` takes the topics of exactly its owner, by whole name segments.
async fn remove_takes_exact_owner_and_name_prefix<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let c = p("/a/b");
    let (x, memory2, report, below) = (
        t("/a/b:memory/x"),
        t("/a/b:memory2"),
        t("/a/b:report"),
        t("/a/b/c:memory/y"),
    );
    for topic in [&x, &memory2, &report, &below] {
        hub.declare(&c, topic, state(int())).unwrap();
    }
    assert_eq!(
        hub.remove(&c, &c, Some(&n("memory"))).unwrap(),
        vec![x.clone()]
    );
    assert_eq!(
        hub.remove(&c, &c, None).unwrap(),
        vec![memory2.clone(), report.clone()]
    );
    assert_eq!(refused(hub.latest(&c, &report)), Refused::Undeclared);
    hub.latest(&c, &below).unwrap();
}

both!(remove_takes_exact_owner_and_name_prefix);

/// A subscription at an owner covers every owner at or below it, by whole
/// segments, held and live.
async fn subscribe_reaches_owner_subtree<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let root = Path::root();
    let (ax, aby, abz) = (t("/a:x"), t("/a/b:y"), t("/ab:z"));
    for topic in [&ax, &aby, &abz] {
        hub.declare(&root, topic, state(int())).unwrap();
    }
    let mut sub = hub.subscribe(&root, &p("/a"), None, None).unwrap();
    let held: Vec<_> = until_live(&mut sub)
        .await
        .iter()
        .filter_map(Event::topic)
        .cloned()
        .collect();
    assert_eq!(held, vec![ax.clone(), aby.clone()]);

    for topic in [&abz, &ax, &abz, &aby] {
        hub.publish(&root, topic, json!(1)).unwrap();
    }
    let live: Vec<_> = take(&mut sub, 2)
        .await
        .iter()
        .filter_map(Event::topic)
        .cloned()
        .collect();
    assert_eq!(live, vec![ax, aby.clone()]);
    assert!(quiet(&mut sub).await, "an event of /ab");

    // A removal is heard by the same rule.
    hub.remove(&root, &p("/ab"), Some(&n("z"))).unwrap();
    assert!(quiet(&mut sub).await, "a removal of /ab:z");
    hub.remove(&root, &p("/a/b"), Some(&n("y"))).unwrap();
    let removed = take(&mut sub, 1).await;
    assert!(
        matches!(removed.as_slice(), [Event::Removed { topic, .. }] if *topic == aby),
        "{removed:?}"
    );
}

both!(subscribe_reaches_owner_subtree);

/// A subscription with a name hears only the topics of exactly that name,
/// held and live, by the whole name: `status` is not `status/x`.
async fn subscribe_takes_only_the_name_given<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let root = Path::root();
    let (one, two, other, below) = (
        t("/a:status"),
        t("/b:status"),
        t("/a:usage"),
        t("/a:status/x"),
    );
    for topic in [&one, &two, &other, &below] {
        hub.declare(&root, topic, state(int())).unwrap();
        hub.publish(&root, topic, json!(1)).unwrap();
    }
    let mut sub = hub
        .subscribe(&root, &root, Some(&n("status")), None)
        .unwrap();
    let held: Vec<_> = until_live(&mut sub)
        .await
        .iter()
        .filter_map(Event::topic)
        .cloned()
        .collect();
    assert_eq!(
        held,
        vec![one.clone(), one.clone(), two.clone(), two.clone()]
    );

    for topic in [&other, &below, &two] {
        hub.publish(&root, topic, json!(2)).unwrap();
    }
    let live = take(&mut sub, 1).await;
    assert!(
        matches!(live.as_slice(), [Event::Published { topic, .. }] if *topic == two),
        "{live:?}"
    );
    assert!(quiet(&mut sub).await, "an event of another name");

    hub.remove(&root, &p("/a"), None).unwrap();
    let removed = take(&mut sub, 1).await;
    assert!(
        matches!(removed.as_slice(), [Event::Removed { topic, .. }] if *topic == one),
        "{removed:?}"
    );
    assert!(quiet(&mut sub).await, "a removal of another name");

    // Resumed, it hears only that name's held events after its Seq.
    let mut resumed = hub
        .subscribe(&root, &root, Some(&n("status")), Some(Seq(0)))
        .unwrap();
    let topics: Vec<_> = until_live(&mut resumed)
        .await
        .iter()
        .filter_map(Event::topic)
        .map(|t| t.name.clone())
        .collect();
    assert!(!topics.is_empty());
    assert!(topics.iter().all(|name| *name == n("status")), "{topics:?}");

    // On the wire, `name` is the same filter.
    let Ok(Answered::Stream(mut wired)) =
        hub.call("subscribe", &root, params(json!({"name": "status"})))
    else {
        panic!("subscribe gave no stream");
    };
    let names: Vec<_> = until_live(&mut wired)
        .await
        .iter()
        .filter_map(Event::topic)
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(names, vec![n("status"), n("status")]);
}

both!(subscribe_takes_only_the_name_given);

fn params(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// A call's answer as JSON.
fn value<R: std::fmt::Debug>(answered: Result<Answered<R>, Fault>) -> Value {
    match answered {
        Ok(Answered::Value(value)) => value,
        other => panic!("expected a value, got {other:?}"),
    }
}

#[tokio::test]
async fn owner_defaults_to_caller() {
    let (_dir, hub) = sqlite_hub();
    let c = p("/p/s");
    let schema = json!({"kind": "State", "shape": {"type": "integer"}});
    value(hub.call(
        "declare",
        &c,
        params(json!({"name": "report", "schema": schema})),
    ));
    let entry = value(hub.call("publish", &c, params(json!({"name": "report", "value": 1}))));
    assert_eq!(entry["value"], json!(1));
    assert_eq!(
        hub.latest(&c, &t("/p/s:report")).unwrap().unwrap().value,
        json!(1)
    );
    assert_eq!(
        value(hub.call("latest", &c, params(json!({"name": "report"}))))["value"],
        json!(1)
    );

    // A given owner is the one used.
    value(hub.call(
        "declare",
        &c,
        params(json!({"name": "report", "schema": schema, "owner": "/p"})),
    ));
    value(hub.call(
        "publish",
        &c,
        params(json!({"name": "report", "value": 2, "owner": "/p"})),
    ));
    assert_eq!(
        hub.latest(&c, &t("/p:report")).unwrap().unwrap().value,
        json!(2)
    );
    assert_eq!(
        hub.latest(&c, &t("/p/s:report")).unwrap().unwrap().value,
        json!(1)
    );

    // A subscription with no owner is at the caller.
    let Ok(Answered::Stream(mut sub)) = hub.call("subscribe", &c, Map::new()) else {
        panic!("subscribe gave no stream");
    };
    let topics: Vec<_> = until_live(&mut sub)
        .await
        .iter()
        .filter_map(Event::topic)
        .cloned()
        .collect();
    assert_eq!(topics, vec![t("/p/s:report"), t("/p/s:report")]);

    // A remove names its owner: a bare one is a usage error and takes
    // nothing, as the user too.
    for caller in [&c, &Path::root()] {
        match hub.call("remove", caller, Map::new()) {
            Err(Fault::Malformed(Kind::BadParams, _)) => {}
            other => panic!("a bare remove as {caller}: {other:?}"),
        }
    }
    hub.latest(&c, &t("/p/s:report")).unwrap().unwrap();
    assert_eq!(
        value(hub.call("remove", &c, params(json!({"owner": "/p/s"})))),
        json!([{"owner": "/p/s", "name": "report"}])
    );
    hub.latest(&c, &t("/p:report")).unwrap();
}

#[test]
fn leading_slash_name_is_refused_with_hint() {
    let (_dir, hub) = sqlite_hub();
    let c = p("/p/s");
    for call in ["declare", "publish", "latest"] {
        let answered = hub.call(
            call,
            &c,
            params(json!({"name": "/p/s/report", "value": 1, "schema": {}})),
        );
        match answered {
            Err(Fault::Malformed(Kind::BadParams, text)) => {
                assert!(text.contains(r#"report --owner /a/b"#), "{call}: {text}")
            }
            other => panic!("{call}: expected BadParams, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_reopened_store_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.db");
    let c = p("/w/p");
    let t = t("/w/p:t");
    let (held, last) = {
        let hub = Hub::new(
            Sqlite::open(&file).unwrap(),
            Broadcast::new(),
            SetClock::at(0),
        );
        hub.declare(&c, &t, series(int())).unwrap();
        let last = hub.publish(&c, &t, json!(1)).unwrap();
        (dump(&hub).await, last)
    };
    let hub = Hub::new(
        Sqlite::open(&file).unwrap(),
        Broadcast::new(),
        SetClock::at(0),
    );
    assert_eq!(dump(&hub).await, held);
    assert_eq!(hub.declare(&c, &t, series(int())).unwrap(), v(1));
    assert!(hub.publish(&c, &t, json!(2)).unwrap().seq > last.seq);
    hub.subscribe(&Path::root(), &Path::root(), None, Some(last.seq))
        .unwrap();
}

#[tokio::test]
async fn a_stream_behind_stays_ended() {
    let (_dir, hub) = sqlite_hub();
    let c = p("/w/p");
    let t = t("/w/p:t");
    hub.declare(&c, &t, series(int())).unwrap();
    let mut sub = hub.subscribe(&c, &c, None, None).unwrap();
    until_live(&mut sub).await;
    for n in 0..=BOUND {
        hub.publish(&c, &t, json!(n)).unwrap();
    }
    assert_eq!(sub.next().await, Err(End::Behind));
    // The listener still holds the newest events; the stream gives none of
    // them, only the same end again.
    assert_eq!(sub.next().await, Err(End::Behind));
}

#[tokio::test]
async fn a_closed_listener_ends_the_stream_closed() {
    let (_dir, store) = sqlite();
    let hub = Hub::new(store, Closed, SetClock::at(0));
    let c = p("/w/p");
    let t = t("/w/p:t");
    hub.declare(&c, &t, state(int())).unwrap();
    hub.publish(&c, &t, json!(1)).unwrap();
    let mut sub = hub.subscribe(&c, &c, None, None).unwrap();
    // What is held, and Live, still come first.
    assert_eq!(until_live(&mut sub).await.len(), 2);
    assert_eq!(sub.next().await, Err(End::Closed));
    assert_eq!(sub.next().await, Err(End::Closed));
}

#[test]
fn a_failing_clock_does_not_hide_a_refusal() {
    let (_dir, store) = sqlite();
    let hub = Hub::new(store, Broadcast::new(), SetClock::failing());
    let c = p("/w/p");
    let none = t("/w/p:none");
    let t = t("/w/p:t");
    assert_eq!(
        refused(hub.publish(&c, &none, json!(1))),
        Refused::Undeclared
    );
    hub.declare(&c, &t, series(int())).unwrap();
    assert_eq!(refused(hub.publish(&c, &t, json!("a"))), Refused::Mismatch);
    assert!(matches!(
        hub.publish(&c, &t, json!(1)),
        Err(hub::Error::Failed(_))
    ));
    assert_eq!(hub.latest(&c, &t).unwrap(), None);
}
