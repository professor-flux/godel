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
  godel inbox add <text>
                      take an item into the inbox; prints its id
  godel inbox list [--json]
                      the unsorted items, or from a session its project's new ones
  godel inbox send <item> <path>
                      send an item to the project at <path>
  godel inbox dismiss <item>
                      put an unsorted item aside
  godel inbox done <item>
                      from a session, mark its project's item done
  godel inbox setup telegram
                      connect your Telegram bot and start its intake
  godel inbox intake telegram --config <file>
                      the Telegram intake, as the process setup starts
  godel install       install this binary's daemon as your service, or upgrade it
  godel install claude [--remove]
                      install godel's hooks into Claude Code's settings, or remove them
  godel install pi [--remove]
                      install godel's extension into pi, or remove it
  godel install opencode [--remove]
                      install godel's plugin into opencode, or remove it
  godel install codex [--remove]
                      install godel's hooks into codex's hooks.json, or remove them
  godel install agy [--remove]
                      install godel's plugin into agy, or remove it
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
                    eprintln!("{}", said(&error));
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

/// What a call that failed with `error` says: a build mismatch names this
/// binary, the one the daemon runs where its service file says, and the fix.
pub fn said(error: &Error) -> String {
    match error {
        Error::Mismatch(theirs) => mismatch(&this_binary(), &daemons_binary(theirs)),
        error => error.to_string(),
    }
}

/// A godel binary: its path, and what its `--version` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binary {
    path: String,
    version: Option<String>,
}

/// The binary a daemon of another build runs, as far as it can be known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Daemons {
    /// The service runs another binary, the very file the daemon started
    /// from.
    Other(Binary),
    /// The service's binary at `path` was replaced, or removed, since the
    /// daemon started from it; `ours` where that file is this binary.
    Replaced { path: String, ours: bool },
    /// The service runs this binary's own file, at this path, as it is now,
    /// and the daemon runs it: this process is the older, its file
    /// replaced while it ran.
    Behind(String),
    /// No service file, at this path, names a binary.
    Unknown(String),
}

/// What a caller refused for a build mismatch is told.
fn mismatch(this: &Binary, daemons: &Daemons) -> String {
    let shown = |binary: &Binary| match &binary.version {
        Some(version) => format!("{}, {version}", binary.path),
        None => binary.path.clone(),
    };
    let ours = format!("  this godel:   {}\n", shown(this));
    let install = format!("{} install", this.path);
    match daemons {
        Daemons::Replaced { ours: true, .. } => format!(
            "your godel daemon runs an older build of {path}, from before the file was replaced, and answers only that build\n\
             {ours}fix: run `{install}` to restart the daemon on this one",
            path = this.path,
        ),
        Daemons::Replaced { path, ours: false } => format!(
            "your godel daemon runs an older build of {path}, from before that file was replaced or removed, and answers only that build\n\
             {ours}  your daemon:  {path}, as it was when the daemon started\n\
             fix: run `<path> install` with the godel you want to use:\n\
             \x20 {path} install   # restarts the daemon on that file as it is now\n\
             \x20 {install}   # moves the daemon to this one; then the same with `install <agent>` for each agent",
        ),
        Daemons::Behind(path) => format!(
            "this godel is an older build of {path}, from before that file was replaced while it ran, and your godel daemon runs that file as it is now\n\
             {ours}fix: run {path} again",
        ),
        Daemons::Other(theirs) => format!(
            "your godel daemon runs another godel, and answers only that one\n\
             {ours}  your daemon:  {theirs}\n\
             fix: run `<path> install` with the godel you want to use:\n\
             \x20 {install}   # moves the daemon to this one; then the same with `install <agent>` for each agent\n\
             \x20 or keep the daemon's: run {path}, its folder first on your PATH",
            theirs = shown(theirs),
            path = theirs.path,
        ),
        Daemons::Unknown(file) => format!(
            "your godel daemon runs another build of godel, and answers only that build\n\
             {ours}  your daemon:  not known: no service file at {file} names its godel\n\
             fix: run `<path> install` with the godel you want to use, as `{install}` for this one",
        ),
    }
}

/// This binary, as its service would name it.
fn this_binary() -> Binary {
    Binary {
        path: crate::install::own_exe()
            .map(|exe| started_from(exe.into()).to_string_lossy().into_owned())
            .unwrap_or_else(|_| "godel".to_owned()),
        version: Some(crate::version(env!("CARGO_PKG_VERSION"), crate::COMMIT)),
    }
}

