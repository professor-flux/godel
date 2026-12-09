//! The godel runtime: starts each part in its role.

mod agents;
mod bridge;
mod build;
mod codex_server;
mod command;
mod daemon;
mod inbox;
mod install;
mod random;
mod screen;

use std::process::ExitCode;

use crate::command::{FAILED, REFUSED, USAGE};
use anyhow::{Context, anyhow, bail};
use workspaces::ports::HOLDER_ENV;
use workspaces::{Holder, Slot};
use workspaces_holders_socket::HolderSocket;
use workspaces_screen_vt100::Vt100;
use workspaces_terminal_pty::UnixPty;

/// The view shown unless `godel view` names one.
const MAIN: &str = "main";
/// The short commit this binary was built from, when built from git.
const COMMIT: Option<&str> = option_env!("GODEL_COMMIT");

/// What `godel --version` prints: the release, and the commit when known.
fn version(release: &str, commit: Option<&str>) -> String {
    match commit {
        Some(commit) => format!("godel {release} ({commit})"),
        None => format!("godel {release}"),
    }
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if let [word] = words.as_slice()
        && (word == "--version" || word == "-V")
    {
        println!("{}", version(env!("CARGO_PKG_VERSION"), COMMIT));
        return ExitCode::SUCCESS;
    }
    match run(&words) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::from(failure_code(&words))
        }
    }
}

/// The exit code of a run that failed. A moment gives 0: the harness reads 2
/// as blocking the agent.
fn failure_code(words: &[String]) -> u8 {
    match words {
        [word, verb, ..] if word == "bridge" && (verb == "hook" || verb == "line") => 0,
        _ => FAILED,
    }
}

