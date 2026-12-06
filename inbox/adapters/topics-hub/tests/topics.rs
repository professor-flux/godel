//! `HubTopics` against a real hub's calls, on a stand-in server that records
//! callers, streams what it holds and can hang.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use inbox::{Held, Topics};
use inbox_topics_hub::{DEADLINE, HubTopics};
use serde_json::{Map, Value, json};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use wire::{Build, Describe, Fault, Name, Path, Topic};
use wire_rpc_socket::{Answer, Handler, serve};

const BUILD: &str = "test-1";

#[derive(Default)]
struct Memory {
    seq: u64,
    declared: HashMap<String, Value>,
    entries: HashMap<String, Value>,
    removed: Vec<String>,
    callers: Vec<String>,
    /// Whether a subscribe's stream ends before `Live`, as a daemon closing
    /// the connection does.
    ends_early: bool,
}

struct Calls {
    describe: Describe,
    memory: Arc<Mutex<Memory>>,
    silent: Arc<AtomicBool>,
}

impl Handler for Calls {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        if self.silent.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let mut memory = self.memory.lock().unwrap();
        memory.callers.push(caller.to_string());
        let owner = match params.get("owner") {
            Some(owner) => serde_json::from_value(owner.clone()).unwrap(),
            None => caller.clone(),
        };
        if method == "subscribe" {
            assert!(params.get("name").is_none(), "a subscribe names no topic");
            return Ok(held_at(&memory, &owner));
        }
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let topic = format!("{owner}:{name}");
        Ok(Answer::Value(match method {
            "declare" => {
                memory.declared.insert(topic, params["schema"].clone());
                json!(1)
            }
            "publish" => {
                if !memory.declared.contains_key(&topic) {
                    return Err(Fault::refused("Undeclared", "never declared"));
                }
                memory.seq += 1;
                let entry = json!({
                    "seq": memory.seq, "time": 0, "version": 1, "value": params["value"],
                });
                memory.entries.insert(topic, entry.clone());
                entry
            }
            other => return Err(Fault::refused("Unknown", other)),
        }))
    }
}

/// What a subscribe at `owner` streams: every entry of a topic whose owner is
/// at or below it, then each removal, then `Live`.
fn held_at(memory: &Memory, owner: &Path) -> Answer {
    let mut events: Vec<Value> = memory
        .entries
        .iter()
        .filter_map(|(key, entry)| {
            let (at, name) = key.split_once(':')?;
            let at = Path::parse(at).ok()?;
            at.is_at_or_below(owner).then(
                || json!({"Published": {"topic": {"owner": at, "name": name}, "entry": entry}}),
            )
        })
        .collect();
    events.sort_by_key(|event| event["Published"]["entry"]["seq"].as_u64());
    for key in &memory.removed {
        let (at, name) = key.split_once(':').unwrap();
        let at = Path::parse(at).unwrap();
        if at.is_at_or_below(owner) {
            events.push(json!({"Removed": {"seq": 99, "topic": {"owner": at, "name": name}}}));
        }
    }
    if !memory.ends_early {
        events.push(json!({"Live": memory.seq}));
    }
    let (items, rx) = mpsc::channel(events.len().max(1));
    for event in events {
        items.try_send(Ok(event)).unwrap();
    }
    Answer::Stream(rx)
}

struct Stand {
    socket: PathBuf,
    memory: Arc<Mutex<Memory>>,
    silent: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

impl Stand {
    async fn start() -> Stand {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hub.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let memory = Arc::new(Mutex::new(Memory::default()));
        let silent = Arc::new(AtomicBool::new(false));
        let calls = Calls {
            describe: hub::describe(),
            memory: Arc::clone(&memory),
            silent: Arc::clone(&silent),
        };
        tokio::spawn(serve(listener, Build(BUILD.into()), Arc::new(calls)));
        Stand {
            socket,
            memory,
            silent,
            _dir: dir,
        }
    }

    fn topics(&self, caller: &str) -> HubTopics {
        HubTopics::new(
            self.socket.clone(),
            Build(BUILD.into()),
            Path::parse(caller).unwrap(),
        )
    }

