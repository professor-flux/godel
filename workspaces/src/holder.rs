//! A holder: the process that owns one path's program, its terminal and a
//! copy of its screen, until the path is ended. It runs in a scope of its
//! own and outlives the server.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pty_process::{OwnedReadPty, OwnedWritePty};
use tokio::io::{AsyncReadExt, AsyncWrite};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::answers::Answers;
use crate::wire::{Call, Conn, Info, Note};
use crate::{Code, Command, Error, Failed, Output, Path, Program, Refused, Size, Status};

/// Input a program may leave unread before a send is refused `NotReading`.
pub(crate) const INPUT_LIMIT: usize = 1024 * 1024;

/// Bytes a viewer may fall behind by before its stream ends.
const VIEWER_LIMIT: usize = 4 * 1024 * 1024;

/// The most bytes one output carries when a viewer's queue is merged.
const MERGED: usize = 1024 * 1024;

/// How long an exited program's last output is waited for.
const LAST_OUTPUT: Duration = Duration::from_secs(1);

/// How long a holder waits for its first command: one whose start a
/// stopping server cut short exits, and its scope with it.
const FIRST_COMMAND: Duration = Duration::from_secs(60);

/// A process started by workspaces to hold one program. The runtime's
/// holder program calls [`Holder::from_env`] and runs what it returns.
#[derive(Debug)]
pub struct Holder {
    files: PathBuf,
}

impl Holder {
    /// The holder this process was started as, if workspaces started it
    /// as one.
    pub fn from_env() -> Option<Holder> {
        std::env::var_os(crate::env::HOLDER).map(|files| Holder {
            files: files.into(),
        })
    }

