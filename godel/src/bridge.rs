//! `godel bridge <verb>`: a session's start and its moments; and `godel
//! guide`, the page any agent in a session reads.

use std::io::{BufRead as _, Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode};

use bridge::{
    AUTO_MEMORY_OFF, BY_ID, Conversation, Moment, Names as _, Session, THEN, Topics as _, Usage,
    agy, codex, forks_claude,
    identity::{self, AGY, CLAUDE, CODEX, Handover, OPENCODE, PI, Resolved},
    is_message, line, names_claude, names_opencode, opencode, pi, place, run, said, said_agy,
    said_codex, said_opencode, said_pi, shown,
};
use bridge_names_workspaces::WorkspacesNames;
use bridge_topics_hub::HubTopics;
use serde_json::Value;
use wire::{Build, Path};
use wire_rpc_socket::socket_path;

use crate::agents::Agent;
use crate::command::Unmade;
use crate::random::random;

/// How many of a transcript's records, and bytes, are read for a message; its
/// first message comes within its first few records.
const RECORDS_READ: usize = 1000;
const BYTES_READ: u64 = 16 << 20;
/// The exit code of a command that cannot be run.
const NOT_RUN: u8 = 127;
/// The exit code of the guide outside a session.
const OUTSIDE: u8 = 1;
/// How long a by-id hook may run, from its start: inside Codex's 3 s for a
/// hook, which also counts the process's and its login shell's start.
const BY_ID_BUDGET: std::time::Duration = std::time::Duration::from_millis(2500);
/// What the launcher says where Claude Code's settings lack godel's hooks.
const NOT_INSTALLED: &str = "godel's hooks are not installed for claude; run godel install claude";
/// What the launcher says where codex's hooks.json lacks godel's handlers.
const CODEX_NOT_INSTALLED: &str =
    "godel's hooks are not installed for codex; run godel install codex";
/// What the launcher says where it could not start a thread on codex's shared
/// server.
const CODEX_UNREACHABLE: &str = "codex's shared server is not reachable; this session runs unregistered, and its godel calls do not act as the session";
/// What the launcher says where pi's extensions folder lacks godel's.
const PI_NOT_INSTALLED: &str = "godel's extension is not installed for pi; run godel install pi";
/// What the launcher says where opencode's config lacks godel's plugin.
const OPENCODE_NOT_INSTALLED: &str =
    "godel's plugin is not installed for opencode; run godel install opencode";
/// What the launcher says where agy's plugins folder lacks godel's plugin.
const AGY_NOT_INSTALLED: &str = "godel's plugin is not installed for agy; run godel install agy";

/// Whether `word` is a verb of the bridge's.
pub fn asks(word: &str) -> bool {
    Agent::parse(word).is_some() || ["hook", "line"].contains(&word)
}

/// The session this process runs for, if any.
fn session() -> Option<Session> {
    let path = std::env::var("GODEL_PATH").ok()?;
    Session::new(Path::parse(&path).ok()?)
}

/// Takes from `agent`'s environment what names its godel session by path, and
/// every agent's session id: the agent is known by the id it sets itself, once
/// workspaces owns it, and one it did not set is another agent's.
fn detach(agent: &mut Command) {
    agent.env_remove("GODEL_PATH");
    for (name, _) in identity::VARS {
        agent.env_remove(name);
    }
}

/// Says that `agent`'s run is not registered, since its arguments name a
/// conversation of their own: it has no `GODEL_PATH` either, so its godel
/// calls do not act as the session.
fn unregistered(agent: Agent) {
    let agent = agent.name();
    eprintln!(
        "godel does not know {agent}'s conversation, which its arguments name; this session runs unregistered, and its godel calls do not act as the session"
    );
}

/// Names `session` the id `id` of `agent` in workspaces, and says so where
/// workspaces did not take it.
async fn register_or_say(session: &Session, agent: Agent, id: &str, build: Build) {
    if !register(session, agent.name(), id, build).await {
        say_unnamed(session, agent, id);
    }
}

