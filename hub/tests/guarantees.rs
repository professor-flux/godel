//! One test per guarantee of `hub/docs/design.md` §2, named as there.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

use common::*;
use hub::{End, Event, Kind, Path, Refused, Schema, Seq, Topic, Version};
use proptest::prelude::*;
use serde_json::json;

fn v(n: u64) -> Version {
    Version(NonZeroU64::new(n).unwrap())
}

async fn schema_first<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let c = p("/w/p");
    let mut live = hub.subscribe(&c, &p("/w"), None, None).unwrap();
    assert!(until_live(&mut live).await.is_empty());

    // Each topic has an owner of its own, so a subscription can be narrow.
    for (topic, kind) in [("/w/p/t:v", Kind::State), ("/w/p/s:v", Kind::Series)] {
        let topic = t(topic);
        hub.declare(&c, &topic, Schema { kind, shape: int() })
            .unwrap();
        hub.publish(&c, &topic, json!(1)).unwrap();
        hub.declare(
            &c,
            &topic,
            Schema {
                kind,
                shape: string(),
            },
        )
        .unwrap();
        hub.publish(&c, &topic, json!("a")).unwrap();
    }
    let events = take(&mut live, 8).await;
    assert_schema_first(&events);

    // A state whose entry is on an old version: a fresh view must carry that
    // version's Declared too, not only the current one's.
    let u = t("/w/p/u:v");
    hub.declare(&c, &u, state(int())).unwrap();
    hub.publish(&c, &u, json!(1)).unwrap();
    hub.declare(&c, &u, state(string())).unwrap();
    let mut fresh = hub.subscribe(&c, &p("/w"), None, None).unwrap();
    let view = until_live(&mut fresh).await;
    assert_schema_first(&view);
    assert_eq!(published(&view, &u).len(), 1);

    let mut resumed = hub.subscribe(&c, &p("/w"), None, Some(Seq(0))).unwrap();
    assert_schema_first(&until_live(&mut resumed).await);

    // Resumed from any Seq, on a wide owner or a narrow one, an entry still
    // follows its version's Declared, whether it is held or arrives live.
    let topics = [t("/w/p/t:v"), t("/w/p/s:v"), t("/w/p/u:v")];
    let seqs: Vec<Seq> = dump(&hub).await.iter().filter_map(Event::seq).collect();
    for after in seqs {
        for owner in ["/w", "/w/p/t", "/w/p/s", "/w/p/u"] {
            let owner = p(owner);
            let mut sub = hub.subscribe(&c, &owner, None, Some(after)).unwrap();
            let mut events = until_live(&mut sub).await;
            for topic in &topics {
                hub.publish(&c, topic, json!("x")).unwrap();
            }
            let live = topics
                .iter()
                .filter(|t| t.owner.is_at_or_below(&owner))
                .count();
            events.extend(take(&mut sub, live).await);
            assert_schema_first(&events);
        }
    }
    // Resumed from the hub's last Seq, nothing is held, and live entries
    // still follow their Declared.
    for owner in ["/w", "/w/p/t", "/w/p/s", "/w/p/u"] {
        let owner = p(owner);
        let mut probe = hub.subscribe(&c, &owner, None, None).unwrap();
        let (_, last) = until_live_at(&mut probe).await;
        let mut sub = hub.subscribe(&c, &owner, None, Some(last)).unwrap();
        let mut events = until_live(&mut sub).await;
        for topic in &topics {
            hub.publish(&c, topic, json!("x")).unwrap();
        }
        let live = topics
            .iter()
            .filter(|t| t.owner.is_at_or_below(&owner))
            .count();
        events.extend(take(&mut sub, live).await);
        assert_schema_first(&events);
    }
}

#[derive(Clone, Debug)]
enum Op {
    Publish(usize, serde_json::Value),
    Redeclare(usize, bool),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let number = prop_oneof![
        any::<i64>().prop_map(|n| json!(n)),
        // Floats must read back bit for bit.
        (prop::num::f64::NORMAL | prop::num::f64::SUBNORMAL | prop::num::f64::ZERO)
            .prop_map(|x| json!(x)),
    ];
    let op = prop_oneof![
        4 => (0..4usize, number).prop_map(|(t, n)| Op::Publish(t, n)),
        1 => (0..4usize, any::<bool>()).prop_map(|(t, b)| Op::Redeclare(t, b)),
    ];
    prop::collection::vec(op, 1..40)
}

mod nothing_is_edited {
    use super::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn memory(ops in ops()) {
            super::nothing_is_edited::<Memory>(ops)?;
        }

        #[test]
        fn sqlite(ops in ops()) {
            super::nothing_is_edited::<hub_datastore_sqlite::Sqlite>(ops)?;
        }
    }
}