    /// Holds its path's program until the path is ended, which stops this
    /// process with it. Returns if it cannot hold the path, or if no command
    /// comes within a minute.
    pub async fn run(self) -> Result<(), Failed> {
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.files.with_extension("lock"))
            .map_err(|e| Failed::because("could not open the lock file", e))?;
        lock.try_lock()
            .map_err(|e| Failed::because("could not claim the path", e))?;
        let socket = self.files.with_extension("sock");
        let _ = std::fs::remove_file(&socket);
        let listener =
            UnixListener::bind(&socket).map_err(|e| Failed::because("could not listen", e))?;
        let holder = Arc::new(Shared {
            state: Mutex::new(State::default()),
            lock,
            base: std::env::vars_os().collect(),
        });
        let first = tokio::time::Instant::now() + FIRST_COMMAND;
        loop {
            let accepted = if holder.state().term.is_none() {
                match tokio::time::timeout_at(first, listener.accept()).await {
                    Ok(accepted) => accepted,
                    Err(_) if holder.state().term.is_none() => return Ok(()),
                    Err(_) => continue,
                }
            } else {
                listener.accept().await
            };
            // A failed accept, as when out of descriptors, is passing; the
            // program is never given up for it.
            match accepted {
                Ok((io, _)) => {
                    tokio::spawn(serve(holder.clone(), Conn::new(io)));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

struct Shared {
    state: Mutex<State>,
    /// Held for the holder's life; records the path it holds.
    lock: std::fs::File,
    /// The environment of the server that started this holder.
    base: Vec<(OsString, OsString)>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
struct State {
    /// None until a command has run.
    term: Option<Term>,
    ending: bool,
    subscribers: Vec<mpsc::UnboundedSender<Program>>,
}

impl State {
    fn changed(&mut self, program: &Program) {
        self.subscribers.retain(|s| s.send(program.clone()).is_ok());
    }
}

struct Term {
    program: Program,
    /// The size of the terminal and the screen copy.
    size: Size,
    screen: vt100::Parser<Answers>,
    viewers: Vec<Viewer>,
    /// Some while the program runs.
    running: Option<Running>,
}

/// A viewer's queue, bounded by the bytes in it, never by waiting.
struct Viewer {
    outputs: mpsc::UnboundedSender<Output>,
    behind: Arc<AtomicUsize>,
}

impl Viewer {
    /// Queues `bytes`; false if the viewer has fallen too far behind, or
    /// has gone.
    fn offer(&self, bytes: &[u8]) -> bool {
        let behind = self.behind.fetch_add(bytes.len(), Ordering::SeqCst);
        behind.saturating_add(bytes.len()) <= VIEWER_LIMIT
            && self.outputs.send(Output::Bytes(bytes.to_vec())).is_ok()
    }
}

struct Running {
    input: Input,
    pty: Arc<Mutex<OwnedWritePty>>,
}

/// The program's unread input, sends and answers alike, bounded by
/// `INPUT_LIMIT`.
struct Input {
    queue: mpsc::UnboundedSender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
}

impl Input {
    /// Queues `bytes`; false, queuing nothing, if they would take the
    /// unread input past `INPUT_LIMIT` or the program has gone.
    fn offer(&self, bytes: Vec<u8>) -> bool {
        let len = bytes.len();
        let admitted = self
            .queued
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |queued| {
                queued.checked_add(len).filter(|&q| q <= INPUT_LIMIT)
            })
            .is_ok();
        admitted && self.queue.send(bytes).is_ok()
    }
}

fn value(result: Result<impl serde::Serialize, Error>) -> Result<serde_json::Value, Error> {
    result.and_then(|v| {
        serde_json::to_value(v).map_err(|e| Failed::because("could not encode", e).into())
    })
}

async fn serve(holder: Arc<Shared>, mut conn: Conn) {
    let Ok(Some((id, call))) = conn.read_call().await else {
        return;
    };
    let reply = match call {
        Call::Info => {
            let state = holder.state();
            value(Ok(Info {
                program: state.term.as_ref().map(|t| t.program.clone()),
                ending: state.ending,
            }))
        }
        Call::Run {
            path,
            command,
            size,
            cwd,
        } => value(run(&holder, path, command, size, cwd)),
        Call::Send { bytes } => value(send(&holder, bytes)),
        Call::Resize { size } => value(resize(&holder, size)),
        Call::Ending => {
            holder.state().ending = true;
            value(Ok(()))
        }
        Call::Attach => return attach(&holder, conn, id).await,
        Call::Subscribe => return subscribe(&holder, conn, id).await,
    };
    let _ = conn.reply(id, reply).await;
}

fn run(
    holder: &Arc<Shared>,
    path: Path,
    command: Command,
    size: Size,
    cwd: PathBuf,
) -> Result<Program, Error> {
    let mut state = holder.state();
    if state.term.as_ref().is_some_and(|t| t.running.is_some()) {
        return Err(Refused::Exists.into());
    }
    let record = path.to_string();
    holder
        .lock
        .set_len(0)
        .and_then(|()| holder.lock.write_all_at(record.as_bytes(), 0))
        .map_err(|e| Failed::because("could not record the path", e))?;
    let (pty, pts) = pty_process::open().map_err(|e| Failed::because("no terminal", e))?;
    pty.resize(pty_process::Size::new(size.rows().get(), size.cols().get()))
        .map_err(|e| Failed::because("could not size the terminal", e))?;
    let mut screen =
        vt100::Parser::new_with_callbacks(size.rows(), size.cols(), 0, Answers::default());
    let (program, args) = (command.program(), command.args());
    let spawned = pty_process::Command::new(program)
        .args(args)
        .env_clear()
        .envs(crate::env::program_env(
            holder.base.clone(),
            &command,
            &path,
        ))
        .current_dir(&cwd)
        .spawn(pts);
    let (status, running) = match spawned {
        Ok(child) => (Status::Running, Some(follow(holder, child, pty))),
        Err(error) => {
            screen.process(format!("godel: cannot run {program}: {error}\r\n").as_bytes());
            (Status::Exited(Code::Exit(127)), None)
        }
    };
    let program = Program {
        path,
        command,
        status,
    };
    state.term = Some(Term {
        program: program.clone(),
        size,
        screen,
        viewers: Vec::new(),
        running,
    });
    state.changed(&program);
    Ok(program)
}

/// Starts the tasks that carry a running program's output and input.
fn follow(holder: &Arc<Shared>, child: tokio::process::Child, pty: pty_process::Pty) -> Running {
    let (read, write) = pty.into_split();
    let pty = Arc::new(Mutex::new(write));
    let (queue, inputs) = mpsc::unbounded_channel();
    let queued = Arc::new(AtomicUsize::new(0));
    tokio::spawn(write_input(pty.clone(), inputs, queued.clone()));
    let reader = tokio::spawn(read_output(holder.clone(), read));
    tokio::spawn(reap(holder.clone(), child, reader));
    Running {
        input: Input { queue, queued },
        pty,
    }
}

/// Updates the screen copy, answers the program's questions from it, and
/// passes the bytes to each viewer without waiting. An answer that would
/// take the unread input past its limit is dropped.
async fn read_output(holder: Arc<Shared>, mut pty: OwnedReadPty) {
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = match pty.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let bytes = &buf[..n];
        let mut state = holder.state();
        let Some(term) = state.term.as_mut() else {
            return;
        };
        term.screen.process(bytes);
        let answers = std::mem::take(&mut term.screen.callbacks_mut().pending);
        if let (false, Some(running)) = (answers.is_empty(), &term.running) {
            running.input.offer(answers);
        }
        term.viewers.retain(|v| v.offer(bytes));
    }
}

async fn write_input(
    pty: Arc<Mutex<OwnedWritePty>>,
    mut inputs: mpsc::UnboundedReceiver<Vec<u8>>,
    queued: Arc<AtomicUsize>,
) {
    while let Some(bytes) = inputs.recv().await {
        let written = write_all(&pty, &bytes).await;
        queued.fetch_sub(bytes.len(), Ordering::SeqCst);
        if written.is_err() {
            return;
        }
    }
}

/// Writes without holding the lock across a wait, so a resize never waits
/// on a program that is not reading.
async fn write_all(pty: &Mutex<OwnedWritePty>, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let n = std::future::poll_fn(|cx| {
            let mut pty = pty.lock().unwrap_or_else(PoisonError::into_inner);
            Pin::new(&mut *pty).poll_write(cx, bytes)
        })
        .await?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

/// Waits for the program to exit and for its last output, then marks it
/// exited; the terminal closes with it.
async fn reap(holder: Arc<Shared>, mut child: tokio::process::Child, mut reader: JoinHandle<()>) {
    let code = match child.wait().await {
        Ok(status) => code(status),
        Err(_) => Code::Exit(255),
    };
    if tokio::time::timeout(LAST_OUTPUT, &mut reader)
        .await
        .is_err()
    {
        reader.abort();
    }
    let mut state = holder.state();
    let Some(term) = state.term.as_mut() else {
        return;
    };
    term.running = None;
    term.program.status = Status::Exited(code);
    for viewer in term.viewers.drain(..) {
        let _ = viewer.outputs.send(Output::Exited(code));
    }
    let program = term.program.clone();
    state.changed(&program);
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

fn send(holder: &Shared, bytes: Vec<u8>) -> Result<(), Error> {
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

fn resize(holder: &Shared, size: Size) -> Result<(), Error> {
    let mut state = holder.state();
    let Some(term) = state.term.as_mut() else {
        return Err(Refused::NotRunning.into());
    };
    let Some(running) = &term.running else {
        return Err(Refused::NotRunning.into());
    };
    running
        .pty
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .resize(pty_process::Size::new(size.rows().get(), size.cols().get()))
        .map_err(|e| Failed::because("could not size the terminal", e))?;
    term.screen.set_size(size.rows(), size.cols());
    term.size = size;
    // In each viewer's queue at this point, so it resizes before the bytes
    // written at the new size.
    term.viewers
        .retain(|v| v.outputs.send(Output::Resized(size)).is_ok());
    Ok(())
}

/// Sends the screen, then each output as it comes, then `Exited`; nothing
/// falls between the screen and the first bytes, since both are taken under
/// one lock. Bytes queued while the viewer was being written to go as one.
async fn attach(holder: &Shared, mut conn: Conn, id: u64) {
    let (sender, mut outputs) = mpsc::unbounded_channel();
    let behind = Arc::new(AtomicUsize::new(0));
    let attached = {
        let mut state = holder.state();
        match state.term.as_mut() {
            None => Err(Error::from(Refused::Unknown)),
            Some(term) => {
                term.viewers.retain(|v| !v.outputs.is_closed());
                let screen = redraw(term.screen.screen());
                let _ = sender.send(Output::Screen(term.size, screen));
                match term.program.status {
                    Status::Exited(code) => {
                        let _ = sender.send(Output::Exited(code));
                    }
                    Status::Running => term.viewers.push(Viewer {
                        outputs: sender.clone(),
                        behind: behind.clone(),
                    }),
                }
                Ok(())
            }
        }
    };
    drop(sender);
    let ok = attached.is_ok();
    if conn.reply(id, value(attached)).await.is_err() || !ok {
        return;
    }
    let mut queued = Vec::new();
    loop {
        // A viewer that hangs up is let go now, not at the next output.
        let received = tokio::select! {
            received = outputs.recv_many(&mut queued, usize::MAX) => received,
            () = conn.closed() => return,
        };
        if received == 0 {
            return;
        }
        for output in merge(std::mem::take(&mut queued)) {
            let sent = match &output {
                Output::Bytes(bytes) => bytes.len(),
                _ => 0,
            };
            if conn.notify(Note::Output(output.into())).await.is_err() {
                return;
            }
            behind.fetch_sub(sent, Ordering::SeqCst);
        }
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

/// Bytes that redraw `screen` on a blank terminal of its size: the
/// alternate screen if it is shown, then the contents, cursor and input
/// modes.
fn redraw(screen: &vt100::Screen) -> Vec<u8> {
    let mut bytes = Vec::new();
    if screen.alternate_screen() {
        bytes.extend(b"\x1b[?1049h");
    }
    bytes.extend(screen.state_formatted().into_bytes());
    bytes
}

async fn subscribe(holder: &Shared, mut conn: Conn, id: u64) {
    let (subscriber, mut changes) = mpsc::unbounded_channel();
    holder.state().subscribers.push(subscriber);
    if conn.reply(id, value(Ok(()))).await.is_err() {
        return;
    }
    loop {
        let program = tokio::select! {
            program = changes.recv() => program,
            () = conn.closed() => return,
        };
        let Some(program) = program else {
            return;
        };
        if conn.notify(Note::Changed(program)).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> vt100::Parser {
        let size = Size::default();
        vt100::Parser::new(size.rows(), size.cols(), 0)
    }

    #[test]
    fn unread_input_is_bounded() {
        let (queue, mut inputs) = mpsc::unbounded_channel();
        let input = Input {
            queue,
            queued: Arc::new(AtomicUsize::new(0)),
        };
        assert!(input.offer(vec![0; INPUT_LIMIT - 1]));
        assert!(!input.offer(vec![0; 2]), "past the limit");
        assert!(input.offer(vec![0; 1]));
        assert!(!input.offer(vec![0; 1]), "at the limit");
        assert_eq!(inputs.try_recv().map(|b| b.len()), Ok(INPUT_LIMIT - 1));
        assert_eq!(inputs.try_recv().map(|b| b.len()), Ok(1));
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

    #[test]
    fn largest_screen_fits_a_line() {
        let (rows, cols) = (crate::MAX_ROWS, crate::MAX_COLS);
        let mut screen = vt100::Parser::new(
            std::num::NonZeroU16::new(rows).unwrap(),
            std::num::NonZeroU16::new(cols).unwrap(),
            0,
        );
        // Every cell a four-byte character in styles unlike its neighbour's.
        for i in 0..usize::from(rows) * usize::from(cols) {
            let (fg, bg) = (i % 256, (i + 128) % 256);
            let cell =
                format!("\x1b[0;1;2;3;4;5;7;9;38;2;{fg};{bg};{fg};48;2;{bg};{fg};{bg}m\u{1F600}",);
            screen.process(cell.as_bytes());
        }
        let bytes = redraw(screen.screen()).len();
        let line = bytes.div_ceil(3) * 4 + 1024;
        assert!(
            line <= crate::wire::MAX_LINE,
            "{bytes} bytes take a {line}-byte line"
        );
    }

    #[test]
    fn redraw_restores_screen_cursor_and_modes() {
        let mut program = parser();
        program.process(b"main\x1b[?1049h\x1b[?2004h\x1b[?1h\x1b[?25l\x1b[5;10Halt");
        let mut viewer = parser();
        viewer.process(&redraw(program.screen()));
        let screen = viewer.screen();
        assert!(screen.alternate_screen());
        assert!(screen.bracketed_paste());
        assert!(screen.application_cursor());
        assert!(screen.hide_cursor());
        assert_eq!(screen.cursor_position(), (4, 12));
        assert_eq!(screen.contents().trim(), "alt");
    }
}
