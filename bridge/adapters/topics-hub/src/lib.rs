//! The bridge's topics, in the hub, over wire-rpc-socket.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use bridge::{Entry, Failed, Session, Topics};
use hub::Event;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};
use wire::{Build, Name, Path, Topic};
use wire_rpc_socket::{Client, Error};

/// How long one moment may spend on the hub, all its calls together.
pub const DEADLINE: Duration = Duration::from_secs(2);

/// The hub at `socket`, reached as a session until the deadline.
pub struct HubTopics {
    socket: PathBuf,
    build: Build,
    caller: Path,
    due: Instant,
    client: Option<Client>,
}

impl HubTopics {
    /// The hub listening on `socket`, which runs `build`, as `session`.
    pub fn new(socket: PathBuf, build: Build, session: &Session) -> HubTopics {
        HubTopics {
            socket,
            build,
            caller: session.path().clone(),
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

    /// Each topic of exactly `owner` whose name is `prefix` or below it, and
    /// its latest value: a subscribe at `owner` reaches its whole subtree, so
    /// the rest is left out here.
    async fn held(&self, owner: &Path, prefix: &Name) -> Result<Vec<(Topic, Value)>, Failed> {
        let client = self.connect().await?;
        let params = json!({"owner": owner});
        let Value::Object(params) = params else {
            return Err(Failed("a call's params are an object".into()));
        };
        let mut stream = client.stream("subscribe", params).await.map_err(failed)?;
        let mut held = BTreeMap::new();
        while let Some(item) = stream.next().await {
            let item = item.map_err(failed)?;
            let event = serde_json::from_value(item.clone())
                .map_err(|e| Failed(format!("subscribe gave {item}: {e}")))?;
            match event {
                Event::Published { topic, entry } => {
                    if &topic.owner == owner && topic.name.is_at_or_below(prefix) {
                        held.insert(topic, entry.value);
                    }
                }
                Event::Removed { topic, .. } => {
                    held.remove(&topic);
                }
                Event::Declared { .. } => {}
                Event::Live(_) => break,
            }
        }
        Ok(held.into_iter().collect())
    }
}

/// A topic's params: its name, and its owner, which the hub would also take
/// from the caller where it is the caller.
fn at(topic: &Topic) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert("owner".into(), json!(topic.owner));
    params.insert("name".into(), json!(topic.name));
    params
}

/// `topic`'s params with `key` set to `value`.
fn with(topic: &Topic, key: &str, value: Value) -> Value {
    let mut params = at(topic);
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

    fn latest(
        &mut self,
        topic: &Topic,
    ) -> impl Future<Output = Result<Option<Entry>, Failed>> + Send {
        let params = Value::Object(at(topic));
        async move {
            let answer = self.ask("latest", params).await?;
            let entry: Option<hub::Entry> = serde_json::from_value(answer.clone())
                .map_err(|e| Failed(format!("latest gave {answer}: {e}")))?;
            Ok(entry.map(|entry| Entry {
                seq: entry.seq.0,
                value: entry.value,
            }))
        }
    }

    fn below(
        &mut self,
        owner: &Path,
        prefix: &Name,
    ) -> impl Future<Output = Result<Vec<(Topic, Value)>, Failed>> + Send {
        let (owner, prefix) = (owner.clone(), prefix.clone());
        async move {
            let due = self.due;
            timeout_at(due, self.held(&owner, &prefix))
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