fn run(words: &[String]) -> anyhow::Result<ExitCode> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("the runtime")?;
    if let Some(files) = std::env::var_os(HOLDER_ENV) {
        runtime.block_on(holder(files.as_ref()))?;
        return Ok(ExitCode::SUCCESS);
    }
    let build = build::own().context("this binary's build")?;
    match words {
        [word] if word == "daemon" => {
            tracing_subscriber::fmt()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .init();
            runtime.block_on(daemon::run(build))?;
        }
        [word] if word == "install" => return Ok(install(&runtime, build)),
        [word, agent] if word == "install" => {
            return Ok(install_agent(agent, agents::Edit::Install));
        }
        [word, agent, flag] if word == "install" && flag == "--remove" => {
            return Ok(install_agent(agent, agents::Edit::Remove));
        }
        [word] if word == "guide" => {
            return Ok(runtime.block_on(bridge::guide(build, bridge::Page::Guide)));
        }
        [word, page] if word == "guide" && page == "board" => {
            return Ok(runtime.block_on(bridge::guide(build, bridge::Page::Board)));
        }
        [word, args @ ..] if word == "inbox" => {
            return Ok(runtime.block_on(inbox::run(args, build)));
        }
        [word, path] if word == "screen" => {
            return Ok(runtime.block_on(screen::run(path, build)));
        }
        [word, ..] if command::asks(word) => {
            return Ok(runtime.block_on(command::run(words, build)));
        }
        [word, verb, args @ ..] if word == "bridge" && bridge::asks(verb) => {
            return Ok(match agents::Agent::parse(verb) {
                Some(agents::Agent::Claude) => runtime.block_on(bridge::claude(args, build)),
                Some(agents::Agent::Codex) => runtime.block_on(bridge::codex(args, build)),
                Some(agents::Agent::Opencode) => runtime.block_on(bridge::opencode(args, build)),
                Some(agents::Agent::Pi) => runtime.block_on(bridge::pi(args, build)),
                Some(agents::Agent::Agy) => runtime.block_on(bridge::agy(args, build)),
                None if verb == "hook" => runtime.block_on(bridge::hook(args, build)),
                None => runtime.block_on(bridge::status_line(args, build)),
            });
        }
        [] => return view(&runtime, MAIN, build),
        [word, name] if word == "view" => return view(&runtime, name, build),
        _ => {
            eprintln!(
                "usage: godel | godel view <name> | godel --version | godel daemon | godel install [claude|pi|opencode|codex|agy [--remove]] | godel guide [board] | godel screen <path> | godel inbox <verb> | godel <part> <call> | godel bridge <verb>; try --help"
            );
            return Ok(ExitCode::from(USAGE));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Opens the view; a view refused for a build mismatch says which binaries
/// and the fix, and exits as a call refused so does.
fn view(
    runtime: &tokio::runtime::Runtime,
    name: &str,
    build: wire::Build,
) -> anyhow::Result<ExitCode> {
    match runtime.block_on(mux_frontend_tui::run(name.to_owned(), build.clone())) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        // The view says a daemon of another build answered; godel says
        // which binaries, and the fix.
        Err(why) => match runtime.block_on(mismatched(&build)) {
            Some(error) => {
                eprintln!("{}", command::said(&error));
                Ok(ExitCode::from(command::code(&error)))
            }
            None => Err(anyhow!(why)),
        },
    }
}

/// The mismatch the mux's daemon answers this build with, if it does
/// within a second.
async fn mismatched(build: &wire::Build) -> Option<wire_rpc_socket::Error> {
    let socket = wire_rpc_socket::socket_path("mux").ok()?;
    let root = wire::Path::parse("/").ok()?;
    let connect = wire_rpc_socket::Client::connect(&socket, build, root);
    match tokio::time::timeout(std::time::Duration::from_secs(1), connect).await {
        Ok(Err(error @ wire_rpc_socket::Error::Mismatch(_))) => Some(error),
        _ => None,
    }
}

/// Installs this binary's daemon as the user's service and starts it.
fn install(runtime: &tokio::runtime::Runtime, build: wire::Build) -> ExitCode {
    let facts = match (std::env::current_exe(), directories::BaseDirs::new()) {
        (Ok(exe), Some(dirs)) => install::Facts {
            exe: install::exe_path(&exe),
            home: dirs.home_dir().to_owned(),
        },
        (Err(e), _) => return said(REFUSED, "", &format!("install: this binary's path: {e}")),
        (_, None) => return said(REFUSED, "", "install: no home directory"),
    };
    // Ending part way could leave the old daemon stopped and no new one taken.
    let held = runtime.block_on(async { hold_signals() });
    let mut host = install::System::new(runtime, build);
    let outcome = install::install(&mut host, install::Os::this(), &facts);
    if let Some(held) = held {
        held.abort();
    }
    let (code, out, err) = told(&outcome, &facts.exe);
    said(code, &out, &err)
}

/// Installs godel's hooks, extension or plugin into `agent`'s own user
/// config, or removes them: 0 done, 2 where the config cannot be read or
/// written, or is a file of someone else's, 64 for an agent godel does not
/// install into.
fn install_agent(name: &str, edit: agents::Edit) -> ExitCode {
    let Some(agent) = agents::Agent::parse(name) else {
        return said(
            USAGE,
            "",
            &format!(
                "install: godel installs into claude, pi, opencode, codex and agy, not {name}"
            ),
        );
    };
    let exe = match install::own_exe() {
        Ok(exe) => exe,
        Err(e) => {
            return said(
                FAILED,
                "",
                &format!("install {name}: this binary's path: {e}"),
            );
        }
    };
    let no_home = || said(FAILED, "", &format!("install {name}: no home directory"));
    // Where the agent's config is, shown, and how it is edited.
    let (shown, done) = match agent {
        agents::Agent::Pi => {
            let Some(file) = agents::pi_file() else {
                return no_home();
            };
            (
                file.display().to_string(),
                agents::edit_pi(&file, edit, &exe),
            )
        }
        agents::Agent::Opencode => {
            let Some(files) = agents::Opencode::found() else {
                return no_home();
            };
            (
                files.cli.display().to_string(),
                agents::edit_opencode(&files, edit, &exe),
            )
        }
        agents::Agent::Codex => {
            let Some(file) = agents::codex_file() else {
                return no_home();
            };
            (
                file.display().to_string(),
                agents::edit_codex(&file, edit, &exe),
            )
        }
        agents::Agent::Agy => {
            let Some(dir) = agents::agy_dir() else {
                return no_home();
            };
            (
                dir.display().to_string(),
                agents::edit_agy(&dir, edit, &exe),
            )
        }
        agents::Agent::Claude => {
            let Some(file) = agents::claude_file() else {
                return no_home();
            };
            (
                file.display().to_string(),
                agents::edit_claude(&file, edit, &exe),
            )
        }
    };
    let (what, are, were) = (agent.what(), agent.what_is(false), agent.what_is(true));
    match done {
        Ok(changed) => {
            let out = match (edit, changed) {
                (agents::Edit::Install, true) => {
                    format!("godel's {what} {are} installed for {name} in {shown}\n")
                }
                (agents::Edit::Install, false) => {
                    format!("godel's {what} {were} already installed for {name} in {shown}\n")
                }
                (agents::Edit::Remove, true) => {
                    format!("godel's {what} {are} removed for {name} from {shown}\n")
                }
                (agents::Edit::Remove, false) => {
                    format!("godel's {what} {were} not installed for {name} in {shown}\n")
                }
            };
            // Codex runs a hook only once the user has trusted its text.
            let trust = match (agent, edit) {
                (agents::Agent::Codex, agents::Edit::Install) => {
                    "Open codex and trust godel's hooks once in /hooks.\n"
                }
                _ => "",
            };
            said(0, &format!("{out}{trust}"), "")
        }
        Err(why) => said(FAILED, "", &format!("install {name}: {why}")),
    }
}

/// Holds an interrupt, a hangup and a terminate for as long as the returned
/// task runs, saying each is held; none if they cannot be caught.
fn hold_signals() -> Option<tokio::task::JoinHandle<()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt()).ok()?;
    let mut hangup = signal(SignalKind::hangup()).ok()?;
    let mut terminate = signal(SignalKind::terminate()).ok()?;
    Some(tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = hangup.recv() => {}
                _ = terminate.recv() => {}
            }
            eprintln!("install: finishing first, so the daemon is not left stopped");
        }
    }))
}

