//! Where the session is placed, in workspaces, over wire-rpc-socket: what it
//! is called, its folder, and the sessions beside it; and the agent ids each
//! session owns.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use bridge::{Failed, Named, Names, Place, Session, Sibling};
use serde_json::{Value, json};
use tokio::time::timeout;
use wire::{Build, Fault, Path};
use wire_rpc_socket::{Client, Error};
use workspaces::{Event, Kind, Process, Status};

/// How long reading the name may take, from connecting to the last node.
pub const DEADLINE: Duration = Duration::from_secs(2);

/// How long an identity call may take, from connecting to its answer; a hook
/// that waits on one still ends within the agent's own limit.
pub const IDENTITY_DEADLINE: Duration = Duration::from_secs(1);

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
    async fn read(&self, session: &Session) -> Result<Option<Place>, Failed> {
        let parent = session.path().parent();
        let client = Client::connect(&self.socket, &self.build, session.path().clone())
            .await
            .map_err(failed)?;
        let Value::Object(params) = json!({"path": parent}) else {
            return Err(Failed("a call's params are an object".into()));
        };
        let mut stream = client.stream("watch", params).await.map_err(failed)?;
        let mut processes: BTreeMap<Path, Process> = BTreeMap::new();
        let mut projects: BTreeMap<Path, String> = BTreeMap::new();
        let mut live = false;
        while let Some(item) = stream.next().await {
            let item = item.map_err(failed)?;
            let event = serde_json::from_value(item.clone())
                .map_err(|e| Failed(format!("watch gave {item}: {e}")))?;
            match event {
                Event::Changed(process) => {
                    processes.insert(process.path.clone(), process);
                }
                Event::Project(project) => {
                    projects.insert(project.path, project.label.as_str().to_owned());
                }
                Event::Ended(path) => {
                    processes.remove(&path);
                    projects.remove(&path);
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
        let Some(own) = processes.remove(session.path()) else {
            return Ok(None);
        };
        // No node sits at `/`, so a session kept under it has no project.
        let named = Named {
            label: own.label.as_str().to_owned(),
            project: projects.remove(&parent),
        };
        let siblings = processes
            .into_values()
            .filter(|p| p.kind == Kind::Session && p.path.parent() == parent)
            .filter_map(|p| {
                Some(Sibling {
                    session: Session::new(p.path)?,
                    label: p.label.as_str().to_owned(),
                    running: p.status == Status::Running,
                })
            })
            .collect();
        Ok(Some(Place {
            named,
            folder: String::from(own.folder),
            siblings,
        }))
    }

    /// The session workspaces keeps each `(agent, id)` pair under, if any,
    /// asked as `/` on one connection within [`IDENTITY_DEADLINE`]. An id
    /// workspaces cannot read as an identity is no session's. No pair asks
    /// nothing, so a plain process never reaches the daemon for it.
    pub async fn whose(
        &self,
        pairs: &[(String, String)],
    ) -> Result<Vec<((String, String), Option<Path>)>, Failed> {
        if pairs.is_empty() {
            return Ok(Vec::new());
        }
        let asked = async {
            let mut client = self.connect(root()?).await?;
            let mut found = Vec::new();
            for (agent, id) in pairs {
                let params = object(json!({"identity": {"agent": agent, "id": id}}))?;
                let session = match client.call("whose", params).await {
                    Ok(value) => serde_json::from_value(value.clone())
                        .map_err(|e| Failed(format!("whose gave {value}: {e}")))?,
                    Err(Error::Fault(Fault::Malformed(..))) => None,
                    Err(error) => return Err(failed(error)),
                };
                found.push(((agent.clone(), id.clone()), session));
            }
            Ok(found)
        };
        timeout(IDENTITY_DEADLINE, asked)
            .await
            .map_err(|_| late_by(IDENTITY_DEADLINE))?
    }

    /// Names `session` the id `id` of `agent`, made as the session.
    pub async fn own(&self, session: &Session, agent: &str, id: &str) -> Result<(), Failed> {
        let params = json!({"identity": {"agent": agent, "id": id}});
        self.once(session.path().clone(), "own", params)
            .await
            .map(drop)
    }

    /// Marks `session`'s identity handed over, made as the session.
    pub async fn hand(&self, session: &Session) -> Result<(), Failed> {
        self.once(session.path().clone(), "hand", json!({}))
            .await
            .map(drop)
    }

    /// Gives the id `id` of `agent` to the session handing over in `folder`,
    /// made as `/`, and the path of the session that took it, if one did.
    pub async fn take(&self, agent: &str, id: &str, folder: &str) -> Result<Option<Path>, Failed> {
        let params = json!({"identity": {"agent": agent, "id": id}, "folder": folder});
        let value = self.once(root()?, "take", params).await?;
        serde_json::from_value(value.clone()).map_err(|e| Failed(format!("take gave {value}: {e}")))
    }

    /// Names the session the id `from` of `agent` names the id `id` in its
    /// place, while its process runs, made as `/`, and gives its path, if
    /// workspaces swapped them: of two swaps from one id, one alone does.
    pub async fn swap(&self, agent: &str, from: &str, id: &str) -> Result<Option<Path>, Failed> {
        let params = json!({
            "from": {"agent": agent, "id": from},
            "identity": {"agent": agent, "id": id},
        });
        let value = self.once(root()?, "swap", params).await?;
        serde_json::from_value(value.clone()).map_err(|e| Failed(format!("swap gave {value}: {e}")))
    }

    /// One call as `caller`, within [`IDENTITY_DEADLINE`].
    async fn once(&self, caller: Path, method: &str, params: Value) -> Result<Value, Failed> {
        let params = object(params)?;
        let called = async {
            let mut client = self.connect(caller).await?;
            client.call(method, params).await.map_err(failed)
        };
        timeout(IDENTITY_DEADLINE, called)
            .await
            .map_err(|_| late_by(IDENTITY_DEADLINE))?
    }

    async fn connect(&self, caller: Path) -> Result<Client, Failed> {
        Client::connect(&self.socket, &self.build, caller)
            .await
            .map_err(failed)
    }
}

fn root() -> Result<Path, Failed> {
    Path::parse("/").map_err(|e| Failed(e.to_string()))
}

fn object(params: Value) -> Result<serde_json::Map<String, Value>, Failed> {
    match params {
        Value::Object(params) => Ok(params),
        _ => Err(Failed("a call's params are an object".into())),
    }
}

impl Names for WorkspacesNames {
    fn place(
        &mut self,
        session: &Session,
    ) -> impl Future<Output = Result<Option<Place>, Failed>> + Send {
        let session = session.clone();
        async move {
            timeout(DEADLINE, self.read(&session))
                .await
                .map_err(|_| late())?
        }
    }
}

fn late() -> Failed {
    late_by(DEADLINE)
}

fn late_by(deadline: Duration) -> Failed {
    Failed(format!(
        "workspaces did not answer within {} s",
        deadline.as_secs()
    ))
}

fn failed(error: Error) -> Failed {
    Failed(error.to_string())
}