/// Says that workspaces did not name `session` by `agent`'s id `id`.
fn say_unnamed(session: &Session, agent: Agent, id: &str) {
    eprintln!(
        "godel cannot name {session} by {name}'s {noun} {id}: its {what} will not find it, and its godel calls do not act as the session",
        session = session.path(),
        name = agent.name(),
        noun = agent.conversation(),
        what = agent.what(),
    );
}

/// The session a hook runs for. Without `by_id`, `GODEL_PATH`'s, as every
/// session's own launch-time hooks name it. With it, the agent `by_id`
/// names, only the session workspaces keeps the id in `input` under, or, at a
/// start that takes over from a conversation handed over, the session that
/// takes the id, or, at pi's start in place of another conversation that says
/// the id it held, the session that held it, which then owns the new id; none
/// where the input carries no id, workspaces knows none or does not answer.
/// An end that hands over has its session hand its id over first.
pub async fn session_for(
    by_id: Option<&str>,
    input: Option<&Value>,
    build: Build,
) -> Option<Session> {
    let Some(agent) = by_id else {
        return session();
    };
    let input = input?;
    let pair = identity::hooked(agent, input)?;
    let names = names(build)?;
    let found = names.whose(std::slice::from_ref(&pair)).await.ok()?;
    let handover = identity::handover(agent, input);
    match (identity::resolve(&found), handover) {
        (Resolved::Session(path), handover) => {
            let session = Session::new(path)?;
            if handover == Some(Handover::Hands) {
                // An id not handed over still names the session; only the
                // next conversation in its place goes untracked.
                let _ = names.hand(&session).await;
            }
            Some(session)
        }
        (Resolved::Unowned(_), Some(Handover::Takes { folder })) => {
            let (agent, id) = pair;
            Session::new(names.take(&agent, &id, &folder).await.ok()??)
        }
        (Resolved::Unowned(_), Some(Handover::Renames { from })) => {
            // The session that held the old id goes on under the new one, in
            // one call: of two moments carrying one old id, one alone wins.
            Session::new(names.swap(agent, &from, &pair.1).await.ok()??)
        }
        (Resolved::Unowned(_) | Resolved::Refused(_) | Resolved::Root, _) => None,
    }
}

/// Names `session` the id `id` of `agent` in workspaces, so its calls and
/// hooks find it by that id; whether workspaces took it.
pub async fn register(session: &Session, agent: &str, id: &str, build: Build) -> bool {
    registered(names(build), session, agent, id).await
}

