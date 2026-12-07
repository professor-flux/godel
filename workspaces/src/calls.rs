//! The calls in wire's call format: the daemon's, which its callers make,
//! and the holder's, the seam between the daemon and its holders, with the
//! holder's version in place of the build.
//!
//! The daemon's calls take and give the core's public types. What crosses
//! the holder's seam has types of its own here, the `Wire…` types and
//! `Out`, so the daemon's public types can change without changing the
//! holder's calls. Their schemas take their descriptions from doc comments,
//! so these types carry plain comments only: every word of a description
//! is pinned by `holder_calls_match_their_version`.

use std::path::PathBuf;

use futures::StreamExt;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use wire::{Bytes, Call, Describe, Fault, Kind, Path};

use crate::ports::{Answer, Holders, Ids, Scope, Tree};
use crate::{
    Caller, Code, Command, Daemon, Error, Event, Failed, Folder, Identity, Kind as ProcessKind,
    Label, Output, Process, Project, Refused, Size, Status, Stream,
};

/// Every call the daemon serves, by its name in the contract.
pub fn describe() -> Describe {
    let path = "The process's path.";
    let identity = "What names a session to its agent: the agent's name and the id of its conversation, each 1 to 128 printable characters without white space.";
    let label = "What the user sees: 1 to 64 characters, no control or unseen characters, trimmed.";
    let calls = vec![
        Call::new(
            "make",
            "Makes a project directly under /, at a path drawn here; the user's alone.",
        )
        .param::<Label>("label", label)
        .param::<Folder>("folder", "Where what starts in it starts, an absolute path.")
        .returns::<Project>(),
        Call::new(
            "start",
            "Starts the command below the parent, at a path drawn here, on a terminal of the size or 24 by 80.",
        )
        .param::<Path>("parent", "Where it goes: /, a project, or a session.")
        .param::<Label>("label", label)
        .param::<Command>("command", "What to run.")
        .param::<ProcessKind>("kind", "What it is in the tree.")
        .optional::<Folder>(
            "folder",
            "A session's folder, an absolute path, or its project's if none.",
        )
        .optional::<Size>("size", "The terminal's size.")
        .returns::<Process>(),
        Call::new(
            "run",
            "Starts the process again, saved or exited: the command, kept in place of its own, or its kept command, on a terminal of the size or 24 by 80.",
        )
        .param::<Path>("path", path)
        .optional::<Command>("command", "What to run in place of the kept command.")
        .optional::<Size>("size", "The terminal's size.")
        .returns::<Process>(),
        Call::new(
            "rename",
            "Gives the project or process at the path a new label, changing nothing else.",
        )
        .param::<Path>("path", "What to label.")
        .param::<Label>("label", label)
        .returns::<()>(),
        Call::new(
            "end",
            "Ends every project and process at or below the path.",
        )
        .param::<Path>("path", "Where to end.")
        .returns::<()>(),
        Call::new("send", "Queues the bytes as input for the process.")
            .param::<Path>("path", path)
            .param::<Bytes>("bytes", "The input.")
            .returns::<()>(),
        Call::new("resize", "Sets the size of the process's terminal.")
            .param::<Path>("path", path)
            .param::<Size>("size", "The new size.")
            .returns::<()>(),
        Call::new(
            "attach",
            "The process's screen, then each output as it happens, then Exited.",
        )
        .param::<Path>("path", path)
        .streams::<Output>(),
        Call::new(
            "watch",
            "Every project and process at or below the path as it is now, Live, then each change as it happens.",
        )
        .param::<Path>("path", "Where to watch.")
        .streams::<Event>(),
        Call::new(
            "own",
            "Names the calling session the identity, in place of the one it had, which it hands over no more; made by the session itself.",
        )
        .param::<Identity>("identity", identity)
        .returns::<()>(),
        Call::new(
            "hand",
            "Marks the calling session's identity as handed over, for the next session of its agent in its folder to take; the pair still names the session until then; made by the session itself.",
        )
        .returns::<()>(),
        Call::new(
            "take",
            "Names the identity the one session handing over an identity of its agent in the folder, which hands over no more, and answers its path; null if no session does, or more than one; made as any caller.",
        )
        .param::<Identity>("identity", identity)
        .param::<Folder>("folder", "Where the session handing over runs, an absolute path.")
        .returns::<Option<Path>>(),
        Call::new(
            "swap",
            "Names the session the identity `from` names the identity in its place, while its process runs, and answers its path; null if no session has `from`, or its process does not run; made as any caller.",
        )
        .param::<Identity>("from", "The identity the session has now.")
        .param::<Identity>("identity", identity)
        .returns::<Option<Path>>(),
        Call::new(
            "whose",
            "The path of the session the identity names, or null if none; made as any caller.",
        )
        .param::<Identity>("identity", identity)
        .returns::<Option<Path>>(),
    ];
    match Describe::new(calls) {
        Ok(describe) => describe,
        Err(e) => unreachable!("the daemon's calls are a description: {e}"),
    }
}