/// What an install's outcome prints, to standard output and to standard
/// error, and its exit code: 0 installed, 1 refused with nothing changed, 2
/// failed once changes began.
fn told(outcome: &install::Outcome, exe: &std::path::Path) -> (u8, String, String) {
    match outcome {
        install::Outcome::Installed { notes, logs } => {
            let mut out: String = notes.iter().map(|n| format!("note: {n}\n")).collect();
            out.push_str(&format!(
                "godel is running: {}\n  open it:   godel\n  a session: Ctrl+Space, then a, then Enter\n  errors:    {logs}\n  upgrade:   build the new godel, then godel install\n",
                exe.display()
            ));
            (0, out, String::new())
        }
        install::Outcome::Refused(why) => (REFUSED, String::new(), format!("install: {why}\n")),
        install::Outcome::Failed { why, stopped } => {
            let mut err = format!("install: {why}\n");
            if *stopped {
                err.push_str("install: the daemon is stopped; run godel install again\n");
            }
            (FAILED, String::new(), err)
        }
    }
}

fn said(code: u8, out: &str, err: &str) -> ExitCode {
    print!("{out}");
    eprint!("{err}");
    if !err.is_empty() && !err.ends_with('\n') {
        eprintln!();
    }
    ExitCode::from(code)
}

/// One process's holder, at `files`, until the process ends.
async fn holder(files: &std::path::Path) -> anyhow::Result<()> {
    let Some((slot, runtime_dir)) = Slot::from_files(files) else {
        bail!("{} are no holder's files", files.display());
    };
    let side = HolderSocket::new(runtime_dir);
    let (_holder, held) = Holder::<_, Vt100, _>::new(slot, UnixPty, side);
    held.await.map_err(|e| anyhow!("the holder: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn a_moment_never_exits_2() {
        assert_eq!(failure_code(&words(&["bridge", "hook"])), 0);
        assert_eq!(failure_code(&words(&["bridge", "hook", "codex"])), 0);
        assert_eq!(
            failure_code(&words(&["bridge", "hook", "--by-id", "codex"])),
            0
        );
        assert_eq!(failure_code(&words(&["bridge", "line"])), 0);
        assert_eq!(failure_code(&words(&["bridge", "claude"])), FAILED);
        assert_eq!(failure_code(&words(&["daemon"])), FAILED);
    }

    #[test]
    fn version_shows_the_commit_only_when_known() {
        assert_eq!(version("0.1.0", Some("a954913")), "godel 0.1.0 (a954913)");
        assert_eq!(version("0.1.0", None), "godel 0.1.0");
    }

    /// An install says how to start a session: the prefix, `a`, then Enter,
    /// as the view's form takes them.
    #[test]
    fn an_install_says_how_to_start_a_session() {
        let installed = install::Outcome::Installed {
            notes: vec![],
            logs: "the log".into(),
        };
        let (_, out, _) = told(&installed, std::path::Path::new("/h/bin/godel"));
        assert!(
            out.contains("\n  a session: Ctrl+Space, then a, then Enter\n"),
            "{out}"
        );
    }

    #[test]
    fn outcomes_have_their_exit_codes() {
        let exe = std::path::Path::new("/h/bin/godel");
        let installed = install::Outcome::Installed {
            notes: vec!["claude is missing".into()],
            logs: "the log".into(),
        };
        let (code, out, err) = told(&installed, exe);
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.contains("note: claude is missing") && out.contains("/h/bin/godel"));
        let (code, _, err) = told(&install::Outcome::Refused("why".into()), exe);
        assert_eq!((code, err.as_str()), (REFUSED, "install: why\n"));
        for stopped in [true, false] {
            let failed = install::Outcome::Failed {
                why: "why".into(),
                stopped,
            };
            let (code, _, err) = told(&failed, exe);
            assert_eq!(code, FAILED);
            assert_eq!(err.contains("the daemon is stopped"), stopped, "{err}");
        }
    }
}
