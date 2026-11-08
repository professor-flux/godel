//! The daemon's calls over wire: each is served as `calls::describe` says,
//! as the caller that made it, and answers what the direct call answers.

// Test code: a failed step is a failed test. Clippy's own test exemption
// does not reach a test file's helpers outside `#[test]` functions.
#![allow(clippy::unwrap_used)]

mod support;

use std::time::Duration;

use serde_json::{Map, Value, json};
use support::{Fixture, View, WAIT, label, p, sh, user};
use wire::{Bytes, Fault, Kind};
use wire_rpc_socket::{Error, Stream};
use workspaces::calls::{describe, fault};
use workspaces::{Command, Event, Kind as ProcessKind, Output, Process, Project, Status};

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
        [
            "make", "start", "run", "rename", "end", "send", "resize", "attach", "watch"
        ]
    );

    let fx = Fixture::new();
    let ws = fx.open().await;
    let mut client = ws.client(&user()).await;
    let a = p("/process1");
    let script = "printf ready.; read line; exit 0";

    // start answers the process the daemon records, at the path it drew,
    // its status by wire's sum rule.
    let mut direct = ws.watch(&user(), &a).await.unwrap();
    assert_eq!(now(&mut direct).await, [Event::Live]);
    ws.ids.script("process1");
    let start = json!({"parent": "/", "label": "a", "command": {"argv": ["sh", "-c", script], "env": []}, "kind": "Plain"});
    let started = client.call("start", params(start)).await.unwrap();
    assert_eq!(started["status"], json!("Running"));
    let started: Process = serde_json::from_value(started).unwrap();
    let changed = tokio::time::timeout(WAIT, direct.next()).await.unwrap();
    assert_eq!(changed, Some(Ok(Event::Changed(started.clone()))));
    assert_eq!(
        started,
        Process {
            path: a.clone(),
            label: label("a"),
            command: sh(script),
            status: Status::Running,
            kind: ProcessKind::Plain,
            folder: fx.config.root.clone(),
        }
    );

    // A refusal is the direct call's, by its name, its definition its text.
    let again = json!({"parent": "/", "label": "a", "command": {"argv": ["true"], "env": []}, "kind": "Plain"});
    let refused = faulted(client.call("start", params(again)).await);
    let direct_refused = ws
        .start(&user(), &user(), "a", Command::new("true"), None)
        .await;
    assert_eq!(refused, fault(direct_refused.unwrap_err()));
    assert_eq!(refusal(&refused), "Taken");
    assert_eq!(
        refused.to_string(),
        "a make, start or rename to a label a sibling has, or that a start under way claims"
    );

    // make answers the project the daemon records, at the path it drew;
    // a start in it goes below it.
    ws.ids.script("project1");
    let make = json!({"label": "godel", "folder": fx.config.root});
    let made = client.call("make", params(make)).await.unwrap();
    let made: Project = serde_json::from_value(made).unwrap();
    let project = p("/project1");
    assert_eq!(
        made,
        Project {
            path: project.clone(),
            label: label("godel"),
            folder: fx.config.root.clone(),
        }
    );
    let session = json!({"parent": project, "label": "main", "command": {"argv": ["sh", "-c", "exec sleep 1000"], "env": []}, "kind": "Session"});
    let session = client.call("start", params(session)).await.unwrap();
    let session: Process = serde_json::from_value(session).unwrap();
    assert_eq!(session.path.parent(), project);
    assert_eq!(session.kind, ProcessKind::Session);
    let taken = json!({"label": "godel", "folder": fx.config.root});
    let taken = faulted(client.call("make", params(taken)).await);
    let direct_taken = ws.make(&user(), label("godel"), ws.root.clone()).await;
    assert_eq!(taken, fault(direct_taken.unwrap_err()));
    assert_eq!(refusal(&taken), "Taken");
    // A label's bound is counted once it is trimmed, over the wire as in a
    // direct call.
    let padded = json!({"label": format!(" {}", "a".repeat(64)), "folder": fx.config.root});
    let padded = client.call("make", params(padded)).await.unwrap();
    let padded: Project = serde_json::from_value(padded).unwrap();
    assert_eq!(padded.label, label(&"a".repeat(64)));

    // rename answers as the direct call does, and a watch shows it.
    let mut renames = ws.watch(&user(), &project).await.unwrap();
    now(&mut renames).await;
    let rename = json!({"path": project, "label": "godel 2"});
    assert_eq!(
        client.call("rename", params(rename)).await.unwrap(),
        Value::Null
    );
    let renamed = tokio::time::timeout(WAIT, renames.next()).await.unwrap();
    let project_now = Project {
        label: label("godel 2"),
        ..made
    };
    assert_eq!(renamed, Some(Ok(Event::Project(project_now))));
    let rename = json!({"path": "/nope", "label": "x"});
    let unknown = faulted(client.call("rename", params(rename)).await);
    let direct_unknown = ws.rename(&user(), &p("/nope"), label("x")).await;
    assert_eq!(unknown, fault(direct_unknown.unwrap_err()));
    assert_eq!(refusal(&unknown), "Unknown");

    // The call is made as the caller the connection gives.
    let mut other = ws.client(&p("/z")).await;
    let input = json!({"path": a, "bytes": Bytes(Vec::new())});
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
            json!({"parent": "a", "label": "m", "command": {"argv": ["true"], "env": []}, "kind": "Plain"}),
        ),
        (
            "send",
            json!({"path": format!("{a}/"), "bytes": Bytes(Vec::new())}),
        ),
        (
            "resize",
            json!({"path": a, "size": {"rows": 0, "cols": 80}}),
        ),
        (
            "start",
            json!({"parent": "/", "label": "m", "command": {"argv": [], "env": []}, "kind": "Plain"}),
        ),
        (
            "start",
            json!({"parent": project, "label": "m", "command": {"argv": ["true"], "env": []}, "kind": "Session", "folder": "not/absolute"}),
        ),
        (
            "start",
            json!({"parent": "/", "label": "m", "command": {"argv": ["true"], "env": []}}),
        ),
        (
            "start",
            json!({"parent": "/", "label": "", "command": {"argv": ["true"], "env": []}, "kind": "Plain"}),
        ),
        (
            "start",
            json!({"path": "/m", "command": {"argv": ["true"], "env": []}, "kind": "Plain"}),
        ),
        ("make", json!({"label": "\u{7}", "folder": fx.config.root})),
        ("make", json!({"label": "m", "folder": "not/absolute"})),
        ("rename", json!({"path": a, "label": " "})),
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
    let resize = json!({"path": a, "size": {"rows": 30, "cols": 100}});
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
    let send = json!({"path": a, "bytes": Bytes(b"\n".to_vec())});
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
    let input = json!({"path": a, "bytes": Bytes(Vec::new())});
    let not_running = faulted(client.call("send", params(input)).await);
    let direct_not_running = ws.send(&user(), &a, b"").await;
    assert_eq!(not_running, fault(direct_not_running.unwrap_err()));
    assert_eq!(refusal(&not_running), "NotRunning");

    // run with a command runs it in place of the kept one, and keeps it.
    let command = json!({"argv": ["sh", "-c", "printf again.; exec sleep 1000"], "env": []});
    let run = json!({"path": a, "command": command});
    let ran = client.call("run", params(run)).await.unwrap();
    let ran: Process = serde_json::from_value(ran).unwrap();
    assert_eq!(ran.status, Status::Running);
    assert_eq!(ran.command, sh("printf again.; exec sleep 1000"));
    assert_eq!(ran.label, label("a"));
    View::attach(&ws, &user(), &a)
        .await
        .until_text("again.")
        .await;

    // end answers as the direct call does; an attach of what it ends ends
    // with no fault.
    let b = ws
        .start(
            &user(),
            &user(),
            "b",
            sh("printf up.; exec sleep 1000"),
            None,
        )
        .await
        .unwrap()
        .path;
    let mut viewer = ws.stream(&user(), "attach", &b).await.unwrap();
    next(&mut viewer).await.unwrap().unwrap();
    let ended = client.call("end", params(json!({"path": b}))).await;
    assert_eq!(ended.unwrap(), Value::Null);
    let (_, fault_at_end) = drain(&mut viewer).await;
    assert!(
        fault_at_end.is_none(),
        "an attach of an ended process ended with {fault_at_end:?}"
    );
    until(&mut watch, |v| *v == json!({"Ended": b})).await;
    let unknown = faulted(client.call("end", params(json!({"path": b}))).await);
    assert_eq!(unknown, fault(ws.end(&user(), &b).await.unwrap_err()));
    assert_eq!(refusal(&unknown), "Unknown");

    // A process whose holder dies is saved, its status by wire's sum rule;
    // run answers as the direct call does, and starts it again.
    let (c, holder, _) = support::start_held(&ws, &user(), "c").await;
    support::kill(holder);
    let c_path = c.clone();
    let is_saved = |v: &Value| v.get("Changed").is_some_and(|c| c["path"] == json!(c_path));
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
    let run = json!({"path": c, "size": {"rows": 30, "cols": 100}});
    let ran = client.call("run", params(run)).await.unwrap();
    assert_eq!(ran["status"], json!("Running"));
    let ran: Process = serde_json::from_value(ran).unwrap();
    assert_eq!(ran.command, sh(support::HELD));
    let again = faulted(client.call("run", params(json!({"path": c}))).await);
    assert_eq!(
        again,
        fault(ws.run(&user(), &c, None, None).await.unwrap_err())
    );
    assert_eq!(refusal(&again), "Exists");
    let unknown = faulted(client.call("run", params(json!({"path": b}))).await);
    assert_eq!(
        unknown,
        fault(ws.run(&user(), &b, None, None).await.unwrap_err())
    );
    assert_eq!(refusal(&unknown), "Unknown");
    let bad = json!({"path": c, "size": {"rows": 1, "cols": 0}});
    let answer = faulted(client.call("run", params(bad)).await);
    assert!(
        matches!(answer, Fault::Malformed(Kind::BadParams, _)),
        "{answer:?}"
    );

    // A viewer that falls behind sees its stream end with `Failed`.
    let script =
        "printf start.; head -c 30000000 /dev/zero | tr '\\0' x; echo; echo DONE.; exec sleep 1000";
    let flood = ws.start(&user(), &user(), "flood", sh(script), None).await;
    let flood = flood.unwrap().path;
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