/// What `make` takes.
#[derive(Deserialize)]
struct Make {
    label: Label,
    folder: Folder,
}

/// What `start` takes.
#[derive(Deserialize)]
struct Start {
    parent: Path,
    label: Label,
    command: Command,
    kind: ProcessKind,
    folder: Option<Folder>,
    size: Option<Size>,
}

/// What `run` takes.
#[derive(Deserialize)]
struct Again {
    path: Path,
    command: Option<Command>,
    size: Option<Size>,
}

/// What `rename` takes.
#[derive(Deserialize)]
struct Rename {
    path: Path,
    label: Label,
}

/// What `hand` takes: nothing.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

/// What `end`, `attach` and `watch` take.
#[derive(Deserialize)]
struct At {
    path: Path,
}

/// What `send` takes.
#[derive(Deserialize)]
struct Input {
    path: Path,
    bytes: Bytes,
}

/// What `resize` takes.
#[derive(Deserialize)]
struct Resize {
    path: Path,
    size: Size,
}

/// What `own` and `whose` take.
#[derive(Deserialize)]
struct Named {
    identity: Identity,
}

/// What `swap` takes.
#[derive(Deserialize)]
struct Swap {
    from: Identity,
    identity: Identity,
}

/// What `take` takes.
#[derive(Deserialize)]
struct Take {
    identity: Identity,
    folder: Folder,
}

impl<S: Scope, H: Holders, T: Tree, I: Ids> Daemon<S, H, T, I> {
    /// Answers a call [`describe`] accepted, made as `caller`, `params` as
    /// its schemas say.
    pub async fn answer(
        &self,
        caller: &Caller,
        method: &str,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        match method {
            "make" => {
                let p: Make = wire::decode(params)?;
                value(self.make(caller, p.label, p.folder).await)
            }
            "start" => {
                let p: Start = wire::decode(params)?;
                let started = self.start(
                    caller, &p.parent, p.label, p.command, p.kind, p.folder, p.size,
                );
                value(started.await)
            }
            "run" => {
                let p: Again = wire::decode(params)?;
                value(self.run(caller, &p.path, p.command, p.size).await)
            }
            "rename" => {
                let p: Rename = wire::decode(params)?;
                value(self.rename(caller, &p.path, p.label).await)
            }
            "end" => {
                let p: At = wire::decode(params)?;
                value(self.end(caller, &p.path).await)
            }
            "send" => {
                let p: Input = wire::decode(params)?;
                value(self.send(caller, &p.path, &p.bytes.0).await)
            }
            "resize" => {
                let p: Resize = wire::decode(params)?;
                value(self.resize(caller, &p.path, p.size).await)
            }
            "attach" => {
                let p: At = wire::decode(params)?;
                items(self.attach(caller, &p.path).await)
            }
            "watch" => {
                let p: At = wire::decode(params)?;
                items(self.watch(caller, &p.path).await)
            }
            "own" => {
                let p: Named = wire::decode(params)?;
                value(self.own(caller, p.identity).await)
            }
            "hand" => {
                let _: Empty = wire::decode(params)?;
                value(self.hand(caller).await)
            }
            "take" => {
                let p: Take = wire::decode(params)?;
                value(self.take(p.identity, &p.folder).await)
            }
            "swap" => {
                let p: Swap = wire::decode(params)?;
                value(self.swap(p.from, p.identity).await)
            }
            "whose" => {
                let p: Named = wire::decode(params)?;
                value(Ok(self.whose(&p.identity)))
            }
            // Unreachable behind `Describe::check`, which answers a call
            // it does not describe before it gets here.
            _ => Err(Fault::Malformed(
                Kind::Unknown,
                format!("no call {method:?}"),
            )),
        }
    }
}