fn nothing_is_edited<S: Fresh>(ops: Vec<Op>) -> Result<(), TestCaseError> {
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let (_keep, hub) = fresh_hub::<S>();
        let c = p("/w/p");
        let topics = ["/w/p:s0", "/w/p:s1", "/w/p:k0", "/w/p:k1"].map(t);
        let kind = |i: usize| if i < 2 { Kind::State } else { Kind::Series };
        // Both shapes accept every number, so every publish is accepted; the
        // float in the second must read back exactly for a redeclare of it
        // to make no version.
        let shapes = [
            json!({}),
            json!({ "type": "number", "default": 0.30000000000000004 }),
        ];
        let mut current = [(v(1), 0usize); 4];

        let mut schemas: HashMap<(Topic, Version), Schema> = HashMap::new();
        let mut accepted: Vec<Vec<hub::Entry>> = vec![Vec::new(); 4];
        for (i, t) in topics.iter().enumerate() {
            let schema = Schema {
                kind: kind(i),
                shape: shapes[0].clone(),
            };
            let version = hub.declare(&c, t, schema.clone()).unwrap();
            schemas.insert((t.clone(), version), schema);
        }
        for op in ops {
            match op {
                Op::Publish(i, n) => {
                    let before = hub.latest(&c, &topics[i]).unwrap();
                    let entry = hub.publish(&c, &topics[i], n.clone()).unwrap();
                    prop_assert_eq!(&entry.value, &n);
                    if let Some(before) = before {
                        prop_assert!(before.seq < entry.seq);
                    }
                    prop_assert_eq!(hub.latest(&c, &topics[i]).unwrap(), Some(entry.clone()));
                    accepted[i].push(entry);
                }
                Op::Redeclare(i, b) => {
                    let schema = Schema {
                        kind: kind(i),
                        shape: shapes[usize::from(b)].clone(),
                    };
                    let version = hub.declare(&c, &topics[i], schema.clone()).unwrap();
                    let (was, shape) = current[i];
                    if shape == usize::from(b) {
                        prop_assert_eq!(
                            version,
                            was,
                            "a redeclare of the current shape made a version"
                        );
                    }
                    current[i] = (version, usize::from(b));
                    schemas.insert((topics[i].clone(), version), schema);
                }
            }
        }

        let held = rt.block_on(dump(&hub));
        for (i, t) in topics.iter().enumerate() {
            let kept = match kind(i) {
                Kind::State => accepted[i].last().cloned().into_iter().collect(),
                Kind::Series => {
                    prop_assert_eq!(&hub.range(&c, t, ALL_TIME).unwrap(), &accepted[i]);
                    accepted[i].clone()
                }
            };
            prop_assert_eq!(published(&held, t), kept);
            prop_assert_eq!(hub.latest(&c, t).unwrap(), accepted[i].last().cloned());
        }
        for ((t, version), schema) in &schemas {
            prop_assert_eq!(&hub.schema(&c, t, *version).unwrap(), schema);
        }
    }
    Ok(())
}

