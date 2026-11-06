//! The `Scope` port of workspaces, on macOS: a holder in a process group of
//! its own, recorded in its scope file, and stopped by signalling every
//! process of its tree and its groups.

mod table;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use workspaces::ports::{HOLDER_ENV, Scope};
use workspaces::{Failed, Slot};

/// How holders are started and stopped.
#[derive(Clone, Debug)]
pub struct MacScopeConfig {
    /// The process run as a holder; it finds its slot's files in
    /// `HOLDER_ENV`, which a launch sets.
    pub holder_program: PathBuf,
    /// Its arguments.
    pub holder_args: Vec<OsString>,
    /// The runtime directory, where a holder's slot names its files.
    pub runtime_dir: PathBuf,
    /// How long a stop waits after hanging up a scope's processes before it
    /// kills those left.
    pub grace: Duration,
}

/// Holders in process groups of their own, one per slot, each recorded in
/// its [`scope_file`].
#[derive(Clone, Debug)]
pub struct MacScopes {
    config: MacScopeConfig,
}

impl MacScopes {
    /// Scopes started and stopped as `config` says.
    pub fn new(config: MacScopeConfig) -> MacScopes {
        MacScopes { config }
    }
}

/// The file recording `slot`'s holder: its pid and start time. Part of the
/// holder version: `holder_files_match_their_version`.
pub fn scope_file(runtime_dir: &Path, slot: &Slot) -> PathBuf {
    slot.files(runtime_dir).with_extension("scope")
}

/// Records the running process `pid` as `slot`'s holder, by its pid and
/// start time, so a later stop never signals a process that reused the pid.
pub fn record(runtime_dir: &Path, slot: &Slot, pid: u32) -> io::Result<()> {
    let ran = capture(ps(std::process::Command::new(PS).args([
        "-o",
        "lstart=",
        "-p",
        &pid.to_string(),
    ])))?;
    let start = ran.out.trim().to_owned();
    if !ran.status.success() || start.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("process {pid} is not running"),
        ));
    }
    let file = scope_file(runtime_dir, slot);
    std::fs::create_dir_all(Slot::dir(runtime_dir))?;
    let new = file.with_extension("scope.new");
    std::fs::write(&new, format!("{pid}\n{start}\n"))?;
    std::fs::rename(&new, &file)
}

/// Whether the holder `slot`'s scope file records is running.
pub fn running(runtime_dir: &Path, slot: &Slot) -> bool {
    let Some(holder) = recorded(runtime_dir, slot) else {
        return false;
    };
    let Ok(ran) = capture(ps(&mut std::process::Command::new(PS))) else {
        return false;
    };
    !table::members(&table::parse(&ran.out), &mut BTreeSet::new(), &holder).is_empty()
}

const PS: &str = "/bin/ps";

/// `command`, a `ps`, made to print the whole table in a fixed format, or
/// with the arguments already given.
fn ps(command: &mut std::process::Command) -> &mut std::process::Command {
    if command.get_args().next().is_none() {
        command.args(["-axo", "pid=,ppid=,pgid=,stat=,lstart="]);
    }
    // A start time read in UTC is the same whatever zone the machine moves to.
    command
        .env("LC_ALL", "C")
        .env("TZ", "UTC0")
        .stdin(std::process::Stdio::null())
}

/// What a captured command did: its status, and what it printed to its
/// standard output and its standard error.
struct Captured {
    status: std::process::ExitStatus,
    out: String,
    err: String,
}

