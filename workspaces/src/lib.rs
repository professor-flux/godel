//! Workspaces: godel's process topology. A tree of sessions and processes,
//! kept running by holders that outlive the daemon.
//!
//! The contract is in `workspaces/docs/design.md`.

mod access;
mod answers;
pub mod calls;
mod daemon;
mod env;
mod holder;
pub mod kept;
mod keys;
pub mod ports;
mod slot;
mod tasks;
mod term;

use core::time::Duration;
use std::num::NonZeroU16;
use std::path::PathBuf;

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use wire::Path;

pub use daemon::Daemon;
pub use holder::Holder;
pub use slot::Slot;

/// How long a stopped holder's scope waits after hanging up its processes
/// before it kills those left; handed to the scope adapter.
pub const GRACE: Duration = Duration::from_secs(5);

/// The path a call is made as; the user is `/`.
pub type Caller = Path;

/// A program's arguments, and the variables added to its environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "CommandFields", into = "CommandFields")]
pub struct Command {
    program: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

/// A command as `argv`, the program first, and `env`.
#[derive(Serialize, Deserialize, JsonSchema)]
struct CommandFields {
    #[schemars(length(min = 1))]
    argv: Vec<String>,
    env: Vec<(String, String)>,
}

impl TryFrom<CommandFields> for Command {
    type Error = &'static str;

    fn try_from(fields: CommandFields) -> Result<Self, Self::Error> {
        let mut argv = fields.argv.into_iter();
        let program = argv.next().ok_or("a command has at least one argument")?;
        Ok(Command {
            program,
            args: argv.collect(),
            env: fields.env,
        })
    }
}

impl From<Command> for CommandFields {
    fn from(command: Command) -> CommandFields {
        CommandFields {
            argv: std::iter::once(command.program)
                .chain(command.args)
                .collect(),
            env: command.env,
        }
    }
}

impl Command {
    /// A command that runs `program` with no further arguments.
    pub fn new(program: impl Into<String>) -> Command {
        Command {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
        }
    }

    /// Adds an argument.
    pub fn arg(mut self, arg: impl Into<String>) -> Command {
        self.args.push(arg.into());
        self
    }

    /// Adds a variable to the program's environment.
    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> Command {
        self.env.push((name.into(), value.into()));
        self
    }

    /// The program run.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The arguments after the program.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// The variables added to the process's environment.
    pub fn vars(&self) -> &[(String, String)] {
        &self.env
    }
}

/// What a process is in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Kind {
    /// Any process but an agent CLI's: it holds nothing.
    Plain,
    /// An agent CLI's process, which may hold processes.
    Session,
}

/// Text that is not an absolute path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an absolute path: {0:?}")]
pub struct BadFolder(pub String);

/// An absolute path where a process starts; it confines nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String")]
pub struct Folder(String);

impl Folder {
    /// The folder `text` names, or `BadFolder` if it is not absolute.
    pub fn parse(text: impl Into<String>) -> Result<Folder, BadFolder> {
        let text = text.into();
        if std::path::Path::new(&text).is_absolute() {
            Ok(Folder(text))
        } else {
            Err(BadFolder(text))
        }
    }

    /// The path it is.
    pub fn as_path(&self) -> &std::path::Path {
        std::path::Path::new(&self.0)
    }
}

impl TryFrom<String> for Folder {
    type Error = BadFolder;

    fn try_from(text: String) -> Result<Folder, Self::Error> {
        Folder::parse(text)
    }
}

impl From<Folder> for String {
    fn from(folder: Folder) -> String {
        folder.0
    }
}

/// A process at its place in the tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Process {
    /// Its place, and its identity.
    pub path: Path,
    /// What it runs.
    pub command: Command,
    /// Whether it runs.
    pub status: Status,
    /// What it is in the tree.
    pub kind: Kind,
    /// Where it starts.
    pub folder: Folder,
}

/// Whether a process runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Status {
    /// It runs.
    Running,
    /// It has exited; it stays, with its last screen, until it is ended or
    /// run.
    Exited(Code),
    /// It is kept, but no holder holds it; it runs again only when a run
    /// asks.
    Saved,
}

/// How a process exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Code {
    /// It exited with this code.
    Exit(u32),
    /// A signal of this number ended it.
    Signal(u32),
}

/// A terminal's size: at least one row and column, at most `MAX_ROWS` by
/// `MAX_COLS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "SizeFields")]
pub struct Size {
    rows: NonZeroU16,
    cols: NonZeroU16,
}

/// The most rows a size has.
pub const MAX_ROWS: u16 = 500;

/// The most columns a size has.
pub const MAX_COLS: u16 = 1000;

#[derive(Deserialize, JsonSchema)]
struct SizeFields {
    #[schemars(range(min = 1, max = MAX_ROWS))]
    rows: u16,
    #[schemars(range(min = 1, max = MAX_COLS))]
    cols: u16,
}

impl TryFrom<SizeFields> for Size {
    type Error = &'static str;

    fn try_from(fields: SizeFields) -> Result<Self, Self::Error> {
        Size::new(fields.rows, fields.cols).ok_or("a size out of bounds")
    }
}

impl Size {
    /// A size of `rows` by `cols`, or none if either is zero or past its
    /// bound.
    pub fn new(rows: u16, cols: u16) -> Option<Size> {
        if rows > MAX_ROWS || cols > MAX_COLS {
            return None;
        }
        Some(Size {
            rows: NonZeroU16::new(rows)?,
            cols: NonZeroU16::new(cols)?,
        })
    }

