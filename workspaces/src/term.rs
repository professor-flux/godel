//! A holder's terminal: the process on it, the copy of its screen, its
//! unread input and its viewers' queues, each bounded by its limit.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use futures::StreamExt;
use futures::channel::mpsc;
use futures::stream::BoxStream;
use serde_json::Value;
use wire::Fault;

use crate::calls::{self, Out, WireProcess, WireStatus};
use crate::keys::Keys;
use crate::ports::{PtyInput, Screen};
use crate::{Error, Failed, Output, Refused, Size};

/// Input a process may leave unread before a send is refused `NotReading`.
pub(crate) const INPUT_LIMIT: usize = 1024 * 1024;

/// Bytes a viewer may fall behind by before its stream ends.
const VIEWER_LIMIT: usize = 4 * 1024 * 1024;

/// The most bytes one output carries when a viewer's queue is merged.
const MERGED: usize = 1024 * 1024;

pub(crate) struct Term<S: Screen> {
    pub(crate) process: WireProcess,
    /// The size of the terminal and the screen copy.
    pub(crate) size: Size,
    pub(crate) screen: S,
    pub(crate) keys: Keys,
    pub(crate) viewers: Vec<Viewer>,
    /// Some while the process runs.
    pub(crate) running: Option<Running>,
}

impl<S: Screen> Term<S> {
    /// Sends the screen, then each output as it comes, then `Exited`;
    /// nothing falls between the screen and the first bytes, since both are
    /// taken while the term is borrowed, under the holder's one lock. Bytes
    /// queued while the viewer was being read go as one.
    pub(crate) fn view(&mut self) -> BoxStream<'static, Result<Value, Fault>> {
        let (sender, outputs) = mpsc::unbounded();
        let behind = Arc::new(AtomicUsize::new(0));
        self.viewers.retain(|v| !v.outputs.is_closed());
        let mut screen = self.keys.replay();
        screen.extend(self.screen.redraw());
        let _ = sender.unbounded_send(Output::Screen(self.size, screen));
        match self.process.status {
            WireStatus::Exited(code) => {
                let _ = sender.unbounded_send(Output::Exited(code.into()));
            }
            WireStatus::Running => self.viewers.push(Viewer {
                outputs: sender,
                behind: behind.clone(),
            }),
        }
        let viewing = Viewing {
            outputs,
            merged: VecDeque::new(),
            behind,
            ended: false,
        };
        futures::stream::unfold(viewing, Viewing::next).boxed()
    }

    /// Sets the terminal and the screen copy to `size` together, and puts
    /// `Resized` in each viewer's queue at this point, so it resizes before
    /// the bytes written at the new size.
    pub(crate) fn resize(&mut self, size: Size) -> Result<(), Error> {
        let Some(running) = &self.running else {
            return Err(Refused::NotRunning.into());
        };
        running
            .terminal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .resize(size)?;
        self.screen.resize(size);
        self.size = size;
        self.viewers
            .retain(|v| v.outputs.unbounded_send(Output::Resized(size)).is_ok());
        Ok(())
    }
}

/// A viewer's queue, bounded by the bytes in it, never by waiting.
pub(crate) struct Viewer {
    pub(crate) outputs: mpsc::UnboundedSender<Output>,
    behind: Arc<AtomicUsize>,
}

impl Viewer {
    /// Queues `bytes`; false if the viewer has fallen too far behind, or
    /// has gone.
    pub(crate) fn offer(&self, bytes: &[u8]) -> bool {
        let behind = self.behind.fetch_add(bytes.len(), Ordering::SeqCst);
        behind.saturating_add(bytes.len()) <= VIEWER_LIMIT
            && self
                .outputs
                .unbounded_send(Output::Bytes(bytes.to_vec()))
                .is_ok()
    }
}

pub(crate) struct Running {
    pub(crate) input: Input,
    pub(crate) terminal: Arc<Mutex<Box<dyn PtyInput>>>,
}

/// The process's unread input, sends and answers alike, bounded by
/// `INPUT_LIMIT`.
pub(crate) struct Input {
    queue: mpsc::UnboundedSender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
}

impl Input {
    /// Queues `bytes`; false, queuing nothing, if they would take the
    /// unread input past `INPUT_LIMIT` or the process has gone.
    pub(crate) fn offer(&self, bytes: Vec<u8>) -> bool {
        let len = bytes.len();
        let admitted = self
            .queued
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |queued| {
                queued.checked_add(len).filter(|&q| q <= INPUT_LIMIT)
            })
            .is_ok();
        admitted && self.queue.unbounded_send(bytes).is_ok()
    }
}