    /// Holds `key` (`<owner>:<name>`) as a published `value`.
    fn hold(&self, key: &str, value: Value) {
        let mut memory = self.memory.lock().unwrap();
        memory.seq += 1;
        let entry = json!({"seq": memory.seq, "time": 0, "version": 1, "value": value});
        memory.entries.insert(key.into(), entry);
    }
}

fn topic(owner: &str, name: &str) -> Topic {
    Topic::new(Path::parse(owner).unwrap(), Name::parse(name).unwrap())
}

fn name(text: &str) -> Name {
    Name::parse(text).unwrap()
}

#[tokio::test]
async fn every_call_is_made_as_the_caller() {
    let stand = Stand::start().await;
    stand.hold("/a:intake/x", json!(1));
    let mut topics = stand.topics("/inbox");
    let id = inbox::ItemId::parse("y").unwrap();
    let (t, schema) = inbox::declares_intake(&Path::parse("/inbox").unwrap(), &id);
    topics.declare(&t, schema).await.unwrap();
    topics.publish(&t, json!(2)).await.unwrap();
    topics.held(&Path::root(), &name("intake")).await.unwrap();
    let memory = stand.memory.lock().unwrap();
    assert_eq!(memory.callers.len(), 3);
    assert!(
        memory.callers.iter().all(|c| c == "/inbox"),
        "{:?}",
        memory.callers
    );
    assert_eq!(memory.entries["/inbox:intake/y"]["value"], json!(2));
}

#[tokio::test]
async fn held_reads_every_owner_below_and_only_names_below_the_prefix() {
    let stand = Stand::start().await;
    stand.hold("/a:intake/x", json!("x"));
    stand.hold("/b:intake/y", json!("y"));
    stand.hold("/a:status", json!("s"));
    stand.hold("/p:inbox/x", json!("p"));
    stand.hold("/q/r:intake/z", json!("z"));
    let mut topics = stand.topics("/inbox");
    let all = topics.held(&Path::root(), &name("intake")).await.unwrap();
    assert_eq!(
        all,
        Held(vec![
            (topic("/a", "intake/x"), json!("x")),
            (topic("/b", "intake/y"), json!("y")),
            (topic("/q/r", "intake/z"), json!("z")),
        ])
    );
    let below = topics
        .held(&Path::parse("/q").unwrap(), &name("intake"))
        .await
        .unwrap();
    assert_eq!(below, Held(vec![(topic("/q/r", "intake/z"), json!("z"))]));
    let projects = topics.held(&Path::root(), &name("inbox")).await.unwrap();
    assert_eq!(projects, Held(vec![(topic("/p", "inbox/x"), json!("p"))]));
}

#[tokio::test]
async fn held_drops_removed_topics() {
    let stand = Stand::start().await;
    stand.hold("/a:intake/x", json!("x"));
    stand.hold("/b:intake/y", json!("y"));
    stand
        .memory
        .lock()
        .unwrap()
        .removed
        .push("/a:intake/x".into());
    let held = stand
        .topics("/inbox")
        .held(&Path::root(), &name("intake"))
        .await
        .unwrap();
    assert_eq!(held, Held(vec![(topic("/b", "intake/y"), json!("y"))]));
}

#[tokio::test]
async fn a_silent_hub_fails_within_the_deadline() {
    let stand = Stand::start().await;
    stand.silent.store(true, Ordering::SeqCst);
    let mut topics = stand.topics("/inbox");
    let began = Instant::now();
    let failed = topics
        .held(&Path::root(), &name("intake"))
        .await
        .unwrap_err();
    assert!(
        began.elapsed() < DEADLINE + Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    assert!(failed.0.contains("did not answer"), "{failed:?}");
}

#[tokio::test]
async fn a_subscription_that_ends_before_live_fails() {
    let stand = Stand::start().await;
    stand.hold("/a:intake/x", json!("x"));
    stand.memory.lock().unwrap().ends_early = true;
    let failed = stand
        .topics("/inbox")
        .held(&Path::root(), &name("intake"))
        .await
        .unwrap_err();
    assert!(failed.0.contains("ended before Live"), "{failed:?}");
}