    /// Its rows.
    pub fn rows(self) -> NonZeroU16 {
        self.rows
    }

    /// Its columns.
    pub fn cols(self) -> NonZeroU16 {
        self.cols
    }
}

impl Default for Size {
    /// 24 rows by 80 columns.
    fn default() -> Size {
        Size {
            rows: NonZeroU16::MIN.saturating_add(23),
            cols: NonZeroU16::MIN.saturating_add(79),
        }
    }
}

/// What an attach sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Output {
    /// Bytes that redraw the process's current screen, the alternate
    /// screen if it is shown, cursor, input modes and keyboard flags on a
    /// blank terminal of the given size, the process's when the screen was
    /// taken.
    Screen(
        Size,
        #[serde(with = "as_bytes")]
        #[schemars(with = "wire::Bytes")]
        Vec<u8>,
    ),
    /// Bytes the process wrote.
    Bytes(
        #[serde(with = "as_bytes")]
        #[schemars(with = "wire::Bytes")]
        Vec<u8>,
    ),
    /// The process's size is now this; every `Bytes` after it was written
    /// at this size.
    Resized(Size),
    /// The process exited; the stream ends.
    Exited(Code),
}

/// Bytes as wire carries them.
mod as_bytes {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(crate) fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        wire::Bytes(bytes.to_vec()).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        wire::Bytes::deserialize(d).map(|bytes| bytes.0)
    }
}

/// What a watch sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Event {
    /// A process's record as it now is.
    Changed(Process),
    /// The process at the path is gone.
    Ended(Path),
    /// Everything that exists has been sent; what follows happens as it
    /// happens.
    Live,
}

/// Why a call was refused. A refused call changes nothing. Its text is its
/// definition in the contract, which wire carries as the refusal's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// The access rule does not let the caller touch the path.
    #[error("the path is outside the caller's reach")]
    OutOfReach,
    /// The tree's levels do not allow the start.
    #[error(
        "a start the tree's levels do not allow: a session not directly under /; a plain process whose parent is neither / nor a session; a folder given to anything but a session; a plain process at a path with processes below it; a start below a session a start, run or cleanup is under way on"
    )]
    NotHere,
    /// The path is claimed, its process is running, or its holder cannot be
    /// read.
    #[error(
        "a start or run at a path that is claimed, whose process is running, or whose holder cannot be read"
    )]
    Exists,
    /// An end is removing the path.
    #[error("a start or run at or below a path an end is removing")]
    Ending,
    /// No process at the path; for an attach, send or resize, one a start,
    /// run or cleanup has claimed; for an end, none at or below it.
    #[error(
        "no process at the path; for attach, send or resize, one a start, run or cleanup has claimed; for end, none at or below it"
    )]
    Unknown,
    /// The process is not running, or for an attach, is saved.
    #[error("a send or resize to a process that is not running, or an attach to a saved one")]
    NotRunning,
    /// The send would take the process's unread input past its limit.
    #[error("a send that would take the process's unread input past its limit")]
    NotReading,
}

/// Workspaces could not complete the call. What it did first stays done: a
/// failed start or run may leave its folder, and an end that fails part-way leaves
/// its path ending until a repeat end finishes it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("workspaces failed: {0}")]
pub struct Failed(pub String);

impl Failed {
    /// A failure to do `what`, for `error`.
    pub fn because(what: &str, error: impl std::fmt::Display) -> Failed {
        Failed(format!("{what}: {error}"))
    }
}

/// Why a call did not happen.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The contract refuses it.
    #[error(transparent)]
    Refused(#[from] Refused),
    /// Workspaces could not complete it.
    #[error(transparent)]
    Failed(#[from] Failed),
}

/// `T`s in order, until workspaces or the caller ends it; dropping it ends
/// it.
#[derive(Debug)]
pub struct Stream<T> {
    items: mpsc::Receiver<T>,
    /// Why workspaces ended it, if a failure did; taken once it ends.
    failed: Option<oneshot::Receiver<Failed>>,
    /// Dropped with the stream, which tells what fills it that it has gone.
    _held: oneshot::Sender<()>,
}

/// What fills a stream holds besides its items: what tells it the stream
/// has gone, and what ends it with a failure.
pub(crate) struct Filling {
    pub(crate) dropped: oneshot::Receiver<()>,
    pub(crate) fail: oneshot::Sender<Failed>,
}

impl<T> Stream<T> {
    /// A stream of `items`, and what its filler holds beside them.
    pub(crate) fn of(items: mpsc::Receiver<T>) -> (Stream<T>, Filling) {
        let (held, dropped) = oneshot::channel();
        let (fail, failed) = oneshot::channel();
        let stream = Stream {
            items,
            failed: Some(failed),
            _held: held,
        };
        (stream, Filling { dropped, fail })
    }

    /// The next item; once the stream has ended, the failure that ended it
    /// if one did, then none.
    pub async fn next(&mut self) -> Option<Result<T, Failed>> {
        if let Some(item) = self.items.next().await {
            return Some(Ok(item));
        }
        // The failure is sent before the items' sender is dropped.
        let failed = self.failed.take()?.try_recv().ok().flatten()?;
        Some(Err(failed))
    }
}

/// What the runtime gives the daemon: where it keeps its state.
#[derive(Clone, Debug)]
pub struct DaemonConfig {
    /// The folder of what runs directly under `/`.
    pub root: Folder,
    /// Holders' sockets and lock files.
    pub runtime_dir: PathBuf,
}
