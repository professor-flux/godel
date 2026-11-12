//! `godel bridge <verb>`: a session's start and its moments; and `godel
//! guide`, the page any agent in a session reads.

use std::io::{BufRead as _, Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode};

use bridge::{
    AUTO_MEMORY_OFF, Conversation, Moment, Session, Topics as _, Usage, codex, is_message, line,
    names_opencode,
    opencode::{self, file_name, plugin},
    pi, place, resumes, run, said, said_codex, said_opencode, said_pi, settings, shown,
};
use bridge_names_workspaces::WorkspacesNames;
use bridge_topics_hub::HubTopics;
use serde_json::{Value, json};
use wire::{Build, Path};
use wire_rpc_socket::socket_path;

/// The agent CLIs a session runs.
const CLAUDE: &str = "claude";
const CODEX: &str = "codex";
const OPENCODE: &str = "opencode";
const PI: &str = "pi";
/// The package that makes opencode load the plugin as its TUI part.
const PACKAGE: &str =
    "{\"name\":\"godel-opencode\",\"type\":\"module\",\"exports\":{\"./tui\":\"./tui.js\"}}";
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
    ["claude", "codex", "opencode", "pi", "hook", "line"].contains(&word)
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
    let mut agent = Command::new(CLAUDE);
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
    eprintln!("{CLAUDE} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Becomes Codex, with the bridge's hooks inside a session and unchanged
/// outside one. Inside one it resumes the session's conversation.
pub async fn codex(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(CODEX);
    if let Some(session) = session()
        && let Ok(program) = std::env::current_exe()
    {
        for config in codex::config(&program.to_string_lossy()) {
            agent.arg("-c").arg(config);
        }
        let kept = conversation(&session, build, codex::is_message).await;
        agent.args(codex::resumes(args, kept.as_ref()));
    }
    let error = agent.args(args).exec();
    eprintln!("{CODEX} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Whether the words after a hook's or a line's verb say Codex runs it.
fn for_codex(args: &[String]) -> bool {
    args.first().is_some_and(|agent| agent == codex::AGENT)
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
    write_whole(&file, &text)?;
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
    let held = Conversation::held(&entry.value)?;
    let Conversation::Claude { transcript, .. } = &held else {
        return None;
    };
    if !holds_a_message(std::path::Path::new(transcript), is_message) {
        return None;
    }
    if let Some(begun) = held.begun()
        && let Ok(value) = serde_json::to_value(begun)
    {
        // Unmarked, it is resumed all the same: a refusal then costs a start
        // more, where a fresh start would lose the conversation.
        let _ = topics.publish(&session.conversation(), value).await;
    }
    Some(held)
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
pub async fn hook(args: &[String], build: Build) -> ExitCode {
    let (Some(session), Some(event)) = (session(), given()) else {
        return ExitCode::SUCCESS;
    };
    let from_codex = for_codex(args);
    let from_opencode = opencode::is_opencode(&event);
    let from_pi = pi::is_pi(&event);
    let (moment, conversation) = if from_codex {
        (codex::moment(&event), codex::conversation(&event))
    } else if from_opencode {
        let moment = std::env::var("GODEL_OPENCODE_SESSION")
            .ok()
            .and_then(|owned| opencode::moment(&event, &owned));
        (moment, opencode::conversation(&event))
    } else if from_pi {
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
    let said = if from_codex {
        said_codex(&session, held.as_ref(), place.as_ref())
    } else {
        let say = if from_opencode {
            said_opencode
        } else if from_pi {
            said_pi
        } else {
            said
        };
        say(
            &session,
            &moment,
            held.as_ref(),
            place.as_ref(),
            shown(&event),
        )
    };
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

/// Publishes the usage on stdin and prints the status line. For Codex, which
/// has no status line, the input is a hook's, and the usage is read from the
/// rollout it names; nothing is printed, as Codex reads a hook's output.
pub async fn status_line(args: &[String], build: Build) -> ExitCode {
    if let Some(session) = session()
        && let Some(input) = given()
        && let Some(mut topics) = topics(&session, build)
    {
        if for_codex(args) {
            let usage = input
                .get("transcript_path")
                .and_then(Value::as_str)
                .and_then(|path| tail(std::path::Path::new(path)))
                .and_then(|text| codex::usage(&text));
            if let Some(usage) = usage {
                line(&mut topics, &session, &usage).await;
            }
            return ExitCode::SUCCESS;
        }
        let usage = if opencode::is_opencode(&input) || pi::is_pi(&input) {
            Usage::read_sent(&input)
        } else {
            Usage::read(&input)
        };
        let shown = line(&mut topics, &session, &usage).await;
        let _ = writeln!(std::io::stdout(), "{shown}");
    }
    ExitCode::SUCCESS
}

/// The last part of a plain file at `path`, from its first whole line; a pipe
/// or a device is never opened, so it cannot hang a turn's end.
fn tail(path: &std::path::Path) -> Option<String> {
    use std::io::Seek as _;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let start = meta.len().saturating_sub(codex::TAIL);
    file.seek(std::io::SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(codex::TAIL).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(if start > 0 {
        text.split_once('\n')
            .map_or_else(String::new, |(_, rest)| rest.to_owned())
    } else {
        text
    })
}

/// Becomes opencode, with the bridge's TUI plugin inside a session and
/// unchanged outside one. Inside one it resumes the session's conversation.
pub async fn opencode(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(OPENCODE);
    if session().is_some() {
        // The user's shared server is theirs, and its port may be taken by a
        // session of their own; a godel session gets a private one.
        agent
            .arg("--standalone")
            // A run that owns no id must not inherit one from the caller.
            .env_remove("OPENCODE_CLI_CONFIG_CONTENT")
            .env_remove("GODEL_OPENCODE_SESSION");
    }
    if let Some(session) = session()
        && !names_opencode(args)
    {
        let kept = kept_opencode(&session, build).await;
        let id = kept
            .as_ref()
            .map_or_else(minted, |kept| kept.id().to_owned());
        if let Ok(program) = std::env::current_exe() {
            match plugin_dir(&program.to_string_lossy()) {
                Ok(dir) => {
                    let config = json!({"plugins": [dir]}).to_string();
                    agent.env("OPENCODE_CLI_CONFIG_CONTENT", config);
                }
                // opencode still runs, as it would outside godel.
                Err(error) => eprintln!("godel's plugin for opencode cannot be written: {error}"),
            }
        }
        agent
            .env("GODEL_OPENCODE_SESSION", &id)
            .arg("--session")
            .arg(&id);
    }
    let error = agent.args(args).exec();
    eprintln!("{OPENCODE} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// The opencode conversation the session last ran; none where it kept none, or
/// kept another harness's.
async fn kept_opencode(session: &Session, build: Build) -> Option<Conversation> {
    let mut topics = topics(session, build)?;
    let entry = topics.latest(&session.conversation()).await.ok()??;
    match Conversation::held(&entry.value)? {
        held @ Conversation::Opencode { .. } => Some(held),
        _ => None,
    }
}

/// The plugin's directory, written whole beside its place and renamed there, so
/// no start reads half of it.
fn plugin_dir(program: &str) -> std::io::Result<std::path::PathBuf> {
    let text = plugin(program);
    let socket = socket_path("hub")?;
    let runtime = socket
        .parent()
        .ok_or_else(|| std::io::Error::other("no runtime directory"))?;
    let dir = runtime.join(file_name(&text));
    std::fs::create_dir_all(&dir)?;
    write_whole(&dir.join("tui.js"), &text)?;
    write_whole(&dir.join("package.json"), PACKAGE)?;
    Ok(dir)
}

/// Writes `text` to `path`, whole before it is renamed there.
fn write_whole(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|held| held == text) {
        return Ok(());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("part");
    let partial = path.with_file_name(format!("{name}.{}", std::process::id()));
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, path)
}

/// A fresh opencode session id: `ses_` and 24 alphanumerics, the shape opencode
/// accepts and [`Conversation::held`] reads back.
fn minted() -> String {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos() as u64);
    let mut state = nanos ^ (u64::from(std::process::id()) << 32) | 1;
    let mut id = String::from("ses_");
    for _ in 0..24 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        id.push(ALPHABET[(state >> 33) as usize % ALPHABET.len()] as char);
    }
    id
}