/// Whether `names` took `session`'s id `id` of `agent`.
async fn registered(
    names: Option<WorkspacesNames>,
    session: &Session,
    agent: &str,
    id: &str,
) -> bool {
    match names {
        Some(names) => names.own(session, agent, id).await.is_ok(),
        None => false,
    }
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

/// Becomes the agent, unchanged outside a session. Inside one it runs
/// without its own memory, resumes the session's conversation or starts one
/// under an id of its own drawing, and names the session by that id in
/// workspaces first, so the hooks installed in the user's settings find it;
/// it says so where they are not installed. Arguments that name a
/// conversation of their own are left alone, and nothing is registered; nor
/// for a fork, which resumes the kept conversation under a new id.
pub async fn claude(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(CLAUDE);
    if let Some(session) = session() {
        detach(&mut agent);
        agent.env(AUTO_MEMORY_OFF.0, AUTO_MEMORY_OFF.1);
        if !hooks_installed() {
            eprintln!("{NOT_INSTALLED}");
        }
        if !names_claude(args) {
            let kept = conversation(&session, build.clone(), is_message).await;
            let chosen = match kept {
                // A fork runs under an id Claude Code draws, which godel
                // cannot know before it starts: nothing is registered.
                Some(kept) if forks_claude(args) => {
                    agent.arg("--resume").arg(kept.id());
                    None
                }
                None if forks_claude(args) => None,
                Some(kept) => Some(Ok(("--resume", kept.id().to_owned()))),
                None => Some(uuid_v4().map(|id| ("--session-id", id))),
            };
            match chosen {
                None => unregistered(Agent::Claude),
                Some(Ok((flag, id))) => {
                    register_or_say(&session, Agent::Claude, &id, build).await;
                    agent.arg(flag).arg(id);
                }
                // Claude Code draws an id of its own, which no hook finds.
                Some(Err(error)) => {
                    eprintln!("godel cannot draw claude's conversation an id: {error}");
                }
            }
        } else {
            unregistered(Agent::Claude);
        }
    }
    let error = agent.args(args).exec();
    eprintln!("{CLAUDE} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Whether Claude Code's user settings hold godel's hooks as this binary
/// installs them.
fn hooks_installed() -> bool {
    let (Some(file), Ok(exe)) = (crate::agents::claude_file(), crate::install::own_exe()) else {
        return false;
    };
    crate::agents::claude_ready(&file, &exe)
}

/// A fresh UUID of version 4, in its lowercase text, from the kernel's random
/// bytes: the shape of id Claude Code takes for a conversation.
fn uuid_v4() -> std::io::Result<String> {
    let mut bytes = random::<16>()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// Becomes Codex, unchanged outside a session. Inside one it opens the
/// session's conversation on codex's shared server as `codex resume <id>`,
/// with no configuration of its own: the kept conversation, or a thread it
/// starts and names after the session there, so Codex runs on the shared
/// server with its remote control. It names the session by that id in
/// workspaces first, so the hooks installed in codex's `hooks.json` find it;
/// it says so where they are not installed. Arguments that name a thread of
/// their own, or none, are left alone and nothing is registered. Where the
/// server cannot start a thread, codex runs as it is, unregistered.
pub async fn codex(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(CODEX);
    if let Some(session) = session() {
        detach(&mut agent);
        if !codex_hooks_installed() {
            eprintln!("{CODEX_NOT_INSTALLED}");
        }
        if !codex::names_codex(args) {
            let kept = conversation(&session, build.clone(), codex::is_message).await;
            let id = match kept {
                Some(kept) => Some(kept.id().to_owned()),
                None => codex_thread(&session, build.clone()).await,
            };
            match id {
                Some(id) => {
                    register_or_say(&session, Agent::Codex, &id, build).await;
                    agent.arg("resume").arg(id);
                }
                None => eprintln!("{CODEX_UNREACHABLE}"),
            }
        } else {
            unregistered(Agent::Codex);
        }
    }
    let error = agent.args(args).exec();
    eprintln!("{CODEX} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// A thread started on codex's shared server in the session's folder, named
/// as godel shows the session (its path where workspaces does not list it);
/// none where there is no server, or it refuses.
async fn codex_thread(session: &Session, build: Build) -> Option<String> {
    let socket = crate::codex_server::socket()?;
    let place = match names(build) {
        Some(mut names) => names.place(session).await.ok().flatten(),
        None => None,
    };
    let (folder, label) = match &place {
        Some(place) => (std::path::PathBuf::from(&place.folder), place.named.title()),
        None => (std::env::current_dir().ok()?, session.path().to_string()),
    };
    match crate::codex_server::start_thread(&socket, &folder, &label).await {
        Ok(id) => Some(id),
        Err(why) => {
            eprintln!("{why}");
            None
        }
    }
}

/// Whether codex's `hooks.json` holds godel's handlers as this binary
/// installs them.
fn codex_hooks_installed() -> bool {
    let (Some(file), Ok(exe)) = (crate::agents::codex_file(), crate::install::own_exe()) else {
        return false;
    };
    crate::agents::codex_ready(&file, &exe)
}

/// Whether the words after a hook's or a line's verb say Codex runs it.
fn for_codex(args: &[String]) -> bool {
    args.first().is_some_and(|agent| agent == codex::AGENT)
}

/// Becomes agy, unchanged outside a session but for a token it inherited,
/// which it never passes on. Inside one, with godel's plugin installed, it
/// resumes the kept conversation, if any, and has the session own a token of
/// this launch alone, one it draws, which no conversation has, handed to agy
/// in [`agy::HANDED`]: the first moment of agy's conversation, carrying it,
/// renames the session to that conversation, so the token names nothing
/// after it. Without the plugin it says so and registers nothing. It gives
/// agy godel's status line for this run only, unless the arguments give
/// settings of their own. Arguments that name a conversation of their own, or
/// a subcommand, are left alone and nothing is registered.
pub async fn agy(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(AGY);
    // A token inherited from an agy above is that launch's, not this one's.
    agent.env_remove(agy::HANDED);
    if let Some(session) = session() {
        detach(&mut agent);
        // A subcommand runs no session of agy's: there is nothing to say.
        if agy::runs_subcommand(args) {
            let error = agent.args(args).exec();
            eprintln!("{AGY} cannot be run: {error}");
            return ExitCode::from(NOT_RUN);
        }
        let installed = agy_plugin_installed();
        if !installed {
            eprintln!("{AGY_NOT_INSTALLED}");
        }
        if !agy::names_agy(args) {
            let kept = match topics(&session, build.clone()) {
                Some(mut topics) => resumable(&mut topics, &session, agy::is_message).await,
                None => None,
            };
            // agy starts afresh for an id it does not know, so a resume is not
            // marked: its first moment renames the session from the token,
            // to the kept id or to agy's new one.
            agent.args(agy::resumes(args, kept.as_ref()));
            match uuid_v4() {
                Ok(id) if installed => {
                    if register(&session, AGY, &id, build).await {
                        agent.env(agy::HANDED, &id);
                    } else {
                        say_unnamed(&session, Agent::Agy, &id);
                    }
                }
                Ok(_) => {}
                Err(error) => eprintln!("godel cannot draw agy's conversation an id: {error}"),
            }
            if !agy::sets_settings(args)
                && let Ok(exe) = crate::install::own_exe()
            {
                let theirs = match crate::agents::agy_settings_file()
                    .map(|file| crate::agents::agy_settings(&file))
                {
                    Some(Ok(theirs)) => theirs,
                    Some(Err(why)) => {
                        eprintln!("{why}; godel gives agy none of the user's settings");
                        None
                    }
                    None => None,
                };
                agent.args(agy::settings_args(&exe, theirs.as_ref()));
            }
        } else {
            unregistered(Agent::Agy);
        }
    }
    let error = agent.args(args).exec();
    eprintln!("{AGY} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Whether agy's plugins folder holds godel's plugin as this binary installs
/// it.
fn agy_plugin_installed() -> bool {
    let (Some(dir), Ok(exe)) = (crate::agents::agy_dir(), crate::install::own_exe()) else {
        return false;
    };
    crate::agents::agy_ready(&dir, &exe)
}

/// Becomes pi, unchanged outside a session. Inside one it resumes the
/// session's conversation or starts one under an id of its own drawing, and
/// names the session by that id in workspaces first, so the extension
/// installed in pi's folder finds it; it says so where it is not installed.
/// Arguments that name a conversation of their own are left alone, and
/// nothing is registered.
pub async fn pi(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(PI);
    if let Some(session) = session() {
        detach(&mut agent);
        if !extension_installed() {
            eprintln!("{PI_NOT_INSTALLED}");
        }
        if !pi::names_pi(args) {
            let kept = conversation(&session, build.clone(), pi::is_message).await;
            let resume = pi::resumes(args, kept.as_ref());
            let chosen = match kept {
                Some(kept) if !resume.is_empty() => {
                    agent.args(resume);
                    Ok(kept.id().to_owned())
                }
                _ => uuid_v4().inspect(|id| {
                    agent.arg("--session-id").arg(id);
                }),
            };
            match chosen {
                Ok(id) => register_or_say(&session, Agent::Pi, &id, build).await,
                // pi draws an id of its own, which no hook finds.
                Err(error) => {
                    eprintln!("godel cannot draw pi's conversation an id: {error}");
                }
            }
        } else {
            unregistered(Agent::Pi);
        }
    }
    let error = agent.args(args).exec();
    eprintln!("{PI} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Whether pi's global extensions folder holds godel's extension as this
/// binary installs it.
fn extension_installed() -> bool {
    let (Some(file), Ok(exe)) = (crate::agents::pi_file(), crate::install::own_exe()) else {
        return false;
    };
    crate::agents::pi_ready(&file, &exe)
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
    let held = resumable(&mut topics, session, is_message).await?;
    if let Some(begun) = held.begun()
        && let Ok(value) = serde_json::to_value(begun)
    {
        // Unmarked, it is resumed all the same: a refusal then costs a start
        // more, where a fresh start would lose the conversation.
        let _ = topics.publish(&session.conversation(), value).await;
    }
    Some(held)
}

/// The conversation the session last ran, while its transcript holds a
/// message, read and left unmarked.
async fn resumable(
    topics: &mut HubTopics,
    session: &Session,
    is_message: fn(&str) -> bool,
) -> Option<Conversation> {
    let entry = topics.latest(&session.conversation()).await.ok()??;
    let held = Conversation::held(&entry.value)?;
    let Conversation::Claude { transcript, .. } = &held else {
        return None;
    };
    holds_a_message(std::path::Path::new(transcript), is_message).then_some(held)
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
    let due = tokio::time::Instant::now() + BY_ID_BUDGET;
    let (by_id, args) = match args {
        [flag, rest @ ..] if flag == BY_ID => (Some(rest.first().map_or("", String::as_str)), rest),
        _ => (None, args),
    };
    let mut event = given();
    if by_id == Some(AGY) {
        // agy's hooks inherit its environment, where its launcher put the id
        // it had the session own.
        let handed = std::env::var(agy::HANDED).ok();
        event = event.map(|event| agy::with_handed(event, handed));
    }
    let told = told(by_id, args, event, build);
    // A by-id hook finds its session before the moment's own deadlines start,
    // so the whole of it is held to one budget; past it, it says nothing.
    let answered = if by_id.is_some() {
        tokio::time::timeout_at(due, told).await.ok().flatten()
    } else {
        told.await
    };
    let (said, retitle) = match answered {
        Some((said, retitle)) => (said, retitle),
        None => (None, None),
    };
    // agy reads a hook's output as one object, so it is given one always.
    let said = said.or_else(|| (by_id == Some(AGY)).then(|| agy::answer(None)));
    if let Some(answer) = said {
        // A harness that left has no use for it.
        let mut out = std::io::stdout();
        let _ = write!(out, "{answer}");
        let _ = out.flush();
    }
    if let Some(retitle) = retitle {
        let _ = tokio::time::timeout_at(due, apply_retitle(retitle)).await;
    }
    ExitCode::SUCCESS
}

/// An out-of-band session rename to run after stdout is written.
enum RetitleJob {
    Codex { thread_id: String, title: String },
    Agy { conv_id: String, title: String },
}

async fn apply_retitle(job: RetitleJob) {
    match job {
        RetitleJob::Codex { thread_id, title } => {
            if let Some(socket) = crate::codex_server::socket() {
                let _ = crate::codex_server::set_thread_name(&socket, &thread_id, &title).await;
            }
        }
        RetitleJob::Agy { conv_id, title } => {
            if let (Ok(addr), Ok(csrf)) = (
                std::env::var("ANTIGRAVITY_LS_ADDRESS"),
                std::env::var("ANTIGRAVITY_CSRF_TOKEN"),
            ) {
                let _ =
                    crate::agy_server::set_conversation_title(&addr, &csrf, &conv_id, &title).await;
            }
        }
    }
}

/// Runs the moment `event` holds, for the session [`session_for`] finds, and
/// gives what the agent is told plus any out-of-band retitle to run after
/// stdout is emitted.
async fn told(
    by_id: Option<&str>,
    args: &[String],
    event: Option<Value>,
    build: Build,
) -> Option<(Option<String>, Option<RetitleJob>)> {
    let session = session_for(by_id, event.as_ref(), build.clone()).await?;
    let event = event?;
    let from_codex = for_codex(args);
    let from_agy = by_id == Some(AGY);
    let from_opencode = opencode::is_opencode(&event);
    let from_pi = pi::is_pi(&event);
    let (moment, conversation) = if from_agy {
        (agy::moment(&event), agy::conversation(&event))
    } else if from_codex {
        (codex::moment(&event), codex::conversation(&event))
    } else if from_opencode {
        // By id, the session is the one the event's own id names; otherwise it
        // is the one the launch-time plugin was started for.
        let moment = if by_id.is_some() {
            opencode::moment(&event, None)
        } else {
            std::env::var("GODEL_OPENCODE_SESSION")
                .ok()
                .and_then(|owned| opencode::moment(&event, Some(&owned)))
        };
        (moment, opencode::conversation(&event))
    } else if from_pi {
        (pi::moment(&event), pi::conversation(&event))
    } else {
        (Moment::read(&event), Conversation::read(&event))
    };
    let moment = moment?;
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
    let answer = if from_agy {
        said_agy(&session, &moment, held.as_ref(), place.as_ref())
    } else if from_codex {
        said_codex(&session, &moment, held.as_ref(), place.as_ref())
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
    let retitle = answer.retitle.and_then(|title| {
        if from_codex {
            let (_, thread_id) = identity::hooked(CODEX, &event)?;
            Some(RetitleJob::Codex { thread_id, title })
        } else if from_agy {
            let (_, conv_id) = identity::hooked(AGY, &event)?;
            Some(RetitleJob::Agy { conv_id, title })
        } else {
            None
        }
    });
    Some((answer.stdout, retitle))
}

/// Which page `godel guide` prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The guide: where the session is, who is nearby, how it publishes.
    Guide,
    /// How the session's agent builds the user a live board.
    Board,
}

/// Prints the page, read as the session a command calls as: 0 when it
/// prints, 1 outside a session, where the caller is refused or cannot be
/// found, 64 where `GODEL_PATH` is no path.
pub async fn guide(build: Build, page: Page) -> ExitCode {
    let path = match crate::command::caller(&build).await {
        Ok(path) => path,
        Err(Unmade::NoDaemon(why)) => {
            eprintln!("{why}");
            return outside();
        }
        Err(unmade) => {
            eprintln!("{}", unmade.why());
            return ExitCode::from(unmade.code());
        }
    };
    let Some(session) = Session::new(path) else {
        return outside();
    };
    let page = match page {
        // The board page reads neither part.
        Page::Board => bridge::board(&session),
        // The hub's deadline starts first, so the two reads end within one.
        Page::Guide => match (topics(&session, build.clone()), names(build)) {
            (Some(mut topics), Some(mut names)) => {
                bridge::guide(&mut names, &mut topics, &session).await
            }
            _ => bridge::page(&session, None, &Default::default()),
        },
    };
    // A reader that left has what it wanted.
    let _ = write!(std::io::stdout(), "{page}");
    ExitCode::SUCCESS
}

fn outside() -> ExitCode {
    eprintln!(
        "godel guide is meant to run inside a godel session, which its agent's id or GODEL_PATH names; see godel --help"
    );
    ExitCode::from(OUTSIDE)
}

/// Publishes the usage on stdin without printing a status line of godel's own.
/// For Codex, which has no status line, the input is a hook's, and the usage is
/// read from the rollout it names.
pub async fn status_line(args: &[String], build: Build) -> ExitCode {
    if let [flag, rest @ ..] = args
        && flag == BY_ID
    {
        return line_by_id(rest, build).await;
    }
    if let Some(session) = session()
        && let Some(input) = given()
        && let Some(mut topics) = topics(&session, build)
    {
        if for_codex(args) {
            if let Some(usage) = codex_usage(&input) {
                line(&mut topics, &session, &usage).await;
            }
            return ExitCode::SUCCESS;
        }
        line(&mut topics, &session, &usage_of(&input)).await;
    }
    ExitCode::SUCCESS
}

/// The usage a status line's `input` carries: what opencode's plugin and pi's
/// extension send, or Claude Code's own.
fn usage_of(input: &Value) -> Usage {
    if opencode::is_opencode(input) || pi::is_pi(input) {
        Usage::read_sent(input)
    } else {
        Usage::read(input)
    }
}

/// The usage in the rollout a Codex hook's `input` names.
fn codex_usage(input: &Value) -> Option<Usage> {
    let path = input.get("transcript_path").and_then(Value::as_str)?;
    codex::usage(&tail(std::path::Path::new(path))?)
}

/// The status line the same in every session: `args` are the agent, and then
/// maybe `--then` and a shell command. Within the by-id budget, the session
/// the agent's id on stdin names publishes usage (and for agy, pending tool
/// confirmation state) silently to the hub; concurrently, any `--then` command
/// runs with the same stdin so the user's status line renders unchanged.
async fn line_by_id(args: &[String], build: Build) -> ExitCode {
    let due = tokio::time::Instant::now() + BY_ID_BUDGET;
    let agent = args.first().map_or("", String::as_str);
    let then = match args.get(1..) {
        Some([flag, command]) if flag == THEN => Some(command.to_owned()),
        _ => None,
    }
    // Codex has no status line of the user's to show.
    .filter(|_| agent != codex::AGENT);
    let mut bytes = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut bytes);
    let input: Option<Value> = serde_json::from_slice(&bytes).ok();
    let godels = async {
        let input = input.as_ref()?;
        let session = session_for(Some(agent), Some(input), build.clone()).await?;
        let mut topics = topics(&session, build)?;
        if agent == codex::AGENT {
            // Codex has no status line: the input is a hook's, the usage is
            // in the rollout it names, and nothing is printed.
            if let Some(usage) = codex_usage(input) {
                line(&mut topics, &session, &usage).await;
            }
            return Some(());
        }
        if agent == agy::AGENT {
            line(&mut topics, &session, &agy::usage(input)).await;
            // agy has no hook for a tool that waits for the user; its line
            // says so, and that it waits no more.
            if agy::asks(input) {
                let _ = run(&mut topics, &session, &agy::asked(), None).await;
            } else {
                bridge::confirmed(&mut topics, &session).await;
            }
            return Some(());
        }
        line(&mut topics, &session, &usage_of(input)).await;
        Some(())
    };
    let forward = async {
        if let Some(command) = then {
            let _ = tokio::task::spawn_blocking(move || theirs(&command, &bytes)).await;
        }
    };
    let _ = tokio::join!(tokio::time::timeout_at(due, godels), forward);
    ExitCode::SUCCESS
}

/// Runs the user's own status line `command` with `sh -c`, given `input`, its
/// output going out unchanged as this process's.
fn theirs(command: &str, input: &[u8]) {
    let Ok(mut child) = Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(std::process::Stdio::piped())
        .spawn()
    else {
        return;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_vec();
        // Written beside the wait, so a line that reads none never blocks it.
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let _ = child.wait();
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

/// Becomes opencode, unchanged outside a session. Inside one it resumes the
/// session's conversation or starts one under an id of its own drawing, and
/// names the session by that id in workspaces first, so the plugin installed
/// in opencode's config finds it; it says so where it is not installed.
/// opencode runs on its shared server, as it does outside godel. Arguments
/// that name a conversation of their own are left alone, and nothing is
/// registered.
pub async fn opencode(args: &[String], build: Build) -> ExitCode {
    let mut agent = Command::new(OPENCODE);
    if let Some(session) = session() {
        detach(&mut agent);
        if !plugin_installed() {
            eprintln!("{OPENCODE_NOT_INSTALLED}");
        }
        if !names_opencode(args) {
            let kept = kept_opencode(&session, build.clone()).await;
            let chosen = match kept {
                Some(kept) => Ok(kept.id().to_owned()),
                None => minted(),
            };
            match chosen {
                Ok(id) => {
                    register_or_say(&session, Agent::Opencode, &id, build).await;
                    agent.arg("--session").arg(&id);
                }
                // opencode draws an id of its own, which no hook finds.
                Err(error) => {
                    eprintln!("godel cannot draw opencode's conversation an id: {error}");
                }
            }
        } else {
            unregistered(Agent::Opencode);
        }
    }
    let error = agent.args(args).exec();
    eprintln!("{OPENCODE} cannot be run: {error}");
    ExitCode::from(NOT_RUN)
}

/// Whether opencode's config holds godel's plugin as this binary installs it.
fn plugin_installed() -> bool {
    let (Some(files), Ok(exe)) = (crate::agents::Opencode::found(), crate::install::own_exe())
    else {
        return false;
    };
    crate::agents::opencode_ready(&files, &exe)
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

/// A fresh opencode session id: `ses_` and 24 alphanumerics, the shape opencode
/// accepts and [`Conversation::held`] reads back.
fn minted() -> std::io::Result<String> {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let bytes = random::<24>()?;
    let letters: String = bytes
        .iter()
        .map(|byte| ALPHABET[usize::from(*byte) % ALPHABET.len()] as char)
        .collect();
    Ok(format!("ses_{letters}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{Arc, Mutex};

    use serde_json::{Map, json};
    use wire::{Describe, Fault};
    use wire_rpc_socket::{Answer, Handler, serve};

    use super::*;

    /// A stand-in workspaces that records each call and takes an `own` of
    /// any id but `taken`.
    struct Stand {
        describe: Describe,
        seen: Arc<Mutex<Vec<(String, String, Value)>>>,
    }

    impl Handler for Stand {
        fn describe(&self) -> &Describe {
            &self.describe
        }

        async fn call(
            &self,
            method: &str,
            caller: Path,
            params: Map<String, Value>,
        ) -> Result<Answer, Fault> {
            let params = Value::Object(params);
            let taken = params["identity"]["id"] == "taken";
            self.seen
                .lock()
                .unwrap()
                .push((method.to_owned(), caller.to_string(), params));
            if taken {
                return Err(Fault::refused("Taken", "another session has it"));
            }
            Ok(Answer::Value(Value::Null))
        }
    }

    #[tokio::test]
    async fn register_owns_the_id_as_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("workspaces.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stand = Stand {
            describe: workspaces::calls::describe(),
            seen: Arc::clone(&seen),
        };
        let build = Build("test-1".into());
        tokio::spawn(serve(listener, build.clone(), Arc::new(stand)));
        let names = || Some(WorkspacesNames::new(socket.clone(), build.clone()));
        let session = Session::new(Path::parse("/p1/s1").unwrap()).unwrap();

        assert!(registered(names(), &session, "codex", "th-1").await);
        assert!(!registered(names(), &session, "codex", "taken").await);
        assert!(!registered(None, &session, "codex", "th-1").await);
        let elsewhere = WorkspacesNames::new(dir.path().join("none.sock"), build.clone());
        assert!(!registered(Some(elsewhere), &session, "codex", "th-1").await);
        let seen = seen.lock().unwrap();
        let identity = json!({"identity": {"agent": "codex", "id": "th-1"}});
        assert_eq!(seen[0], ("own".into(), "/p1/s1".into(), identity));
        assert_eq!(seen.len(), 2);
    }
}
