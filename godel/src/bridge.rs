//! `godel bridge <verb>`: a session's start and its moments.

use std::io::{Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode};

use bridge::{AUTO_MEMORY_OFF, Moment, Session, Usage, line, run, settings};
use bridge_topics_hub::HubTopics;
use serde_json::Value;
use wire::{Build, Path};
use wire_rpc_socket::socket_path;

/// The agent CLI a session runs.
const AGENT: &str = "claude";
/// The exit code of a command that cannot be run.
const NOT_RUN: u8 = 127;

/// Whether `word` is a verb of the bridge's.
pub fn asks(word: &str) -> bool {
    ["claude", "hook", "line"].contains(&word)
}

/// The session this process runs for, if any.
fn session() -> Option<Session> {
    let path = std::env::var("GODEL_PATH").ok()?;
    Session::new(Path::parse(&path).ok()?)
}

fn topics(session: &Session, build: Build) -> Option<HubTopics> {
    let socket = socket_path("hub").ok()?;
    Some(HubTopics::new(socket, build, session))
}

/// What the harness gave on stdin.
fn given() -> Option<Value> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// Becomes the agent, with the bridge's settings inside a session and
/// unchanged outside one.
pub fn claude(args: &[String]) -> ExitCode {
    let mut agent = Command::new(AGENT);
    if session().is_some()
        && let Ok(program) = std::env::current_exe()
    {
        let program = program.to_string_lossy();
        agent
            .arg("--settings")
            .arg(settings(&program).to_string())
            .env(AUTO_MEMORY_OFF.0, AUTO_MEMORY_OFF.1);
    }
    let error = agent.args(args).exec();
    eprintln!("{AGENT} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Runs the moment on stdin; whatever fails, the agent is left to go on.
pub async fn hook(build: Build) -> ExitCode {
    if let Some(session) = session()
        && let Some(event) = given()
        && let Some(moment) = Moment::read(&event)
        && let Some(mut topics) = topics(&session, build)
        && let Some(told) = run(&mut topics, &session, &moment).await
    {
        // A harness that left has no use for it.
        let _ = write!(std::io::stdout(), "{told}");
    }
    ExitCode::SUCCESS
}

/// Publishes the usage on stdin and prints the status line.
pub async fn status_line(build: Build) -> ExitCode {
    if let Some(session) = session()
        && let Some(input) = given()
        && let Some(mut topics) = topics(&session, build)
    {
        let shown = line(&mut topics, &session, &Usage::read(&input)).await;
        let _ = writeln!(std::io::stdout(), "{shown}");
    }
    ExitCode::SUCCESS
}
