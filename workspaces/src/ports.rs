//! The seams the core reaches the world through: each a trait, with the
//! types it passes. An adapter crate implements one.

use core::time::Duration;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use futures::future::BoxFuture;
use futures::stream::BoxStream;
use serde_json::{Map, Value};
use wire::{Fault, Path};

use crate::{Code, Command, Failed, Size, Slot};

/// A control sequence the screen copy did not handle: a question to the
/// terminal, a change to its keyboard flags, or something it does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Csi {
    /// Its intermediate byte, as in the `>` of `CSI > c`.
    pub intermediate: Option<u8>,
    /// Its first parameter, zero if it has none.
    pub first: u16,
    /// Its second parameter, zero if it has none.
    pub second: u16,
    /// Its final character.
    pub last: char,
}

/// A control sequence the screen copy did not handle, and where it came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unhandled {
    /// The sequence.
    pub csi: Csi,
    /// The cursor's `(row, column)`, from zero.
    pub cursor: (u16, u16),
    /// Whether the alternate screen was shown.
    pub alternate: bool,
}

/// A copy of what a terminal shows.
pub trait Screen: Send + 'static {
    /// A blank screen of `size`.
    fn new(size: Size) -> Self;

    /// Reads bytes the process wrote. Returns each control sequence the
    /// screen did not handle, in order.
    fn process(&mut self, bytes: &[u8]) -> Vec<Unhandled>;

    /// Gives the screen a new size.
    fn resize(&mut self, size: Size);

    /// Bytes that redraw the screen on a blank terminal of its size: the
    /// alternate screen if it is shown, the contents, the cursor and the
    /// input modes.
    fn redraw(&self) -> Vec<u8>;
}

/// How a process's environment differs from the holder's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvPlan {
    /// Names removed first.
    pub remove: Vec<String>,
    /// Variables set after, in order; a later one wins.
    pub add: Vec<(String, String)>,
}

/// What to run on a terminal.
#[derive(Clone, Debug)]
pub struct Spawn {
    /// What to run.
    pub command: Command,
    /// Where it runs, made if missing.
    pub folder: PathBuf,
    /// Its environment, against the holder's own.
    pub env: EnvPlan,
    /// The terminal's size.
    pub size: Size,
    /// How long after the process exits its last output is waited for.
    pub last_output: Duration,
}

/// A process on a terminal.
pub struct Pty {
    /// What the process wrote, in order; ends when nothing more will come.
    pub output: BoxStream<'static, Vec<u8>>,
    /// Its input and its size.
    pub input: Box<dyn PtyInput>,
    /// How it ended. Resolves once the process has exited and its output
    /// has been given, or `last_output` after it exited. A command that
    /// cannot run has already exited, `Exit(127)`, its reason in `output`.
    pub exited: BoxFuture<'static, Code>,
}

/// The input and the size of a terminal.
pub trait PtyInput: Send {
    /// Writes `bytes`, in order after those before. Cancel-safe: the bytes
    /// are taken at the call, and one a dropped future did not write goes
    /// out with the next call, which may carry none.
    fn write(&mut self, bytes: Vec<u8>) -> BoxFuture<'_, Result<(), Failed>>;

    /// Gives the terminal a new size, without waiting.
    fn resize(&mut self, size: Size) -> Result<(), Failed>;
}

/// Terminals to run commands on.
pub trait Terminal: Send + Sync + 'static {
    /// Runs `spawn.command` on a new terminal in `spawn.folder`. Fails only
    /// if the folder or the terminal could not be made.
    fn spawn(&self, spawn: Spawn) -> impl Future<Output = Result<Pty, Failed>> + Send;
}

/// The variable that marks a process as a holder, naming its files without
/// an extension; a scope adapter sets it for the holder it starts.
pub const HOLDER_ENV: &str = crate::env::HOLDER;

/// Holders' scopes: the OS processes each holder starts, held together so
/// they stop together, as a cgroup on Linux or a process group and the
/// processes found from it on macOS.
pub trait Scope: Send + Sync + 'static {
    /// Starts the holder of `slot` in a scope of its own and a process group
    /// of its own, so stopping the server signals neither it nor its
    /// processes. Returns once it is started, not once it listens.
    fn launch(&self, slot: &Slot) -> impl Future<Output = Result<(), Failed>> + Send;

    /// Stops `slot`'s scope: hangs up and terminates every process in it,
    /// kills those left after a grace period, and returns once they are
    /// gone. A scope that is not there is already stopped.
    fn stop(&self, slot: &Slot) -> impl Future<Output = Result<(), Failed>> + Send;
}

/// What the daemon finds of a holder by its slot.
pub enum Found {
    /// No process holds its lock.
    Dead,
    /// It runs, but does not answer, and its lock file records no path: it
    /// never ran a command.
    Unheld,
    /// It runs at the path its lock file records, but is of another
    /// version, or did not answer in time.
    Other(Path),
    /// It runs and answered as this holder version.
    Holding(Box<dyn HolderConn>),
}

/// A holder the daemon can call, as `calls::holder_describe` says.
pub trait HolderConn: Send + Sync {
    /// Calls `method` with `params`; a holder that does not answer
    /// `within` fails the call.
    fn call(
        &self,
        method: &str,
        params: Map<String, Value>,
        within: Duration,
    ) -> BoxFuture<'_, Result<Value, Fault>>;

    /// Calls the stream `method` with `params`, answered `within`; gives
    /// its items until it ends or the holder closes it, or a failure, the
    /// last item, ends it. Dropping the items closes the stream.
    fn stream(
        &self,
        method: &str,
        params: Map<String, Value>,
        within: Duration,
    ) -> BoxFuture<'_, Result<BoxStream<'static, Result<Value, Failed>>, Fault>>;

