//! Workspaces: godel's process topology. A tree of projects, sessions and
//! processes, kept running by holders that outlive the daemon.
//!
//! The contract is in `workspaces/docs/design.md`.

mod access;
mod answers;
pub mod calls;
mod daemon;
mod env;
mod holder;
mod id;
mod identity;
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
pub use identity::Identity;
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

/// Text that is not a label.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "not a label, 1 to {MAX_LABEL} characters with no control or unseen characters once trimmed: {0:?}"
)]
pub struct BadLabel(pub String);

/// The most characters a label has.
pub const MAX_LABEL: usize = 64;

/// What the user sees of a node: 1 to [`MAX_LABEL`] characters with no
/// control or unseen characters ([`is_unseen`]), trimmed of white space at
/// both ends. Siblings' labels differ.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Label(String);

/// A string of at least one character, inline where it is used; its upper
/// bound is counted once it is trimmed, so the schema leaves it to `parse`.
impl JsonSchema for Label {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Label".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "minLength": 1,
        })
    }
}

impl Label {
    /// The label `text` is once trimmed, or `BadLabel` if it is empty, too
    /// long, or holds a control or unseen character.
    pub fn parse(text: impl Into<String>) -> Result<Label, BadLabel> {
        let text = text.into();
        let trimmed = text.trim();
        let length = trimmed.chars().count();
        if length == 0 || length > MAX_LABEL || trimmed.chars().any(is_unseen) {
            return Err(BadLabel(text));
        }
        Ok(Label(trimmed.to_owned()))
    }

    /// The label `text` reads as where it was kept, by an older build or by
    /// one whose rules were looser: each control or unseen character becomes
    /// `?`, and it is trimmed and cut to [`MAX_LABEL`] characters; one left
    /// empty is `?`.
    pub(crate) fn shown(text: &str) -> Label {
        let shown: String = text
            .chars()
            .map(|c| if is_unseen(c) { '?' } else { c })
            .collect();
        let cut: String = shown.trim().chars().take(MAX_LABEL).collect();
        Label::parse(cut).unwrap_or_else(|_| Label("?".to_owned()))
    }

    /// The text it is.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether `c` is a control character, or one that shows nothing or
/// reorders the text around it, so that two labels it alone sets apart look
/// alike: soft hyphen, the combining grapheme joiner, the Arabic letter
/// mark, the Khmer inherent vowels, the Mongolian vowel separator, the
/// zero-width space, the direction marks, embeddings, overrides and
/// isolates, the line and paragraph separators, the word joiner and
/// invisible operators, the deprecated format controls, the byte order
/// mark, the interlinear annotation marks, and the Hangul fillers. The
/// zero-width joiner and non-joiner stay, since scripts and emoji need
/// them.
pub fn is_unseen(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180E}'
                | '\u{200B}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{206A}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}'
        )
}

impl TryFrom<String> for Label {
    type Error = BadLabel;

    fn try_from(text: String) -> Result<Label, Self::Error> {
        Label::parse(text)
    }
}

impl From<Label> for String {
    fn from(label: Label) -> String {
        label.0
    }
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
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

/// A project: a node directly under `/` that holds sessions and plain
/// processes. It is never a process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Project {
    /// Its place, and its identity; its last segment is an id workspaces
    /// drew.
    pub path: Path,
    /// What the user sees.
    pub label: Label,
    /// Where what starts in it starts, made by the first start there.
    pub folder: Folder,
}

/// A process at its place in the tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Process {
    /// Its place, and its identity; its last segment is an id workspaces
    /// drew, or a name an older build kept.
    pub path: Path,
    /// What the user sees.
    pub label: Label,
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
    /// A project's record as it now is.
    Project(Project),
    /// The process or project at the path is gone.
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
    /// The tree's levels do not allow the call, or an own or hand has no
    /// session to act on.
    #[error(
        "a call the tree's levels do not allow: a session whose parent is not a project; a plain process whose parent is neither /, a project nor a session; a folder given to anything but a session; a start below a session of the old level, or below one a start, run or cleanup is under way on; a run, attach, send or resize of a project; an own by a caller that is not a session, or a hand by a session with no identity"
    )]
    NotHere,
    /// A sibling has the label, or a start under way claims it, or another
    /// session has the identity.
    #[error(
        "a make, start or rename to a label a sibling has, or that a start under way claims; an own or take of an identity another session has"
    )]
    Taken,
    /// The run's path is claimed, its process is running, or its holder
    /// cannot be read.
    #[error(
        "a run at a path that is claimed, whose process is running, or whose holder cannot be read"
    )]
    Exists,
    /// An end is removing the path.
    #[error("a start or run at or below a path an end is removing")]
    Ending,
    /// Nothing at the path; for an attach, send, resize or rename, a
    /// process a start, run or cleanup has claimed; for an end, nothing at
    /// or below it.
    #[error(
        "nothing at the path; for attach, send, resize or rename, a process a start, run or cleanup has claimed; for end, nothing at or below it"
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

    /// A call that needs what only the kept tree, not yet read, can give.
    pub(crate) fn unread() -> Failed {
        Failed("the kept tree is not yet read".to_owned())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_trimmed_and_bounded() {
        assert_eq!(Label::parse("  main ").unwrap().as_str(), "main");
        assert_eq!(
            Label::parse("é".repeat(64))
                .unwrap()
                .as_str()
                .chars()
                .count(),
            64
        );
        for bad in ["", "   ", "a\u{1b}[31m", "tab\there", &"x".repeat(65)] {
            assert!(Label::parse(bad).is_err(), "{bad:?} is a label");
        }
        let decoded: Result<Label, _> = serde_json::from_value(serde_json::json!("a\nb"));
        assert!(decoded.is_err(), "a label with a control character decoded");
        let decoded: Label = serde_json::from_value(serde_json::json!(" ok ")).unwrap();
        assert_eq!(decoded.as_str(), "ok");
    }

    /// A label cannot hold what shows nothing or reorders the text, so two
    /// siblings never look alike; what scripts and emoji join with stays.
    #[test]
    fn a_label_holds_nothing_unseen() {
        // Every one listed, each range at both ends.
        for unseen in [
            '\u{00AD}', '\u{034F}', '\u{061C}', '\u{115F}', '\u{1160}', '\u{17B4}', '\u{17B5}',
            '\u{180E}', '\u{200B}', '\u{200E}', '\u{200F}', '\u{2028}', '\u{2029}', '\u{202A}',
            '\u{202E}', '\u{2060}', '\u{2061}', '\u{2062}', '\u{2063}', '\u{2064}', '\u{2066}',
            '\u{2069}', '\u{206A}', '\u{206F}', '\u{3164}', '\u{FEFF}', '\u{FFA0}', '\u{FFF9}',
            '\u{FFFB}',
        ] {
            let text = format!("ma{unseen}in");
            assert!(Label::parse(&text).is_err(), "{text:?} is a label");
            assert_eq!(Label::shown(&text).as_str(), "ma?in");
        }
        for joined in ["\u{1F468}\u{200D}\u{1F4BB}", "\u{0645}\u{200C}\u{06CC}"] {
            assert!(Label::parse(joined).is_ok(), "{joined:?} is no label");
        }
    }
}