/// The binary the user's service file names, for a daemon of build `theirs`.
fn daemons_binary(theirs: &Build) -> Daemons {
    let os = crate::install::Os::this();
    let Some(home) = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_owned()) else {
        return Daemons::Unknown("~".to_owned());
    };
    let this = std::env::current_exe()
        .map(started_from)
        .unwrap_or_default();
    daemons(
        crate::install::served(&home, os).as_deref(),
        &crate::install::service_file(&home, os),
        theirs,
        &this,
    )
}

/// What the service file at `file`, naming `served`, says of a daemon of
/// build `theirs`, to the binary at `this`. The served file is the one the
/// daemon runs only while its build is still `theirs`; files are compared
/// by identity, not by how their paths are written.
fn daemons(
    served: Option<&std::path::Path>,
    file: &std::path::Path,
    theirs: &Build,
    this: &std::path::Path,
) -> Daemons {
    use std::os::unix::fs::MetadataExt as _;
    let Some(served) = served else {
        return Daemons::Unknown(file.display().to_string());
    };
    let path = served.display().to_string();
    let ours = match (std::fs::metadata(served), std::fs::metadata(this)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    };
    match (crate::build::of(served).ok().as_ref() == Some(theirs), ours) {
        (true, true) => Daemons::Behind(path),
        (true, false) => Daemons::Other(Binary {
            version: version_of(served, std::time::Duration::from_secs(1)),
            path,
        }),
        (false, ours) => Daemons::Replaced { path, ours },
    }
}

/// The path of the file this binary started from, given `exe`, its
/// current_exe: Linux names a file replaced while it runs with
/// " (deleted)" after its path.
fn started_from(exe: std::path::PathBuf) -> std::path::PathBuf {
    if exe.exists() {
        return exe;
    }
    match exe
        .to_str()
        .and_then(|text| text.strip_suffix(" (deleted)"))
    {
        Some(path) => std::path::PathBuf::from(path),
        None => exe,
    }
}

