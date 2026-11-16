//! The `tree` port of workspaces, on the hub over `wire-rpc-socket`: the
//! kept tree is the state topic `workspaces` of owner `/`, written as the
//! user `/`, in the hub's contract types.

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use wire::{Build, Fault, Name, Path, Topic};
use wire_rpc_socket::{Client, Error};
use workspaces::ports::{Entry, Published, Reached, Tree};

/// The topic the tree is kept at: owner `/`, so only the user writes it.
fn topic() -> Topic {
    match Name::parse("workspaces") {
        Ok(name) => Topic::new(Path::root(), name),
        Err(e) => unreachable!("`workspaces` is a name: {e}"),
    }
}

/// How long `answers` waits before each try, so a hub that answers but
/// refuses is called once in each wait, not at once again.
pub const AGAIN: Duration = Duration::from_secs(1);

/// How long one try of `answers` may take to connect.
const TRY: Duration = Duration::from_secs(1);

/// The tree kept in the hub listening on a socket. Each call opens a
/// connection of its own, so one the hub dropped is never reused.
#[derive(Clone, Debug)]
pub struct HubTree {
    socket: PathBuf,
    build: Build,
}

impl HubTree {
    /// The tree kept in the hub listening on `socket`, which runs `build`.
    pub fn new(socket: PathBuf, build: Build) -> HubTree {
        HubTree { socket, build }
    }

    async fn connect(&self) -> Result<Client, Missed> {
        Client::connect(&self.socket, &self.build, Path::root())
            .await
            .map_err(Missed::Wire)
    }
}

/// Why a call came to nothing.
#[derive(Debug)]
enum Missed {
    /// The connection or the hub's answer.
    Wire(Error),
    /// A call or an answer that is not the hub's contract.
    Unread(String),
}

impl Missed {
    /// Whether the hub refused the call because the topic, or the version
    /// asked for, was never declared.
    fn undeclared(&self) -> bool {
        let Missed::Wire(Error::Fault(Fault::Refused { name, .. })) = self else {
            return false;
        };
        let undeclared = Fault::from(hub::Error::from(hub::Refused::Undeclared));
        matches!(undeclared, Fault::Refused { name: ref theirs, .. } if theirs == name)
    }
}

impl std::fmt::Display for Missed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Missed::Wire(error) => error.fmt(f),
            Missed::Unread(why) => f.write_str(why),
        }
    }
}

/// Makes `method` with `params` on `client`, and reads its answer as `T`.
async fn ask<T: DeserializeOwned>(
    client: &mut Client,
    method: &str,
    params: Value,
) -> Result<T, Missed> {
    let Value::Object(params) = params else {
        return Err(Missed::Unread(format!(
            "{method}'s params are not an object"
        )));
    };
    let answer = client.call(method, params).await.map_err(Missed::Wire)?;
    serde_json::from_value(answer.clone())
        .map_err(|e| Missed::Unread(format!("{method} answered {answer}: {e}")))
}

/// What `call` came to `within` its deadline; anything but its answer is
/// `Unreachable`, and is logged.
async fn reach<T>(
    method: &str,
    within: Duration,
    call: impl Future<Output = Result<T, Missed>>,
) -> Reached<T> {
    match tokio::time::timeout(within, call).await {
        Ok(Ok(answer)) => Reached::Yes(answer),
        Ok(Err(missed)) => {
            tracing::warn!("the hub did not take {method}: {missed}");
            Reached::Unreachable
        }
        Err(_) => {
            tracing::warn!("the hub did not answer {method} within {within:?}");
            Reached::Unreachable
        }
    }
}

impl Tree for HubTree {
    async fn latest(&self, within: Duration) -> Reached<Option<Entry>> {
        reach("latest", within, async {
            let mut client = self.connect().await?;
            let Topic { owner, name } = topic();
            let params = json!({"owner": owner, "name": name});
            let latest = ask(&mut client, "latest", params).await;
            let entry: Option<hub::Entry> = match latest {
                Err(missed) if missed.undeclared() => None,
                latest => latest?,
            };
            let Some(entry) = entry else {
                return Ok(None);
            };
            let params = json!({"owner": owner, "name": name, "version": entry.version});
            let schema: hub::Schema = ask(&mut client, "schema", params).await?;
            Ok(Some(Entry {
                version: entry.version.0.get(),
                shape: schema.shape,
                value: entry.value,
            }))
        })
        .await
    }

    async fn declare(&self, shape: &Value, within: Duration) -> Reached<u64> {
        reach("declare", within, async {
            let mut client = self.connect().await?;
            let schema = hub::Schema {
                kind: hub::Kind::State,
                shape: shape.clone(),
            };
            let Topic { owner, name } = topic();
            let params = json!({"owner": owner, "name": name, "schema": schema});
            let version: hub::Version = ask(&mut client, "declare", params).await?;
            Ok(version.0.get())
        })
        .await
    }

    async fn publish(&self, value: &Value, within: Duration) -> Reached<Published> {
        reach("publish", within, async {
            let mut client = self.connect().await?;
            let Topic { owner, name } = topic();
            let params = json!({"owner": owner, "name": name, "value": value});
            match ask::<hub::Entry>(&mut client, "publish", params).await {
                Err(missed) if missed.undeclared() => Ok(Published::Undeclared),
                published => published.map(|_| Published::Taken),
            }
        })
        .await
    }

    async fn answers(&self) {
        loop {
            tokio::time::sleep(AGAIN).await;
            if let Ok(Ok(_)) = tokio::time::timeout(TRY, self.connect()).await {
                return;
            }
        }
    }
}