/// A call's answer as wire carries it.
fn value(answer: Result<impl Serialize, Error>) -> Result<Answer, Fault> {
    answer.and_then(encode).map(Answer::Value).map_err(fault)
}

/// A stream as wire carries it: its items, then the failure that ended it,
/// if one did.
fn items<T: Serialize + Send + 'static>(stream: Result<Stream<T>, Error>) -> Result<Answer, Fault> {
    let items = futures::stream::unfold(stream.map_err(fault)?, |mut stream| async move {
        let item = match stream.next().await? {
            Ok(item) => encode(item).map_err(fault),
            Err(Failed(text)) => Err(Fault::Failed(text)),
        };
        Some((item, stream))
    });
    Ok(Answer::Stream(items.boxed()))
}

/// The holder's version, given in place of wire's build: `holder-<n>`, where
/// `n` changes whenever [`holder_describe`] does
/// (`holder_calls_match_their_version`).
pub const HOLDER_BUILD: &str = "holder-1";

pub(crate) const INFO: &str = "info";
pub(crate) const RUN: &str = "run";
pub(crate) const SEND: &str = "send";
pub(crate) const RESIZE: &str = "resize";
pub(crate) const ATTACH: &str = "attach";
pub(crate) const SUBSCRIBE: &str = "subscribe";
pub(crate) const ENDING: &str = "ending";

/// Every call a holder serves the daemon.
pub fn holder_describe() -> Describe {
    let calls = vec![
        Call::new(
            INFO,
            "The process the holder holds, unless no command has run, and whether an end told it it is ending.",
        )
        .returns::<Info>(),
        Call::new(
            RUN,
            "Records the path, then runs the command on a fresh terminal; refused Exists while a process runs or starts.",
        )
        .param::<Path>("path", "The path the holder holds.")
        .param::<WireCommand>("command", "What to run.")
        .param::<WireSize>("size", "The terminal's size.")
        .param::<PathBuf>("folder", "Where it runs, made if missing.")
        .returns::<WireProcess>(),
        Call::new(
            SEND,
            "Queues input for the process; refused NotRunning or NotReading.",
        )
        .param::<Bytes>("bytes", "The input.")
        .returns::<()>(),
        Call::new(
            RESIZE,
            "Sets the terminal and the screen copy to a size; refused NotRunning.",
        )
        .param::<WireSize>("size", "The new size.")
        .returns::<()>(),
        Call::new(
            ATTACH,
            "The screen, then each output as it comes, then Exited; ends with Failed if the viewer falls behind.",
        )
        .streams::<Out>(),
        Call::new(
            SUBSCRIBE,
            "The process as it is after each change, for the holder's life.",
        )
        .streams::<WireProcess>(),
        Call::new(ENDING, "Records that an end is removing the holder.").returns::<()>(),
    ];
    match Describe::new(calls) {
        Ok(describe) => describe,
        Err(e) => unreachable!("the holder's calls are a description: {e}"),
    }
}

fn bad(what: &str) -> Error {
    Error::Failed(Failed(format!("a holder's {what} is not one")))
}

// What `info` answers: the process, unless no command has run, and whether
// an end told the holder it is ending.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Info {
    pub(crate) process: Option<WireProcess>,
    pub(crate) ending: bool,
}

// A process as a holder holds it. A holder never holds a saved process, so
// its status is running or exited only.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(crate) struct WireProcess {
    pub(crate) path: Path,
    pub(crate) command: WireCommand,
    pub(crate) status: WireStatus,
}

