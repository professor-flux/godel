//! Test-only helpers: an in-memory `Views`, and a daemon served on a tempdir socket.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use mux::{Failed, Kept, Name, View, Views};
use mux_rpc_socket::Daemon;
use tokio::net::UnixListener;
use tokio::task::JoinHandle;
use wire::{Build, Path};
use wire_rpc_socket::{Client, serve};

/// The build both sides run.
pub const BUILD: &str = "test-1";

#[derive(Default)]
struct Inner {
    kept: Mutex<HashMap<Name, View>>,
    saves: Mutex<Vec<(Name, View)>>,
    fail: AtomicBool,
}

/// Views kept in memory, shared by its clones; records each save and can be set to fail.
#[derive(Clone, Default)]
pub struct Memory(Arc<Inner>);

impl Memory {
    /// Makes every load and save fail, or work again.
    pub fn fail(&self, fail: bool) {
        self.0.fail.store(fail, Ordering::SeqCst);
    }

    /// The last view saved, if any.
    pub fn last_save(&self) -> Option<(Name, View)> {
        self.0.saves.lock().expect("lock").last().cloned()
    }

    /// How many saves there have been.
    pub fn saves(&self) -> usize {
        self.0.saves.lock().expect("lock").len()
    }
}

impl Views for Memory {
    async fn load(&self, name: &Name) -> Result<Kept, Failed> {
        tokio::task::yield_now().await;
        if self.0.fail.load(Ordering::SeqCst) {
            return Err(Failed("the store is down".into()));
        }
        let kept = self.0.kept.lock().expect("lock");
        Ok(kept.get(name).cloned().map_or(Kept::Empty, Kept::Found))
    }

    async fn save(&self, name: &Name, view: &View) -> Result<(), Failed> {
        tokio::task::yield_now().await;
        if self.0.fail.load(Ordering::SeqCst) {
            return Err(Failed("the store is down".into()));
        }
        let mut kept = self.0.kept.lock().expect("lock");
        kept.insert(name.clone(), view.clone());
        let mut saves = self.0.saves.lock().expect("lock");
        saves.push((name.clone(), view.clone()));
        Ok(())
    }
}

/// A daemon serving on a tempdir socket until dropped.
pub struct Served {
    pub socket: PathBuf,
    task: JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Serves a new daemon over `memory`.
pub fn start(memory: &Memory) -> Served {
    let dir = tempfile::tempdir().expect("a dir");
    let socket = dir.path().join("mux.sock");
    let listener = UnixListener::bind(&socket).expect("binds");
    let daemon = Arc::new(Daemon::new(memory.clone()));
    let task = tokio::spawn(serve(listener, Build(BUILD.into()), daemon));
    Served {
        socket,
        task,
        _dir: dir,
    }
}

/// A client of the daemon, calling as `caller`.
pub async fn client(served: &Served, caller: &str) -> Client {
    let caller = Path::parse(caller).expect("a path");
    Client::connect(&served.socket, &Build(BUILD.into()), caller)
        .await
        .expect("connects")
}
