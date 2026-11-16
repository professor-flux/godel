//! A stand-in hub: the declare, latest, schema and publish calls, in memory.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::net::UnixListener;
use tokio::runtime::Runtime;
use wire::{Build, Describe, Fault, Path};
use wire_rpc_socket::{Answer, Handler, serve};

/// The build both sides run.
pub const BUILD: &str = "test-1";

/// What the hub keeps: each topic's shapes, numbered from 1, and its latest
/// entry; each topic written `<owner>:<name>`.
#[derive(Default)]
struct Memory {
    shapes: HashMap<String, Vec<Value>>,
    declares: usize,
    writes: usize,
    entries: HashMap<String, Value>,
    seq: u64,
}

impl Memory {
    fn declare(&mut self, topic: &str, shape: Value) -> u64 {
        let shapes = self.shapes.entry(topic.into()).or_default();
        if shapes.last() != Some(&shape) {
            shapes.push(shape);
        }
        shapes.len() as u64
    }

    fn publish(&mut self, topic: &str, value: Value) -> Result<Value, Fault> {
        let version = self
            .shapes
            .get(topic)
            .map(Vec::len)
            .ok_or_else(|| Fault::refused("Undeclared", "the topic was never declared"))?;
        self.seq += 1;
        let entry = json!({"seq": self.seq, "time": 0, "version": version, "value": value});
        self.entries.insert(topic.into(), entry.clone());
        Ok(entry)
    }
}

struct Calls {
    describe: Describe,
    memory: Arc<Mutex<Memory>>,
    silent: Arc<AtomicBool>,
    refusals: Arc<Mutex<HashMap<String, String>>>,
}

impl Handler for Calls {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        _caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        // Every call but the two reads may write: `declare`, `publish`,
        // `remove`, or any other.
        if !matches!(method, "latest" | "schema") {
            let mut memory = self
                .memory
                .lock()
                .map_err(|_| Fault::Failed("poisoned".into()))?;
            memory.writes += 1;
            if method == "declare" {
                memory.declares += 1;
            }
        }
        if self.silent.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let refusal = self
            .refusals
            .lock()
            .map_err(|_| Fault::Failed("poisoned".into()))?
            .get(method)
            .cloned();
        if let Some(name) = refusal {
            return Err(Fault::refused(name, "refused on cue"));
        }
        // The topic as `<owner>:<name>`, with the owner as sent: a call that
        // leaves it out is kept as `:<name>`, not as the caller's.
        let field = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or_default();
        let topic = format!("{}:{}", field("owner"), field("name"));
        let mut memory = self
            .memory
            .lock()
            .map_err(|_| Fault::Failed("poisoned".into()))?;
        let value = match method {
            "declare" => json!(memory.declare(&topic, params["schema"].clone())),
            "latest" => {
                if !memory.shapes.contains_key(&topic) {
                    return Err(Fault::refused("Undeclared", "the topic was never declared"));
                }
                memory.entries.get(&topic).cloned().unwrap_or(Value::Null)
            }
            "schema" => {
                let version = params["version"].as_u64().unwrap_or_default();
                let shapes = memory.shapes.get(&topic);
                let shape = version
                    .checked_sub(1)
                    .and_then(|i| shapes?.get(usize::try_from(i).ok()?));
                match shape {
                    Some(shape) => shape.clone(),
                    None => {
                        return Err(Fault::refused("Undeclared", "no such version"));
                    }
                }
            }
            "publish" => memory.publish(&topic, params["value"].clone())?,
            other => return Err(Fault::Failed(format!("the stand-in has no {other}"))),
        };
        Ok(Answer::Value(value))
    }
}

/// A hub on a socket in a temporary directory, which can stop and come back
/// with the memory it had.
pub struct Hub {
    pub socket: PathBuf,
    memory: Arc<Mutex<Memory>>,
    silent: Arc<AtomicBool>,
    refusals: Arc<Mutex<HashMap<String, String>>>,
    running: Option<Runtime>,
    _dir: tempfile::TempDir,
}

impl Hub {
    pub fn start() -> Hub {
        let dir = tempfile::tempdir().expect("a dir");
        let mut hub = Hub {
            socket: dir.path().join("hub.sock"),
            memory: Arc::default(),
            silent: Arc::default(),
            refusals: Arc::default(),
            running: None,
            _dir: dir,
        };
        hub.restart();
        hub
    }

    /// Serves again on the same socket, from the same memory.
    pub fn restart(&mut self) {
        self.stop();
        let _ = std::fs::remove_file(&self.socket);
        // Its own runtime, so that stopping drops every connection too.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        // The hub's own description, so the adapter's params are checked
        // against the hub's contract.
        let describe = hub::describe();
        let handler = Arc::new(Calls {
            describe,
            memory: Arc::clone(&self.memory),
            silent: Arc::clone(&self.silent),
            refusals: Arc::clone(&self.refusals),
        });
        let listener = {
            let _guard = runtime.enter();
            UnixListener::bind(&self.socket).expect("binds")
        };
        runtime.spawn(serve(listener, Build(BUILD.into()), handler));
        self.running = Some(runtime);
    }

    /// Stops serving and drops every connection; the memory stays.
    pub fn stop(&mut self) {
        if let Some(runtime) = self.running.take() {
            runtime.shutdown_background();
        }
    }

    /// While silent, the hub accepts calls and never answers them.
    pub fn hang(&self, silent: bool) {
        self.silent.store(silent, Ordering::SeqCst);
    }

    /// From now on, refuses every `method` call by the refusal `name`.
    pub fn refuse(&self, method: &str, name: &str) {
        self.refusals
            .lock()
            .expect("refusals")
            .insert(method.into(), name.into());
    }

    /// Records a second version of the topic, of another shape.
    pub fn declare_newer(&self, topic: &str) {
        self.memory
            .lock()
            .expect("memory")
            .declare(topic, json!({"kind": "State", "shape": {"type": "string"}}));
    }

    /// How many `declare` calls have reached the hub over its socket, of any
    /// topic, refused or unanswered ones included; the stand-in's own are not.
    pub fn declares(&self) -> usize {
        self.memory.lock().expect("memory").declares
    }

    /// How many calls that may write, all but `latest` and `schema`, have
    /// reached the hub over its socket, as `declares` counts them.
    pub fn writes(&self) -> usize {
        self.memory.lock().expect("memory").writes
    }

    /// How many versions the topic has had declared; none if never declared.
    pub fn versions(&self, topic: &str) -> usize {
        self.memory
            .lock()
            .expect("memory")
            .shapes
            .get(topic)
            .map_or(0, Vec::len)
    }

    /// Publishes under the topic's current version, as any caller could.
    pub fn publish(&self, topic: &str, value: Value) {
        self.memory
            .lock()
            .expect("memory")
            .publish(topic, value)
            .expect("the topic is declared");
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.stop();
    }
}