async fn a_removed_topic_is_gone<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let c = p("/w/p");
    let (a, b, k) = (t("/w/p:a"), t("/w/p:a/b"), t("/w/p:c"));
    hub.declare(&c, &a, state(int())).unwrap();
    hub.publish(&c, &a, json!(1)).unwrap();
    hub.declare(&c, &b, series(int())).unwrap();
    hub.publish(&c, &b, json!(2)).unwrap();
    hub.declare(&c, &k, state(int())).unwrap();
    // A neighbour whose text starts like the removed name, but is not below it.
    let ab = t("/w/p:ab");
    hub.declare(&c, &ab, state(int())).unwrap();
    let mut wide = hub.subscribe(&c, &p("/w"), None, None).unwrap();
    let (_, at) = until_live_at(&mut wide).await;
    let mut narrow = hub.subscribe(&c, &c, None, None).unwrap();
    until_live(&mut narrow).await;

    assert_eq!(
        hub.remove(&c, &c, Some(&n("a"))).unwrap(),
        vec![a.clone(), b.clone()]
    );

    // Every live subscriber at or above a removed topic's owner hears its
    // Removed.
    let heard = take(&mut wide, 2).await;
    let topics: Vec<_> = heard.iter().filter_map(Event::topic).cloned().collect();
    assert_eq!(topics, vec![a.clone(), b.clone()]);
    assert!(
        heard.iter().all(|e| matches!(e, Event::Removed { .. })),
        "{heard:?}"
    );
    assert_rising(&heard);
    let gone = heard.last().and_then(Event::seq).unwrap();
    assert_eq!(take(&mut narrow, 2).await, heard);

    // No call shows them, nor any version or entry of theirs.
    for t in [&a, &b] {
        assert_eq!(refused(hub.latest(&c, t)), Refused::Undeclared, "{t}");
        assert_eq!(refused(hub.schema(&c, t, v(1))), Refused::Undeclared);
        assert_eq!(refused(hub.publish(&c, t, json!(3))), Refused::Undeclared);
    }
    assert_eq!(refused(hub.range(&c, &b, ALL_TIME)), Refused::Undeclared);
    let mut fresh = hub.subscribe(&c, &p("/w"), None, None).unwrap();
    let view = until_live(&mut fresh).await;
    let shown: Vec<_> = view.iter().filter_map(Event::topic).cloned().collect();
    assert_eq!(shown, vec![k.clone(), ab.clone()], "{view:?}");
    hub.latest(&c, &ab).unwrap();

    // A resume from before the removal hears each Removed, and nothing else
    // of the removed topics; one from after hears none.
    let mut resumed = hub.subscribe(&c, &p("/w"), None, Some(at)).unwrap();
    let got = until_live(&mut resumed).await;
    let of_removed: Vec<_> = got
        .iter()
        .filter(|e| e.topic() == Some(&a) || e.topic() == Some(&b))
        .cloned()
        .collect();
    assert_eq!(of_removed, heard);
    let mut after = hub.subscribe(&c, &p("/w"), None, Some(gone)).unwrap();
    let got = until_live(&mut after).await;
    assert!(
        got.iter()
            .all(|e| e.topic() == Some(&k) || e.topic() == Some(&ab)),
        "{got:?}"
    );
    let mut from_zero = hub.subscribe(&c, &p("/w"), None, Some(Seq(0))).unwrap();
    let got = until_live(&mut from_zero).await;
    assert!(
        got.iter()
            .filter(|e| e.topic() != Some(&k) && e.topic() != Some(&ab))
            .all(|e| matches!(e, Event::Removed { .. })),
        "{got:?}"
    );

    // Removing what is gone, or nothing, answers none and sends nothing.
    let held = dump(&hub).await;
    assert!(hub.remove(&c, &c, Some(&n("a"))).unwrap().is_empty());
    assert!(hub.remove(&c, &c, Some(&n("none"))).unwrap().is_empty());
    assert!(hub.remove(&c, &p("/w/p/none"), None).unwrap().is_empty());
    assert!(quiet(&mut wide).await);
    assert_eq!(dump(&hub).await, held);
}

async fn a_removed_topic_starts_fresh<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let c = p("/w/p");
    // Each topic has an owner of its own, so a subscription hears it alone.
    for (topic, kind, other) in [
        ("/w/p/t:v", Kind::State, Kind::Series),
        ("/w/p/s:v", Kind::Series, Kind::State),
    ] {
        let t = t(topic);
        let schema = |shape| Schema { kind, shape };
        hub.declare(&c, &t, schema(int())).unwrap();
        hub.publish(&c, &t, json!(1)).unwrap();
        hub.declare(&c, &t, schema(json!({}))).unwrap();
        hub.publish(&c, &t, json!(2)).unwrap();
        hub.remove(&c, &t.owner, Some(&t.name)).unwrap();
        let mut live = hub.subscribe(&c, &t.owner, None, None).unwrap();
        let (none, removed_at) = until_live_at(&mut live).await;
        assert!(none.is_empty(), "{none:?}");

        // The kind its path's first declare fixed still holds.
        assert_eq!(
            refused(hub.declare(
                &c,
                &t,
                Schema {
                    kind: other,
                    shape: int()
                }
            )),
            Refused::KindFixed
        );
        // The shape it had is a new version, after the path's last.
        assert_eq!(hub.declare(&c, &t, schema(json!({}))).unwrap(), v(3));
        assert!(matches!(
            &take(&mut live, 1).await[..],
            [Event::Declared { version, .. }] if *version == v(3)
        ));
        assert_eq!(hub.latest(&c, &t).unwrap(), None);
        for old in [1, 2] {
            assert_eq!(refused(hub.schema(&c, &t, v(old))), Refused::Undeclared);
        }
        assert_eq!(hub.schema(&c, &t, v(3)).unwrap(), schema(json!({})));
        if kind == Kind::Series {
            assert!(hub.range(&c, &t, ALL_TIME).unwrap().is_empty());
        }
        let entry = hub.publish(&c, &t, json!(3)).unwrap();
        assert_eq!(entry.version, v(3));
        assert_eq!(hub.latest(&c, &t).unwrap(), Some(entry.clone()));
        if kind == Kind::Series {
            assert_eq!(hub.range(&c, &t, ALL_TIME).unwrap(), vec![entry.clone()]);
        }

        // A fresh view and a resume from the removal show the new life only;
        // a resume from before the removal hears it before the new Declared.
        for after in [None, Some(Seq(0)), Some(removed_at)] {
            let mut sub = hub.subscribe(&c, &t.owner, None, after).unwrap();
            let got = until_live(&mut sub).await;
            assert_schema_first(&got);
            let removed = got.iter().position(|e| matches!(e, Event::Removed { .. }));
            let declared = got.iter().position(|e| matches!(e, Event::Declared { .. }));
            if after == Some(Seq(0)) {
                assert!(removed.is_some() && removed < declared, "{got:?}");
            } else {
                assert_eq!(removed, None, "{after:?}: {got:?}");
            }
            // A fresh view carries a state's entry, not a series'.
            let shown = match (after, kind) {
                (None, Kind::Series) => vec![],
                _ => vec![entry.clone()],
            };
            assert_eq!(published(&got, &t), shown, "{after:?}");
            assert!(
                got.iter().all(|e| match e {
                    Event::Declared { version, .. } => *version == v(3),
                    _ => true,
                }),
                "{after:?}: {got:?}"
            );
        }

        // Removed again, it is gone again, and comes back under the next.
        assert_eq!(hub.remove(&c, &t.owner, None).unwrap(), vec![t.clone()]);
        assert!(matches!(
            &take(&mut live, 2).await[..],
            [Event::Published { .. }, Event::Removed { .. }]
        ));
        assert_eq!(refused(hub.latest(&c, &t)), Refused::Undeclared);
        assert_eq!(refused(hub.schema(&c, &t, v(3))), Refused::Undeclared);
        assert_eq!(hub.declare(&c, &t, schema(json!({}))).unwrap(), v(4));
        assert_eq!(hub.latest(&c, &t).unwrap(), None);
    }
}

