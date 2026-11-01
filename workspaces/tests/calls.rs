//! The daemon's calls over wire: each is served as `calls::describe` says,
//! as the caller that made it, and answers what the direct call answers.

// Test code: a failed step is a failed test. Clippy's own test exemption
// does not reach a test file's helpers outside `#[test]` functions.
#![allow(clippy::unwrap_used)]

mod support;

use std::time::Duration;

use serde_json::{Map, Value, json};
use support::{Fixture, View, WAIT, p, sh, user};
use wire::{Bytes, Fault, Kind};
use wire_rpc_socket::{Error, Stream};
use workspaces::calls::{describe, fault};
use workspaces::{Command, Event, Kind as ProcessKind, Output, Process, Status};

fn params(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// The fault a call over the socket answered.
fn faulted(answer: Result<Value, Error>) -> Fault {
    match answer {
        Err(Error::Fault(fault)) => fault,
        other => panic!("not a fault: {other:?}"),
    }
}

fn refusal(fault: &Fault) -> &str {
    match fault {
        Fault::Refused { name, .. } => name,
        other => panic!("not a refusal: {other:?}"),
    }
}

/// Whether `value` is bytes as wire carries them: base64 chunks.
fn is_bytes(value: &Value) -> bool {
    let chunks = value.as_array();
    chunks.is_some_and(|chunks| !chunks.is_empty() && chunks.iter().all(|c| c.is_string()))
}

/// The next item of a stream over the socket, as its raw JSON.
async fn next(stream: &mut Stream) -> Option<Result<Value, Error>> {
    tokio::time::timeout(WAIT, stream.next()).await.unwrap()
}

/// Reads items until one satisfies `done`, and gives it.
async fn until(stream: &mut Stream, done: impl Fn(&Value) -> bool) -> Value {
    loop {
        match next(stream).await {
            Some(Ok(value)) if done(&value) => return value,
            Some(Ok(_)) => {}
            other => panic!("the stream ended: {other:?}"),
        }
    }
}

/// Reads a stream to its end, and gives its items and the error that ended
/// it, if one did.
async fn drain(stream: &mut Stream) -> (usize, Option<Error>) {
    let mut items = 0;
    loop {
        match next(stream).await {
            Some(Ok(_)) => items += 1,
            Some(Err(e)) => return (items, Some(e)),
            None => return (items, None),
        }
    }
}

/// A direct watch's events up to and including `Live`.
async fn now(stream: &mut workspaces::Stream<Event>) -> Vec<Event> {
    let mut events = Vec::new();
    while events.last() != Some(&Event::Live) {
        let event = tokio::time::timeout(WAIT, stream.next()).await.unwrap();
        events.push(event.unwrap().unwrap());
    }
    events
}

#[tokio::test]
async fn every_call_is_served_as_described() {
    let describe = describe();
    let names: Vec<&str> = describe.calls().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["start", "run", "end", "send", "resize", "attach", "watch"]
    );

    let fx = Fixture::new();
    let ws = fx.open().await;
    let mut client = ws.client(&user()).await;
    let a = p("/a");
    let script = "printf ready.; read line; exit 0";

    // start answers the process the daemon records, its status by wire's
    // sum rule.
    let mut direct = ws.watch(&user(), &a).await.unwrap();
    assert_eq!(now(&mut direct).await, [Event::Live]);
    let start = json!({"path": "/a", "command": {"argv": ["sh", "-c", script], "env": []}, "kind": "Plain"});
    let started = client.call("start", params(start)).await.unwrap();
    assert_eq!(started["status"], json!("Running"));
    let started: Process = serde_json::from_value(started).unwrap();
    let changed = tokio::time::timeout(WAIT, direct.next()).await.unwrap();
    assert_eq!(changed, Some(Ok(Event::Changed(started.clone()))));
    assert_eq!(
        started,
        Process {
            path: a.clone(),
            command: sh(script),
            status: Status::Running,
            kind: ProcessKind::Plain,
            folder: fx.config.root.clone(),
        }
    );

    // A refusal is the direct call's, by its name, its definition its text.
    let again = json!({"path": "/a", "command": {"argv": ["true"], "env": []}, "kind": "Plain"});
    let refused = faulted(client.call("start", params(again)).await);
    let direct_refused = ws.start(&user(), &a, Command::new("true"), None).await;
    assert_eq!(refused, fault(direct_refused.unwrap_err()));
    assert_eq!(refusal(&refused), "Exists");
    assert_eq!(
        refused.to_string(),
        "a start or run at a path that is claimed, whose process is running, or whose holder cannot be read"
    );

    // The call is made as the caller the connection gives.
    let mut other = ws.client(&p("/z")).await;
    let input = json!({"path": "/a", "bytes": Bytes(Vec::new())});
    let out_of_reach = faulted(other.call("send", params(input)).await);
    let direct_out = ws.send(&p("/z"), &a, b"").await;
    assert_eq!(out_of_reach, fault(direct_out.unwrap_err()));
    assert_eq!(refusal(&out_of_reach), "OutOfReach");

    // What is not a call's params reaches no call: a send that did would
    // be answered.
    let scopes = fx.scopes();
    let malformed = [
        (
            "start",
            json!({"path": "a", "command": {"argv": ["true"], "env": []}, "kind": "Plain"}),
        ),
        ("send", json!({"path": "/a/", "bytes": Bytes(Vec::new())})),
        (
            "resize",
            json!({"path": "/a", "size": {"rows": 0, "cols": 80}}),
        ),
        (
            "start",
            json!({"path": "/m", "command": {"argv": [], "env": []}, "kind": "Plain"}),
        ),
        (
            "start",
            json!({"path": "/m", "command": {"argv": ["true"], "env": []}, "kind": "Session", "folder": "not/absolute"}),
        ),
        (
            "start",
            json!({"path": "/m", "command": {"argv": ["true"], "env": []}}),
        ),
    ];
    for (method, bad) in malformed {
        let answer = faulted(client.call(method, params(bad)).await);
        assert!(
            matches!(answer, Fault::Malformed(Kind::BadParams, _)),
            "{method}: {answer:?}"
        );
    }
    assert_eq!(fx.scopes(), scopes, "a malformed call started a holder");

    // attach gives the direct call's screen.
    View::attach(&ws, &user(), &a)
        .await
        .until_text("ready.")
        .await;
    let mut attach = ws.stream(&user(), "attach", &a).await.unwrap();
    let screen = next(&mut attach).await.unwrap().unwrap();
    assert_eq!(screen["Screen"][0], json!({"rows": 24, "cols": 80}));
    assert!(is_bytes(&screen["Screen"][1]), "{screen}");
    let mut direct_attach = ws.attach(&user(), &a).await.unwrap();
    let direct_screen = tokio::time::timeout(WAIT, direct_attach.next()).await;
    assert_eq!(
        Some(Ok(serde_json::from_value::<Output>(screen).unwrap())),
        direct_screen.unwrap()
    );
    drop(direct_attach);

    // resize answers what the direct call does, and the attach follows it.
    let resize = json!({"path": "/a", "size": {"rows": 30, "cols": 100}});
    let resized = client.call("resize", params(resize)).await.unwrap();
    let direct_resized = ws.resize(&user(), &a, support::size(30, 100)).await;
    assert_eq!(direct_resized, Ok(()));
    assert_eq!(resized, Value::Null, "() in wire's shapes");
    let raw = until(&mut attach, |v| v.get("Resized").is_some()).await;
    assert_eq!(raw, json!({"Resized": {"rows": 30, "cols": 100}}));

    // watch gives the direct call's events.
    let mut watch = ws.stream(&user(), "watch", &p("/")).await.unwrap();
    let mut events = Vec::new();
    loop {
        let raw = next(&mut watch).await.unwrap().unwrap();
        events.push(serde_json::from_value::<Event>(raw.clone()).unwrap());
        if raw == json!("Live") {
            break;
        }
    }
    let mut direct_watch = ws.watch(&user(), &p("/")).await.unwrap();
    assert_eq!(events, now(&mut direct_watch).await);

    // send queues the input; the process exits, and its attach ends with
    // no fault after `Exited`.
    let send = json!({"path": "/a", "bytes": Bytes(b"\n".to_vec())});
    assert_eq!(
        client.call("send", params(send)).await.unwrap(),
        Value::Null
    );
    // The terminal echoes the input.
    let echo = until(&mut attach, |v| v.get("Bytes").is_some()).await;
    assert!(is_bytes(&echo["Bytes"]), "{echo}");
    let exited = until(&mut attach, |v| v.get("Exited").is_some()).await;
    assert_eq!(exited, json!({"Exited": {"Exit": 0}}));
    assert!(
        next(&mut attach).await.is_none(),
        "an attach whose process exits ended with a fault"
    );
    let is_exit = |v: &Value| v.get("Changed").is_some_and(|c| c["status"] != "Running");
    let changed = until(&mut watch, is_exit).await;
    assert_eq!(changed["Changed"]["status"], json!({"Exited": {"Exit": 0}}));
    let input = json!({"path": "/a", "bytes": Bytes(Vec::new())});
    let not_running = faulted(client.call("send", params(input)).await);
    let direct_not_running = ws.send(&user(), &a, b"").await;
    assert_eq!(not_running, fault(direct_not_running.unwrap_err()));
    assert_eq!(refusal(&not_running), "NotRunning");

    // end answers as the direct call does; an attach of what it ends ends
    // with no fault.
    let b = p("/b");
    ws.start(&user(), &b, sh("printf up.; exec sleep 1000"), None)
        .await
        .unwrap();
    let mut viewer = ws.stream(&user(), "attach", &b).await.unwrap();
    next(&mut viewer).await.unwrap().unwrap();
    let ended = client.call("end", params(json!({"path": "/b"}))).await;
    assert_eq!(ended.unwrap(), Value::Null);
    let (_, fault_at_end) = drain(&mut viewer).await;
    assert!(
        fault_at_end.is_none(),
        "an attach of an ended process ended with {fault_at_end:?}"
    );
    until(&mut watch, |v| *v == json!({"Ended": "/b"})).await;
    let unknown = faulted(client.call("end", params(json!({"path": "/b"}))).await);
    assert_eq!(unknown, fault(ws.end(&user(), &b).await.unwrap_err()));
    assert_eq!(refusal(&unknown), "Unknown");

    // A process whose holder dies is saved, its status by wire's sum rule;
    // run answers as the direct call does, and starts it again.
    let c = p("/c");
    let (holder, _) = support::start_held(&ws, &c).await;
    support::kill(holder);
    let is_saved = |v: &Value| v.get("Changed").is_some_and(|c| c["path"] == "/c");
    let saved = until(&mut watch, |v| {
        is_saved(v) && v["Changed"]["status"] != "Running"
    })
    .await;
    assert_eq!(saved["Changed"]["status"], json!("Saved"));
    let saved: Event = serde_json::from_value(saved).unwrap();
    assert!(matches!(
        saved,
        Event::Changed(Process {
            status: Status::Saved,
            ..
        })
    ));
    let run = json!({"path": "/c", "size": {"rows": 30, "cols": 100}});
    let ran = client.call("run", params(run)).await.unwrap();
    assert_eq!(ran["status"], json!("Running"));
    let ran: Process = serde_json::from_value(ran).unwrap();
    assert_eq!(ran.command, sh(support::HELD));
    let again = faulted(client.call("run", params(json!({"path": "/c"}))).await);
    assert_eq!(again, fault(ws.run(&user(), &c, None).await.unwrap_err()));
    assert_eq!(refusal(&again), "Exists");
    let unknown = faulted(client.call("run", params(json!({"path": "/b"}))).await);
    assert_eq!(unknown, fault(ws.run(&user(), &b, None).await.unwrap_err()));
    assert_eq!(refusal(&unknown), "Unknown");
    let bad = json!({"path": "/c", "size": {"rows": 1, "cols": 0}});
    let answer = faulted(client.call("run", params(bad)).await);
    assert!(
        matches!(answer, Fault::Malformed(Kind::BadParams, _)),
        "{answer:?}"
    );

    // A viewer that falls behind sees its stream end with `Failed`.
    let flood = p("/flood");
    let script =
        "printf start.; head -c 30000000 /dev/zero | tr '\\0' x; echo; echo DONE.; exec sleep 1000";
    ws.start(&user(), &flood, sh(script), None).await.unwrap();
    let mut slow = ws.stream(&user(), "attach", &flood).await.unwrap();
    let deadline = tokio::time::Instant::now() + WAIT;
    while !View::attach(&ws, &user(), &flood)
        .await
        .contents()
        .contains("DONE.")
    {
        assert!(tokio::time::Instant::now() < deadline, "the flood stalled");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_, failed) = drain(&mut slow).await;
    assert!(
        matches!(failed, Some(Error::Fault(Fault::Failed(_)))),
        "{failed:?}"
    );
}
