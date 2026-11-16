//! `HubTopics` and the bridge's moments against a real hub's calls, on a
//! stand-in server that records callers and can hang.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bridge::{Conversation, Moment, Session, Topics, run};
use bridge_topics_hub::{DEADLINE, HubTopics};
use serde_json::{Map, Value, json};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use wire::{Build, Describe, Fault, Name, Path, Topic};
use wire_rpc_socket::{Answer, Handler, serve};

const BUILD: &str = "test-1";

#[derive(Default)]
struct Memory {
    seq: u64,
    declared: HashMap<String, Vec<Value>>,
    entries: HashMap<String, Value>,
    callers: Vec<String>,
    calls: Vec<String>,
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
        memory.calls.push(method.to_owned());
        // A topic is kept as `<owner>:<name>`, the owner the caller where
        // the call gives none, as the hub does.
        let owner = match params.get("owner") {
            Some(owner) => serde_json::from_value(owner.clone()).unwrap(),
            None => caller.clone(),
        };
        if method == "subscribe" {
            return Ok(held_at(&memory, &owner));
        }
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let topic = format!("{owner}:{name}");
        Ok(Answer::Value(match method {
            "declare" => {
                let kind = &params["schema"]["kind"];
                let earlier = memory.declared.get(&topic).and_then(|d| d.last());
                if earlier.is_some_and(|schema| &schema["kind"] != kind) {
                    return Err(Fault::refused("KindFixed", "a topic keeps its kind"));
                }
                memory
                    .declared
                    .entry(topic)
                    .or_default()
                    .push(params["schema"].clone());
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
            "latest" => memory.entries.get(&topic).cloned().unwrap_or(Value::Null),
            other => return Err(Fault::refused("Unknown", other)),
        }))
    }
}

/// What a subscribe at `owner` streams: every entry of a topic whose owner
/// is at or below it, as the hub's subscription reaches, then `Live`.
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
    events.push(json!({"Live": memory.seq}));
    let (items, rx) = mpsc::channel(events.len());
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

    fn topics(&self, session: &Session) -> HubTopics {
        HubTopics::new(self.socket.clone(), Build(BUILD.into()), session)
    }
}

fn session() -> Session {
    Session::new(Path::parse("/notes").unwrap()).unwrap()
}

#[tokio::test]
async fn every_call_is_made_as_godel_path() {
    let stand = Stand::start().await;
    let session = session();
    run(
        &mut stand.topics(&session),
        &session,
        &Moment::Started,
        None,
    )
    .await;
    let memory = stand.memory.lock().unwrap();
    assert!(!memory.callers.is_empty());
    assert!(
        memory.callers.iter().all(|c| c == "/notes"),
        "{:?}",
        memory.callers
    );
}

#[tokio::test]
async fn a_prompt_declares_the_topics() {
    let stand = Stand::start().await;
    let session = session();
    run(
        &mut stand.topics(&session),
        &session,
        &Moment::Prompted,
        None,
    )
    .await;
    let memory = stand.memory.lock().unwrap();
    assert_eq!(
        memory.entries["/notes:status"]["value"],
        json!({"state": "working", "worked": false})
    );
    assert!(memory.entries.contains_key("/notes:turn"));
}

#[tokio::test]
async fn a_moment_after_the_first_declares_nothing_more() {
    let stand = Stand::start().await;
    let session = session();
    run(
        &mut stand.topics(&session),
        &session,
        &Moment::Started,
        None,
    )
    .await;
    stand.memory.lock().unwrap().calls.clear();
    run(&mut stand.topics(&session), &session, &Moment::Ran, None).await;
    assert_eq!(stand.memory.lock().unwrap().calls, ["publish"]);
}

#[tokio::test]
async fn a_report_stands_against_the_turn_across_processes() {
    let stand = Stand::start().await;
    let session = session();
    run(
        &mut stand.topics(&session),
        &session,
        &Moment::Prompted,
        None,
    )
    .await;
    run(&mut stand.topics(&session), &session, &Moment::Ran, None).await;
    {
        let mut memory = stand.memory.lock().unwrap();
        memory.seq += 1;
        let seq = memory.seq;
        memory.entries.insert(
            "/notes:report".into(),
            json!({
                "seq": seq, "time": 0, "version": 1, "value": {},
            }),
        );
    }
    run(&mut stand.topics(&session), &session, &Moment::Ran, None).await;
    run(
        &mut stand.topics(&session),
        &session,
        &Moment::Stopped,
        None,
    )
    .await;
    let memory = stand.memory.lock().unwrap();
    assert_eq!(
        memory.entries["/notes:status"]["value"],
        json!({"state": "done", "report": "ok"})
    );
}

