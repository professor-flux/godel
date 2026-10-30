//! Serves the hub's calls on a Unix socket, through `wire-rpc-socket`.

use std::sync::Arc;

use hub::{Answered, Clock, Datastore, Hub, Live, Subscription};
use serde_json::{Map, Value};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use wire::{Build, Describe, Fault, Path};
use wire_rpc_socket::{Answer, Handler};

/// How many items a stream holds unsent before its pump waits.
const PENDING: usize = 64;

/// The hub, as the server serves it.
pub struct Served<S, L, C> {
    hub: Arc<Hub<S, L, C>>,
    describe: Describe,
}

impl<S, L, C> Served<S, L, C> {
    /// Serves `hub`'s calls, as `hub::describe` lists them.
    pub fn new(hub: Arc<Hub<S, L, C>>) -> Served<S, L, C> {
        Served {
            hub,
            describe: hub::describe(),
        }
    }
}

impl<S: Datastore, L: Live, C: Clock> Handler for Served<S, L, C> {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        let hub = Arc::clone(&self.hub);
        let method = method.to_owned();
        let answered = tokio::task::spawn_blocking(move || hub.call(&method, &caller, params))
            .await
            .map_err(|e| Fault::Failed(format!("the call did not finish: {e}")))??;
        Ok(match answered {
            Answered::Value(value) => Answer::Value(value),
            Answered::Stream(sub) => {
                let (items, rx) = mpsc::channel(PENDING);
                tokio::spawn(pump(Arc::clone(&self.hub), sub, items));
                Answer::Stream(rx)
            }
        })
    }
}

/// Sends a subscription's events as items, then the fault that ends it; stops
/// as soon as the stream's receiver is gone. It holds the hub for as long as
/// it runs, so a pump that outlives its stream shows as a held `Arc`.
async fn pump<S, L: Live, C>(
    hub: Arc<Hub<S, L, C>>,
    mut sub: Subscription<L::Listener>,
    items: mpsc::Sender<Result<Value, Fault>>,
) {
    loop {
        let next = tokio::select! {
            () = items.closed() => break,
            next = sub.next() => next,
        };
        let item = match next {
            Ok(event) => serde_json::to_value(event).map_err(|e| Fault::Failed(e.to_string())),
            Err(end) => Err(end.fault()),
        };
        let last = item.is_err();
        if items.send(item).await.is_err() || last {
            break;
        }
    }
    drop(hub);
}

/// Serves `hub` on `listener`, as `build`, for as long as it runs.
pub async fn serve<S: Datastore, L: Live, C: Clock>(
    listener: UnixListener,
    build: Build,
    hub: Arc<Hub<S, L, C>>,
) {
    wire_rpc_socket::serve(listener, build, Arc::new(Served::new(hub))).await;
}