async fn access<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let root = Path::root();
    let out = Refused::OutOfReach;
    let x = |owner: &str| t(&format!("{owner}:x"));
    // A series `x` at each owner, for the reads; the user writes every owner.
    for owner in ["/", "/p", "/p/s", "/p/s/x", "/p/t", "/q", "/pq", "/s"] {
        hub.declare(&root, &x(owner), series(int())).unwrap();
    }

    // Reads reach an owner at or below the caller's workspace, by whole
    // segments.
    let c = p("/p/s");
    for owner in ["/p", "/p/t", "/p/s", "/p/s/x"] {
        hub.latest(&c, &x(owner)).unwrap();
        hub.range(&c, &x(owner), ALL_TIME).unwrap();
        hub.schema(&c, &x(owner), v(1)).unwrap();
        hub.subscribe(&c, &p(owner), None, None).unwrap();
        hub.subscribe(&c, &p(owner), None, Some(Seq(0))).unwrap();
    }
    hub.subscribe(&root, &root, None, None).unwrap();

    // Writes reach an owner at or below the caller, or the caller's workspace
    // when it is not `/`; the user reaches every owner.
    for (caller, owner) in [
        ("/p/s", "/p/s"),
        ("/p/s", "/p/s/x"),
        ("/p/s", "/p"),
        ("/s", "/s"),
        ("/", "/"),
        ("/", "/p/s"),
        ("/p/s/x", "/p/s/x"),
        ("/p/s/x", "/p/s"),
    ] {
        let (c, w) = (p(caller), t(&format!("{owner}:w")));
        hub.declare(&c, &w, state(int()))
            .unwrap_or_else(|e| panic!("{caller} declare {w}: {e}"));
        hub.publish(&c, &w, json!(1)).unwrap();
        assert_eq!(
            hub.remove(&c, &w.owner, Some(&w.name)).unwrap(),
            vec![w.clone()]
        );
    }

    let before = dump(&hub).await;
    for (caller, owner) in [
        ("/p/s", "/p/t"),
        ("/p/s", "/q"),
        ("/p/s", "/pq"),
        ("/p/s", "/p/sx"),
        ("/p/s", "/"),
        // A session under `/` never writes the root's topics.
        ("/s", "/"),
        // A process writes its session's topics, not its project's.
        ("/p/s/x", "/p"),
    ] {
        let (c, w) = (p(caller), x(owner));
        let what = format!("{caller} writes {w}");
        assert_eq!(refused(hub.declare(&c, &w, series(int()))), out, "{what}");
        assert_eq!(refused(hub.publish(&c, &w, json!(2))), out, "{what}");
        assert_eq!(refused(hub.remove(&c, &w.owner, None)), out, "{what}");
        assert_eq!(
            refused(hub.remove(&c, &w.owner, Some(&w.name))),
            out,
            "{what}"
        );
    }
    for owner in ["/q", "/pq", "/"] {
        assert_eq!(refused(hub.latest(&c, &x(owner))), out, "latest {owner}");
        assert_eq!(
            refused(hub.range(&c, &x(owner), ALL_TIME)),
            out,
            "range {owner}"
        );
        assert_eq!(
            refused(hub.schema(&c, &x(owner), v(1))),
            out,
            "schema {owner}"
        );
        assert_eq!(
            refused(hub.subscribe(&c, &p(owner), None, None)),
            out,
            "subscribe {owner}"
        );
    }
    // Reach is checked before anything else.
    assert_eq!(refused(hub.publish(&c, &t("/q:none"), json!("x"))), out);
    assert_eq!(refused(hub.declare(&c, &x("/q"), state(json!(3)))), out);
    assert_eq!(refused(hub.range(&c, &t("/q:none"), ALL_TIME)), out);
    assert_eq!(refused(hub.schema(&c, &x("/q"), v(9))), out);
    assert_eq!(
        refused(hub.subscribe(&c, &root, None, Some(Seq(u64::MAX)))),
        out
    );
    // Refusals for other reasons change nothing either.
    refused(hub.publish(&c, &x("/p/s"), json!("x")));
    refused(hub.publish(&c, &t("/p/s:none"), json!(1)));
    refused(hub.declare(&c, &x("/p/s"), state(int())));
    refused(hub.declare(&c, &x("/p/s"), series(json!(3))));

    assert_eq!(dump(&hub).await, before, "a refused call changed the store");
}

