//! Keeps the mux's views in the hub, over wire-rpc-socket.

use std::path::PathBuf;
use std::time::Duration;

use hub::{Entry, Kind, Refused, Schema, Version};
use mux::{Failed, Kept, Name, View, Views, topic};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;
use wire::{Build, Fault, Path, Topic, schema_of};
use wire_rpc_socket::{Client, Error};

/// How long a call to the hub, its wait for the connection and connecting
/// included, may take before it fails.
pub const HUB_TIMEOUT: Duration = Duration::from_secs(2);

/// Views kept as `State` topics `mux-<name>` of owner `/` in the hub at
/// `socket`, written as caller `/`, in the hub's contract types.
pub struct HubViews {
    socket: PathBuf,
    build: Build,
    client: Mutex<Option<Client>>,
}

impl HubViews {
    /// Views kept in the hub listening on `socket`, which runs `build`.
    pub fn new(socket: PathBuf, build: Build) -> HubViews {
        HubViews {
            socket,
            build,
            client: Mutex::new(None),
        }
    }

    /// Calls the hub, connecting first when no connection is held, and reads
    /// its answer as `T`; a lost connection, or one that gives no answer in
    /// time, is dropped, so the next call connects again.
    async fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T, Failed> {
        self.read(method, params)
            .await?
            .ok_or_else(|| Failed(format!("{method}: the topic is not declared")))
    }

    /// As `call`, but a topic never declared, or removed, is none.
    async fn read<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Option<T>, Failed> {
        let Value::Object(params) = params else {
            return Err(Failed("a call's params are an object".into()));
        };
        let silent = || {
            Failed(format!(
                "the hub did not answer within {} s",
                HUB_TIMEOUT.as_secs()
            ))
        };
        // The bound covers the wait for the connection, held by a call on
        // another view, as well as the call.
        let due = tokio::time::Instant::now() + HUB_TIMEOUT;
        let Ok(mut held) = tokio::time::timeout_at(due, self.client.lock()).await else {
            return Err(silent());
        };
        let answer = tokio::time::timeout_at(due, self.ask(&mut held, method, params)).await;
        let answer = match answer {
            Ok(Err(Error::Fault(Fault::Refused { name, .. }))) if undeclared(&name) => {
                return Ok(None);
            }
            Ok(answer) => answer.map_err(failed)?,
            Err(_) => {
                *held = None;
                return Err(silent());
            }
        };
        serde_json::from_value(answer.clone())
            .map(Some)
            .map_err(|e| Failed(format!("{method} answered {answer}: {e}")))
    }

    async fn ask(
        &self,
        held: &mut Option<Client>,
        method: &str,
        params: Map<String, Value>,
    ) -> Result<Value, Error> {
        if held.is_none() {
            let client = Client::connect(&self.socket, &self.build, Path::root()).await?;
            *held = Some(client);
        }
        let Some(client) = held.as_mut() else {
            return Err(Error::Lost("no connection".into()));
        };
        let answer = client.call(method, params).await;
        if matches!(answer, Err(Error::NoDaemon(_) | Error::Lost(_))) {
            *held = None;
        }
        answer
    }

    /// Declares the view's topic; the version the hub names for its shape.
    async fn declare(&self, topic: &Topic) -> Result<Version, Failed> {
        let params = json!({"owner": topic.owner, "name": topic.name, "schema": shape()});
        self.call("declare", params).await
    }
}

/// The shape a view's topic is declared with.
fn shape() -> Schema {
    Schema {
        kind: Kind::State,
        shape: schema_of::<View>(),
    }
}

/// Whether `name` is the hub's refusal of a topic never declared, or removed,
/// as the hub's own mapping names it.
fn undeclared(name: &str) -> bool {
    let undeclared = Fault::from(hub::Error::from(Refused::Undeclared));
    matches!(undeclared, Fault::Refused { name: theirs, .. } if theirs == name)
}

fn failed(error: Error) -> Failed {
    Failed(error.to_string())
}

impl Views for HubViews {
    /// Reads only, so a view asked for by a name never saved leaves the hub
    /// as it was: an entry is ours when the version it was written under has
    /// this build's shape.
    async fn load(&self, name: &Name) -> Result<Kept, Failed> {
        let topic = topic(name);
        let params = json!({"owner": topic.owner, "name": topic.name});
        let latest: Option<Option<Entry>> = self.read("latest", params).await?;
        let Some(entry) = latest.flatten() else {
            return Ok(Kept::Empty);
        };
        let params = json!({"owner": topic.owner, "name": topic.name, "version": entry.version});
        let written: Option<Schema> = self.read("schema", params).await?;
        Ok(Some(entry)
            .filter(|_| written == Some(shape()))
            .and_then(|entry| serde_json::from_value::<View>(entry.value).ok())
            .map_or(Kept::Empty, Kept::Found))
    }

    async fn save(&self, name: &Name, view: &View) -> Result<(), Failed> {
        let topic = topic(name);
        let value = serde_json::to_value(view).map_err(|e| Failed(e.to_string()))?;
        self.declare(&topic).await?;
        let params = json!({"owner": topic.owner, "name": topic.name, "value": value});
        self.call::<Entry>("publish", params).await.map(drop)
    }
}
