//! `godel <part> <call>`: one call from the command line, read through
//! wire's `Parts`, with the exit codes wire's design gives.

use std::io::Write as _;
use std::process::ExitCode;

use serde_json::Value;
use wire::{Build, Describe, Fault, Invocation, Parts, Path, Words};
use wire_rpc_socket::{Client, Error, socket_path};

const DONE: u8 = 0;
const REFUSED: u8 = 1;
const FAILED: u8 = 2;
const NO_DAEMON: u8 = 3;
const USAGE: u8 = 64;

/// The parts a call can reach.
const PARTS: [&str; 3] = ["hub", "workspaces", "mux"];

/// godel's own commands, which top-level help lists after the parts.
const COMMANDS: &str = "
commands:
  godel               open the view main
  godel view <name>   open the view of that name
  godel guide         inside a session: where you are, who is nearby, and how to publish
  godel install       install this binary's daemon as your service, or upgrade it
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
    ExitCode::from(match (read, caller()) {
        (Ok(Words::Help(text)), _) => {
            // The parts' help, and at the top godel's own commands.
            let own = if words.len() == 1 { COMMANDS } else { "" };
            // A reader that left has what it wanted.
            let _ = writeln!(std::io::stdout(), "{text}{own}");
            DONE
        }
        (Err(usage), _) | (_, Err(usage)) => {
            eprintln!("{usage}");
            USAGE
        }
        (Ok(Words::Call(call)), Ok(caller)) => match made(&call, caller, &build).await {
            Ok(()) => DONE,
            Err(error) => {
                eprintln!("{error}");
                code(&error)
            }
        },
    })
}

/// The caller of a command: `GODEL_PATH`, or `/` where it is not set.
fn caller() -> Result<Path, String> {
    let Some(path) = std::env::var_os("GODEL_PATH") else {
        return Path::parse("/").map_err(|e| e.to_string());
    };
    path.to_str()
        .and_then(|text| Path::parse(text).ok())
        .ok_or_else(|| format!("GODEL_PATH {path:?} is not a path"))
}

fn code(error: &Error) -> u8 {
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