async fn every_value_fits_its_version<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let c = p("/w/p");
    for (topic, kind) in [("/w/p:t", Kind::State), ("/w/p:s", Kind::Series)] {
        let t = t(topic);
        hub.declare(&c, &t, Schema { kind, shape: int() }).unwrap();
        assert_eq!(refused(hub.publish(&c, &t, json!("a"))), Refused::Mismatch);
        assert_eq!(hub.publish(&c, &t, json!(1)).unwrap().version, v(1));
        hub.declare(
            &c,
            &t,
            Schema {
                kind,
                shape: string(),
            },
        )
        .unwrap();
        // Valid under the old version only.
        assert_eq!(refused(hub.publish(&c, &t, json!(2))), Refused::Mismatch);
        assert_eq!(hub.publish(&c, &t, json!("b")).unwrap().version, v(2));
    }
    let held = dump(&hub).await;
    let entries: Vec<_> = held
        .iter()
        .filter_map(|e| match e {
            Event::Published { topic, entry } => Some((topic, entry)),
            _ => None,
        })
        .collect();
    assert_eq!(entries.len(), 3);
    for (topic, entry) in entries {
        let shape = hub.schema(&c, topic, entry.version).unwrap().shape;
        let fits = match shape["type"].as_str() {
            Some("integer") => entry.value.is_i64(),
            Some("string") => entry.value.is_string(),
            _ => false,
        };
        assert!(fits, "{topic} {entry:?} does not fit {shape}");
    }
}

async fn kind_is_fixed<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let c = p("/w/p");
    let t = t("/w/p:t");
    assert_eq!(hub.declare(&c, &t, state(int())).unwrap(), v(1));
    assert_eq!(
        refused(hub.declare(&c, &t, series(int()))),
        Refused::KindFixed
    );
    assert_eq!(
        refused(hub.declare(&c, &t, series(string()))),
        Refused::KindFixed
    );
    assert_eq!(hub.declare(&c, &t, state(string())).unwrap(), v(2));
    assert_eq!(hub.schema(&c, &t, v(1)).unwrap().kind, Kind::State);
    assert_eq!(hub.schema(&c, &t, v(2)).unwrap().kind, Kind::State);
    assert_eq!(refused(hub.range(&c, &t, ALL_TIME)), Refused::WrongKind);
}