/// Runs `command` and gives what it did. What it prints goes to files, not
/// pipes: macOS makes a pipe and marks it close-on-exec in two steps, so a
/// process started from another thread between them keeps the pipe's write
/// end, and reading to the end waits until that process exits, as a holder
/// may not for days. A file is close-on-exec from the moment it is opened,
/// and each is unlinked at once.
fn capture(command: &mut std::process::Command) -> io::Result<Captured> {
    let (mut out, mut err) = (unlinked()?, unlinked()?);
    let status = command
        .stdin(std::process::Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .status()?;
    Ok(Captured {
        status,
        out: read_all(&mut out)?,
        err: read_all(&mut err)?,
    })
}

/// A new file no other process can reach, close-on-exec.
fn unlinked() -> io::Result<std::fs::File> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        "godel-capture-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::temp_dir().join(name);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// All of `file`, from its start.
fn read_all(file: &mut std::fs::File) -> io::Result<String> {
    use std::io::{Read as _, Seek as _};
    file.rewind()?;
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// The holder `slot`'s scope file records, as `(pid, start)`.
fn recorded(runtime_dir: &Path, slot: &Slot) -> Option<BTreeSet<(u32, String)>> {
    let text = std::fs::read_to_string(scope_file(runtime_dir, slot)).ok()?;
    let mut lines = text.lines();
    let pid = lines.next()?.trim().parse().ok()?;
    let start = lines.next()?.trim().to_owned();
    Some(BTreeSet::from([(pid, start)]))
}

/// The process table now.
async fn table() -> Result<Vec<table::Proc>, Failed> {
    let ran = tokio::task::spawn_blocking(|| capture(ps(&mut std::process::Command::new(PS))))
        .await
        .map_err(|e| Failed::because("could not run ps", e))?
        .map_err(|e| Failed::because("could not run ps", e))?;
    if !ran.status.success() {
        return Err(Failed(format!("ps failed: {}", ran.err.trim())));
    }
    Ok(table::parse(&ran.out))
}

/// Sends `signal` to `members`. One already gone is no failure.
async fn signal(signal: &str, members: &BTreeSet<(u32, String)>) -> Result<(), Failed> {
    if members.is_empty() {
        return Ok(());
    }
    tokio::process::Command::new("/bin/kill")
        .arg(format!("-{signal}"))
        .args(members.iter().map(|(pid, _)| pid.to_string()))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|e| Failed::because("could not run kill", e))?;
    Ok(())
}

const POLL: Duration = Duration::from_millis(50);

impl Scope for MacScopes {
    async fn launch(&self, slot: &Slot) -> Result<(), Failed> {
        let config = &self.config;
        let mut child = tokio::process::Command::new(&config.holder_program)
            .args(&config.holder_args)
            .env(HOLDER_ENV, slot.files(&config.runtime_dir))
            .process_group(0)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| Failed::because("could not start the holder", e))?;
        let pid = child.id();
        let pid = pid.ok_or_else(|| Failed("the holder ended as it started".to_owned()))?;
        let (runtime_dir, slot) = (config.runtime_dir.clone(), slot.clone());
        let recorded = tokio::task::spawn_blocking(move || record(&runtime_dir, &slot, pid))
            .await
            .map_err(|e| Failed::because("could not record the holder", e))
            .and_then(|r| r.map_err(|e| Failed::because("could not record the holder", e)));
        if recorded.is_err() {
            // No stop could find it: it goes now, with its group.
            let _ = tokio::process::Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stderr(std::process::Stdio::null())
                .status()
                .await;
        }
        // Reaped only once recorded, so its pid is not reused before.
        tokio::spawn(async move { child.wait().await });
        recorded
    }

    /// Hangs up and terminates the scope's processes, as they are found,
    /// until none is left or the grace period ends; then kills the rest.
    /// A process stays in the scope once found, even once its parent is
    /// gone.
    async fn stop(&self, slot: &Slot) -> Result<(), Failed> {
        let runtime_dir = &self.config.runtime_dir;
        let Some(mut members) = recorded(runtime_dir, slot) else {
            return Ok(());
        };
        let began = Instant::now();
        let mut told = BTreeSet::new();
        let mut groups = BTreeSet::new();
        loop {
            members = table::members(&table().await?, &mut groups, &members);
            if members.is_empty() {
                let _ = std::fs::remove_file(scope_file(runtime_dir, slot));
                return Ok(());
            }
            let elapsed = began.elapsed();
            if elapsed >= 2 * self.config.grace {
                let pids: Vec<String> = members.iter().map(|(p, _)| p.to_string()).collect();
                return Err(Failed(format!(
                    "could not stop {slot}: {} still running",
                    pids.join(", ")
                )));
            }
            if elapsed >= self.config.grace {
                signal("KILL", &members).await?;
            } else {
                let new: BTreeSet<(u32, String)> = members.difference(&told).cloned().collect();
                signal("HUP", &new).await?;
                signal("TERM", &new).await?;
                told.extend(new);
            }
            tokio::time::sleep(POLL).await;
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_capture_never_waits_on_a_process_started_beside_it() {
        // Long-lived processes started from other threads for as long as
        // captures run, paced to stay well under the user's process limit:
        // none of them may keep a capture reading.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let starters: Vec<_> = (0..4)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut started = Vec::new();
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) && started.len() < 250 {
                        started.push(
                            std::process::Command::new("/bin/sleep")
                                .arg("30")
                                .stdin(std::process::Stdio::null())
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .spawn()
                                .unwrap(),
                        );
                        std::thread::sleep(Duration::from_millis(3));
                    }
                    started
                })
            })
            .collect();
        let capturers: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    let mut slowest = Duration::ZERO;
                    for _ in 0..250 {
                        let began = Instant::now();
                        let mut ps = std::process::Command::new(PS);
                        let ran = capture(ps.args(["-o", "pid=", "-p", "1"])).unwrap();
                        assert!(
                            ran.status.success() && ran.out.trim() == "1",
                            "{:?}",
                            ran.out
                        );
                        slowest = slowest.max(began.elapsed());
                    }
                    slowest
                })
            })
            .collect();
        let slowest = capturers.into_iter().map(|c| c.join().unwrap()).max();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for starter in starters {
            for mut child in starter.join().unwrap() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        assert!(slowest.unwrap() < Duration::from_secs(5), "{slowest:?}");
    }

    /// Holders of a runtime directory of their own, each a `/bin/sh` script
    /// that writes the pids it starts to `pids`. Whatever a test leaves
    /// running is killed when it ends, even by a panic.
    struct Fixture {
        dir: tempfile::TempDir,
        slot: Slot,
    }

    impl Fixture {
        fn new() -> Fixture {
            let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
            let slot = Slot::of(dir.path(), &wire::Path::parse("/a").unwrap());
            Fixture { dir, slot }
        }

        fn scopes(&self, script: &str, grace: Duration) -> MacScopes {
            let script = script.replace("PIDS", &self.pids().display().to_string());
            MacScopes::new(MacScopeConfig {
                holder_program: "/bin/sh".into(),
                holder_args: vec!["-c".into(), script.into()],
                runtime_dir: self.dir.path().to_path_buf(),
                grace,
            })
        }

        fn pids(&self) -> PathBuf {
            self.dir.path().join("pids")
        }

        /// The pids the script wrote, once it wrote `n`.
        fn written(&self, n: usize) -> Vec<u32> {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let text = std::fs::read_to_string(self.pids()).unwrap_or_default();
                let pids: Vec<u32> = text
                    .split_whitespace()
                    .map(|p| p.parse().unwrap())
                    .collect();
                if pids.len() >= n {
                    return pids;
                }
                assert!(Instant::now() < deadline, "the script wrote {pids:?}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn holder(&self) -> u32 {
            let text = std::fs::read_to_string(scope_file(self.dir.path(), &self.slot)).unwrap();
            text.lines().next().unwrap().parse().unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::process::Command::new("/usr/bin/pkill")
                .args(["-KILL", "-f", &self.dir.path().display().to_string()])
                .status();
            let text = std::fs::read_to_string(self.pids()).unwrap_or_default();
            let mut pids: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
            if let Ok(text) = std::fs::read_to_string(scope_file(self.dir.path(), &self.slot))
                && let Some(holder) = text.lines().next()
            {
                pids.push(format!("-{holder}"));
            }
            if !pids.is_empty() {
                let _ = std::process::Command::new("/bin/kill")
                    .arg("-KILL")
                    .arg("--")
                    .args(pids)
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
    }

    /// Whether `pid` runs and is not a zombie.
    fn alive(pid: u32) -> bool {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().starts_with('Z')
    }

    const SETSID: &str = "perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV'";

    #[tokio::test]
    async fn launch_records_a_running_holder() {
        let fx = Fixture::new();
        let scopes = fx.scopes("echo $$ > PIDS; exec sleep 1000", workspaces::GRACE);
        scopes.launch(&fx.slot).await.unwrap();
        assert!(scope_file(fx.dir.path(), &fx.slot).exists());
        assert_eq!(fx.written(1), vec![fx.holder()]);
        assert!(running(fx.dir.path(), &fx.slot));
        scopes.stop(&fx.slot).await.unwrap();
        assert!(!running(fx.dir.path(), &fx.slot));
    }

    #[tokio::test]
    async fn stop_kills_the_tree_and_a_setsid_child() {
        let fx = Fixture::new();
        let script = format!("{SETSID} sleep 1000 & echo $! > PIDS; exec sleep 1000");
        let scopes = fx.scopes(&script, workspaces::GRACE);
        scopes.launch(&fx.slot).await.unwrap();
        let child = fx.written(1)[0];
        let holder = fx.holder();
        scopes.stop(&fx.slot).await.unwrap();
        assert!(!alive(holder) && !alive(child), "{holder} {child}");
        assert!(!running(fx.dir.path(), &fx.slot));
    }

    /// As Claude's tool shells: a session of its own, under a parent that
    /// dies on the hang-up, and itself deaf to it.
    #[tokio::test]
    async fn stop_reaches_a_child_whose_parent_dies_first() {
        let fx = Fixture::new();
        let deaf =
            "perl -MPOSIX -e '$SIG{HUP} = $SIG{TERM} = q(IGNORE); POSIX::setsid(); exec @ARGV'";
        let inner = fx.dir.path().join("inner");
        let body = format!("{deaf} sleep 1000 & echo $! > PIDS; exec sleep 1000");
        let body = body.replace("PIDS", &fx.pids().display().to_string());
        std::fs::write(&inner, body).unwrap();
        let script = format!("sh {} & exec sleep 1000", inner.display());
        let scopes = fx.scopes(&script, Duration::from_secs(1));
        scopes.launch(&fx.slot).await.unwrap();
        let grandchild = fx.written(1)[0];
        scopes.stop(&fx.slot).await.unwrap();
        assert!(!alive(grandchild), "{grandchild} outlived its scope");
    }

    #[tokio::test]
    async fn stop_kills_a_same_group_orphan() {
        let fx = Fixture::new();
        let script = "(nohup sleep 1000 >/dev/null 2>&1 & echo $! > PIDS); exec sleep 1000";
        let scopes = fx.scopes(script, workspaces::GRACE);
        scopes.launch(&fx.slot).await.unwrap();
        let orphan = fx.written(1)[0];
        scopes.stop(&fx.slot).await.unwrap();
        assert!(!alive(orphan), "{orphan} outlived its scope");
    }

    #[tokio::test]
    async fn stop_waits_out_a_term_ignorer() {
        let fx = Fixture::new();
        let script = "trap '' HUP TERM; echo $$ > PIDS; while :; do sleep 0.1; done";
        let scopes = fx.scopes(script, Duration::from_secs(1));
        scopes.launch(&fx.slot).await.unwrap();
        let holder = fx.written(1)[0];
        let began = Instant::now();
        scopes.stop(&fx.slot).await.unwrap();
        assert!(
            began.elapsed() >= Duration::from_secs(1),
            "{:?}",
            began.elapsed()
        );
        assert!(!alive(holder));
    }

    #[tokio::test]
    async fn stop_spares_a_reused_pid() {
        let fx = Fixture::new();
        let mut stranger = std::process::Command::new("sleep")
            .arg("1000")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::fs::create_dir_all(Slot::dir(fx.dir.path())).unwrap();
        let file = scope_file(fx.dir.path(), &fx.slot);
        std::fs::write(
            &file,
            format!("{}\nMon Jan  1 00:00:00 2001\n", stranger.id()),
        )
        .unwrap();
        let scopes = fx.scopes("exec sleep 1000", workspaces::GRACE);
        assert!(!running(fx.dir.path(), &fx.slot));
        scopes.stop(&fx.slot).await.unwrap();
        let lives = alive(stranger.id());
        stranger.kill().unwrap();
        stranger.wait().unwrap();
        assert!(lives, "stop signalled a process not of its scope");
    }

    /// The start time is read the same in every time zone, so a holder is
    /// still the one recorded after the zone changes. Fails without the
    /// fix only where the local zone is not UTC.
    #[tokio::test]
    async fn start_times_are_utc() {
        let fx = Fixture::new();
        let scopes = fx.scopes("exec sleep 1000", workspaces::GRACE);
        scopes.launch(&fx.slot).await.unwrap();
        let text = std::fs::read_to_string(scope_file(fx.dir.path(), &fx.slot)).unwrap();
        let utc = std::process::Command::new(PS)
            .args(["-o", "lstart=", "-p", &fx.holder().to_string()])
            .env("TZ", "UTC0")
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let utc = String::from_utf8_lossy(&utc.stdout).trim().to_owned();
        assert_eq!(text.lines().nth(1), Some(utc.as_str()));
        scopes.stop(&fx.slot).await.unwrap();
    }

    /// A holder that could not be recorded would be out of every stop's
    /// reach, so its launch fails with it gone.
    #[tokio::test]
    async fn a_holder_not_recorded_is_killed() {
        let fx = Fixture::new();
        std::fs::write(Slot::dir(fx.dir.path()), "not a directory").unwrap();
        let mark = fx.dir.path().display().to_string();
        let scopes = fx.scopes(
            &format!("exec perl -e 'sleep 1000' {mark}"),
            workspaces::GRACE,
        );
        assert!(scopes.launch(&fx.slot).await.is_err());
        let deadline = Instant::now() + Duration::from_secs(5);
        while marked(&mark) {
            assert!(Instant::now() < deadline, "an unrecorded holder still runs");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Whether a process names `mark` in its arguments.
    fn marked(mark: &str) -> bool {
        std::process::Command::new("/usr/bin/pgrep")
            .args(["-f", mark])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    #[tokio::test]
    async fn stop_of_a_slot_never_launched_is_ok() {
        let fx = Fixture::new();
        let scopes = fx.scopes("exec sleep 1000", workspaces::GRACE);
        scopes.stop(&fx.slot).await.unwrap();
    }
}
