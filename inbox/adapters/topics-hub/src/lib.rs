//! The inbox's topics, in the hub, over wire-rpc-socket.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use hub::Event;
use inbox::{Failed, Held, Topics};
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};
use wire::{Build, Name, Path, Topic};
use wire_rpc_socket::{Client, Error};

/// How long one call may spend on the hub, all its hub calls together.
pub const DEADLINE: Duration = Duration::from_secs(5);

/// The hub at `socket`, reached as the caller until the deadline.
pub struct HubTopics {
    socket: PathBuf,
    build: Build,
    caller: Path,
    due: Instant,
    client: Option<Client>,
}

impl HubTopics {
    /// The hub listening on `socket`, which runs `build`, as `caller`.
    pub fn new(socket: PathBuf, build: Build, caller: Path) -> HubTopics {
        HubTopics {
            socket,
            build,
            caller,
            due: Instant::now() + DEADLINE,
            client: None,
        }
    }

    async fn ask(&mut self, method: &str, params: Value) -> Result<Value, Failed> {
        let Value::Object(params) = params else {
            return Err(Failed("a call's params are an object".into()));
        };
        let due = self.due;
        timeout_at(due, self.made(method, params))
            .await
            .map_err(|_| late())?
    }

    async fn made(&mut self, method: &str, params: Map<String, Value>) -> Result<Value, Failed> {
        let client = match self.client.take() {
            Some(client) => client,
            None => self.connect().await?,
        };
        let client = self.client.insert(client);
        client.call(method, params).await.map_err(failed)
    }

    async fn connect(&self) -> Result<Client, Failed> {
        Client::connect(&self.socket, &self.build, self.caller.clone())
            .await
            .map_err(failed)
    }

    /// Each topic of an owner at or below `under` whose name is `prefix` or
    /// below it, and its latest value, up to `Live`; a stream that ends
    /// before `Live` fails.
    async fn read(&self, under: &Path, prefix: &Name) -> Result<Held, Failed> {
        let client = self.connect().await?;
        let mut params = Map::new();
        params.insert("owner".into(), json!(under));
        let mut stream = client.stream("subscribe", params).await.map_err(failed)?;
        let mut held = BTreeMap::new();
        while let Some(item) = stream.next().await {
            let item = item.map_err(failed)?;
            let event = serde_json::from_value(item.clone())
                .map_err(|e| Failed(format!("subscribe gave {item}: {e}")))?;
            match event {
                Event::Published { topic, entry } => {
                    if topic.owner.is_at_or_below(under) && topic.name.is_at_or_below(prefix) {
                        held.insert(topic, entry.value);
                    }
                }
                Event::Removed { topic, .. } => {
                    held.remove(&topic);
                }
                Event::Declared { .. } => {}
                Event::Live(_) => return Ok(Held(held.into_iter().collect())),
            }
        }
        // Part of what is held is not what is held: the core would take a
        // missing topic for one never written.
        Err(Failed("the subscription ended before Live".into()))
    }
}

/// `topic`'s params with `key` set to `value`.
fn with(topic: &Topic, key: &str, value: Value) -> Value {
    let mut params = Map::new();
    params.insert("owner".into(), json!(topic.owner));
    params.insert("name".into(), json!(topic.name));
    params.insert(key.into(), value);
    Value::Object(params)
}

impl Topics for HubTopics {
    fn declare(
        &mut self,
        topic: &Topic,
        schema: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send {
        let params = with(topic, "schema", schema);
        async move { self.ask("declare", params).await.map(|_| ()) }
    }

    fn publish(
        &mut self,
        topic: &Topic,
        value: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send {
        let params = with(topic, "value", value);
        async move { self.ask("publish", params).await.map(|_| ()) }
    }

    fn held(
        &mut self,
        under: &Path,
        prefix: &Name,
    ) -> impl Future<Output = Result<Held, Failed>> + Send {
        let (under, prefix) = (under.clone(), prefix.clone());
        async move {
            let due = self.due;
            timeout_at(due, self.read(&under, &prefix))
                .await
                .map_err(|_| late())?
        }
    }
}

fn late() -> Failed {
    Failed(format!(
        "the hub did not answer within {} s",
        DEADLINE.as_secs()
    ))
}

fn failed(error: Error) -> Failed {
    Failed(error.to_string())
}