async fn one_order<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let hub = std::sync::Arc::new(hub);
    let root = Path::root();
    let mut early = hub.subscribe(&root, &root, None, None).unwrap();
    assert!(until_live(&mut early).await.is_empty());

    const WRITERS: usize = 4;
    const EACH: usize = 100;
    let writers: Vec<_> = (0..WRITERS)
        .map(|w| {
            let hub = hub.clone();
            std::thread::spawn(move || {
                let c = p(&format!("/w/p{w}"));
                let t = Topic::new(c.clone(), n("t"));
                let k = Topic::new(c.clone(), n("k"));
                let r = Topic::new(c.clone(), n("r"));
                hub.declare(&c, &t, series(int())).unwrap();
                hub.declare(&c, &k, state(int())).unwrap();
                let mut seqs = Vec::new();
                for n in 0..EACH {
                    let topic = if n % 3 == 0 { &k } else { &t };
                    seqs.push(hub.publish(&c, topic, json!(n)).unwrap().seq);
                    if n % 25 == 0 {
                        hub.declare(&c, &t, series(json!({ "minimum": 0 })))
                            .unwrap();
                        hub.declare(&c, &t, series(int())).unwrap();
                        hub.declare(&c, &r, state(int())).unwrap();
                        hub.remove(&c, &c, Some(&r.name)).unwrap();
                    }
                }
                seqs
            })
        })
        .collect();
    let mut all = Vec::new();
    for writer in writers {
        let seqs = writer.join().unwrap();
        assert!(
            seqs.windows(2).all(|s| s[0] < s[1]),
            "one caller's seqs fell"
        );
        all.extend(seqs);
    }
    let count = all.len();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), count, "two entries share a seq");

    let mut seen = Vec::new();
    while published_count(&seen) < count {
        seen.extend(take(&mut early, 1).await);
    }
    assert_rising(&seen);
    let held = dump(&hub).await;
    assert_rising(&held);
}

fn published_count(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::Published { .. }))
        .count()
}

async fn resume_has_no_gap<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let hub = std::sync::Arc::new(hub);
    let root = Path::root();
    let c = p("/w/p");
    let (k, s) = (t("/w/p:k"), t("/w/p:s"));
    let mut live = hub.subscribe(&root, &root, None, None).unwrap();
    until_live(&mut live).await;
    hub.declare(&c, &k, state(int())).unwrap();
    hub.declare(&c, &s, series(int())).unwrap();
    for n in 0..10 {
        hub.publish(&c, if n % 2 == 0 { &k } else { &s }, json!(n))
            .unwrap();
    }
    // A version no entry names and that is not the newest: a resume from
    // before it still gets its Declared.
    hub.declare(&c, &s, series(json!({ "minimum": 0 })))
        .unwrap();
    hub.declare(&c, &s, series(json!({}))).unwrap();
    hub.publish(&c, &s, json!(10)).unwrap();
    let seen = take(&mut live, 15).await;

    // What is held: every Declared, every series entry, a state's latest.
    let held = dump(&hub).await;
    let latest_k = published(&seen, &k).pop();
    let expected: Vec<Event> = seen
        .iter()
        .filter(|e| match e {
            Event::Published { topic, entry } if *topic == k => Some(entry) == latest_k.as_ref(),
            _ => true,
        })
        .cloned()
        .collect();
    assert_eq!(held, expected);
    let mut held = held;

    for after in seen.iter().filter_map(Event::seq) {
        let mut sub = hub.subscribe(&root, &root, None, Some(after)).unwrap();
        let got = until_live(&mut sub).await;
        let want: Vec<_> = held
            .iter()
            .filter(|e| e.seq() > Some(after))
            .cloned()
            .collect();
        let (new, again): (Vec<_>, Vec<_>) = got.into_iter().partition(|e| e.seq() > Some(after));
        assert_eq!(new, want, "resumed after {after:?}");
        // What it repeats is a held Declared, for schema first.
        for e in again {
            assert!(
                matches!(e, Event::Declared { .. }) && held.contains(&e),
                "{e:?}"
            );
        }
        // Live follows straight on.
        let entry = hub.publish(&c, &s, json!(0)).unwrap();
        let event = Event::Published {
            topic: s.clone(),
            entry,
        };
        assert_eq!(take(&mut sub, 1).await, vec![event.clone()]);
        held.push(event);
    }
    let last = hub.publish(&c, &s, json!(0)).unwrap().seq;
    // Resuming from the head sends no entry, only the topics' current
    // `Declared` (design §1), then `Live(head)`; where nothing is declared,
    // exactly `[Live(head)]` comes before any live event.
    let mut at_head = hub.subscribe(&root, &root, None, Some(last)).unwrap();
    let (repeated, at) = until_live_at(&mut at_head).await;
    assert_eq!(at, last);
    assert!(repeated.iter().all(|e| matches!(e, Event::Declared { .. })));
    let mut bare = hub
        .subscribe(&c, &p("/w/p/none"), None, Some(last))
        .unwrap();
    assert_eq!(take(&mut bare, 1).await, vec![Event::Live(last)]);
    assert!(quiet(&mut bare).await);
    assert_eq!(
        refused(hub.subscribe(&root, &root, None, Some(Seq(last.0 + 1)))),
        Refused::Ahead
    );

    // A subscriber that saw no event resumes from the Seq its Live carried,
    // and loses nothing that came after.
    let fresh_path = p("/w/p/fresh");
    let mut empty = hub.subscribe(&c, &fresh_path, None, None).unwrap();
    let (none, at) = until_live_at(&mut empty).await;
    assert!(none.is_empty());
    assert_eq!(at, last, "Live carries the hub's last Seq");
    let f = t("/w/p/fresh:s");
    hub.declare(&c, &f, series(int())).unwrap();
    let entry = hub.publish(&c, &f, json!(1)).unwrap();
    drop(empty);
    let mut back = hub.subscribe(&c, &fresh_path, None, Some(at)).unwrap();
    let got = until_live(&mut back).await;
    assert_eq!(published(&got, &f), vec![entry]);
    assert_schema_first(&got);

    // Subscribing while publishes race: the series arrives whole.
    // An owner of its own, so the subscription hears the race alone.
    let t = t("/w/p/race:t");
    hub.declare(&c, &t, series(int())).unwrap();
    let from = hub.publish(&c, &t, json!(-1)).unwrap().seq;
    const N: i64 = 2000;
    let writer = {
        let (hub, c, t) = (hub.clone(), c.clone(), t.clone());
        std::thread::spawn(move || {
            for n in 0..N {
                hub.publish(&c, &t, json!(n)).unwrap();
            }
        })
    };
    tokio::time::sleep(Duration::from_millis(1)).await;
    let mut sub = hub.subscribe(&c, &t.owner, None, Some(from)).unwrap();
    let mut values = Vec::new();
    while values.len() < N as usize {
        if let Some(Event::Published { entry, .. }) = take(&mut sub, 1).await.pop() {
            values.push(entry.value.as_i64().unwrap());
        }
    }
    writer.join().unwrap();
    assert_eq!(values, (0..N).collect::<Vec<_>>());
}

