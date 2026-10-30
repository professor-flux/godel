//! Keeps the mux's views in the hub, over wire-rpc-socket.

use std::path::PathBuf;
use std::time::Duration;

use hub::{Entry, Kind, Schema, Version};
use mux::{Failed, Kept, Name, View, Views, topic};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;
use wire::{Build, Path, schema_of};
use wire_rpc_socket::{Client, Error};

/// How long a call to the hub, its wait for the connection and connecting
/// included, may take before it fails.
pub const HUB_TIMEOUT: Duration = Duration::from_secs(2);

/// Views kept as `State` topics `/mux-<name>` of the hub at `socket`, written
/// as caller `/`, in the hub's contract types.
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
            Ok(answer) => answer?,
            Err(_) => {
                *held = None;
                return Err(silent());
            }
        };
        serde_json::from_value(answer.clone())
            .map_err(|e| Failed(format!("{method} answered {answer}: {e}")))
    }

    async fn ask(
        &self,
        held: &mut Option<Client>,
        method: &str,
        params: Map<String, Value>,
    ) -> Result<Value, Failed> {
        if held.is_none() {
            let client = Client::connect(&self.socket, &self.build, Path::root())
                .await
                .map_err(failed)?;
            *held = Some(client);
        }
        let Some(client) = held.as_mut() else {
            return Err(Failed("no connection".into()));
        };
        let answer = client.call(method, params).await;
        if matches!(answer, Err(Error::NoDaemon(_) | Error::Lost(_))) {
            *held = None;
        }
        answer.map_err(failed)
    }

    /// Declares the view's topic; the version the hub names for its shape.
    async fn declare(&self, topic: &Path) -> Result<Version, Failed> {
        let schema = Schema {
            kind: Kind::State,
            shape: schema_of::<View>(),
        };
        self.call("declare", json!({"topic": topic, "schema": schema}))
            .await
    }
}

fn failed(error: Error) -> Failed {
    Failed(error.to_string())
}

impl Views for HubViews {
    async fn load(&self, name: &Name) -> Result<Kept, Failed> {
        let topic = topic(name);
        let declared = self.declare(&topic).await?;
        let latest: Option<Entry> = self.call("latest", json!({"topic": topic})).await?;
        Ok(latest
            .filter(|entry| entry.version == declared)
            .and_then(|entry| serde_json::from_value::<View>(entry.value).ok())
            .map_or(Kept::Empty, Kept::Found))
    }

    async fn save(&self, name: &Name, view: &View) -> Result<(), Failed> {
        let topic = topic(name);
        let value = serde_json::to_value(view).map_err(|e| Failed(e.to_string()))?;
        self.declare(&topic).await?;
        self.call::<Entry>("publish", json!({"topic": topic, "value": value}))
            .await
            .map(drop)
    }
}
