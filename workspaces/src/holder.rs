//! A holder: the process that owns one path's process, its terminal and a
//! copy of its screen, until the path is ended. It runs in a scope of its
//! own and outlives the daemon.

use core::time::Duration;
use std::fmt;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::channel::mpsc;
use futures::future::{BoxFuture, Either, select};
use futures::stream::BoxStream;
use futures::{FutureExt, StreamExt};
use serde_json::{Map, Value};
use wire::{Fault, Kind, Path};

use crate::answers::answer;
use crate::calls::{self, Info, ResizeParams, RunParams, SendParams, WireProcess, WireStatus};
use crate::keys::Keys;
use crate::ports::{Answer, HolderCalls, HolderSide, Pty, Screen, Spawn, Terminal};
use crate::tasks::{Tasks, tasks, yield_now};
use crate::term::{Running, Term};
use crate::{Code, Command, Error, Failed, Output, Refused, Size, Slot};

/// How long an exited process's last output is waited for.
const LAST_OUTPUT: Duration = Duration::from_secs(1);

/// How long a holder waits for its first command: one whose start a
/// stopping daemon cut short exits, and its scope with it.
const FIRST_COMMAND: Duration = Duration::from_secs(60);

/// A process started by workspaces to hold one process, on its terminal
/// `T` with its screen copy `S`, serving the daemon through `H`.
pub struct Holder<T, S: Screen, H> {
    holder: Arc<Shared<T, S, H>>,
}

impl<T, S: Screen, H> fmt::Debug for Holder<T, S, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Holder")
            .field("slot", &self.holder.slot)
            .finish_non_exhaustive()
    }
}

impl<T: Terminal, S: Screen, H: HolderSide> Holder<T, S, H> {
    /// The holder of `slot`, and what holds its path's process, serving
    /// the daemon through `side`, until the path is ended, which stops this
    /// process with it. That future returns if it cannot hold the path, or
    /// if no command comes within a minute.
    pub fn new(
        slot: Slot,
        terminal: T,
        side: H,
    ) -> (
        Holder<T, S, H>,
        impl Future<Output = Result<(), Failed>> + Send + 'static,
    ) {
        let (tasks, background) = tasks();
        let holder = Arc::new(Shared {
            state: Mutex::new(State::default()),
            slot,
            side,
            terminal,
            tasks,
        });
        let run = hold(holder.clone());
        let held = async move {
            match select(pin!(run), pin!(background)).await {
                Either::Left((held, _)) => held,
                Either::Right(((), run)) => run.await,
            }
        };
        (Holder { holder }, held)
    }

    /// Its slot.
    pub fn slot(&self) -> &Slot {
        &self.holder.slot
    }
}

/// Serves the daemon until it cannot, or, if no command comes within
/// `FIRST_COMMAND`, until then.
async fn hold<T: Terminal, S: Screen, H: HolderSide>(
    holder: Arc<Shared<T, S, H>>,
) -> Result<(), Failed> {
    let calls = Arc::new(Calls(holder.clone()));
    let mut serving = pin!(holder.side.serve(&holder.slot, calls));
    let first = pin!(holder.side.first_command(FIRST_COMMAND));
    match select(serving.as_mut(), first).await {
        Either::Left((served, _)) => served,
        Either::Right((false, _)) => Ok(()),
        Either::Right((true, _)) => serving.await,
    }
}

struct Shared<T, S: Screen, H> {
    state: Mutex<State<S>>,
    slot: Slot,
    side: H,
    terminal: T,
    tasks: Tasks,
}

impl<T, S: Screen, H> Shared<T, S, H> {
    fn state(&self) -> MutexGuard<'_, State<S>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct State<S: Screen> {
    /// None until a command has run.
    term: Option<Term<S>>,
    /// A command is being started; no other starts meanwhile.
    starting: bool,
    ending: bool,
    subscribers: Vec<mpsc::UnboundedSender<WireProcess>>,
}

impl<S: Screen> Default for State<S> {
    fn default() -> State<S> {
        State {
            term: None,
            starting: false,
            ending: false,
            subscribers: Vec::new(),
        }
    }
}

impl<S: Screen> State<S> {
    fn changed(&mut self, process: &WireProcess) {
        self.subscribers
            .retain(|s| s.unbounded_send(process.clone()).is_ok());
    }
}

/// The holder's calls, answered from its state.
struct Calls<T, S: Screen, H>(Arc<Shared<T, S, H>>);