async fn publish_never_waits_on_a_slow_subscriber<S: Fresh>() {
    let (_keep, hub) = fresh_hub::<S>();
    let root = Path::root();
    let c = p("/w/p");
    let t = t("/w/p:t");
    hub.declare(&c, &t, series(int())).unwrap();
    let hub = std::sync::Arc::new(hub);
    // Far more than any bound on unsent events. Publishes run on their own
    // thread, so a publish that waits fails the test instead of hanging it.
    const N: i64 = 5_000;
    let publish_all = |base: i64| {
        let (hub, c, t) = (hub.clone(), c.clone(), t.clone());
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = Instant::now();
            for n in base..base + N {
                hub.publish(&c, &t, json!(n)).unwrap();
            }
            done.send(started.elapsed()).unwrap();
        });
        finished
            .recv_timeout(Duration::from_secs(60))
            .expect("publishes never finished")
    };
    let alone = publish_all(0);
    let mut slow = hub.subscribe(&root, &root, None, None).unwrap();
    let watched = publish_all(N);
    assert!(
        watched < alone * 3 + Duration::from_millis(200),
        "{N} publishes took {watched:?} with a slow subscriber, {alone:?} without"
    );

    // Its stream ends; it resumes from the last Seq it saw and gets the rest.
    let mut last = None;
    let mut values = Vec::new();
    loop {
        match tokio::time::timeout(WAIT, slow.next()).await {
            Ok(Ok(Event::Live(at))) => last = Some(at),
            Ok(Ok(event)) => {
                last = event.seq();
                if let Event::Published { entry, .. } = event {
                    values.push(entry.value.as_i64().unwrap());
                }
            }
            Ok(Err(end)) => {
                assert_eq!(end, End::Behind);
                break;
            }
            Err(_) => panic!("the slow stream neither ended nor kept up"),
        }
    }
    assert!(
        values.len() < N as usize,
        "nothing bounds the slow subscriber"
    );
    let mut resumed = hub.subscribe(&root, &root, None, last).unwrap();
    values.extend(
        published(&until_live(&mut resumed).await, &t)
            .iter()
            .map(|e| e.value.as_i64().unwrap()),
    );
    assert_eq!(values, (N..2 * N).collect::<Vec<_>>());
    // The hub carries on for everyone else.
    let mut fresh = hub.subscribe(&root, &root, None, None).unwrap();
    until_live(&mut fresh).await;
    let entry = hub.publish(&c, &t, json!(0)).unwrap();
    assert_eq!(
        take(&mut fresh, 1).await,
        vec![Event::Published { topic: t, entry }]
    );
}

both!(schema_first);

both!(a_removed_topic_is_gone);

both!(a_removed_topic_starts_fresh);

both!(access);

both!(every_value_fits_its_version);

both!(kind_is_fixed);

both!(one_order, flavor = "multi_thread", worker_threads = 4);

both!(
    resume_has_no_gap,
    flavor = "multi_thread",
    worker_threads = 4
);

both!(publish_never_waits_on_a_slow_subscriber);