    /// Resolves once the holder is gone: no process holds its lock.
    fn died(&self) -> BoxFuture<'static, ()>;

    /// The path its lock file records, if it has run a command.
    fn recorded(&self) -> Option<Path>;
}

/// The daemon's end of the seam with its holders.
pub trait Holders: Send + Sync + 'static {
    /// Takes the one-daemon lock, waiting until no other daemon holds it,
    /// and keeps it for as long as this value lives.
    fn lock_daemon(&self) -> impl Future<Output = Result<(), Failed>> + Send;

    /// Every slot with a lock file, whether or not its holder runs.
    fn slots(&self) -> impl Future<Output = Result<Vec<Slot>, Failed>> + Send;

    /// What `slot`'s holder is; one that does not answer its version
    /// `within` is [`Found::Other`].
    fn find(&self, slot: &Slot, within: Duration) -> impl Future<Output = Found> + Send;

    /// What `slot`'s holder, just launched, is once it answers as this
    /// holder version, or, if it has not `within` the call, what it was at
    /// the last try: a new holder takes a moment to listen. Each try is as
    /// [`Holders::find`] with at most `each`, so one that listens but
    /// stalls is tried again.
    fn started(
        &self,
        slot: &Slot,
        within: Duration,
        each: Duration,
    ) -> impl Future<Output = Found> + Send;

    /// Removes `slot`'s lock file and socket, once its holder's scope is
    /// stopped and no holder can be started for it meanwhile. Files that are
    /// not there are already removed.
    fn forget(&self, slot: &Slot) -> impl Future<Output = Result<(), Failed>> + Send;

    /// Resolves once no process holds `slot`'s lock, and not before `after`
    /// has passed; it borrows nothing, so waiting on it keeps nothing alive.
    fn follow_other(
        &self,
        slot: &Slot,
        after: Duration,
    ) -> impl Future<Output = ()> + Send + 'static;
}

/// What a call answers, the daemon's or a holder's: a value, or a
/// stream's items.
pub enum Answer {
    /// The call's value.
    Value(Value),
    /// A stream's items; a fault ends it.
    Stream(BoxStream<'static, Result<Value, Fault>>),
}

/// The holder's calls, as the holder core answers them; the holder's side
/// of the seam serves them.
pub trait HolderCalls: Send + Sync + 'static {
    /// Answers a call `calls::holder_describe` accepted, `params` as its
    /// schemas say.
    fn call(
        &self,
        method: &str,
        params: Map<String, Value>,
    ) -> impl Future<Output = Result<Answer, Fault>> + Send;
}

/// A holder's end of the seam with the daemon.
pub trait HolderSide: Send + Sync + 'static {
    /// Claims `slot`'s lock for this process's life, then serves `calls`
    /// at its socket as `calls::HOLDER_BUILD`. Returns only if it cannot.
    fn serve<C: HolderCalls>(
        &self,
        slot: &Slot,
        calls: Arc<C>,
    ) -> impl Future<Output = Result<(), Failed>> + Send;

    /// Records in `slot`'s lock file the path the holder holds, once it
    /// runs a command.
    fn record(&self, slot: &Slot, path: &Path) -> Result<(), Failed>;

    /// Whether a path is recorded `within` the call.
    fn first_command(&self, within: Duration) -> impl Future<Output = bool> + Send;
}

/// How many bytes one draw of [`Ids`] gives.
pub const DRAW: usize = 32;

/// Where the ids of the nodes workspaces makes come from.
pub trait Ids: Send + Sync + 'static {
    /// [`DRAW`] bytes, each drawn at random and alike; the core makes an id
    /// of them.
    fn draw(&self) -> impl Future<Output = Result<[u8; DRAW], Failed>> + Send;
}

/// The kept tree's latest entry: its version, that version's shape, and
/// the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The entry's version.
    pub version: u64,
    /// That version's shape, as `schema` gives it.
    pub shape: Value,
    /// The tree as kept.
    pub value: Value,
}

/// What a call to where the tree is kept came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Reached<T> {
    /// It took the call and answered this.
    Yes(T),
    /// It did not take the call: it is down, of another build, or slow, or
    /// it failed or refused it.
    Unreachable,
}

/// What became of a write of the tree that was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Published {
    /// The tree is replaced.
    Taken,
    /// Nothing is replaced: where the tree is kept has no such topic.
    Undeclared,
}

/// Where the tree is kept.
pub trait Tree: Send + Sync + 'static {
    /// The latest entry, answered `within`; a topic never declared and one
    /// with no entry are both none.
    fn latest(&self, within: Duration) -> impl Future<Output = Reached<Option<Entry>>> + Send;

    /// Declares the kept tree's topic of `shape`, taken `within`; answers
    /// the version declared.
    fn declare(&self, shape: &Value, within: Duration)
    -> impl Future<Output = Reached<u64>> + Send;

    /// Replaces the kept tree with `value`, answered `within`.
    fn publish(
        &self,
        value: &Value,
        within: Duration,
    ) -> impl Future<Output = Reached<Published>> + Send;

    /// Resolves once where the tree is kept answers again.
    fn answers(&self) -> impl Future<Output = ()> + Send;
}

/// A tree kept nowhere: it reads empty and takes every write.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoTree;

impl Tree for NoTree {
    async fn latest(&self, _within: Duration) -> Reached<Option<Entry>> {
        Reached::Yes(None)
    }

    async fn declare(&self, _shape: &Value, _within: Duration) -> Reached<u64> {
        Reached::Yes(0)
    }

    async fn publish(&self, _value: &Value, _within: Duration) -> Reached<Published> {
        Reached::Yes(Published::Taken)
    }

    async fn answers(&self) {}
}
