//! `godel screen <path>`: a process's screen as plain text, the way the
//! view would draw it, for a reader that cannot look at a pane.

use std::io::Write as _;
use std::process::ExitCode;

use serde_json::{Map, Value};
use wire::{Build, Path};
use wire_rpc_socket::{Client, Error, socket_path};
use workspaces::Output;
use workspaces::ports::Screen as _;
use workspaces_screen_vt100::Vt100;

use crate::command;

const USAGE: u8 = 64;
const FAILED: u8 = 2;

/// Attaches to the process at `path` as the caller a call would go as, takes
/// the first screen, prints its size as `ROWSxCOLS` and then each row as
/// plain text, and detaches.
pub async fn run(path: &str, build: Build) -> ExitCode {
    let Ok(path) = Path::parse(path) else {
        eprintln!("screen: {path:?} is not a path");
        return ExitCode::from(USAGE);
    };
    let caller = match command::caller(&build).await {
        Ok(caller) => caller,
        Err(unmade) => {
            eprintln!("{}", unmade.why());
            return ExitCode::from(unmade.code());
        }
    };
    match taken(&path, caller, &build).await {
        Ok(Some(text)) => {
            // A reader that left has what it wanted.
            let _ = std::io::stdout().write_all(text.as_bytes());
            ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("screen: {path} gave no screen");
            ExitCode::from(FAILED)
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(command::code(&error))
        }
    }
}

/// The first screen of `path`'s attach, as text; none where the attach ends
/// or does not begin with a screen.
async fn taken(path: &Path, caller: Path, build: &Build) -> Result<Option<String>, Error> {
    let socket = socket_path("workspaces").map_err(Error::NoDaemon)?;
    let client = Client::connect(&socket, build, caller).await?;
    let params = Map::from_iter([("path".to_owned(), Value::String(path.to_string()))]);
    let mut items = client.stream("attach", params).await?;
    let Some(first) = items.next().await else {
        return Ok(None);
    };
    Ok(match serde_json::from_value(first?) {
        Ok(Output::Screen(size, bytes)) => {
            let mut screen = Vt100::new(size);
            screen.process(&bytes);
            Some(shown(size.rows().get(), size.cols().get(), &screen.text()))
        }
        _ => None,
    })
}

/// The size line, then each row.
fn shown(rows: u16, cols: u16, text: &[String]) -> String {
    let mut out = format!("{rows}x{cols}\n");
    for row in text {
        out.push_str(row);
        out.push('\n');
    }
    out
}