/// A store or clock that fails, or a store that panics, in the middle of a
/// call: the call answers `Failed` (a panic reaches the caller), nothing is
/// saved or sent, and the next call works. Only `Memory` can be told to fail,
/// so this runs on it alone.
mod a_failed_port_changes_nothing {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;
    use hub::{Error, Hub};
    use hub_live_tokio::Broadcast;

    type MemoryHub = Hub<Memory, Broadcast, SetClock>;

    /// A hub with the series `/a:t` declared and a subscriber on `/` that has
    /// seen everything so far; also the hub's head.
    async fn rig(
        memory: Memory,
        clock: SetClock,
    ) -> (MemoryHub, hub::Subscription<hub_live_tokio::Receiver>, Seq) {
        let hub = Hub::new(memory, Broadcast::new(), clock);
        hub.declare(&Path::root(), &t("/a:t"), series(int()))
            .unwrap();
        let mut sub = hub
            .subscribe(&Path::root(), &Path::root(), None, None)
            .unwrap();
        let (_, head) = until_live_at(&mut sub).await;
        (hub, sub, head)
    }

    /// Nothing changed since `head`: the same head, no entries, a quiet
    /// subscriber; then the next publish works and lands above `head`.
    async fn nothing_changed_then_works(
        hub: &MemoryHub,
        sub: &mut hub::Subscription<hub_live_tokio::Receiver>,
        head: Seq,
    ) {
        let root = Path::root();
        let t = t("/a:t");
        let mut probe = hub.subscribe(&root, &root, None, None).unwrap();
        assert_eq!(until_live_at(&mut probe).await.1, head, "the head moved");
        assert_eq!(hub.latest(&root, &t).unwrap(), None);
        assert!(hub.range(&root, &t, ALL_TIME).unwrap().is_empty());
        assert!(quiet(sub).await, "a subscriber heard a failed call");
        let entry = hub.publish(&root, &t, json!(1)).unwrap();
        assert!(entry.seq > head);
        assert_eq!(
            take(sub, 1).await,
            vec![Event::Published { topic: t, entry }]
        );
    }

    fn failed<T: std::fmt::Debug>(r: Result<T, Error>) {
        assert!(matches!(r, Err(Error::Failed(_))), "{r:?}");
    }

    #[tokio::test]
    async fn memory_store_fails_every_call() {
        let memory = Memory::new();
        let switch = memory.switch();
        let (hub, mut sub, head) = rig(memory, SetClock::at(0)).await;
        switch.fail_after(0);
        failed(hub.publish(&Path::root(), &t("/a:t"), json!(1)));
        failed(hub.declare(&Path::root(), &t("/a:u"), series(int())));
        failed(hub.remove(&Path::root(), &p("/a"), None));
        switch.restore();
        nothing_changed_then_works(&hub, &mut sub, head).await;
    }

    /// `publish` and `declare` read the topic and the head, then save: the
    /// third call.
    #[tokio::test]
    async fn memory_store_fails_the_save() {
        let memory = Memory::new();
        let switch = memory.switch();
        let (hub, mut sub, head) = rig(memory, SetClock::at(0)).await;
        switch.fail_after(2);
        failed(hub.publish(&Path::root(), &t("/a:t"), json!(1)));
        switch.fail_after(2);
        failed(hub.declare(&Path::root(), &t("/a:u"), series(int())));
        // `remove` reads the topics and the head, then saves.
        for after in [1, 2] {
            switch.fail_after(after);
            failed(hub.remove(&Path::root(), &p("/a"), None));
        }
        switch.restore();
        assert_eq!(
            refused(hub.latest(&Path::root(), &t("/a:u"))),
            Refused::Undeclared
        );
        nothing_changed_then_works(&hub, &mut sub, head).await;
    }

    #[tokio::test]
    async fn clock_fails() {
        let clock = SetClock::at(0);
        let (hub, mut sub, head) = rig(Memory::new(), clock.clone()).await;
        clock.break_down();
        failed(hub.publish(&Path::root(), &t("/a:t"), json!(1)));
        clock.mend();
        nothing_changed_then_works(&hub, &mut sub, head).await;
    }

    #[tokio::test]
    async fn memory_store_panics() {
        let memory = Memory::new();
        let switch = memory.switch();
        let (hub, mut sub, head) = rig(memory, SetClock::at(0)).await;
        switch.panic_once();
        let attempt = catch_unwind(AssertUnwindSafe(|| {
            hub.publish(&Path::root(), &t("/a:t"), json!(1))
        }));
        assert!(attempt.is_err(), "the store did not panic");
        nothing_changed_then_works(&hub, &mut sub, head).await;
    }
}
