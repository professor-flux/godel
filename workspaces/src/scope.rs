//! Holders' cgroups: each holder in a systemd user scope of its own.

use std::process::Stdio;

use crate::{Config, Failed};

/// How long an end waits after hanging up a holder's processes before it
/// kills those left.
const GRACE: &str = "5s";

fn unit(id: &str) -> String {
    format!("godel-{id}.scope")
}

/// Starts the runtime's holder process in a new scope, in a new process
/// group, so stopping the server signals neither it nor its processes.
pub(crate) fn launch(
    config: &Config,
    id: &str,
    files: &std::path::Path,
) -> Result<tokio::process::Child, Failed> {
    tokio::process::Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "--collect", "--send-sighup"])
        .arg(format!("--slice={}.slice", config.slice))
        .arg(format!("--unit={}", unit(id)))
        .arg(format!("--property=TimeoutStopSec={GRACE}"))
        .arg("--")
        .arg(&config.holder_program)
        .args(&config.holder_args)
        .env(crate::env::HOLDER, files)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Failed::because("could not run systemd-run", e))
}

/// Stops a holder's scope: hangs up and terminates every process in it,
/// kills those left after the grace period, and returns once they are
/// gone. A scope that is not there is already stopped.
pub(crate) async fn stop(id: &str) -> Result<(), Failed> {
    let out = tokio::process::Command::new("systemctl")
        .args(["--user", "stop", &unit(id)])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| Failed::because("could not run systemctl", e))?;
    // 5: the unit is not loaded.
    if out.status.success() || out.status.code() == Some(5) {
        Ok(())
    } else {
        Err(Failed(format!(
            "could not stop {}: {}",
            unit(id),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}