/// The first line `<path> --version` prints, if it is a godel's and comes
/// within `bound`. The output is read on a thread of its own, so a run that
/// leaves its output open, or never ends, costs `bound` at most.
fn version_of(path: &std::path::Path, bound: std::time::Duration) -> Option<String> {
    use std::io::BufRead as _;
    use std::process::{Command, Stdio};
    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (sender, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line);
    });
    let line = read.recv_timeout(bound);
    // Its answer is in, or its time is up: it is not waited for further.
    let _ = child.kill();
    let _ = child.wait();
    let line = line.ok()?;
    let line = line.trim();
    line.starts_with("godel ").then(|| line.to_owned())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn binary(path: &str, version: Option<&str>) -> Binary {
        Binary {
            path: path.to_owned(),
            version: version.map(str::to_owned),
        }
    }

    #[test]
    fn a_mismatch_names_both_binaries_and_the_fix() {
        let this = binary("/h/.cargo/bin/godel", Some("godel 0.2.0 (e673a5c)"));
        let other = binary("/h/.local/bin/godel", Some("godel 0.2.0-rc.1 (abc1234)"));
        let said = mismatch(&this, &Daemons::Other(other));
        assert!(
            said.contains("this godel:   /h/.cargo/bin/godel, godel 0.2.0 (e673a5c)"),
            "{said}"
        );
        assert!(
            said.contains("your daemon:  /h/.local/bin/godel, godel 0.2.0-rc.1 (abc1234)"),
            "{said}"
        );
        assert!(
            said.contains("run `<path> install` with the godel you want to use"),
            "{said}"
        );
        assert!(said.contains("\n  /h/.cargo/bin/godel install "), "{said}");
        assert!(said.contains("run /h/.local/bin/godel"), "{said}");
        // A version that could not be read is left out.
        let said = mismatch(&this, &Daemons::Other(binary("/x/godel", None)));
        assert!(said.contains("your daemon:  /x/godel\n"), "{said}");
    }

    #[test]
    fn a_replaced_binary_is_told_to_restart_its_daemon() {
        let this = binary("/h/.cargo/bin/godel", Some("godel 0.2.0"));
        let replaced = |path: &str, ours| Daemons::Replaced {
            path: path.to_owned(),
            ours,
        };
        let said = mismatch(&this, &replaced("/h/.cargo/bin/godel", true));
        assert!(
            said.contains("older build of /h/.cargo/bin/godel"),
            "{said}"
        );
        assert!(said.contains("run `/h/.cargo/bin/godel install`"), "{said}");
        // Another binary's file, replaced: its file now is not what the
        // daemon runs, so no version is given for it, and either install
        // is the fix.
        let said = mismatch(&this, &replaced("/h/.local/bin/godel", false));
        assert!(
            said.contains("older build of /h/.local/bin/godel, from before that file was replaced"),
            "{said}"
        );
        assert!(
            said.contains("\n  /h/.local/bin/godel install ")
                && said.contains("\n  /h/.cargo/bin/godel install "),
            "{said}"
        );
        assert!(!said.contains("keep the daemon's"), "{said}");
        // This one is the older: run again, it is the daemon's build.
        let said = mismatch(&this, &Daemons::Behind("/h/.cargo/bin/godel".into()));
        assert!(
            said.contains("this godel is an older build of /h/.cargo/bin/godel, from before that file was replaced while it ran"),
            "{said}"
        );
        assert!(
            said.contains("fix: run /h/.cargo/bin/godel again"),
            "{said}"
        );
        assert!(!said.contains(" install"), "{said}");
        let said = mismatch(
            &this,
            &Daemons::Unknown("/h/Library/LaunchAgents/godel.plist".into()),
        );
        assert!(
            said.contains("no service file at /h/Library/LaunchAgents/godel.plist"),
            "{said}"
        );
        assert!(said.contains("`/h/.cargo/bin/godel install`"), "{said}");
    }

    #[test]
    fn the_daemons_binary_is_known_by_its_build_and_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("godel.service");
        let served = dir.path().join("served");
        let this = dir.path().join("this");
        std::fs::write(&served, "served").unwrap();
        std::fs::write(&this, "this one").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&this, &link).unwrap();
        let build = crate::build::of(&served).unwrap();
        let other = Build("1-2.3".into());
        let replaced = |path: &std::path::Path, ours| Daemons::Replaced {
            path: path.display().to_string(),
            ours,
        };
        // No service file names one.
        assert_eq!(
            daemons(None, &file, &build, &this),
            Daemons::Unknown(file.display().to_string())
        );
        // The served file is still the daemon's build: another binary.
        assert_eq!(
            daemons(Some(&served), &file, &build, &this),
            Daemons::Other(binary(&served.display().to_string(), None))
        );
        // It is not: that file was replaced since the daemon started.
        assert_eq!(
            daemons(Some(&served), &file, &other, &this),
            replaced(&served, false)
        );
        // This binary's own file, however its path is written.
        assert_eq!(
            daemons(Some(&link), &file, &other, &this),
            replaced(&link, true)
        );
        // This binary's own file, as the daemon runs it now: this process
        // is the older, its file replaced while it ran.
        let now = crate::build::of(&this).unwrap();
        assert_eq!(
            daemons(Some(&link), &file, &now, &this),
            Daemons::Behind(link.display().to_string())
        );
        // Removed.
        let gone = dir.path().join("gone");
        assert_eq!(
            daemons(Some(&gone), &file, &other, &this),
            replaced(&gone, false)
        );
    }

    #[test]
    fn a_binary_replaced_while_it_runs_is_known_by_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("godel");
        std::fs::write(&file, "now").unwrap();
        // As Linux names it once replaced.
        let deleted = dir.path().join("godel (deleted)");
        assert_eq!(started_from(deleted), file);
        assert_eq!(started_from(file.clone()), file);
        let gone = dir.path().join("gone");
        assert_eq!(started_from(gone.clone()), gone);
    }

    #[test]
    fn a_version_is_waited_for_a_second_at_most() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        // One that answers, then leaves its output open behind it: its
        // line is taken without waiting for the output to close. (A new
        // file's first run can take a while on macOS, so the bound here is
        // generous, and far below the sleep.)
        let held = script("held", "echo 'godel 9.9 (abc)'\nsleep 10 &");
        let started = Instant::now();
        assert_eq!(
            version_of(&held, Duration::from_secs(4)),
            Some("godel 9.9 (abc)".to_owned())
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        // One that never answers costs the bound.
        let hangs = script("hangs", "sleep 10");
        let started = Instant::now();
        assert_eq!(version_of(&hangs, Duration::from_secs(1)), None);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        let bound = Duration::from_secs(4);
        let other = script("other", "echo 'not godel'");
        assert_eq!(version_of(&other, bound), None);
    }
}
