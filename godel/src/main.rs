//! The godel runtime: starts each part in its role.

mod bridge;
mod build;
mod command;
mod daemon;
mod install;

use std::process::ExitCode;

use anyhow::{Context, anyhow, bail};
use workspaces::ports::HOLDER_ENV;
use workspaces::{Holder, Slot};
use workspaces_holders_socket::HolderSocket;
use workspaces_screen_vt100::Vt100;
use workspaces_terminal_pty::UnixPty;

/// The view shown unless `godel view` names one.
const MAIN: &str = "main";
/// The exit code of a call refused before it changed anything.
const REFUSED: u8 = 1;
const FAILED: u8 = 2;
const USAGE: u8 = 64;

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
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
        [word] if word == "guide" => return Ok(runtime.block_on(bridge::guide(build))),
        [word, ..] if command::asks(word) => {
            return Ok(runtime.block_on(command::run(words, build)));
        }
        [word, verb, args @ ..] if word == "bridge" && bridge::asks(verb) => {
            return Ok(match verb.as_str() {
                "claude" => runtime.block_on(bridge::claude(args, build)),
                "codex" => runtime.block_on(bridge::codex(args, build)),
                "opencode" => runtime.block_on(bridge::opencode(args, build)),
                "pi" => runtime.block_on(bridge::pi(args, build)),
                "hook" => runtime.block_on(bridge::hook(args, build)),
                _ => runtime.block_on(bridge::status_line(args, build)),
            });
        }
        [] => view(&runtime, MAIN, build)?,
        [word, name] if word == "view" => view(&runtime, name, build)?,
        _ => {
            eprintln!(
                "usage: godel | godel view <name> | godel daemon | godel install | godel guide | godel <part> <call> | godel bridge <verb>; try --help"
            );
            return Ok(ExitCode::from(USAGE));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn view(runtime: &tokio::runtime::Runtime, name: &str, build: wire::Build) -> anyhow::Result<()> {
    runtime
        .block_on(mux_frontend_tui::run(name.to_owned(), build))
        .map_err(|why| anyhow!(why))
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
                "godel is running: {}\n  open it:   godel\n  a session: Ctrl+Space, then a, a name and the folder\n  errors:    {logs}\n  upgrade:   build the new godel, then godel install\n",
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
        assert_eq!(failure_code(&words(&["bridge", "line"])), 0);
        assert_eq!(failure_code(&words(&["bridge", "claude"])), FAILED);
        assert_eq!(failure_code(&words(&["daemon"])), FAILED);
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
