//! What the session is called, in workspaces, over wire-rpc-socket.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use bridge::{Failed, Named, Names, Session};
use serde_json::{Value, json};
use tokio::time::timeout;
use wire::{Build, Path};
use wire_rpc_socket::{Client, Error};
use workspaces::Event;

/// How long reading the name may take, from connecting to the last node.
pub const DEADLINE: Duration = Duration::from_secs(2);

/// Workspaces listening on `socket`, which runs `build`, reached as the
/// session it names.
pub struct WorkspacesNames {
    socket: PathBuf,
    build: Build,
}

impl WorkspacesNames {
    /// Workspaces listening on `socket`, which runs `build`.
    pub fn new(socket: PathBuf, build: Build) -> WorkspacesNames {
        WorkspacesNames { socket, build }
    }

    /// The nodes at or below the session's parent, as they are now: what a
    /// watch sends before `Live`. A watch that ends before `Live` read only
    /// part of them, so it fails.
    async fn read(&self, session: &Session) -> Result<Option<Named>, Failed> {
        let parent = session.path().parent();
        let client = Client::connect(&self.socket, &self.build, session.path().clone())
            .await
            .map_err(failed)?;
        let Value::Object(params) = json!({"path": parent}) else {
            return Err(Failed("a call's params are an object".into()));
        };
        let mut stream = client.stream("watch", params).await.map_err(failed)?;
        let mut labels: BTreeMap<Path, String> = BTreeMap::new();
        let mut live = false;
        while let Some(item) = stream.next().await {
            let item = item.map_err(failed)?;
            let event = serde_json::from_value(item.clone())
                .map_err(|e| Failed(format!("watch gave {item}: {e}")))?;
            match event {
                Event::Changed(process) => {
                    labels.insert(process.path, process.label.as_str().to_owned());
                }
                Event::Project(project) => {
                    labels.insert(project.path, project.label.as_str().to_owned());
                }
                Event::Ended(path) => {
                    labels.remove(&path);
                }
                Event::Live => {
                    live = true;
                    break;
                }
            }
        }
        if !live {
            return Err(Failed("the watch ended before Live".into()));
        }
        let Some(label) = labels.remove(session.path()) else {
            return Ok(None);
        };
        // No node sits at `/`, so a session kept under it has no project.
        let project = labels.remove(&parent);
        Ok(Some(Named { label, project }))
    }
}

impl Names for WorkspacesNames {
    fn named(
        &mut self,
        session: &Session,
    ) -> impl Future<Output = Result<Option<Named>, Failed>> + Send {
        let session = session.clone();
        async move {
            timeout(DEADLINE, self.read(&session))
                .await
                .map_err(|_| late())?
        }
    }
}

fn late() -> Failed {
    Failed(format!(
        "workspaces did not answer within {} s",
        DEADLINE.as_secs()
    ))
}

fn failed(error: Error) -> Failed {
    Failed(error.to_string())
}
