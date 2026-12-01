//! `godel <part> <call>`: one call from the command line, read through
//! wire's `Parts`, with the exit codes wire's design gives.

use std::io::Write as _;
use std::process::ExitCode;

use bridge::identity::{self, Resolved, VARS};
use bridge_names_workspaces::WorkspacesNames;
use serde_json::Value;
use wire::{Build, Describe, Fault, Invocation, Parts, Path, Words};
use wire_rpc_socket::{Client, Error, socket_path};

const DONE: u8 = 0;
/// The exit code of a call refused before it changed anything.
pub const REFUSED: u8 = 1;
/// The exit code of a call that failed, or of a look that got no screen.
pub const FAILED: u8 = 2;
const NO_DAEMON: u8 = 3;
/// The exit code of a command line that does not parse.
pub const USAGE: u8 = 64;

/// The parts a call can reach.
const PARTS: [&str; 3] = ["hub", "workspaces", "mux"];

/// godel's own commands, which top-level help lists after the parts.
const COMMANDS: &str = "
commands:
  godel               open the view main
  godel view <name>   open the view of that name
  godel guide         inside a session: where you are, who is nearby, and how to publish
  godel guide board   inside a session: how to build the user a live board of the hub
  godel --version, -V this binary's release, and the commit it was built from
  godel screen <path> a process's screen as text: ROWSxCOLS (exited CODE), then each row
  godel install       install this binary's daemon as your service, or upgrade it
  godel install claude [--remove]
                      install godel's hooks into Claude Code's settings, or remove them
  godel install pi [--remove]
                      install godel's extension into pi, or remove it
  godel install opencode [--remove]
                      install godel's plugin into opencode, or remove it
  godel install codex [--remove]
                      install godel's hooks into codex's hooks.json, or remove them
  godel daemon        run the daemon; the service does this
";

/// Whether `word` opens a call or asks for help, not a view.
pub fn asks(word: &str) -> bool {
    word == "--help" || PARTS.contains(&word)
}

fn describe(part: &str) -> Option<Describe> {
    match part {
        "hub" => Some(hub::describe()),
        "workspaces" => Some(workspaces::calls::describe()),
        "mux" => Some(mux::describe()),
        _ => None,
    }
}

/// Reads `words` and makes the call they ask for.
pub async fn run(words: &[String], build: Build) -> ExitCode {
    let parts = PARTS
        .iter()
        .filter_map(|part| Some(((*part).to_owned(), describe(part)?)))
        .collect();
    let read = Parts::new(parts)
        .map_err(|e| e.to_string())
        .and_then(|parts| parts.read(words).map_err(|e| e.to_string()));
    ExitCode::from(match read {
        Ok(Words::Help(text)) => {
            // The parts' help, and at the top godel's own commands.
            let own = if words.len() == 1 { COMMANDS } else { "" };
            // A reader that left has what it wanted.
            let _ = writeln!(std::io::stdout(), "{text}{own}");
            DONE
        }
        Err(usage) => {
            eprintln!("{usage}");
            USAGE
        }
        Ok(Words::Call(call)) => match caller(&build).await {
            Err(unmade) => {
                eprintln!("{}", unmade.why());
                unmade.code()
            }
            Ok(caller) => match made(&call, caller, &build).await {
                Ok(()) => DONE,
                Err(error) => {
                    eprintln!("{error}");
                    code(&error)
                }
            },
        },
    })
}

/// Why a process makes no call.
pub enum Unmade {
    /// Its agent ids name no session it may act as.
    Refused(String),
    /// Its `GODEL_PATH` is no path.
    Usage(String),
    /// It carries agent ids and no `GODEL_PATH`, and workspaces, which would
    /// say whose they are, does not answer.
    NoDaemon(String),
    /// The root path cannot be made.
    Failed(String),
}

impl Unmade {
    /// What it says.
    pub fn why(&self) -> &str {
        match self {
            Unmade::Refused(why)
            | Unmade::Usage(why)
            | Unmade::NoDaemon(why)
            | Unmade::Failed(why) => why,
        }
    }

