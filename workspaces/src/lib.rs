//! Workspaces: godel's process topology. A tree of workspaces and the
//! processes in them, kept running by holders that outlive the server.
//!
//! The contract is in `workspaces/docs/design.md`.

mod access;
mod answers;
mod env;
mod holder;
mod id;
mod path;
mod scope;
mod server;
mod wire;

use std::ffi::OsString;
use std::num::NonZeroU16;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub use holder::Holder;
pub use path::{Path, Segment};
pub use server::Workspaces;

/// The path a call is made as; the user is `/`.
pub type Caller = Path;

/// A program's arguments, and the variables added to its environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "CommandFields", into = "CommandFields")]
pub struct Command {
    program: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

/// A command as `argv`, the program first, and `env`.
#[derive(Serialize, Deserialize)]
struct CommandFields {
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

    /// The arguments after the process.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// The variables added to the process's environment.
    pub fn vars(&self) -> &[(String, String)] {
        &self.env
    }
}

/// A process at its place in the tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    /// Its place, and its identity.
    pub path: Path,
    /// What it runs.
    pub command: Command,
    /// Whether it runs.
    pub status: Status,
}

/// Whether a process runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// It runs.
    Running,
    /// It has exited; it stays, with its last screen, until it is ended.
    Exited(Code),
}

/// How a process exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// It exited with this code.
    Exit(u32),
    /// A signal of this number ended it.
    Signal(u32),
}

/// A terminal's size: at least one row and column, at most `MAX_ROWS` by
/// `MAX_COLS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SizeFields")]
pub struct Size {
    rows: NonZeroU16,
    cols: NonZeroU16,
}

/// The most rows a size has.
pub const MAX_ROWS: u16 = 500;

/// The most columns a size has.
pub const MAX_COLS: u16 = 1000;

#[derive(Deserialize)]
struct SizeFields {
    rows: u16,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Bytes that redraw the process's current screen, the alternate
    /// screen if it is shown, cursor and input modes on a blank terminal of
    /// the given size, the process's when the screen was taken.
    Screen(Size, Vec<u8>),
    /// Bytes the process wrote.
    Bytes(Vec<u8>),
    /// The process's size is now this; every `Bytes` after it was written
    /// at this size.
    Resized(Size),
    /// The process exited; the stream ends.
    Exited(Code),
}

/// What a watch sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A process's record as it now is.
    Changed(Process),
    /// The process at the path is gone.
    Ended(Path),
    /// Everything that exists has been sent; what follows happens as it
    /// happens.
    Live,
}

/// Why a call was refused. A refused call changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// A segment, or a path, with something that is not a segment in it;
    /// raised only where one is made.
    #[error("not a path")]
    BadPath,
    /// The access rule does not let the caller touch the path.
    #[error("out of reach")]
    OutOfReach,
    /// The path is claimed, its process is running, or its holder cannot be
    /// read.
    #[error("a process exists at the path")]
    Exists,
    /// An end is removing the path.
    #[error("the path is ending")]
    Ending,
    /// No process at the path, or for an end, none at or below it.
    #[error("no process at the path")]
    Unknown,
    /// The process has exited.
    #[error("the process is not running")]
    NotRunning,
    /// The send would take the process's unread input past its limit.
    #[error("the process is not reading")]
    NotReading,
}

/// Workspaces could not complete the call. What it did first stays done: a
/// failed start may leave its folder, and an end that fails part-way leaves
/// its path ending until a repeat end finishes it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("workspaces failed: {0}")]
pub struct Failed(pub String);

impl Failed {
    pub(crate) fn because(what: &str, error: impl std::fmt::Display) -> Failed {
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
pub struct Stream<T>(mpsc::Receiver<T>);

impl<T> Stream<T> {
    /// The next item, or none once the stream has ended.
    pub async fn next(&mut self) -> Option<T> {
        self.0.recv().await
    }
}

/// Where workspaces keeps its state and how it starts holders.
#[derive(Clone, Debug)]
pub struct Config {
    /// Sockets and lock files.
    pub runtime_dir: PathBuf,
    /// The root workspace's folder.
    pub root: PathBuf,
    /// The process the runtime runs as a holder; it calls [`Holder::from_env`].
    pub holder_program: PathBuf,
    /// Its arguments.
    pub holder_args: Vec<OsString>,
    /// The systemd slice the holders' scopes go in, without `.slice`.
    pub slice: String,
}

impl Config {
    /// The user's: the runtime directory's `godel`, `~/godel`, and the slice
    /// `godel`.
    pub fn for_user(holder_program: PathBuf, holder_args: Vec<OsString>) -> Result<Config, Failed> {
        let dirs =
            directories::BaseDirs::new().ok_or_else(|| Failed("no home directory".to_owned()))?;
        let runtime = dirs
            .runtime_dir()
            .ok_or_else(|| Failed("no runtime directory".to_owned()))?;
        Ok(Config {
            runtime_dir: runtime.join("godel"),
            root: dirs.home_dir().join("godel"),
            holder_program,
            holder_args,
            slice: "godel".to_owned(),
        })
    }
}
