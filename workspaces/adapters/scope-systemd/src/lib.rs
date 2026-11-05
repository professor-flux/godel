//! The `Scope` port of workspaces, on systemd user scopes.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use workspaces::ports::{HOLDER_ENV, Scope};
use workspaces::{Failed, Slot};

/// Where and how holders are started.
#[derive(Clone, Debug)]
pub struct ScopeConfig {
    /// The systemd slice the scopes go in, without `.slice`.
    pub slice: String,
    /// The process run as a holder; it finds its slot's files in
    /// `HOLDER_ENV`, which a launch sets.
    pub holder_program: PathBuf,
    /// Its arguments.
    pub holder_args: Vec<OsString>,
    /// The runtime directory, where a holder's slot names its files.
    pub runtime_dir: PathBuf,
    /// How long a stop waits after hanging up a scope's processes before it
    /// kills those left, in whole seconds.
    pub grace: Duration,
}

/// Holders in systemd user scopes, one per slot: `godel-<slot>.scope`.
#[derive(Clone, Debug)]
pub struct SystemdScopes {
    config: ScopeConfig,
}

impl SystemdScopes {
    /// Scopes started and stopped as `config` says.
    pub fn new(config: ScopeConfig) -> SystemdScopes {
        SystemdScopes { config }
    }
}

/// The unit of `slot`'s holder. Part of the holder version:
/// `holder_files_match_their_version`.
pub fn unit(slot: &Slot) -> String {
    format!("godel-{slot}.scope")
}

impl Scope for SystemdScopes {
    async fn launch(&self, slot: &Slot) -> Result<(), Failed> {
        let config = &self.config;
        let mut child = tokio::process::Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect", "--send-sighup"])
            .arg(format!("--slice={}.slice", config.slice))
            .arg(format!("--unit={}", unit(slot)))
            .arg(format!(
                "--property=TimeoutStopSec={}s",
                config.grace.as_secs()
            ))
            .arg("--")
            .arg(&config.holder_program)
            .args(&config.holder_args)
            .env(HOLDER_ENV, slot.files(&config.runtime_dir))
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Failed::because("could not run systemd-run", e))?;
        tokio::spawn(async move { child.wait().await });
        Ok(())
    }

    async fn stop(&self, slot: &Slot) -> Result<(), Failed> {
        let out = tokio::process::Command::new("systemctl")
            .args(["--user", "stop", &unit(slot)])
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
                unit(slot),
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Scopes of a slice of their own, which stops when the test ends, even
    /// by a panic.
    struct Fixture {
        scopes: SystemdScopes,
        slice: String,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let slice = format!("godeltest_scope_{}_{name}", std::process::id());
            let scopes = SystemdScopes::new(ScopeConfig {
                slice: slice.clone(),
                holder_program: "sleep".into(),
                holder_args: vec!["1000".into()],
                runtime_dir: "/tmp".into(),
                grace: workspaces::GRACE,
            });
            Fixture { scopes, slice }
        }

        /// Whether `slot`'s scope is loaded in this fixture's slice.
        fn running(&self, slot: &Slot) -> bool {
            let out = std::process::Command::new("systemctl")
                .args(["--user", "show", "--property=Slice", "--value"])
                .arg(unit(slot))
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim() == format!("{}.slice", self.slice)
        }

        async fn until(&self, slot: &Slot, running: bool) {
            for _ in 0..200 {
                if self.running(slot) == running {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("{} never came to running: {running}", unit(slot));
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "stop"])
                .arg(format!("{}.slice", self.slice))
                .status();
        }
    }

    fn slot(text: &str) -> Slot {
        let path = wire::Path::parse(text).unwrap();
        Slot::of(std::path::Path::new("/run/scope-test"), &path)
    }

    #[tokio::test]
    async fn a_launched_scope_runs_in_its_slice_until_stopped() {
        let fx = Fixture::new("run");
        let (a, b) = (slot("/run/a"), slot("/run/b"));
        fx.scopes.launch(&a).await.unwrap();
        fx.scopes.launch(&b).await.unwrap();
        fx.until(&a, true).await;
        fx.until(&b, true).await;
        fx.scopes.stop(&a).await.unwrap();
        fx.until(&a, false).await;
        assert!(fx.running(&b), "stopping one scope stopped another");
        fx.scopes.stop(&b).await.unwrap();
        fx.until(&b, false).await;
    }

    #[tokio::test]
    async fn stopping_a_scope_that_is_not_there_is_stopped() {
        let fx = Fixture::new("absent");
        fx.scopes.stop(&slot("/never")).await.unwrap();
    }
}