#[tokio::test]
async fn a_hung_hub_ends_the_moment() {
    let stand = Stand::start().await;
    stand.silent.store(true, Ordering::SeqCst);
    let session = session();
    let began = Instant::now();
    let told = run(
        &mut stand.topics(&session),
        &session,
        &Moment::Started,
        None,
    )
    .await;
    assert!(
        began.elapsed() < DEADLINE + Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(
        told,
        Some(bridge::Held::default()),
        "told, with nothing held"
    );
}

#[tokio::test]
async fn no_hub_still_tells_the_rules() {
    let dir = tempfile::tempdir().unwrap();
    let session = session();
    let mut topics = HubTopics::new(dir.path().join("none.sock"), Build(BUILD.into()), &session);
    let told = run(&mut topics, &session, &Moment::Started, None).await;
    assert_eq!(
        told,
        Some(bridge::Held::default()),
        "told, with nothing held"
    );
}

#[tokio::test]
async fn a_conversation_is_kept_after_the_status() {
    let stand = Stand::start().await;
    let session = session();
    let conversation = Conversation::Claude {
        id: "0c72da8c-b336-4d38-9d45-ecde1d4decd9".into(),
        transcript: "/t/c1.jsonl".into(),
        resuming: false,
    };
    let moment = &Moment::Prompted;
    run(
        &mut stand.topics(&session),
        &session,
        moment,
        Some(&conversation),
    )
    .await;
    let memory = stand.memory.lock().unwrap();
    let kept = &memory.entries["/notes:conversation"];
    assert_eq!(kept["value"], serde_json::to_value(&conversation).unwrap());
    assert!(kept["seq"].as_u64() > memory.entries["/notes:status"]["seq"].as_u64());
}

#[tokio::test]
async fn a_refused_declare_leaves_the_others() {
    let stand = Stand::start().await;
    let session = session();
    stand
        .memory
        .lock()
        .unwrap()
        .declared
        .insert("/notes:tasks".into(), vec![json!({"kind": "Series"})]);
    let conversation = Conversation::Claude {
        id: "0c72da8c-b336-4d38-9d45-ecde1d4decd9".into(),
        transcript: "/t/c1.jsonl".into(),
        resuming: false,
    };
    let moment = &Moment::Prompted;
    run(
        &mut stand.topics(&session),
        &session,
        moment,
        Some(&conversation),
    )
    .await;
    let memory = stand.memory.lock().unwrap();
    assert!(memory.entries.contains_key("/notes:conversation"));
    assert!(memory.declared.contains_key("/notes:report"));
}

fn topic(owner: &str, name: &str) -> Topic {
    Topic::new(Path::parse(owner).unwrap(), Name::parse(name).unwrap())
}

/// A stand-in holding a memory and its neighbours at a session `/p/s` and
/// its project `/p`.
async fn kept() -> Stand {
    let stand = Stand::start().await;
    {
        let mut memory = stand.memory.lock().unwrap();
        for (key, text) in [
            ("/p/s:memory/a", "own"),
            ("/p/s:memory2", "another name"),
            ("/p/s:report", "not a memory"),
            ("/p/s/x:memory/z", "a process's"),
            ("/p:memory/b", "shared"),
            ("/p/t:memory/c", "a sibling's"),
        ] {
            memory.seq += 1;
            let entry = json!({"seq": memory.seq, "time": 0, "version": 1, "value": text});
            memory.entries.insert(key.into(), entry);
        }
    }
    stand
}

fn session_at(text: &str) -> Session {
    Session::new(Path::parse(text).unwrap()).unwrap()
}

#[tokio::test]
async fn below_takes_the_exact_owner_and_the_names_at_or_below() {
    let stand = kept().await;
    let session = session_at("/p/s");
    let memory = Name::parse("memory").unwrap();
    let mut topics = stand.topics(&session);
    let own = topics.below(session.path(), &memory).await.unwrap();
    assert_eq!(own, [(topic("/p/s", "memory/a"), json!("own"))]);
    let mut topics = stand.topics(&session);
    let project = topics
        .below(&Path::parse("/p").unwrap(), &memory)
        .await
        .unwrap();
    assert_eq!(project, [(topic("/p", "memory/b"), json!("shared"))]);
}

#[tokio::test]
async fn a_start_holds_its_own_memories_then_its_projects() {
    let stand = kept().await;
    let session = session_at("/p/s");
    let held = run(
        &mut stand.topics(&session),
        &session,
        &Moment::Started,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        held.memories,
        [
            (topic("/p/s", "memory/a"), json!("own")),
            (topic("/p", "memory/b"), json!("shared")),
        ]
    );
    let memory = stand.memory.lock().unwrap();
    assert!(
        memory.callers.iter().all(|c| c == "/p/s"),
        "{:?}",
        memory.callers
    );
}
