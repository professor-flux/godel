//! The live port, on a tokio broadcast channel.

use hub::{End, Event, Heard, Listener, Live};
use tokio::sync::broadcast::{self, error::RecvError};

/// How many sent events a listener may leave unheard, over all topics,
/// before it hears `Behind`.
pub const BOUND: usize = 1024;

/// The live port: one broadcast channel of [`BOUND`] events.
#[derive(Debug)]
pub struct Broadcast {
    sender: broadcast::Sender<Event>,
}

impl Broadcast {
    /// A channel no one listens to yet.
    pub fn new() -> Broadcast {
        let (sender, _) = broadcast::channel(BOUND);
        Broadcast { sender }
    }
}

impl Default for Broadcast {
    fn default() -> Broadcast {
        Broadcast::new()
    }
}

/// One listener on a [`Broadcast`].
#[derive(Debug)]
pub struct Receiver {
    receiver: broadcast::Receiver<Event>,
}

impl Live for Broadcast {
    type Listener = Receiver;

    fn send(&self, event: Event) {
        // An error here only means no one is listening.
        let _ = self.sender.send(event);
    }

    fn listen(&self) -> Receiver {
        Receiver {
            receiver: self.sender.subscribe(),
        }
    }
}

impl Listener for Receiver {
    async fn next(&mut self) -> Heard {
        match self.receiver.recv().await {
            Ok(event) => Heard::Event(event),
            Err(RecvError::Lagged(_)) => Heard::End(End::Behind),
            Err(RecvError::Closed) => Heard::End(End::Closed),
        }
    }
}