    /// Its exit code.
    pub fn code(&self) -> u8 {
        match self {
            Unmade::Refused(_) => REFUSED,
            Unmade::Usage(_) => USAGE,
            Unmade::NoDaemon(_) => NO_DAEMON,
            Unmade::Failed(_) => FAILED,
        }
    }
}

/// The caller of a command: the session the agent ids it carries name; else
/// `GODEL_PATH`, which a plain process carries, and so does an agent process
/// that was launched with it; else, where it carries an id no session owns,
/// none; else `/`.
///
/// Ids of two sessions are refused whatever `GODEL_PATH` says. Where
/// workspaces does not say whose the ids are, the call goes as `GODEL_PATH`,
/// and with none it finds no daemon, as the call would: one that carries an
/// id never goes as `/`.
pub async fn caller(build: &Build) -> Result<Path, Unmade> {
    let vars: Vec<(String, String)> = VARS
        .iter()
        .filter_map(|(name, _)| Some(((*name).to_owned(), std::env::var(name).ok()?)))
        .collect();
    let carried = identity::carried(&vars);
    let found = match socket_path("workspaces") {
        Ok(socket) => WorkspacesNames::new(socket, build.clone())
            .whose(&carried)
            .await
            .map_err(|failed| failed.0),
        Err(error) => Err(Error::NoDaemon(error).to_string()),
    };
    match found.map(|found| identity::resolve(&found)) {
        Ok(Resolved::Session(path)) => Ok(path),
        Ok(Resolved::Refused(why)) => Err(Unmade::Refused(why)),
        Ok(Resolved::Unowned(why)) => godel_path().unwrap_or(Err(Unmade::Refused(why))),
        Err(why) => godel_path().unwrap_or(Err(Unmade::NoDaemon(why))),
        Ok(Resolved::Root) => godel_path()
            .unwrap_or_else(|| Path::parse("/").map_err(|e| Unmade::Failed(e.to_string()))),
    }
}

/// The path `GODEL_PATH` names, if it is set.
fn godel_path() -> Option<Result<Path, Unmade>> {
    let path = std::env::var_os("GODEL_PATH")?;
    Some(
        path.to_str()
            .and_then(|text| Path::parse(text).ok())
            .ok_or_else(|| Unmade::Usage(format!("GODEL_PATH {path:?} is not a path"))),
    )
}

/// The exit code wire's design gives a call that failed with `error`.
pub fn code(error: &Error) -> u8 {
    match error {
        Error::NoDaemon(_) | Error::Mismatch(_) => NO_DAEMON,
        Error::Fault(Fault::Refused { .. }) => REFUSED,
        Error::Fault(Fault::Malformed { .. }) => USAGE,
        Error::Fault(_) | Error::Lost(_) => FAILED,
    }
}

async fn made(call: &Invocation, caller: Path, build: &Build) -> Result<(), Error> {
    let socket = socket_path(&call.part).map_err(Error::NoDaemon)?;
    let mut client = Client::connect(&socket, build, caller).await?;
    let stream = describe(&call.part)
        .and_then(|d| d.call(&call.method).map(|c| c.item.is_some()))
        .unwrap_or(false);
    if !stream {
        let value = client.call(&call.method, call.params.clone()).await?;
        let _ = print(&value, call.json);
        return Ok(());
    }
    let mut items = client.stream(&call.method, call.params.clone()).await?;
    while let Some(item) = items.next().await {
        // A reader that left has what it wanted, so the stream stops.
        if print(&item?, call.json).is_err() {
            break;
        }
    }
    Ok(())
}

fn print(value: &Value, json: bool) -> std::io::Result<()> {
    let mut out = std::io::stdout();
    match value {
        Value::Null if !json => Ok(()),
        Value::String(text) if !json => writeln!(out, "{text}"),
        value if json => writeln!(out, "{value}"),
        value => writeln!(out, "{value:#}"),
    }
}
