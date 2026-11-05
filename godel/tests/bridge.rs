//! `godel bridge`: the real binary against a real daemon, with a stand-in for
//! the agent CLI.

#![allow(clippy::unwrap_used)]

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(20);
const SESSION: &str = "/notes";

struct Home {
    dir: tempfile::TempDir,
    daemon: Option<Child>,
}

impl Home {
    fn new() -> Home {
        // In `/tmp`, so a holder's socket path fits.
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let run = dir.path().join("run");
        std::fs::create_dir(&run).unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        // systemd-run and systemctl find the user's manager through these.
        #[cfg(target_os = "linux")]
        {
            let real = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
            for name in ["bus", "systemd"] {
                std::os::unix::fs::symlink(real.join(name), run.join(name)).unwrap();
            }
        }
        Home { dir, daemon: None }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_godel"));
        command
            .env("XDG_RUNTIME_DIR", self.dir.path().join("run"))
            .env("HOME", self.dir.path().join("home"))
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("GODEL_PATH")
            .stdin(Stdio::null());
        command
    }

    fn godel(&self, words: &[&str]) -> Output {
        self.command().args(words).output().unwrap()
    }

    fn start(&mut self) {
        let daemon = self.command().arg("daemon").spawn().unwrap();
        self.daemon = Some(daemon);
        let deadline = Instant::now() + WAIT;
        while !self.godel(&["hub", "latest", "/none"]).status.success()
            && !String::from_utf8_lossy(&self.godel(&["hub", "latest", "/none"]).stderr)
                .contains("never declared")
        {
            assert!(Instant::now() < deadline, "the daemon never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs `verb` as the session, or outside one, with `input` on stdin.
    fn verb(&self, session: Option<&str>, verb: &str, input: &Value) -> Output {
        let mut command = self.command();
        command
            .args(["bridge", verb])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(session) = session {
            command.env("GODEL_PATH", session);
        }
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.to_string().as_bytes()).unwrap();
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    fn moment(&self, event: &str) -> Output {
        let input = json!({"hook_event_name": event, "source": "startup", "tool_name": "Bash"});
        let output = self.verb(Some(SESSION), "hook", &input);
        assert!(output.status.success(), "{output:?}");
        output
    }

    /// The value of the session's topic `name`, as the user reads it.
    fn latest(&self, name: &str) -> Value {
        let output = self.godel(&["hub", "latest", &format!("{SESSION}/{name}"), "--json"]);
        assert!(output.status.success(), "{output:?}");
        let entry: Value = serde_json::from_slice(&output.stdout).unwrap();
        entry["value"].clone()
    }

    /// Makes a call as the session.
    fn as_session(&self, words: &[&str]) {
        let output = self
            .command()
            .env("GODEL_PATH", SESSION)
            .args(words)
            .output()
            .unwrap();
        assert!(output.status.success(), "{words:?}: {output:?}");
    }

    /// Declares and publishes the memory `name`.
    fn remember(&self, name: &str, value: &Value) {
        let topic = format!("{SESSION}/memory/{name}");
        let schema = json!({"kind": "State", "shape": {"type": "object"}}).to_string();
        self.as_session(&["hub", "declare", &topic, &schema]);
        self.as_session(&["hub", "publish", &topic, &value.to_string()]);
    }

    /// A stand-in `claude` that records its arguments and environment.
    fn agent(&self) -> PathBuf {
        let bin = self.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("claude");
        let out = self.dir.path().display();
        let body = format!(
            "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done > {out}/args\n\
             echo \"${{CLAUDE_CODE_DISABLE_AUTO_MEMORY:-on}}\" > {out}/memory\n"
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    fn claude(&self, bin: &Path, session: Option<&str>) -> Output {
        let mut command = self.command();
        command
            .args(["bridge", "claude", "--model", "x"])
            .env("PATH", bin);
        if let Some(session) = session {
            command.env("GODEL_PATH", session);
        }
        command.output().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn moments_reach_the_real_hub() {
    let mut home = Home::new();
    home.start();
    let told = home.moment("SessionStart");
    assert!(text(&told).contains("/notes/report"), "{told:?}");
    assert_eq!(home.latest("status"), json!({"state": "idle"}));

    home.moment("UserPromptSubmit");
    home.moment("PermissionRequest");
    assert_eq!(
        home.latest("status"),
        json!({"state": "waiting", "waiting_on": "Bash", "worked": false})
    );
    home.moment("PostToolUse");
    home.moment("Stop");
    assert_eq!(
        home.latest("status"),
        json!({"state": "done", "report": "missing"})
    );

    home.moment("UserPromptSubmit");
    home.moment("PostToolUse");
    let report = json!({"summary": "s", "produced": "p", "checks": "c", "needs_you": ""});
    home.as_session(&["hub", "publish", "/notes/report", &report.to_string()]);
    home.moment("PostToolUse");
    home.moment("Stop");
    assert_eq!(
        home.latest("status"),
        json!({"state": "done", "report": "ok"})
    );
    home.moment("SessionEnd");
    assert_eq!(home.latest("status"), json!({"state": "ended"}));
}

#[test]
fn a_new_start_tells_what_the_hub_kept() {
    let mut home = Home::new();
    home.start();
    home.moment("SessionStart");
    home.remember("colour", &json!({"title": "colour", "text": "teal"}));
    home.remember("animal", &json!({"title": "animal", "text": "otter"}));
    home.as_session(&[
        "hub",
        "publish",
        "/notes/memory/animal",
        r#"{"deleted":true}"#,
    ]);
    let tasks = json!({"tasks": [{"title": "merge", "state": "todo"}]});
    home.as_session(&["hub", "publish", "/notes/tasks", &tasks.to_string()]);

    let told = text(&home.moment("SessionStart"));
    assert!(told.contains("teal"), "{told}");
    assert!(told.contains("merge"), "{told}");
    assert!(!told.contains("otter"), "{told}");
}

#[test]
fn the_status_line_publishes_usage() {
    let mut home = Home::new();
    home.start();
    home.moment("SessionStart");
    let input = json!({
        "cost": {"total_cost_usd": 0.25},
        "context_window": {"used_percentage": 5},
    });
    let line = home.verb(Some(SESSION), "line", &input);
    assert!(text(&line).contains("/notes · context 5%"), "{line:?}");
    assert_eq!(home.latest("usage")["cost_usd"], json!(0.25));
}

#[test]
fn no_godel_path_publishes_nothing() {
    let mut home = Home::new();
    home.start();
    let input = json!({"hook_event_name": "SessionStart", "source": "startup"});
    let output = home.verb(None, "hook", &input);
    assert!(output.status.success());
    assert!(output.stdout.is_empty(), "{output:?}");
    let refused = home.godel(&["hub", "latest", "/status"]);
    assert!(!refused.status.success(), "{refused:?}");
}

#[test]
fn a_failed_call_still_exits_zero() {
    let home = Home::new();
    let began = Instant::now();
    let told = home.moment("SessionStart");
    assert!(text(&told).contains("/notes/report"), "{told:?}");
    home.moment("Stop");
    assert!(began.elapsed() < Duration::from_secs(5));
    let line = home.verb(Some(SESSION), "line", &json!({}));
    assert!(line.status.success());
}

#[test]
fn claude_execs_the_agent() {
    let home = Home::new();
    let bin = home.agent();
    let inside = home.claude(&bin, Some(SESSION));
    assert!(inside.status.success(), "{inside:?}");
    let args = home.read("args");
    let args: Vec<_> = args.lines().collect();
    assert_eq!(args[0], "--settings");
    let settings: Value = serde_json::from_str(args[1]).unwrap();
    let hook = settings["hooks"]["Stop"][0]["hooks"][0]["command"].as_str();
    assert!(
        hook.is_some_and(|c| c.ends_with(" bridge hook")),
        "{hook:?}"
    );
    assert_eq!(args[2..], ["--model", "x"]);

    let outside = home.claude(&bin, None);
    assert!(outside.status.success(), "{outside:?}");
    assert_eq!(home.read("args"), "--model\nx\n");
    assert_eq!(home.read("memory"), "on\n");
}

#[test]
fn claude_runs_without_auto_memory() {
    let home = Home::new();
    let bin = home.agent();
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.read("memory"), "1\n");
}

#[test]
fn a_missing_claude_exits_127() {
    let home = Home::new();
    let empty = home.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let output = home.claude(&empty, Some(SESSION));
    assert_eq!(output.status.code(), Some(127), "{output:?}");
}
