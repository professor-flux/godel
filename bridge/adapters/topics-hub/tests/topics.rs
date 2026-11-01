//! `HubTopics` and the bridge's moments against a real hub's calls, on a
//! stand-in server that records callers and can hang.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bridge::{Moment, Session, run};
use bridge_topics_hub::{DEADLINE, HubTopics};
use serde_json::{Map, Value, json};
use tokio::net::UnixListener;
use wire::{Build, Describe, Fault, Path};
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
        let topic = params
            .get("topic")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        Ok(Answer::Value(match method {
            "declare" => {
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
    run(&mut stand.topics(&session), &session, &Moment::Started).await;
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
    run(&mut stand.topics(&session), &session, &Moment::Prompted).await;
    let memory = stand.memory.lock().unwrap();
    assert_eq!(
        memory.entries["/notes/status"]["value"],
        json!({"state": "working", "worked": false})
    );
    assert!(memory.entries.contains_key("/notes/turn"));
}

#[tokio::test]
async fn a_moment_after_the_first_declares_nothing_more() {
    let stand = Stand::start().await;
    let session = session();
    run(&mut stand.topics(&session), &session, &Moment::Started).await;
    stand.memory.lock().unwrap().calls.clear();
    run(&mut stand.topics(&session), &session, &Moment::Ran).await;
    assert_eq!(stand.memory.lock().unwrap().calls, ["publish"]);
}

#[tokio::test]
async fn a_report_stands_against_the_turn_across_processes() {
    let stand = Stand::start().await;
    let session = session();
    run(&mut stand.topics(&session), &session, &Moment::Prompted).await;
    run(&mut stand.topics(&session), &session, &Moment::Ran).await;
    {
        let mut memory = stand.memory.lock().unwrap();
        memory.seq += 1;
        let seq = memory.seq;
        memory.entries.insert(
            "/notes/report".into(),
            json!({
                "seq": seq, "time": 0, "version": 1, "value": {},
            }),
        );
    }
    run(&mut stand.topics(&session), &session, &Moment::Ran).await;
    run(&mut stand.topics(&session), &session, &Moment::Stopped).await;
    let memory = stand.memory.lock().unwrap();
    assert_eq!(
        memory.entries["/notes/status"]["value"],
        json!({"state": "done", "report": "ok"})
    );
}

#[tokio::test]
async fn a_hung_hub_ends_the_moment() {
    let stand = Stand::start().await;
    stand.silent.store(true, Ordering::SeqCst);
    let session = session();
    let began = Instant::now();
    let told = run(&mut stand.topics(&session), &session, &Moment::Started).await;
    assert!(
        began.elapsed() < DEADLINE + Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    assert!(told.is_some_and(|text| text.contains("/notes/report")));
}

#[tokio::test]
async fn no_hub_still_tells_the_rules() {
    let dir = tempfile::tempdir().unwrap();
    let session = session();
    let mut topics = HubTopics::new(dir.path().join("none.sock"), Build(BUILD.into()), &session);
    let told = run(&mut topics, &session, &Moment::Started).await;
    assert!(told.is_some_and(|text| text.contains("/notes/report")));
}