impl<T: Terminal, S: Screen, H: HolderSide> HolderCalls for Calls<T, S, H> {
    async fn call(&self, method: &str, params: Map<String, Value>) -> Result<Answer, Fault> {
        let holder = &self.0;
        let answered = match method {
            calls::INFO => {
                let state = holder.state();
                calls::encode(Info {
                    process: state.term.as_ref().map(|t| t.process.clone()),
                    ending: state.ending,
                })
            }
            calls::RUN => {
                let p: RunParams = wire::decode(params)?;
                let (command, size) = (p.command.command(), p.size.size());
                let (command, size) = (command.map_err(calls::fault)?, size.map_err(calls::fault)?);
                run(holder, p.path, command, size, p.folder)
                    .await
                    .and_then(calls::encode)
            }
            calls::SEND => {
                let p: SendParams = wire::decode(params)?;
                send(holder, p.bytes.0).and_then(calls::encode)
            }
            calls::RESIZE => {
                let p: ResizeParams = wire::decode(params)?;
                let size = p.size.size().map_err(calls::fault)?;
                resize(holder, size).and_then(calls::encode)
            }
            calls::ENDING => {
                holder.state().ending = true;
                calls::encode(())
            }
            calls::ATTACH => return attach(holder).map(Answer::Stream).map_err(calls::fault),
            calls::SUBSCRIBE => return Ok(Answer::Stream(subscribe(holder))),
            _ => {
                let unknown = format!("no call {method:?}");
                return Err(Fault::Malformed(Kind::Unknown, unknown));
            }
        };
        answered.map(Answer::Value).map_err(calls::fault)
    }
}

async fn run<T: Terminal, S: Screen, H: HolderSide>(
    holder: &Arc<Shared<T, S, H>>,
    path: Path,
    command: Command,
    size: Size,
    cwd: PathBuf,
) -> Result<WireProcess, Error> {
    {
        let mut state = holder.state();
        if state.starting || state.term.as_ref().is_some_and(|t| t.running.is_some()) {
            return Err(Refused::Exists.into());
        }
        state.starting = true;
    }
    let spawned = spawn(holder, &path, &command, size, cwd).await;
    let mut state = holder.state();
    state.starting = false;
    let mut pty = spawned?;
    let mut screen = S::new(size);
    // A command that cannot run has exited already, its reason waiting in
    // the output.
    let (status, running) = match (&mut pty.exited).now_or_never() {
        Some(code) => {
            while let Some(Some(bytes)) = pty.output.next().now_or_never() {
                screen.process(&bytes);
            }
            (WireStatus::Exited(code.into()), None)
        }
        None => (WireStatus::Running, Some(follow(holder, pty))),
    };
    let process = WireProcess {
        path,
        command: (&command).into(),
        status,
    };
    state.term = Some(Term {
        process: process.clone(),
        size,
        screen,
        keys: Keys::default(),
        viewers: Vec::new(),
        running,
    });
    state.changed(&process);
    Ok(process)
}

/// Records the path and runs the command on a terminal.
async fn spawn<T: Terminal, S: Screen, H: HolderSide>(
    holder: &Shared<T, S, H>,
    path: &Path,
    command: &Command,
    size: Size,
    folder: PathBuf,
) -> Result<Pty, Error> {
    holder.side.record(&holder.slot, path)?;
    let spawn = Spawn {
        command: command.clone(),
        folder,
        env: crate::env::plan(command, path),
        size,
        last_output: LAST_OUTPUT,
    };
    Ok(holder.terminal.spawn(spawn).await?)
}

/// Starts the tasks that carry a running process's output and input.
fn follow<T: Terminal, S: Screen, H: HolderSide>(
    holder: &Arc<Shared<T, S, H>>,
    pty: Pty,
) -> Running {
    let Pty {
        output,
        input,
        exited,
    } = pty;
    let (running, writer) = crate::term::input(input);
    holder.tasks.spawn(writer);
    let reader = holder.tasks.run(read_output(holder.clone(), output));
    holder
        .tasks
        .spawn(reap(holder.clone(), exited, reader.boxed()));
    running
}

