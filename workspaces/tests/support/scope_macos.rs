//! Holder scopes on macOS: each holder in a process group of its own,
//! recorded in its scope file, as `workspaces-scope-macos` starts them; a
//! fixture's are those its runtime directory records, and `tag` names
//! nothing.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use workspaces::Slot;
use workspaces::ports::Scope;
use workspaces_scope_macos::{MacScopeConfig, MacScopes};

use super::role_args;

pub type Scopes = MacScopes;

/// The scopes that start this binary as a holder.
pub fn scopes(runtime_dir: &Path, _tag: &str) -> Scopes {
    MacScopes::new(MacScopeConfig {
        holder_program: std::env::current_exe().unwrap(),
        holder_args: role_args(),
        runtime_dir: runtime_dir.to_owned(),
        grace: workspaces::GRACE,
    })
}

/// This binary, to be started in a process group of its own.
pub fn command(_tag: &str, _unit: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(role_args()).process_group(0);
    command
}

/// Records the holder `id` that `command` started as `pid`, as a launch
/// does.
pub fn holder_started(runtime_dir: &Path, id: &str, pid: u32) {
    let slot = Slot::parse(id).unwrap();
    workspaces_scope_macos::record(runtime_dir, &slot, pid).unwrap();
}

/// The processes of killed holders: once its holder is gone, a process
/// that ignores the hang-up outlives it on macOS, as the workspaces design's
/// Open assumptions say, so the fixtures kill them themselves.
static ORPHANS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Notes the processes of the holder `pid` before it is killed.
pub fn orphaning(pid: u32) {
    let out = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid="])
        .output()
        .unwrap();
    let children = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let child: u32 = words.next()?.parse().ok()?;
            (words.next()?.parse::<u32>().ok()? == pid).then_some(child)
        })
        .collect::<Vec<_>>();
    ORPHANS.lock().unwrap().extend(children);
}

/// The slots whose scope files are under `runtime_dir`.
fn recorded(runtime_dir: &Path) -> Vec<Slot> {
    let Ok(files) = std::fs::read_dir(Slot::dir(runtime_dir)) else {
        return Vec::new();
    };
    files
        .map(|f| f.unwrap().path())
        .filter(|f| f.extension().is_some_and(|e| e == "scope"))
        .filter_map(|f| Slot::parse(f.file_stem()?.to_str()?))
        .collect()
}

/// How many recorded holders run.
pub fn count(runtime_dir: &Path, _tag: &str) -> usize {
    recorded(runtime_dir)
        .iter()
        .filter(|slot| workspaces_scope_macos::running(runtime_dir, slot))
        .count()
}

/// Stops every recorded holder's scope, and kills what killed holders left;
/// whether it could. Runs on a thread of its own, so it serves a test's
/// runtime and a drop alike.
pub fn stop_all(runtime_dir: &Path, tag: &str) -> bool {
    let orphans: Vec<String> =
        std::mem::take(&mut *ORPHANS.lock().unwrap_or_else(|e| e.into_inner()))
            .iter()
            .map(u32::to_string)
            .collect();
    if !orphans.is_empty() {
        let _ = Command::new("/bin/kill")
            .arg("-KILL")
            .args(orphans)
            .stderr(std::process::Stdio::null())
            .status();
    }
    let scopes = scopes(runtime_dir, tag);
    let slots = recorded(runtime_dir);
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut stopped = true;
            for slot in slots {
                stopped &= scopes.stop(&slot).await.is_ok();
            }
            stopped
        })
    })
    .join()
    .unwrap_or(false)
}

/// Stops the daemon `command` started as `pid` the way launchd stops a
/// job: kills its process group, and waits until it is gone.
pub fn stop_daemon(_unit: &str, pid: u32) {
    let _ = Command::new("/bin/kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stderr(std::process::Stdio::null())
        .status();
    let deadline = std::time::Instant::now() + super::WAIT;
    while super::alive(pid) {
        assert!(std::time::Instant::now() < deadline, "{pid} still runs");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
