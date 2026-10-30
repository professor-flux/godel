//! Work that runs beside the calls, as one future the runtime runs: the
//! core picks no runtime, so it hands its tasks to that future.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};

/// Hands tasks to the background future it was made with.
#[derive(Clone, Debug)]
pub(crate) struct Tasks(mpsc::UnboundedSender<BoxFuture<'static, ()>>);

impl Tasks {
    /// Runs `task` in the background; a task given once the background has
    /// gone never runs.
    pub(crate) fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let _ = self.0.unbounded_send(task.boxed());
    }

    /// Runs `task` in the background, so dropping what waits on it does not
    /// stop it; gives its output, or none if the background went first.
    pub(crate) fn run<T: Send + 'static>(
        &self,
        task: impl Future<Output = T> + Send + 'static,
    ) -> impl Future<Output = Option<T>> + Send + 'static {
        let (done, output) = oneshot::channel();
        self.spawn(async move {
            let _ = done.send(task.await);
        });
        output.map(Result::ok)
    }
}

/// Lets the background's other tasks run before this one goes on: a task
/// whose input is always ready would otherwise hold the background, since
/// every task shares the one future.
pub(crate) async fn yield_now() {
    let mut yielded = false;
    std::future::poll_fn(|cx| {
        if yielded {
            return Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

/// A way to hand tasks to the background, and the background: it runs
/// every task it is given until each has finished and no `Tasks` is left.
pub(crate) fn tasks() -> (Tasks, impl Future<Output = ()> + Send + 'static) {
    let (sender, given) = mpsc::unbounded();
    let background = Background {
        given: Some(given),
        running: FuturesUnordered::new(),
    };
    (Tasks(sender), background)
}

struct Background {
    /// None once every `Tasks` is gone.
    given: Option<mpsc::UnboundedReceiver<BoxFuture<'static, ()>>>,
    running: FuturesUnordered<BoxFuture<'static, ()>>,
}

impl Future for Background {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = &mut *self;
        while let Some(given) = &mut this.given {
            match given.poll_next_unpin(cx) {
                Poll::Ready(Some(task)) => this.running.push(task),
                Poll::Ready(None) => this.given = None,
                Poll::Pending => break,
            }
        }
        loop {
            match this.running.poll_next_unpin(cx) {
                Poll::Ready(Some(())) => {}
                // Empty: woken by the next task given, if any can be.
                Poll::Ready(None) if this.given.is_some() => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(()),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_tasks_given_until_none_can_be() {
        let (tasks, background) = tasks();
        let (ran, done) = oneshot::channel();
        let output = tasks.run(async { 7 });
        tasks.spawn(async move {
            let _ = ran.send(());
        });
        let mut background = Box::pin(background);
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        assert!(
            background.as_mut().poll(&mut cx).is_pending(),
            "a Tasks is left"
        );
        drop(tasks);
        assert!(background.as_mut().poll(&mut cx).is_ready());
        assert_eq!(output.now_or_never(), Some(Some(7)));
        assert_eq!(done.now_or_never(), Some(Ok(())));
    }
}
