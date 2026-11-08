//! The `rpc` port of workspaces, on `wire-rpc-socket`: the daemon's calls,
//! served as `calls::describe` says, each made as the caller its connection
//! gives.

use std::sync::Arc;

use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::{Map, Value};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use wire::{Build, Describe, Fault, Path};
use wire_rpc_socket::Handler;
use workspaces::Daemon;
use workspaces::calls::describe;
use workspaces::ports::{Answer, Holders, Ids, Scope, Tree};

/// Serves `daemon`'s calls on every connection `listener` accepts, as
/// `build`, for as long as it runs.
pub async fn serve<S: Scope, H: Holders, T: Tree, I: Ids>(
    listener: UnixListener,
    build: Build,
    daemon: Arc<Daemon<S, H, T, I>>,
) {
    let handler = Arc::new(Bridge {
        daemon,
        describe: describe(),
    });
    wire_rpc_socket::serve(listener, build, handler).await;
}

/// The daemon's calls as `wire-rpc-socket` serves them.
struct Bridge<S, H, T, I> {
    daemon: Arc<Daemon<S, H, T, I>>,
    describe: Describe,
}

impl<S: Scope, H: Holders, T: Tree, I: Ids> Handler for Bridge<S, H, T, I> {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> Result<wire_rpc_socket::Answer, Fault> {
        Ok(match self.daemon.answer(&caller, method, params).await? {
            Answer::Value(value) => wire_rpc_socket::Answer::Value(value),
            Answer::Stream(items) => wire_rpc_socket::Answer::Stream(forward(items)),
        })
    }
}

/// Passes a stream's items on as the server sends them; once the caller has
/// gone, the stream is dropped at once, even if it has nothing to give.
fn forward(
    mut items: BoxStream<'static, Result<Value, Fault>>,
) -> mpsc::Receiver<Result<Value, Fault>> {
    let (sender, receiver) = mpsc::channel(1);
    tokio::spawn(async move {
        loop {
            let item = tokio::select! {
                item = items.next() => item,
                () = sender.closed() => return,
            };
            let Some(item) = item else {
                return;
            };
            if sender.send(item).await.is_err() {
                return;
            }
        }
    });
    receiver
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A quiet stream is dropped once its caller goes, not at its next
    /// item: an attach holds the holder's viewer.
    #[tokio::test]
    async fn forward_lets_a_quiet_stream_go_with_its_caller() {
        let alive = Arc::new(());
        let held = alive.clone();
        let quiet = futures::stream::pending::<Result<Value, Fault>>()
            .inspect(move |_| {
                let _ = &held;
            })
            .boxed();
        let receiver = forward(quiet);
        tokio::task::yield_now().await;
        assert_eq!(Arc::strong_count(&alive), 2, "the stream is forwarded");
        drop(receiver);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while Arc::strong_count(&alive) > 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the stream outlived its caller"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
