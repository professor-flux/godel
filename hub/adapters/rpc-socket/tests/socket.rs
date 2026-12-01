//! `hub-rpc-socket` serves the core's calls as the core answers them.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hub::{Clock, Event, Failure, Hub, Name, Path, Schema, Span, Time, Topic};
use hub_clock_system::SystemClock;
use hub_datastore_sqlite::Sqlite;
use hub_live_tokio::Broadcast;
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio::net::UnixListener;
use wire::{Build, Fault, Kind};
use wire_rpc_socket::{Client, Error};

fn build() -> Build {
    Build("test".into())
}

fn path(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

/// The topic written as its `Display`, `<owner>:<name>`.
fn at(text: &str) -> Topic {
    let (owner, name) = text.split_once(':').expect("owner:name");
    Topic::new(path(owner), Name::parse(name).expect("a name"))
}

struct Served<C = SystemClock> {
    _dir: TempDir,
    socket: PathBuf,
    hub: Arc<Hub<Sqlite, Broadcast, C>>,
}

fn serve() -> Served {
    serve_on(SystemClock)
}

fn serve_on<C: Clock>(clock: C) -> Served<C> {
    let dir = tempfile::tempdir().expect("a tempdir");
    let store = Sqlite::open(&dir.path().join("hub.db")).expect("a store");
    let hub = Arc::new(Hub::new(store, Broadcast::new(), clock));
    let socket = dir.path().join("hub.sock");
    let listener = UnixListener::bind(&socket).expect("a socket");
    tokio::spawn(hub_rpc_socket::serve(listener, build(), Arc::clone(&hub)));
    Served {
        _dir: dir,
        socket,
        hub,
    }
}

impl<C> Served<C> {
    async fn client(&self, caller: &str) -> Client {
        Client::connect(&self.socket, &build(), path(caller))
            .await
            .expect("a client")
    }
}

fn params(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => panic!("not params: {other}"),
    }
}

fn schema(kind: &str, shape: Value) -> Value {
    json!({ "kind": kind, "shape": shape })
}

