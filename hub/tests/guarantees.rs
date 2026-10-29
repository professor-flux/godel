//! One test per guarantee of `hub/docs/design.md` §2, named as there.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

use common::*;
use hub::{Event, Kind, Path, Refused, Schema, Seq, Version};
use proptest::prelude::*;
use serde_json::json;

fn v(n: u64) -> Version {
    Version(NonZeroU64::new(n).unwrap())
}

#[tokio::test]
async fn schema_first() {
    let (_dir, hub) = hub();
    let c = p("/w/p");
    let mut live = hub.subscribe(&c, &p("/w"), None).unwrap();
    assert!(until_live(&mut live).await.is_empty());

    for (topic, kind) in [("/w/p/t", Kind::State), ("/w/p/s", Kind::Series)] {
        let t = p(topic);
        hub.declare(&c, &t, Schema { kind, shape: int() }).unwrap();
        hub.publish(&c, &t, json!(1)).unwrap();
        hub.declare(
            &c,
            &t,
            Schema {
                kind,
                shape: string(),
            },
        )
        .unwrap();
        hub.publish(&c, &t, json!("a")).unwrap();
    }
    let events = take(&mut live, 8).await;
    assert_schema_first(&events);

    // A state whose entry is on an old version: a fresh view must carry that
    // version's Declared too, not only the current one's.
    let u = p("/w/p/u");
    hub.declare(&c, &u, state(int())).unwrap();
    hub.publish(&c, &u, json!(1)).unwrap();
    hub.declare(&c, &u, state(string())).unwrap();
    let mut fresh = hub.subscribe(&c, &p("/w"), None).unwrap();
    let view = until_live(&mut fresh).await;
    assert_schema_first(&view);
    assert_eq!(published(&view, &u).len(), 1);

    let mut resumed = hub.subscribe(&c, &p("/w"), Some(Seq(0))).unwrap();
    assert_schema_first(&until_live(&mut resumed).await);

    // Resumed from any Seq, on a wide path or a narrow one, an entry still
    // follows its version's Declared, whether it is held or arrives live.
    let topics = [p("/w/p/t"), p("/w/p/s"), p("/w/p/u")];
    let seqs: Vec<Seq> = dump(&hub).await.iter().filter_map(Event::seq).collect();
    for after in seqs {
        for path in ["/w", "/w/p/t", "/w/p/s", "/w/p/u"] {
            let path = p(path);
            let mut sub = hub.subscribe(&c, &path, Some(after)).unwrap();
            let mut events = until_live(&mut sub).await;
            for t in &topics {
                hub.publish(&c, t, json!("x")).unwrap();
            }
            let live = topics.iter().filter(|t| t.is_at_or_below(&path)).count();
            events.extend(take(&mut sub, live).await);
            assert_schema_first(&events);
        }
    }
    // Resumed from the hub's last Seq, nothing is held, and live entries
    // still follow their Declared.
    for path in ["/w", "/w/p/t", "/w/p/s", "/w/p/u"] {
        let path = p(path);
        let mut probe = hub.subscribe(&c, &path, None).unwrap();
        let (_, last) = until_live_at(&mut probe).await;
        let mut sub = hub.subscribe(&c, &path, Some(last)).unwrap();
        let mut events = until_live(&mut sub).await;
        for t in &topics {
            hub.publish(&c, t, json!("x")).unwrap();
        }
        let live = topics.iter().filter(|t| t.is_at_or_below(&path)).count();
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

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn nothing_is_edited(ops in ops()) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (_dir, hub) = hub();
        let c = p("/w/p");
        let topics = ["/w/p/s0", "/w/p/s1", "/w/p/k0", "/w/p/k1"].map(p);
        let kind = |i: usize| if i < 2 { Kind::State } else { Kind::Series };
        // Both shapes accept every number, so every publish is accepted; the
        // float in the second must read back exactly for a redeclare of it
        // to make no version.
        let shapes = [json!({}), json!({ "type": "number", "default": 0.30000000000000004 })];
        let mut current = [(v(1), 0usize); 4];

        let mut schemas: HashMap<(Path, Version), Schema> = HashMap::new();
        let mut accepted: Vec<Vec<hub::Entry>> = vec![Vec::new(); 4];
        for (i, t) in topics.iter().enumerate() {
            let schema = Schema { kind: kind(i), shape: shapes[0].clone() };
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
                    let schema = Schema { kind: kind(i), shape: shapes[usize::from(b)].clone() };
                    let version = hub.declare(&c, &topics[i], schema.clone()).unwrap();
                    let (was, shape) = current[i];
                    if shape == usize::from(b) {
                        prop_assert_eq!(version, was, "a redeclare of the current shape made a version");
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
}

#[tokio::test]
async fn access() {
    let (_dir, hub) = hub();
    let root = Path::root();
    let c = p("/w/p");
    // Topics others own, for the reads.
    hub.declare(&p("/w/q"), &p("/w/q/t"), series(int()))
        .unwrap();
    hub.declare(&p("/v/q"), &p("/v/q/t"), series(int()))
        .unwrap();
    hub.declare(&p("/wx/q"), &p("/wx/q/t"), series(int()))
        .unwrap();

    // Writes reach a topic strictly below the caller, by whole segments.
    hub.declare(&c, &p("/w/p/t"), series(int())).unwrap();
    hub.declare(&c, &p("/w/p/t/u"), state(int())).unwrap();
    hub.publish(&c, &p("/w/p/t"), json!(1)).unwrap();
    hub.declare(&root, &p("/x"), state(int())).unwrap();

    // Reads reach a path at or below the caller's workspace.
    hub.latest(&c, &p("/w/q/t")).unwrap();
    hub.range(&c, &p("/w/q/t"), ALL_TIME).unwrap();
    hub.schema(&c, &p("/w/q/t"), v(1)).unwrap();
    hub.subscribe(&c, &p("/w"), None).unwrap();
    hub.subscribe(&c, &p("/w/q"), Some(Seq(0))).unwrap();
    hub.subscribe(&root, &root, None).unwrap();

    let before = dump(&hub).await;
    let out = Refused::OutOfReach;
    for topic in ["/w/p", "/w/q/t", "/w/pq/t", "/w", "/"] {
        let t = p(topic);
        assert_eq!(
            refused(hub.declare(&c, &t, series(int()))),
            out,
            "declare {topic}"
        );
        assert_eq!(
            refused(hub.publish(&c, &t, json!(2))),
            out,
            "publish {topic}"
        );
    }
    assert_eq!(refused(hub.declare(&root, &root, state(int()))), out);
    // A sibling's topic is readable but not writable.
    assert_eq!(refused(hub.publish(&c, &p("/w/q/t"), json!(2))), out);
    for topic in ["/v/q/t", "/wx/q/t"] {
        let t = p(topic);
        assert_eq!(refused(hub.latest(&c, &t)), out, "latest {topic}");
        assert_eq!(refused(hub.range(&c, &t, ALL_TIME)), out, "range {topic}");
        assert_eq!(refused(hub.schema(&c, &t, v(1))), out, "schema {topic}");
    }
    for path in ["/", "/wx", "/v"] {
        assert_eq!(
            refused(hub.subscribe(&c, &p(path), None)),
            out,
            "subscribe {path}"
        );
    }
    // Reach is checked before anything else.
    assert_eq!(refused(hub.publish(&c, &p("/v/none"), json!("x"))), out);
    assert_eq!(refused(hub.declare(&c, &p("/v/q/t"), state(json!(3)))), out);
    assert_eq!(refused(hub.range(&c, &p("/v/none"), ALL_TIME)), out);
    assert_eq!(refused(hub.schema(&c, &p("/v/q/t"), v(9))), out);
    assert_eq!(refused(hub.subscribe(&c, &root, Some(Seq(u64::MAX)))), out);
    // Refusals for other reasons change nothing either.
    refused(hub.publish(&c, &p("/w/p/t"), json!("x")));
    refused(hub.publish(&c, &p("/w/p/none"), json!(1)));
    refused(hub.declare(&c, &p("/w/p/t"), state(int())));
    refused(hub.declare(&c, &p("/w/p/t"), series(json!(3))));

    assert_eq!(dump(&hub).await, before, "a refused call changed the store");
}

#[tokio::test]
async fn every_value_fits_its_version() {
    let (_dir, hub) = hub();
    let c = p("/w/p");
    for (topic, kind) in [("/w/p/t", Kind::State), ("/w/p/s", Kind::Series)] {
        let t = p(topic);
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

#[tokio::test]
async fn kind_is_fixed() {
    let (_dir, hub) = hub();
    let c = p("/w/p");
    let t = p("/w/p/t");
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_order() {
    let (_dir, hub) = hub();
    let hub = std::sync::Arc::new(hub);
    let root = Path::root();
    let mut early = hub.subscribe(&root, &root, None).unwrap();
    assert!(until_live(&mut early).await.is_empty());

    const WRITERS: usize = 4;
    const EACH: usize = 100;
    let writers: Vec<_> = (0..WRITERS)
        .map(|w| {
            let hub = hub.clone();
            std::thread::spawn(move || {
                let c = p(&format!("/w/p{w}"));
                let t = c.child("t").unwrap();
                let k = c.child("k").unwrap();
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_has_no_gap() {
    let (_dir, hub) = hub();
    let hub = std::sync::Arc::new(hub);
    let root = Path::root();
    let c = p("/w/p");
    let (k, s) = (p("/w/p/k"), p("/w/p/s"));
    let mut live = hub.subscribe(&root, &root, None).unwrap();
    until_live(&mut live).await;
    hub.declare(&c, &k, state(int())).unwrap();
    hub.declare(&c, &s, series(int())).unwrap();
    for n in 0..10 {
        hub.publish(&c, if n % 2 == 0 { &k } else { &s }, json!(n))
            .unwrap();
    }
    hub.declare(&c, &s, series(json!({}))).unwrap();
    hub.publish(&c, &s, json!(10)).unwrap();
    let seen = take(&mut live, 14).await;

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
        let mut sub = hub.subscribe(&root, &root, Some(after)).unwrap();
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
    hub.subscribe(&root, &root, Some(last)).unwrap();
    assert_eq!(
        refused(hub.subscribe(&root, &root, Some(Seq(last.0 + 1)))),
        Refused::Ahead
    );

    // A subscriber that saw no event resumes from the Seq its Live carried,
    // and loses nothing that came after.
    let fresh_path = p("/w/p/fresh");
    let mut empty = hub.subscribe(&c, &fresh_path, None).unwrap();
    let (none, at) = until_live_at(&mut empty).await;
    assert!(none.is_empty());
    assert_eq!(at, last, "Live carries the hub's last Seq");
    let f = p("/w/p/fresh/s");
    hub.declare(&c, &f, series(int())).unwrap();
    let entry = hub.publish(&c, &f, json!(1)).unwrap();
    drop(empty);
    let mut back = hub.subscribe(&c, &fresh_path, Some(at)).unwrap();
    let got = until_live(&mut back).await;
    assert_eq!(published(&got, &f), vec![entry]);
    assert_schema_first(&got);

    // Subscribing while publishes race: the series arrives whole.
    let t = p("/w/p/race");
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
    let mut sub = hub.subscribe(&c, &t, Some(from)).unwrap();
    let mut values = Vec::new();
    while values.len() < N as usize {
        if let Some(Event::Published { entry, .. }) = take(&mut sub, 1).await.pop() {
            values.push(entry.value.as_i64().unwrap());
        }
    }
    writer.join().unwrap();
    assert_eq!(values, (0..N).collect::<Vec<_>>());
}

#[tokio::test]
async fn publish_never_waits_on_a_slow_subscriber() {
    let (_dir, hub) = hub();
    let root = Path::root();
    let c = p("/w/p");
    let t = p("/w/p/t");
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
    let mut slow = hub.subscribe(&root, &root, None).unwrap();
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
            Ok(Some(Event::Live(at))) => last = Some(at),
            Ok(Some(event)) => {
                last = event.seq();
                if let Event::Published { entry, .. } = event {
                    values.push(entry.value.as_i64().unwrap());
                }
            }
            Ok(None) => break,
            Err(_) => panic!("the slow stream neither ended nor kept up"),
        }
    }
    assert!(
        values.len() < N as usize,
        "nothing bounds the slow subscriber"
    );
    let mut resumed = hub.subscribe(&root, &root, last).unwrap();
    values.extend(
        published(&until_live(&mut resumed).await, &t)
            .iter()
            .map(|e| e.value.as_i64().unwrap()),
    );
    assert_eq!(values, (N..2 * N).collect::<Vec<_>>());
    // The hub carries on for everyone else.
    let mut fresh = hub.subscribe(&root, &root, None).unwrap();
    until_live(&mut fresh).await;
    let entry = hub.publish(&c, &t, json!(0)).unwrap();
    assert_eq!(
        take(&mut fresh, 1).await,
        vec![Event::Published { topic: t, entry }]
    );
}