impl WireProcess {
    /// The process it is, if its command is one, of the label, kind and
    /// folder the daemon has for it: a holder knows none of them.
    pub(crate) fn process(
        self,
        label: Label,
        kind: ProcessKind,
        folder: Folder,
    ) -> Result<Process, Error> {
        Ok(Process {
            path: self.path,
            label,
            command: self.command.command()?,
            status: self.status.into(),
            kind,
            folder,
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub(crate) enum WireStatus {
    Running,
    Exited(WireCode),
}

impl From<WireStatus> for Status {
    fn from(status: WireStatus) -> Status {
        match status {
            WireStatus::Running => Status::Running,
            WireStatus::Exited(code) => Status::Exited(code.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub(crate) enum WireCode {
    Exit(u32),
    Signal(u32),
}

impl From<Code> for WireCode {
    fn from(code: Code) -> WireCode {
        match code {
            Code::Exit(n) => WireCode::Exit(n),
            Code::Signal(n) => WireCode::Signal(n),
        }
    }
}

impl From<WireCode> for Code {
    fn from(code: WireCode) -> Code {
        match code {
            WireCode::Exit(n) => Code::Exit(n),
            WireCode::Signal(n) => Code::Signal(n),
        }
    }
}

// A command: its arguments, the program first, and the variables added to
// its environment.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(crate) struct WireCommand {
    #[schemars(length(min = 1))]
    argv: Vec<String>,
    env: Vec<(String, String)>,
}

impl From<&Command> for WireCommand {
    fn from(command: &Command) -> WireCommand {
        WireCommand {
            argv: std::iter::once(command.program.clone())
                .chain(command.args.iter().cloned())
                .collect(),
            env: command.env.clone(),
        }
    }
}

impl WireCommand {
    /// The command it is, if it has a program.
    pub(crate) fn command(self) -> Result<Command, Error> {
        let mut argv = self.argv.into_iter();
        let program = argv.next().ok_or_else(|| bad("command"))?;
        Ok(Command {
            program,
            args: argv.collect(),
            env: self.env,
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub(crate) struct WireSize {
    #[schemars(range(min = 1, max = 500))]
    rows: u16,
    #[schemars(range(min = 1, max = 1000))]
    cols: u16,
}

impl From<Size> for WireSize {
    fn from(size: Size) -> WireSize {
        WireSize {
            rows: size.rows().get(),
            cols: size.cols().get(),
        }
    }
}

impl WireSize {
    /// The size it is, if it is within bounds.
    pub(crate) fn size(self) -> Result<Size, Error> {
        Size::new(self.rows, self.cols).ok_or_else(|| bad("size"))
    }
}

/// What `run` takes.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RunParams {
    pub(crate) path: Path,
    pub(crate) command: WireCommand,
    pub(crate) size: WireSize,
    pub(crate) folder: PathBuf,
}

/// What `send` takes.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SendParams {
    pub(crate) bytes: Bytes,
}

/// What `resize` takes.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ResizeParams {
    pub(crate) size: WireSize,
}

// An `Output` as an `attach` item carries it: its bytes as wire's.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) enum Out {
    Screen(WireSize, Bytes),
    Bytes(Bytes),
    Resized(WireSize),
    Exited(WireCode),
}

impl From<Output> for Out {
    fn from(output: Output) -> Out {
        match output {
            Output::Screen(size, bytes) => Out::Screen(size.into(), Bytes(bytes)),
            Output::Bytes(bytes) => Out::Bytes(Bytes(bytes)),
            Output::Resized(size) => Out::Resized(size.into()),
            Output::Exited(code) => Out::Exited(code.into()),
        }
    }
}

impl Out {
    /// The output it is, if its size is one.
    pub(crate) fn output(self) -> Result<Output, Error> {
        Ok(match self {
            Out::Screen(size, bytes) => Output::Screen(size.size()?, bytes.0),
            Out::Bytes(bytes) => Output::Bytes(bytes.0),
            Out::Resized(size) => Output::Resized(size.size()?),
            Out::Exited(code) => Output::Exited(code.into()),
        })
    }
}

/// `value` as a call's params: its fields, or none.
pub(crate) fn params(value: impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(value) {
        Ok(Value::Object(params)) => params,
        _ => Map::new(),
    }
}

/// `value` as a call's answer.
pub(crate) fn encode(value: impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|e| Failed::because("could not encode", e).into())
}

/// An answer as `T`.
pub(crate) fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value)
        .map_err(|e| Failed::because("a holder answered what is not its call's", e).into())
}

/// The name wire carries a refusal under.
fn name(why: Refused) -> &'static str {
    match why {
        Refused::OutOfReach => "OutOfReach",
        Refused::NotHere => "NotHere",
        Refused::Taken => "Taken",
        Refused::Exists => "Exists",
        Refused::Ending => "Ending",
        Refused::Unknown => "Unknown",
        Refused::NotRunning => "NotRunning",
        Refused::NotReading => "NotReading",
    }
}

/// Every refusal, to find one by its name (`every_refusal_round_trips`).
const REFUSALS: [Refused; 8] = [
    Refused::OutOfReach,
    Refused::Exists,
    Refused::Ending,
    Refused::Unknown,
    Refused::NotRunning,
    Refused::NotReading,
    Refused::NotHere,
    Refused::Taken,
];

/// An error as wire carries it: a refusal by its name, with its definition
/// as its text; a failure by its text.
pub fn fault(error: Error) -> Fault {
    match error {
        Error::Refused(why) => Fault::refused(name(why), why.to_string()),
        Error::Failed(Failed(text)) => Fault::Failed(text),
    }
}

/// A fault a holder answered, as the error it is: a refusal this build does
/// not name, and every other fault, is a failure.
pub(crate) fn error(fault: Fault) -> Error {
    if let Fault::Refused { name: named, .. } = &fault
        && let Some(why) = REFUSALS.into_iter().find(|why| name(*why) == named)
    {
        return Error::Refused(why);
    }
    Error::Failed(Failed(fault.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_round_trips() {
        // Each refusal's place in `REFUSALS`: a new refusal does not
        // compile here until it has one.
        let place = |why: Refused| match why {
            Refused::OutOfReach => 0,
            Refused::NotHere => 6,
            Refused::Taken => 7,
            Refused::Exists => 1,
            Refused::Ending => 2,
            Refused::Unknown => 3,
            Refused::NotRunning => 4,
            Refused::NotReading => 5,
        };
        for (i, why) in REFUSALS.into_iter().enumerate() {
            assert_eq!(place(why), i, "{why:?} is out of place");
            assert_eq!(error(fault(why.into())), Error::Refused(why));
        }
    }

    #[test]
    fn errors_round_trip() {
        let failed = Error::Failed(Failed("x".into()));
        assert_eq!(error(fault(failed.clone())), failed);
        let unknown = Fault::refused("Later", "a refusal of a later build");
        assert!(matches!(error(unknown), Error::Failed(_)));
    }

    #[test]
    fn processes_round_trip() {
        let process = Process {
            path: Path::parse("/a").unwrap(),
            label: Label::parse("a").unwrap(),
            command: Command::new("sh").arg("-c").env("K", "V"),
            status: Status::Exited(Code::Exit(3)),
            kind: ProcessKind::Session,
            folder: Folder::parse("/work").unwrap(),
        };
        let held = WireProcess {
            path: process.path.clone(),
            command: (&process.command).into(),
            status: WireStatus::Exited(WireCode::Exit(3)),
        };
        let value = serde_json::to_value(held).unwrap();
        let back: WireProcess = serde_json::from_value(value).unwrap();
        let (label, kind, folder) = (process.label.clone(), process.kind, process.folder.clone());
        assert_eq!(back.process(label, kind, folder).unwrap(), process);
        let none = WireCommand {
            argv: Vec::new(),
            env: Vec::new(),
        };
        assert!(none.command().is_err());
        let wide = WireSize {
            rows: 1,
            cols: 1001,
        };
        assert!(wide.size().is_err());
    }

    #[test]
    fn outputs_round_trip() {
        let size = Size::default();
        for output in [
            Output::Screen(size, vec![1; 64 * 1024 + 1]),
            Output::Bytes(b"x".to_vec()),
            Output::Resized(size),
            Output::Exited(Code::Signal(9)),
        ] {
            let value = serde_json::to_value(Out::from(output.clone())).unwrap();
            let back: Out = serde_json::from_value(value).unwrap();
            assert_eq!(back.output().unwrap(), output);
        }
    }
}
