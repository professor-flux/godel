//! `godel bridge <verb>`: a session's start and its moments; and `godel
//! guide`, the page any agent in a session reads.

use std::io::{BufRead as _, Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode};

use bridge::{
    AUTO_MEMORY_OFF, Conversation, Moment, Session, Topics as _, Usage, is_message, line, pi,
    place, resumes, run, said, said_pi, settings, shown,
};
use bridge_names_workspaces::WorkspacesNames;
use bridge_topics_hub::HubTopics;
use serde_json::Value;
use wire::{Build, Path};
use wire_rpc_socket::socket_path;

/// The agent CLIs a session runs.
const AGENT: &str = "claude";
const PI: &str = "pi";
/// How many of a transcript's records, and bytes, are read for a message; its
/// first message comes within its first few records.
const RECORDS_READ: usize = 1000;
const BYTES_READ: u64 = 16 << 20;
/// The exit code of a command that cannot be run.
const NOT_RUN: u8 = 127;
/// The exit code of the guide outside a session.
const OUTSIDE: u8 = 1;
/// The exit code of a `GODEL_PATH` that is no path.
const USAGE: u8 = 64;

/// Whether `word` is a verb of the bridge's.
pub fn asks(word: &str) -> bool {
    ["claude", "pi", "hook", "line"].contains(&word)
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

fn names(build: Build) -> Option<WorkspacesNames> {
    let socket = socket_path("workspaces").ok()?;
    Some(WorkspacesNames::new(socket, build))
}

/// What the harness gave on stdin.
fn given() -> Option<Value> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// Becomes the agent, with the bridge's settings inside a session and
/// unchanged outside one. Inside one it resumes the session's conversation.
pub async fn claude(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(AGENT);
    if let Some(session) = session()
        && let Ok(program) = std::env::current_exe()
    {
        let program = program.to_string_lossy();
        agent
            .arg("--settings")
            .arg(settings(&program, &session).to_string())
            .env(AUTO_MEMORY_OFF.0, AUTO_MEMORY_OFF.1);
        let kept = conversation(&session, build, is_message).await;
        agent.args(resumes(args, kept.as_ref()));
    }
    let error = agent.args(args).exec();
    eprintln!("{AGENT} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Becomes pi, with the bridge's extension inside a session and unchanged
/// outside one. Inside one it resumes the session's conversation.
pub async fn pi(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(PI);
    if let Some(session) = session()
        && let Ok(program) = std::env::current_exe()
    {
        match extension(&program.to_string_lossy()) {
            Ok(file) => {
                agent.arg("-e").arg(file);
            }
            // pi still runs, as it would outside godel.
            Err(error) => eprintln!("godel's extension for pi cannot be written: {error}"),
        }
        let kept = conversation(&session, build, pi::is_message).await;
        agent.args(pi::resumes(args, kept.as_ref()));
    }
    let error = agent.args(args).exec();
    eprintln!("{PI} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Writes the extension that runs `program`, in godel's runtime directory,
/// and gives its file. Its name follows its text, and it is written whole
/// beside its place before it is renamed there, so no start reads half of it.
fn extension(program: &str) -> std::io::Result<std::path::PathBuf> {
    let text = pi::extension(program);
    let socket = socket_path("hub")?;
    let dir = socket
        .parent()
        .ok_or_else(|| std::io::Error::other("no runtime directory"))?;
    std::fs::create_dir_all(dir)?;
    let file = dir.join(pi::file_name(&text));
    if std::fs::read_to_string(&file).is_ok_and(|held| held == text) {
        return Ok(file);
    }
    let partial = dir.join(format!("{}.{}", pi::file_name(&text), std::process::id()));
    std::fs::write(&partial, &text)?;
    std::fs::rename(&partial, &file)?;
    Ok(file)
}

/// The conversation the session last ran, while its transcript holds a
/// message; it is marked begun first, so one the agent refuses is not tried
/// again.
async fn conversation(
    session: &Session,
    build: Build,
    is_message: fn(&str) -> bool,
) -> Option<Conversation> {
    let mut topics = topics(session, build)?;
    let entry = topics.latest(&session.conversation()).await.ok()??;
    let kept = Conversation::held(&entry.value)?;
    if !holds_a_message(std::path::Path::new(&kept.transcript), is_message) {
        return None;
    }
    if let Ok(begun) = serde_json::to_value(kept.begun()) {
        // Unmarked, it is resumed all the same: a refusal then costs a start
        // more, where a fresh start would lose the conversation.
        let _ = topics.publish(&session.conversation(), begun).await;
    }
    Some(kept)
}

/// Whether the transcript at `path` is a plain file with a message among its
/// first records; a pipe or a device is never opened, so it cannot hang a start.
fn holds_a_message(path: &std::path::Path, is_message: fn(&str) -> bool) -> bool {
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    std::io::BufReader::new(file.take(BYTES_READ))
        .lines()
        .take(RECORDS_READ)
        .map_while(Result::ok)
        .any(|line| is_message(&line))
}

/// Runs the moment on stdin, and names the session after its label at a
/// moment that can; whatever fails, the agent is left to go on.
pub async fn hook(build: Build) -> ExitCode {
    let (Some(session), Some(event)) = (session(), given()) else {
        return ExitCode::SUCCESS;
    };
    let from_pi = pi::is_pi(&event);
    let (moment, conversation) = if from_pi {
        (pi::moment(&event), pi::conversation(&event))
    } else {
        (Moment::read(&event), Conversation::read(&event))
    };
    let Some(moment) = moment else {
        return ExitCode::SUCCESS;
    };
    let held = async {
        let mut topics = topics(&session, build.clone())?;
        run(&mut topics, &session, &moment, conversation.as_ref()).await
    };
    // Read beside the hub's calls, so the two deadlines overlap.
    let place = async {
        let mut names = names(build.clone())?;
        place(&mut names, &session, &moment).await
    };
    let (held, place) = tokio::join!(held, place);
    let say = if from_pi { said_pi } else { said };
    let said = say(
        &session,
        &moment,
        held.as_ref(),
        place.as_ref(),
        shown(&event),
    );
    if let Some(answer) = said {
        // A harness that left has no use for it.
        let _ = write!(std::io::stdout(), "{answer}");
    }
    ExitCode::SUCCESS
}

/// Prints the guide's page, read as the session `GODEL_PATH` names: 0 when it
/// prints, 1 outside a session, 64 where `GODEL_PATH` is no path.
pub async fn guide(build: Build) -> ExitCode {
    let Some(path) = std::env::var_os("GODEL_PATH") else {
        return outside();
    };
    let Some(path) = path.to_str().and_then(|text| Path::parse(text).ok()) else {
        eprintln!("GODEL_PATH {path:?} is not a path");
        return ExitCode::from(USAGE);
    };
    let Some(session) = Session::new(path) else {
        return outside();
    };
    // The hub's deadline starts first, so the two reads end within one.
    let page = match (topics(&session, build.clone()), names(build)) {
        (Some(mut topics), Some(mut names)) => {
            bridge::guide(&mut names, &mut topics, &session).await
        }
        _ => bridge::page(&session, None, &Default::default()),
    };
    // A reader that left has what it wanted.
    let _ = write!(std::io::stdout(), "{page}");
    ExitCode::SUCCESS
}

fn outside() -> ExitCode {
    eprintln!(
        "godel guide is meant to run inside a godel session, where GODEL_PATH names it; see godel --help"
    );
    ExitCode::from(OUTSIDE)
}

/// Publishes the usage on stdin and prints the status line.
pub async fn status_line(build: Build) -> ExitCode {
    if let Some(session) = session()
        && let Some(input) = given()
        && let Some(mut topics) = topics(&session, build)
    {
        let usage = if pi::is_pi(&input) {
            Usage::read_pi(&input)
        } else {
            Usage::read(&input)
        };
        let shown = line(&mut topics, &session, &usage).await;
        let _ = writeln!(std::io::stdout(), "{shown}");
    }
    ExitCode::SUCCESS
}