/// A process's input, and what writes it to its terminal in order until
/// the process has gone.
pub(crate) fn input(
    terminal: Box<dyn PtyInput>,
) -> (Running, impl Future<Output = ()> + Send + 'static) {
    let terminal = Arc::new(Mutex::new(terminal));
    let (queue, inputs) = mpsc::unbounded();
    let queued = Arc::new(AtomicUsize::new(0));
    let writer = write_input(terminal.clone(), inputs, queued.clone());
    let running = Running {
        input: Input { queue, queued },
        terminal,
    };
    (running, writer)
}

async fn write_input(
    terminal: Arc<Mutex<Box<dyn PtyInput>>>,
    mut inputs: mpsc::UnboundedReceiver<Vec<u8>>,
    queued: Arc<AtomicUsize>,
) {
    while let Some(bytes) = inputs.next().await {
        let len = bytes.len();
        let written = write_all(&terminal, bytes).await;
        queued.fetch_sub(len, Ordering::SeqCst);
        if written.is_err() {
            return;
        }
    }
}

/// Writes without holding the lock across a wait, so a resize never waits
/// on a process that is not reading: each poll takes the lock for one call
/// of the port's cancel-safe `write`, which carries the bytes only first.
async fn write_all(terminal: &Mutex<Box<dyn PtyInput>>, bytes: Vec<u8>) -> Result<(), Failed> {
    let mut bytes = Some(bytes);
    std::future::poll_fn(|cx| {
        let mut terminal = terminal.lock().unwrap_or_else(PoisonError::into_inner);
        terminal
            .write(bytes.take().unwrap_or_default())
            .as_mut()
            .poll(cx)
    })
    .await
}

/// A viewer's side of its queue, read as its stream.
struct Viewing {
    outputs: mpsc::UnboundedReceiver<Output>,
    /// Outputs taken from the queue and merged, not yet given.
    merged: VecDeque<Output>,
    behind: Arc<AtomicUsize>,
    ended: bool,
}

impl Viewing {
    /// The next output, until `Exited`; a queue dropped before it, as for
    /// a viewer that fell behind, ends the stream with `Failed`.
    async fn next(mut self) -> Option<(Result<Value, Fault>, Viewing)> {
        if self.ended {
            return None;
        }
        if self.merged.is_empty() {
            let Some(first) = self.outputs.next().await else {
                self.ended = true;
                let behind = Fault::Failed("the viewer fell behind".to_owned());
                return Some((Err(behind), self));
            };
            let mut queued = vec![first];
            while let Ok(output) = self.outputs.try_recv() {
                queued.push(output);
            }
            self.merged.extend(merge(queued));
        }
        let output = self.merged.pop_front()?;
        match &output {
            Output::Bytes(bytes) => {
                self.behind.fetch_sub(bytes.len(), Ordering::SeqCst);
            }
            Output::Exited(_) => self.ended = true,
            Output::Screen(..) | Output::Resized(_) => {}
        }
        let item = calls::encode(Out::from(output)).map_err(calls::fault);
        Some((item, self))
    }
}

/// Runs of `Bytes` joined into outputs of at most `MERGED` bytes.
fn merge(outputs: Vec<Output>) -> Vec<Output> {
    let mut merged: Vec<Output> = Vec::new();
    for output in outputs {
        match (merged.last_mut(), output) {
            (Some(Output::Bytes(last)), Output::Bytes(bytes))
                if last.len() + bytes.len() <= MERGED =>
            {
                last.extend(bytes);
            }
            (_, output) => merged.push(output),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Code;

    #[test]
    fn unread_input_is_bounded() {
        let (queue, mut inputs) = mpsc::unbounded();
        let input = Input {
            queue,
            queued: Arc::new(AtomicUsize::new(0)),
        };
        assert!(input.offer(vec![0; INPUT_LIMIT - 1]));
        assert!(!input.offer(vec![0; 2]), "past the limit");
        assert!(input.offer(vec![0; 1]));
        assert!(!input.offer(vec![0; 1]), "at the limit");
        let len = |r: Result<Vec<u8>, _>| r.map(|b| b.len()).ok();
        assert_eq!(len(inputs.try_recv()), Some(INPUT_LIMIT - 1));
        assert_eq!(len(inputs.try_recv()), Some(1));
        assert!(inputs.try_recv().is_err());
    }

    #[test]
    fn merges_runs_of_bytes() {
        let b = |s: &[u8]| Output::Bytes(s.to_vec());
        let merged = merge(vec![
            Output::Screen(Size::default(), b"s".to_vec()),
            b(b"a"),
            b(b"b"),
            Output::Resized(Size::default()),
            b(b"c"),
            b(b"d"),
            Output::Exited(Code::Exit(0)),
        ]);
        assert_eq!(
            merged,
            vec![
                Output::Screen(Size::default(), b"s".to_vec()),
                b(b"ab"),
                Output::Resized(Size::default()),
                b(b"cd"),
                Output::Exited(Code::Exit(0))
            ]
        );
    }
}
