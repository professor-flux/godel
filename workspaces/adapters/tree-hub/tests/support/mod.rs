//! A stand-in hub: the declare, schema, latest and publish calls, in memory,
//! checked against the hub's own description.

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

/// The hub's own refusal of a topic, or a version of it, never declared.
fn undeclared() -> Fault {
    hub::Error::from(hub::Refused::Undeclared).into()
}

/// What the hub keeps: each topic's schemas, numbered from 1, and its latest
/// entry; and every call it took, as (method, caller, topic), each topic
/// written `<owner>:<name>`.
#[derive(Default)]
struct Memory {
    schemas: HashMap<String, Vec<Value>>,
    entries: HashMap<String, Value>,
    seq: u64,
    calls: Vec<(String, String, String)>,
    /// A method that answers this fault, as a hub whose store fails.
    failing: Option<(String, Fault)>,
}

impl Memory {
    fn declare(&mut self, topic: &str, schema: Value) -> u64 {
        let schemas = self.schemas.entry(topic.into()).or_default();
        if schemas.last() != Some(&schema) {
            schemas.push(schema);
        }
        schemas.len() as u64
    }

    fn publish(&mut self, topic: &str, value: Value) -> Result<Value, Fault> {
        let version = self
            .schemas
            .get(topic)
            .map(Vec::len)
            .ok_or_else(undeclared)?;
        self.seq += 1;
        let entry = json!({"seq": self.seq, "time": 0, "version": version, "value": value});
        self.entries.insert(topic.into(), entry.clone());
        Ok(entry)
    }

    fn schema(&self, topic: &str, version: u64) -> Result<Value, Fault> {
        let schemas = self.schemas.get(topic).ok_or_else(undeclared)?;
        let at = usize::try_from(version).ok().and_then(|v| v.checked_sub(1));
        at.and_then(|at| schemas.get(at))
            .cloned()
            .ok_or_else(undeclared)
    }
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
        // The topic as `<owner>:<name>`, with the owner as sent: a call that
        // leaves it out is kept as `:<name>`, not as the caller's.
        let topic = format!(
            "{}:{}",
            params["owner"].as_str().unwrap_or_default(),
            params["name"].as_str().unwrap_or_default()
        );
        let mut memory = self
            .memory
            .lock()
            .map_err(|_| Fault::Failed("poisoned".into()))?;
        memory
            .calls
            .push((method.into(), caller.to_string(), topic.clone()));
        if let Some((_, fault)) = memory.failing.as_ref().filter(|(m, _)| m == method) {
            return Err(fault.clone());
        }
        let value = match method {
            "declare" => json!(memory.declare(&topic, params["schema"].clone())),
            "schema" => memory.schema(&topic, params["version"].as_u64().unwrap_or(0))?,
            "latest" => {
                if !memory.schemas.contains_key(&topic) {
                    return Err(undeclared());
                }
                memory.entries.get(&topic).cloned().unwrap_or(Value::Null)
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
    running: Option<Runtime>,
    _dir: tempfile::TempDir,
}

impl Hub {
    pub fn start() -> Hub {
        Hub::start_as(BUILD)
    }

    /// A hub that runs `build`.
    pub fn start_as(build: &str) -> Hub {
        let dir = tempfile::tempdir().expect("a dir");
        let mut hub = Hub {
            socket: dir.path().join("hub.sock"),
            memory: Arc::default(),
            silent: Arc::default(),
            running: None,
            _dir: dir,
        };
        hub.serve(build);
        hub
    }

    fn serve(&mut self, build: &str) {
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
        let handler = Arc::new(Calls {
            describe: hub::describe(),
            memory: Arc::clone(&self.memory),
            silent: Arc::clone(&self.silent),
        });
        let listener = {
            let _guard = runtime.enter();
            UnixListener::bind(&self.socket).expect("binds")
        };
        runtime.spawn(serve(listener, Build(build.into()), handler));
        self.running = Some(runtime);
    }

    /// Serves again on the same socket, from the same memory.
    pub fn restart(&mut self) {
        self.serve(BUILD);
    }

    /// Stops serving and drops every connection; the memory stays.
    pub fn stop(&mut self) {
        if let Some(runtime) = self.running.take() {
            runtime.shutdown_background();
        }
        let _ = std::fs::remove_file(&self.socket);
    }

    /// While silent, the hub accepts calls and never answers them.
    pub fn hang(&self, silent: bool) {
        self.silent.store(silent, Ordering::SeqCst);
    }

    /// Makes `method` answer `Failed` from now on.
    pub fn fail(&self, method: &str) {
        let fault = Fault::Failed("the store failed".into());
        self.memory.lock().expect("memory").failing = Some((method.into(), fault));
    }

    /// Makes `method` answer the hub's refusal `OutOfReach` from now on.
    pub fn refuse(&self, method: &str) {
        let fault = hub::Error::from(hub::Refused::OutOfReach).into();
        self.memory.lock().expect("memory").failing = Some((method.into(), fault));
    }

    /// The schema declared at `version` of `topic`.
    pub fn declared(&self, topic: &str, version: u64) -> Value {
        let memory = self.memory.lock().expect("memory");
        memory.schema(topic, version).expect("declared")
    }

    /// Every call taken, as (method, caller, topic).
    pub fn calls(&self) -> Vec<(String, String, String)> {
        self.memory.lock().expect("memory").calls.clone()
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A hub that is wedged: its socket takes connections into the kernel's
/// backlog and nothing ever reads them, so not even the build is answered.
pub struct Wedged {
    pub socket: PathBuf,
    _listener: std::os::unix::net::UnixListener,
    _dir: tempfile::TempDir,
}

impl Wedged {
    pub fn start() -> Wedged {
        let dir = tempfile::tempdir().expect("a dir");
        let socket = dir.path().join("hub.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).expect("binds");
        Wedged {
            socket,
            _listener: listener,
            _dir: dir,
        }
    }
}