/// Updates the screen copy, answers the process's questions from it, and
/// passes the bytes to each viewer without waiting. An answer that would
/// take the unread input past its limit is dropped. A process that writes
/// without pause leaves the holder's calls their turn after each write.
async fn read_output<T: Terminal, S: Screen, H: HolderSide>(
    holder: Arc<Shared<T, S, H>>,
    mut output: BoxStream<'static, Vec<u8>>,
) {
    while let Some(bytes) = output.next().await {
        {
            let mut state = holder.state();
            let Some(term) = state.term.as_mut() else {
                return;
            };
            let keys = &mut term.keys;
            let answers: Vec<u8> = term
                .screen
                .process(&bytes)
                .iter()
                .filter_map(|seen| {
                    keys.apply(&seen.csi, seen.alternate);
                    answer(&seen.csi, seen.cursor)
                })
                .flatten()
                .collect();
            if let (false, Some(running)) = (answers.is_empty(), &term.running) {
                running.input.offer(answers);
            }
            term.viewers.retain(|v| v.offer(&bytes));
        }
        yield_now().await;
    }
}

/// Waits for the process to exit and for its last output, then marks it
/// exited; the terminal closes with it.
async fn reap<T: Terminal, S: Screen, H: HolderSide>(
    holder: Arc<Shared<T, S, H>>,
    exited: BoxFuture<'static, Code>,
    reader: BoxFuture<'static, Option<()>>,
) {
    let code = exited.await;
    // The output ends with the exit, so every byte is on the screen first.
    let _ = reader.await;
    let mut state = holder.state();
    let Some(term) = state.term.as_mut() else {
        return;
    };
    term.running = None;
    term.process.status = WireStatus::Exited(code.into());
    for viewer in term.viewers.drain(..) {
        let _ = viewer.outputs.unbounded_send(Output::Exited(code));
    }
    let process = term.process.clone();
    state.changed(&process);
}

fn send<T, S: Screen, H>(holder: &Shared<T, S, H>, bytes: Vec<u8>) -> Result<(), Error> {
    let state = holder.state();
    let Some(running) = state.term.as_ref().and_then(|t| t.running.as_ref()) else {
        return Err(Refused::NotRunning.into());
    };
    if running.input.offer(bytes) {
        Ok(())
    } else {
        Err(Refused::NotReading.into())
    }
}

fn resize<T, S: Screen, H>(holder: &Shared<T, S, H>, size: Size) -> Result<(), Error> {
    let mut state = holder.state();
    let term = state.term.as_mut().ok_or(Refused::NotRunning)?;
    term.resize(size)
}

/// The screen, then each output as it comes, then `Exited`.
fn attach<T, S: Screen, H>(
    holder: &Shared<T, S, H>,
) -> Result<BoxStream<'static, Result<Value, Fault>>, Error> {
    let mut state = holder.state();
    let term = state.term.as_mut().ok_or(Refused::Unknown)?;
    Ok(term.view())
}

/// The process after each change, for the holder's life.
fn subscribe<T, S: Screen, H>(
    holder: &Shared<T, S, H>,
) -> BoxStream<'static, Result<Value, Fault>> {
    let (subscriber, changes) = mpsc::unbounded();
    holder.state().subscribers.push(subscriber);
    changes
        .map(|process| calls::encode(process).map_err(calls::fault))
        .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::Unhandled;

    struct NoTerminal;

    impl Terminal for NoTerminal {
        async fn spawn(&self, _: Spawn) -> Result<Pty, Failed> {
            Err(Failed("no terminal".to_owned()))
        }
    }

    struct NoScreen;

    impl Screen for NoScreen {
        fn new(_: Size) -> NoScreen {
            NoScreen
        }
        fn process(&mut self, _: &[u8]) -> Vec<Unhandled> {
            Vec::new()
        }
        fn resize(&mut self, _: Size) {}
        fn redraw(&self) -> Vec<u8> {
            Vec::new()
        }
    }

    /// A side that serves forever and whose first command never comes.
    struct Silent;

    impl HolderSide for Silent {
        async fn serve<C: HolderCalls>(&self, _: &Slot, _: Arc<C>) -> Result<(), Failed> {
            std::future::pending().await
        }
        fn record(&self, _: &Slot, _: &Path) -> Result<(), Failed> {
            Ok(())
        }
        async fn first_command(&self, _: Duration) -> bool {
            false
        }
    }

    #[test]
    fn a_holder_with_no_command_exits() {
        let dir = std::path::Path::new("/run/user/1/godel");
        let slot = Slot::of(dir, &Path::parse("/a").unwrap());
        let (_holder, held) = Holder::<NoTerminal, NoScreen, Silent>::new(slot, NoTerminal, Silent);
        assert_eq!(
            held.now_or_never(),
            Some(Ok(())),
            "the holder returns at once, serving nothing more"
        );
    }
}
