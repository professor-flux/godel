//! The godel runtime: starts each part in its role.

mod bridge;
mod build;
mod command;
mod daemon;

use std::process::ExitCode;

use anyhow::{Context, anyhow, bail};
use workspaces::ports::HOLDER_ENV;
use workspaces::{Holder, Slot};
use workspaces_holders_socket::HolderSocket;
use workspaces_screen_vt100::Vt100;
use workspaces_terminal_pty::UnixPty;

/// The view shown unless one is named.
const MAIN: &str = "main";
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
        [word, verb] if word == "bridge" && (verb == "hook" || verb == "line") => 0,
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
        [word, ..] if command::asks(word) => {
            return Ok(runtime.block_on(command::run(words, build)));
        }
        [word, verb, args @ ..] if word == "bridge" && bridge::asks(verb) => {
            return Ok(match verb.as_str() {
                "claude" => runtime.block_on(bridge::claude(args, build)),
                "hook" => runtime.block_on(bridge::hook(build)),
                _ => runtime.block_on(bridge::status_line(build)),
            });
        }
        [] => view(&runtime, MAIN, build)?,
        [name] if !name.starts_with('-') => view(&runtime, name, build)?,
        _ => {
            eprintln!(
                "usage: godel [view] | godel daemon | godel <part> <call> | godel bridge <verb>; try --help"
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
}
