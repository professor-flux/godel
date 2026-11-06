//! The `Terminal` port of workspaces, on `pty-process`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use futures::channel::mpsc;
use futures::future::BoxFuture;
use futures::{FutureExt, SinkExt, StreamExt, stream};
use pty_process::{OwnedReadPty, OwnedWritePty};
use tokio::io::{AsyncReadExt, AsyncWrite};
use tokio::task::JoinHandle;
use workspaces::ports::{EnvPlan, Pty, PtyInput, Spawn, Terminal};
use workspaces::{Code, Failed, Size};

/// Terminals made with `openpt`: the process leads a session with the
/// terminal as its controlling terminal.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnixPty;

impl Terminal for UnixPty {
    async fn spawn(&self, spawn: Spawn) -> Result<Pty, Failed> {
        let Spawn {
            command,
            folder,
            env,
            size,
            last_output,
        } = spawn;
        tokio::fs::create_dir_all(&folder)
            .await
            .map_err(|e| Failed::because("could not make the folder", e))?;
        let (pty, pts) = open()
            .await
            .map_err(|e| Failed::because("no terminal", e))?;
        pty.resize(os_size(size))
            .map_err(|e| Failed::because("could not size the terminal", e))?;
        let (read, write) = pty.into_split();
        let input: Box<dyn PtyInput> = Box::new(Input {
            pty: write,
            pending: Vec::new(),
        });
        let program = command.program();
        let spawned = pty_process::Command::new(program)
            .args(command.args())
            .env_clear()
            .envs(environment(std::env::vars_os(), &env))
            .current_dir(&folder)
            .spawn(pts);
        Ok(match spawned {
            Ok(child) => {
                let (sender, receiver) = mpsc::channel(16);
                let reader = tokio::spawn(read_output(read, sender));
                Pty {
                    output: receiver.boxed(),
                    input,
                    exited: exit(child, reader, last_output).boxed(),
                }
            }
            Err(error) => Pty {
                output: stream::iter([
                    format!("godel: cannot run {program}: {error}\r\n").into_bytes()
                ])
                .boxed(),
                input,
                exited: futures::future::ready(Code::Exit(127)).boxed(),
            },
        })
    }
}

/// The error macOS's `posix_openpt` gives, now and then, while other
/// processes or threads open a terminal at the same moment; it is not an
/// errno of the system's, and opening again succeeds.
const OPENPT_RACE: i32 = -6;
/// Tries for a terminal while `OPENPT_RACE` is all that comes back.
const OPEN_TRIES: u64 = 20;

/// A new terminal, opened again while macOS reports `OPENPT_RACE`.
async fn open() -> pty_process::Result<(pty_process::Pty, pty_process::Pts)> {
    let mut tried = 1;
    loop {
        match pty_process::open() {
            Err(pty_process::Error::Rustix(errno))
                if errno.raw_os_error() == OPENPT_RACE && tried < OPEN_TRIES =>
            {
                tokio::time::sleep(Duration::from_millis(tried)).await;
                tried += 1;
            }
            opened => return opened,
        }
    }
}

fn os_size(size: Size) -> pty_process::Size {
    pty_process::Size::new(size.rows().get(), size.cols().get())
}

/// `base` without the names `plan` removes, then with its variables.
fn environment(
    base: impl IntoIterator<Item = (OsString, OsString)>,
    plan: &EnvPlan,
) -> BTreeMap<OsString, OsString> {
    let mut env: BTreeMap<OsString, OsString> = base
        .into_iter()
        .filter(|(name, _)| !plan.remove.iter().any(|r| name == r.as_str()))
        .collect();
    for (name, value) in &plan.add {
        env.insert(name.into(), value.into());
    }
    env
}

/// Passes what the process writes on, one chunk at a time.
async fn read_output(mut read: OwnedReadPty, mut sender: mpsc::Sender<Vec<u8>>) {
    let mut buf = vec![0; 64 * 1024];
    loop {
        match read.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if sender.send(buf[..n].to_vec()).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Waits for the process to exit and for its last output, which ends the
/// output once `last_output` has passed.
async fn exit(
    mut child: tokio::process::Child,
    mut reader: JoinHandle<()>,
    last_output: Duration,
) -> Code {
    let code = match child.wait().await {
        Ok(status) => code(status),
        Err(_) => Code::Exit(255),
    };
    if tokio::time::timeout(last_output, &mut reader)
        .await
        .is_err()
    {
        reader.abort();
        let _ = reader.await;
    }
    code
}

fn code(status: std::process::ExitStatus) -> Code {
    use std::os::unix::process::ExitStatusExt;
    let natural = |n: i32| u32::try_from(n).unwrap_or(255);
    match (status.code(), status.signal()) {
        (Some(n), _) => Code::Exit(natural(n)),
        (None, Some(n)) => Code::Signal(natural(n)),
        (None, None) => Code::Exit(255),
    }
}

struct Input {
    pty: OwnedWritePty,
    /// Bytes taken and not yet written.
    pending: Vec<u8>,
}

impl PtyInput for Input {
    fn write(&mut self, bytes: Vec<u8>) -> BoxFuture<'_, Result<(), Failed>> {
        self.pending.extend(bytes);
        Box::pin(std::future::poll_fn(|cx| {
            while !self.pending.is_empty() {
                match Pin::new(&mut self.pty).poll_write(cx, &self.pending) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(e)) => {
                        return Poll::Ready(Err(Failed::because("could not write", e)));
                    }
                    Poll::Ready(Ok(0)) => {
                        return Poll::Ready(Err(Failed::because(
                            "could not write",
                            "wrote nothing",
                        )));
                    }
                    Poll::Ready(Ok(n)) => {
                        self.pending.drain(..n);
                    }
                }
            }
            Poll::Ready(Ok(()))
        }))
    }

    fn resize(&mut self, size: Size) -> Result<(), Failed> {
        self.pty
            .resize(os_size(size))
            .map_err(|e| Failed::because("could not size the terminal", e))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn many_terminals_opened_at_once_all_open() {
        for _ in 0..5 {
            let opening: Vec<_> = (0..50)
                .map(|_| {
                    std::thread::spawn(|| {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .unwrap();
                        // Held open until every thread has tried.
                        let opened = runtime.block_on(open()).map_err(|e| e.to_string());
                        (runtime, opened)
                    })
                })
                .collect();
            let opened: Vec<_> = opening.into_iter().map(|t| t.join().unwrap()).collect();
            for (_, terminal) in &opened {
                assert!(terminal.is_ok(), "{:?}", terminal.as_ref().err());
            }
        }
    }
}
