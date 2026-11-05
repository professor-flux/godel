//! Holder scopes on Linux: systemd user scopes in a slice of the fixture's
//! own, `tag`.

use std::path::Path;
use std::process::Command;

use workspaces_scope_systemd::{ScopeConfig, SystemdScopes};

use super::role_args;

pub type Scopes = SystemdScopes;

/// The scopes that start this binary as a holder, in the slice `tag`.
pub fn scopes(runtime_dir: &Path, tag: &str) -> Scopes {
    SystemdScopes::new(ScopeConfig {
        slice: tag.to_owned(),
        holder_program: std::env::current_exe().unwrap(),
        holder_args: role_args(),
        runtime_dir: runtime_dir.to_owned(),
        grace: workspaces::GRACE,
    })
}

/// This binary, to be started in the scope `unit` of the slice `tag`.
pub fn command(tag: &str, unit: &str) -> Command {
    let mut command = Command::new("systemd-run");
    command
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg(format!("--slice={tag}.slice"))
        .arg(format!("--unit={unit}"))
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args(role_args());
    command
}

/// Records the holder `id` that `command` started as `pid`: its scope
/// already says so.
pub fn holder_started(_runtime_dir: &Path, _id: &str, _pid: u32) {}

/// Notes the processes of the holder `pid` before it is killed: its scope
/// stops them.
pub fn orphaning(_pid: u32) {}

/// How many holder scopes run in the slice `tag`.
pub fn count(_runtime_dir: &Path, tag: &str) -> usize {
    let out = Command::new("systemctl")
        .args([
            "--user",
            "list-units",
            "--plain",
            "--no-legend",
            "--state=active",
            "--type=scope",
        ])
        .output()
        .unwrap();
    let slice = format!("{tag}.slice");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|unit| unit.starts_with("godel-") && in_slice(unit, &slice))
        .count()
}

fn in_slice(unit: &str, slice: &str) -> bool {
    Command::new("systemctl")
        .args(["--user", "show", "-p", "Slice", "--value", unit])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim() == slice)
        .unwrap_or(false)
}

/// Stops every scope of the slice `tag`; whether it could.
pub fn stop_all(_runtime_dir: &Path, tag: &str) -> bool {
    Command::new("systemctl")
        .args(["--user", "stop"])
        .arg(format!("{tag}.slice"))
        .status()
        .is_ok_and(|s| s.success())
}

/// Stops the daemon `command` started in the scope `unit`, the way it is
/// run: its whole scope.
pub fn stop_daemon(unit: &str, _pid: u32) {
    let status = Command::new("systemctl")
        .args(["--user", "stop"])
        .arg(format!("{unit}.scope"))
        .status()
        .unwrap();
    assert!(status.success());
}