fn fault(result: Result<Value, Error>) -> Fault {
    match result {
        Err(Error::Fault(fault)) => fault,
        other => panic!("not a fault: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn socket_matches_core() {
    let served = serve();
    let hub = &served.hub;
    let me = path("/proj/agent");
    let topic = at("/proj/agent:t");
    let mut client = served.client("/proj/agent").await;

    let declared = client
        .call(
            "declare",
            params(json!({"name": "t", "schema": schema("State", json!({"type": "integer"}))})),
        )
        .await
        .expect("declare");
    assert_eq!(declared, json!(1));

    let published = client
        .call("publish", params(json!({"name": "t", "value": 7})))
        .await
        .expect("publish");
    let entry = hub.latest(&me, &topic).expect("latest").expect("an entry");
    assert_eq!(published, serde_json::to_value(&entry).expect("json"));

    let latest = client
        .call("latest", params(json!({"name": "t"})))
        .await
        .expect("latest");
    assert_eq!(latest, serde_json::to_value(Some(&entry)).expect("json"));

    let version = hub::Version(std::num::NonZeroU64::MIN);
    let shape = client
        .call("schema", params(json!({"name": "t", "version": 1})))
        .await
        .expect("schema");
    let core: Schema = hub.schema(&me, &topic, version).expect("schema");
    assert_eq!(shape, serde_json::to_value(core).expect("json"));

    let refused = fault(
        client
            .call(
                "publish",
                params(json!({"name": "t", "owner": "/other", "value": 1})),
            )
            .await,
    );
    assert_eq!(
        refused,
        Fault::Refused {
            name: "OutOfReach".into(),
            text: "the access rule does not let the caller touch the topic or path".into(),
        }
    );

    let mut want = hub
        .subscribe(&me, &path("/proj"), None, None)
        .expect("subscribe");
    let mut stream = served
        .client("/proj/agent")
        .await
        .stream("subscribe", params(json!({"owner": "/proj"})))
        .await
        .expect("stream");
    for _ in 0..3 {
        let event = want.next().await.expect("an event");
        let item = stream.next().await.expect("an item").expect("not a fault");
        assert_eq!(item, serde_json::to_value(&event).expect("json"));
    }
    hub.publish(&me, &topic, json!(8)).expect("publish");
    let event = want.next().await.expect("live");
    assert!(matches!(event, Event::Published { .. }));
    let item = stream.next().await.expect("an item").expect("not a fault");
    assert_eq!(item, serde_json::to_value(&event).expect("json"));

    let series = at("/proj/agent:s");
    client
        .call(
            "declare",
            params(json!({"name": "s", "schema": schema("Series", json!({"type": "integer"}))})),
        )
        .await
        .expect("declare");
    for n in 0..2 {
        client
            .call("publish", params(json!({"name": "s", "value": n})))
            .await
            .expect("publish");
    }
    let span = Span {
        from: Time(i64::MIN),
        to: Time(i64::MAX),
    };
    let ranged = client
        .call("range", params(json!({"name": "s", "span": span})))
        .await
        .expect("range");
    let core = hub.range(&me, &series, span).expect("range");
    assert_eq!(core.len(), 2);
    assert_eq!(ranged, serde_json::to_value(core).expect("json"));

    let removed = client
        .call(
            "remove",
            params(json!({"owner": "/proj/agent", "prefix": "s"})),
        )
        .await
        .expect("remove");
    assert_eq!(removed, json!([{"owner": "/proj/agent", "name": "s"}]));
    let gone = fault(client.call("latest", params(json!({"name": "s"}))).await);
    assert!(matches!(gone, Fault::Refused { name, .. } if name == "Undeclared"));
    // The series' Declared, its two entries, then its Removed, as the core's.
    let mut last = None;
    for _ in 0..4 {
        let event = want.next().await.expect("an event");
        let item = stream.next().await.expect("an item").expect("not a fault");
        assert_eq!(item, serde_json::to_value(&event).expect("json"));
        last = Some(event);
    }
    assert!(matches!(last, Some(Event::Removed { topic, .. }) if topic == series));
    a_slow_subscriber_ends_behind().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_publish_without_owner_lands_on_the_callers_topic() {
    let served = serve();
    let mut client = served.client("/p/s").await;
    client
        .call(
            "declare",
            params(
                json!({"name": "report", "schema": schema("State", json!({"type": "integer"}))}),
            ),
        )
        .await
        .expect("declare");
    client
        .call("publish", params(json!({"name": "report", "value": 5})))
        .await
        .expect("publish");
    let entry = served
        .hub
        .latest(&path("/"), &at("/p/s:report"))
        .expect("latest")
        .expect("an entry");
    assert_eq!(entry.value, json!(5));
    let given = client
        .call("latest", params(json!({"name": "report", "owner": "/p/s"})))
        .await
        .expect("latest");
    assert_eq!(given, serde_json::to_value(Some(&entry)).expect("json"));
}

#[test]
fn the_description_names_the_seven_calls() {
    let names: Vec<_> = hub::describe()
        .calls()
        .iter()
        .map(|c| c.name.clone())
        .collect();
    assert_eq!(
        names,
        [
            "declare",
            "publish",
            "remove",
            "schema",
            "latest",
            "range",
            "subscribe"
        ]
    );
    let describe = hub::describe();
    let subscribe = describe.call("subscribe").expect("subscribe");
    assert!(subscribe.is_stream());
    let optional: Vec<_> = describe
        .calls()
        .iter()
        .flat_map(|c| {
            c.params
                .iter()
                .filter(|p| !p.required)
                .map(|p| (c.name.as_str(), p.name.as_str()))
        })
        .collect();
    assert_eq!(
        optional,
        [
            ("declare", "owner"),
            ("publish", "owner"),
            ("remove", "prefix"),
            ("schema", "owner"),
            ("latest", "owner"),
            ("range", "owner"),
            ("subscribe", "owner"),
            ("subscribe", "name"),
            ("subscribe", "after"),
        ]
    );
}

/// A subscriber that never reads ends with `Refused("Behind")`.
async fn a_slow_subscriber_ends_behind() {
    let served = serve();
    let me = path("/proj/agent");
    let topic = at("/proj/agent:t");
    served
        .hub
        .declare(
            &me,
            &topic,
            serde_json::from_value(schema("Series", json!({"type": "string"}))).expect("schema"),
        )
        .expect("declare");
    let mut stream = served
        .client("/proj/agent")
        .await
        .stream("subscribe", params(json!({"owner": "/proj"})))
        .await
        .expect("stream");
    let big = "x".repeat(1024);
    for _ in 0..1024 + 500 {
        served
            .hub
            .publish(&me, &topic, json!(big))
            .expect("publish");
    }
    let end = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match stream.next().await {
                Some(Ok(_)) => {}
                Some(Err(Error::Fault(fault))) => break fault,
                other => panic!("the stream ended otherwise: {other:?}"),
            }
        }
    })
    .await
    .expect("the stream ends");
    assert!(
        matches!(end, Fault::Refused { ref name, .. } if name == "Behind"),
        "{end:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_stream_frees_its_pump() {
    let served = serve();
    let me = path("/proj/agent");
    let topic = at("/proj/agent:t");
    served
        .hub
        .declare(
            &me,
            &topic,
            serde_json::from_value(schema("Series", json!({"type": "integer"}))).expect("schema"),
        )
        .expect("declare");
    let baseline = Arc::strong_count(&served.hub);
    let mut stream = served
        .client("/proj/agent")
        .await
        .stream("subscribe", params(json!({"owner": "/proj"})))
        .await
        .expect("stream");
    stream.next().await.expect("an item").expect("not a fault");
    assert!(Arc::strong_count(&served.hub) > baseline, "the pump runs");
    drop(stream);

    for n in 0..2048 {
        served.hub.publish(&me, &topic, json!(n)).expect("publish");
    }

    let freed = tokio::time::timeout(Duration::from_secs(5), async {
        while Arc::strong_count(&served.hub) > baseline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(freed.is_ok(), "the pump of a closed stream ends");

    let mut stream = served
        .client("/proj/agent")
        .await
        .stream("subscribe", params(json!({"owner": "/proj"})))
        .await
        .expect("stream");
    loop {
        let item = stream.next().await.expect("an item").expect("not a fault");
        if item.get("Live").is_some() {
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_params_are_malformed() {
    let served = serve();
    let mut client = served.client("/proj/agent").await;
    client
        .call(
            "declare",
            params(json!({"name": "t", "schema": schema("Series", json!({"type": "integer"}))})),
        )
        .await
        .expect("declare");
    for (method, p) in [
        ("schema", json!({"name": "t", "version": 0})),
        ("latest", json!({"name": "/proj/agent/t"})),
    ] {
        let got = fault(client.call(method, params(p)).await);
        assert!(
            matches!(got, Fault::Malformed(Kind::BadParams, _)),
            "{got:?}"
        );
    }
    let empty = client
        .call(
            "range",
            params(json!({"name": "t", "span": {"from": 10, "to": 5}})),
        )
        .await
        .expect("range");
    assert_eq!(empty, json!([]));
}

/// A clock that panics when read.
struct Panics;

impl Clock for Panics {
    fn now(&self) -> Result<Time, Failure> {
        panic!("the clock panics")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_panics_answers_failed() {
    let served = serve_on(Panics);
    let mut client = served.client("/proj/agent").await;
    client
        .call(
            "declare",
            params(json!({"name": "t", "schema": schema("Series", json!({"type": "integer"}))})),
        )
        .await
        .expect("declare");
    let got = fault(
        client
            .call("publish", params(json!({"name": "t", "value": 1})))
            .await,
    );
    assert!(matches!(got, Fault::Failed(_)), "{got:?}");
    // The connection, and the hub, still serve.
    let latest = client
        .call("latest", params(json!({"name": "t"})))
        .await
        .expect("latest");
    assert_eq!(latest, json!(null));
}
