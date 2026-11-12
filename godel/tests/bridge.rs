//! `godel bridge`: the real binary against a real daemon, with a stand-in for
//! the agent CLI.

#![allow(clippy::unwrap_used)]

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(20);
/// The exit code of a call that found no daemon to reach.
const NO_DAEMON: i32 = 3;
/// More than a pipe holds at its default size, as `Command` makes them, so
/// a write of it ends only once it is read.
const PIPE_FILL: usize = 1 << 20;
const SESSION: &str = "/notes";
const C1: &str = "0c72da8c-b336-4d38-9d45-ecde1d4decd9";
const C2: &str = "327b94c6-121f-4f79-bf09-7122a237c2e2";
/// What a transcript's first records look like, its first message last.
const MESSAGE: &str = "{\"type\":\"permission-mode\"}\n{\"type\":\"user\",\"message\":{}}\n";

struct Home {
    dir: tempfile::TempDir,
    daemon: Option<Child>,
    /// A project the test made, ended when the test ends.
    made: Option<String>,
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
        Home {
            dir,
            daemon: None,
            made: None,
        }
    }

    fn command(&self) -> Command {
        self.environment(Command::new(env!("CARGO_BIN_EXE_godel")))
    }

    /// `command` in the test's own environment, outside any session.
    fn environment(&self, mut command: Command) -> Command {
        command
            .env("XDG_RUNTIME_DIR", self.dir.path().join("run"))
            .env("HOME", self.dir.path().join("home"))
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("GODEL_PATH")
            // A test run from inside a godel session inherits it.
            .env_remove("CLAUDE_CODE_DISABLE_AUTO_MEMORY")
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
            self.still_running();
            assert!(Instant::now() < deadline, "the daemon never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Workspaces listens only once it has opened, after the hub: a call
        // to it in between finds no daemon. Any answer, even a refusal of
        // this rename of nothing, says it listens.
        while self
            .godel(&["workspaces", "rename", "/none", "x"])
            .status
            .code()
            == Some(NO_DAEMON)
        {
            self.still_running();
            assert!(Instant::now() < deadline, "workspaces never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Fails the test if the daemon has exited.
    fn still_running(&mut self) {
        if let Some(daemon) = &mut self.daemon
            && let Ok(Some(status)) = daemon.try_wait()
        {
            panic!("the daemon exited, {status}");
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
        let output = self.verb(Some(SESSION), "hook", &moment_of(event));
        assert!(output.status.success(), "{output:?}");
        output
    }

    /// Runs the moment `event` as the session, and how long the hook took
    /// once it was reading its input. The input leads with more blank space
    /// than a pipe holds, so writing it ends only once the hook reads it: the
    /// hook's launch, which a loaded machine stretches, is over before the
    /// time starts.
    fn timed_moment(&self, event: &str) -> (Output, Duration) {
        let mut child = self
            .command()
            .args(["bridge", "hook"])
            .env("GODEL_PATH", SESSION)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&[b' '; PIPE_FILL]).unwrap();
        stdin
            .write_all(moment_of(event).to_string().as_bytes())
            .unwrap();
        drop(stdin);
        let began = Instant::now();
        let output = child.wait_with_output().unwrap();
        let took = began.elapsed();
        assert!(output.status.success(), "{output:?}");
        (output, took)
    }

    /// Sends `event` as the session, in the conversation `id` kept in
    /// `transcript`.
    fn in_conversation(&self, event: &str, id: &str, transcript: &Path) {
        let input = json!({
            "hook_event_name": event,
            "source": "startup",
            "session_id": id,
            "transcript_path": transcript,
        });
        let output = self.verb(Some(SESSION), "hook", &input);
        assert!(output.status.success(), "{output:?}");
    }

    /// A transcript the agent keeps, at `name`, holding a message.
    fn transcript(&self, name: &str) -> PathBuf {
        self.transcript_of(name, MESSAGE)
    }

    /// A transcript the agent keeps, at `name`, holding `records`.
    fn transcript_of(&self, name: &str, records: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, records).unwrap();
        path
    }

    /// The arguments the stand-in agent was given after the settings.
    fn given(&self) -> Vec<String> {
        let args = self.read("args");
        let args: Vec<String> = args.lines().map(str::to_owned).collect();
        assert_eq!(args[0], "--settings");
        args[2..].to_vec()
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
        self.agent_named("claude")
    }

    /// A stand-in agent CLI called `name` that records its arguments and
    /// environment.
    fn agent_named(&self, name: &str) -> PathBuf {
        let bin = self.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join(name);
        let out = self.dir.path().display();
        // `printf`, as `sh`'s `echo` may read a backslash as an escape.
        let body = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > {out}/args\n\
             echo \"${{CLAUDE_CODE_DISABLE_AUTO_MEMORY:-on}}\" > {out}/memory\n"
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // On macOS a new file's first run waits for the system to scan it,
        // behind every other new file on a loaded machine. Run once here, so
        // a test that times a start never times the scan. On Linux a child
        // another test forks while the script is open for writing holds it
        // open until that child execs, and a run before then finds it busy.
        let deadline = Instant::now() + WAIT;
        let ran = loop {
            match Command::new(&script).stdin(Stdio::null()).status() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    assert!(Instant::now() < deadline, "the stand-in stayed busy");
                    std::thread::sleep(Duration::from_millis(10));
                }
                ran => break ran.unwrap(),
            }
        };
        assert!(ran.success());
        for name in ["args", "memory"] {
            std::fs::remove_file(self.dir.path().join(name)).unwrap();
        }
        bin
    }

    /// Makes the project `label`, as the user, and gives its path.
    fn make(&mut self, label: &str) -> String {
        let folder = self.dir.path().join(label);
        let folder = folder.to_str().unwrap();
        let made = self.godel(&["workspaces", "make", label, folder, "--json"]);
        assert!(made.status.success(), "{made:?}");
        let project: Value = serde_json::from_slice(&made.stdout).unwrap();
        let path = project["path"].as_str().unwrap().to_owned();
        self.made = Some(path.clone());
        path
    }

    /// Starts a session labelled `label` in `project`, and gives its path.
    fn start_session(&self, project: &str, label: &str) -> String {
        let command = json!({"argv": ["sleep", "600"], "env": []}).to_string();
        let words = [
            "workspaces",
            "start",
            project,
            label,
            &command,
            r#""Session""#,
            "--json",
        ];
        let started = self.godel(&words);
        assert!(started.status.success(), "{started:?}");
        let process: Value = serde_json::from_slice(&started.stdout).unwrap();
        process["path"].as_str().unwrap().to_owned()
    }

    /// What the hook prints for `input`, as `session`.
    fn hook_as(&self, session: &str, input: &Value) -> String {
        let output = self.verb(Some(session), "hook", input);
        assert!(output.status.success(), "{output:?}");
        text(&output)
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

    /// The `SessionStart` hook's command and the status line's, as
    /// `bridge claude` wrote them into the settings it gave the agent.
    fn written(&self) -> (String, String) {
        let args = self.read("args");
        let args: Vec<_> = args.lines().collect();
        assert_eq!(args[0], "--settings");
        let settings: Value = serde_json::from_str(args[1]).unwrap();
        let command = |value: &Value| value.as_str().unwrap().to_owned();
        (
            command(&settings["hooks"]["SessionStart"][0]["hooks"][0]["command"]),
            command(&settings["statusLine"]["command"]),
        )
    }

    /// Runs `line` as the harness runs a hook's command, with `sh -c`, and
    /// `input` on stdin. Its environment is the test's, as a background job's
    /// is the user's terminal's, holding `inherited` as `GODEL_PATH`, or none.
    fn shell(&self, line: &str, inherited: Option<&str>, input: &Value) -> Output {
        let mut command = self.environment(Command::new("sh"));
        command
            .args(["-c", line])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(inherited) = inherited {
            command.env("GODEL_PATH", inherited);
        }
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.to_string().as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        output
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // A failed test must leave no holder in the user's real slice.
        if let (Some(_), Some(made)) = (&self.daemon, &self.made) {
            let _ = self.command().args(["workspaces", "end", made]).output();
        }
        if let Some(daemon) = &mut self.daemon {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

/// What the harness gives the hook at the moment `event`.
fn moment_of(event: &str) -> Value {
    json!({"hook_event_name": event, "source": "startup", "tool_name": "Bash"})
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn moments_reach_the_real_hub() {
    let mut home = Home::new();
    home.start();
    let told = home.moment("SessionStart");
    assert!(
        text(&told).contains("You run in godel as /notes."),
        "{told:?}"
    );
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

/// The title a hook's output sets, and what it tells the agent.
fn titled(printed: &str) -> (Value, Value) {
    let output: Value = serde_json::from_str(printed).unwrap();
    let specific = &output["hookSpecificOutput"];
    (
        specific["sessionTitle"].clone(),
        specific["additionalContext"].clone(),
    )
}

#[test]
fn a_session_is_named_after_its_label_and_a_rename_reaches_it() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");

    let start = json!({"hook_event_name": "SessionStart", "source": "startup"});
    let (title, told) = titled(&home.hook_as(&session, &start));
    assert_eq!(title, json!("notes/scribe"));
    let told = told.as_str().unwrap();
    assert!(
        told.contains(&format!("as notes/scribe ({session}).")),
        "{told}"
    );

    let shown = json!({"hook_event_name": "UserPromptSubmit", "session_title": "notes/scribe"});
    assert_eq!(home.hook_as(&session, &shown), "");

    let renamed = home.godel(&["workspaces", "rename", &session, "editor"]);
    assert!(renamed.status.success(), "{renamed:?}");
    let (title, told) = titled(&home.hook_as(&session, &shown));
    assert_eq!(title, json!("notes/editor"));
    assert_eq!(told, Value::Null);
}

/// A socket that takes every connection and answers none, so each call on
/// it waits out its deadline; it notes when the first connection came.
struct Silent(Arc<Mutex<Option<Instant>>>);

impl Silent {
    fn bind(path: &Path) -> Silent {
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        let first = Arc::new(Mutex::new(None));
        let noted = first.clone();
        std::thread::spawn(move || {
            // Held, not dropped: a closed connection would answer at once.
            let mut held = Vec::new();
            for connection in listener.incoming() {
                let Ok(connection) = connection else { continue };
                noted.lock().unwrap().get_or_insert_with(Instant::now);
                held.push(connection);
            }
        });
        Silent(first)
    }

    fn first(&self) -> Option<Instant> {
        *self.0.lock().unwrap()
    }
}

#[test]
fn a_hung_hub_and_workspaces_hold_up_a_start_once() {
    let home = Home::new();
    let sockets = home.dir.path().join("run").join("godel");
    std::fs::create_dir_all(&sockets).unwrap();
    let hub_socket = Silent::bind(&sockets.join("hub.sock"));
    let workspaces_socket = Silent::bind(&sockets.join("workspaces.sock"));
    let began = Instant::now();
    let start = json!({"hook_event_name": "SessionStart", "source": "startup"});
    let told = home.hook_as(SESSION, &start);
    let ended = Instant::now();
    assert!(told.contains("You run in godel as /notes."), "{told}");
    let (hub, workspaces) = (
        bridge_topics_hub::DEADLINE,
        bridge_names_workspaces::DEADLINE,
    );
    // The start waited out a deadline.
    let took = ended - began;
    assert!(took >= hub.max(workspaces), "{took:?}");
    // And not one after the other, timed from the first call: the hook's
    // launch, which a loaded machine stretches, starts neither deadline.
    let called = |socket: &Silent, name| {
        socket
            .first()
            .unwrap_or_else(|| panic!("{name} was not called"))
    };
    let first = called(&hub_socket, "the hub").min(called(&workspaces_socket, "workspaces"));
    let held = ended - first;
    let margin = hub.min(workspaces) / 4;
    assert!(
        held < hub + workspaces - margin,
        "{held:?} from the first call, {took:?} in all"
    );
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
fn a_backgrounded_session_still_acts_as_itself() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    let (hook, status_line) = home.written();

    // A background job keeps the settings, but not the session's environment.
    let start = json!({"hook_event_name": "SessionStart", "source": "startup"});
    let told = home.shell(&hook, None, &start);
    assert!(
        text(&told).contains("You run in godel as /notes."),
        "{told:?}"
    );
    assert_eq!(home.latest("status"), json!({"state": "idle"}));

    let usage = json!({"cost": {"total_cost_usd": 0.5}});
    let line = home.shell(&status_line, None, &usage);
    assert!(text(&line).starts_with("/notes"), "{line:?}");
    assert_eq!(home.latest("usage")["cost_usd"], json!(0.5));
}

#[test]
fn a_hook_calls_as_the_session_its_settings_name() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    // A path the shell would split, expand, substitute or end a quote at, if
    // unquoted.
    let session = "/it's a $HOME/`x`\n\\";
    assert!(home.claude(&bin, Some(session)).status.success());
    let (hook, status_line) = home.written();

    // The environment names another session, as the agent's daemon would
    // if a session started it; the settings' own path wins.
    let start = json!({"hook_event_name": "SessionStart", "source": "startup"});
    home.shell(&hook, Some(SESSION), &start);
    let usage = json!({"cost": {"total_cost_usd": 0.5}});
    home.shell(&status_line, Some(SESSION), &usage);
    let latest = |name: &str| {
        let topic = format!("{session}/{name}");
        let read = home.godel(&["hub", "latest", &topic, "--json"]);
        assert!(read.status.success(), "{read:?}");
        let entry: Value = serde_json::from_slice(&read.stdout).unwrap();
        entry["value"].clone()
    };
    assert_eq!(latest("status"), json!({"state": "idle"}));
    assert_eq!(latest("usage")["cost_usd"], json!(0.5));
    for name in ["status", "usage"] {
        let other = home.godel(&["hub", "latest", &format!("{SESSION}/{name}")]);
        assert!(!other.status.success(), "{other:?}");
    }
}

#[test]
fn a_backgrounded_session_is_still_named() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    assert!(home.claude(&bin, Some(&session)).status.success());
    let (hook, _) = home.written();

    let start = json!({"hook_event_name": "SessionStart", "source": "startup"});
    let (title, _) = titled(&text(&home.shell(&hook, None, &start)));
    assert_eq!(title, json!("notes/scribe"));
}

#[test]
fn a_failed_call_still_exits_zero() {
    let home = Home::new();
    let (told, started) = home.timed_moment("SessionStart");
    assert!(
        text(&told).contains("You run in godel as /notes."),
        "{told:?}"
    );
    let (_, stopped) = home.timed_moment("Stop");
    // With no daemon each call fails at once: neither waits out a deadline.
    let deadline = bridge_topics_hub::DEADLINE.min(bridge_names_workspaces::DEADLINE);
    for took in [started, stopped] {
        assert!(took < deadline, "{took:?}");
    }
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

#[test]
fn a_reopened_session_resumes_its_conversation() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let first = home.transcript("first.jsonl");
    home.in_conversation("SessionStart", C1, &first);
    assert_eq!(
        home.latest("conversation"),
        json!({"id": C1, "transcript": first, "resuming": false})
    );
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--resume", C1, "--model", "x"]);

    // A clear, or a session whose start was not kept, is kept at its next
    // message.
    let second = home.transcript("second.jsonl");
    home.in_conversation("UserPromptSubmit", C2, &second);
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--resume", C2, "--model", "x"]);
}

#[test]
fn a_resume_that_never_started_is_not_tried_again() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let transcript = home.transcript("c1.jsonl");
    home.in_conversation("SessionStart", C1, &transcript);
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--resume", C1, "--model", "x"]);
    assert_eq!(home.latest("conversation")["resuming"], json!(true));

    // The stand-in fired no moment, as an agent that refused the id would not.
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--model", "x"]);

    // A resume that starts keeps the conversation again.
    home.in_conversation("SessionStart", C1, &transcript);
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--resume", C1, "--model", "x"]);
}

#[test]
fn a_transcript_with_no_message_starts_fresh() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let records = "{\"type\":\"permission-mode\"}\n{\"type\":\"file-history-snapshot\"}\n";
    let empty = home.transcript_of("empty.jsonl", records);
    home.in_conversation("SessionStart", C1, &empty);
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--model", "x"]);
}

#[test]
fn a_lost_transcript_starts_fresh() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let gone = home.dir.path().join("gone.jsonl");
    home.in_conversation("SessionStart", C1, &gone);
    assert_eq!(home.latest("conversation")["id"], json!(C1));
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--model", "x"]);
}

#[test]
fn a_new_session_starts_fresh() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--model", "x"]);
}

#[test]
fn a_transcript_that_is_no_file_starts_fresh_at_once() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let pipe = home.dir.path().join("pipe.jsonl");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    home.in_conversation("SessionStart", C1, &pipe);
    assert_eq!(home.latest("conversation")["transcript"], json!(pipe));
    let mut command = home.command();
    command
        .args(["bridge", "claude", "--model", "x"])
        .env("PATH", &bin)
        .env("GODEL_PATH", SESSION);
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("a pipe as the transcript held up the start");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(home.given(), ["--model", "x"]);
}

/// `godel guide`, run as `session`, or outside any session.
fn guide(home: &Home, session: Option<&str>) -> Output {
    let mut command = home.command();
    command.arg("guide");
    if let Some(session) = session {
        command.env("GODEL_PATH", session);
    }
    command.output().unwrap()
}

#[test]
fn godel_guide_works_inside_a_session() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let scribe = home.start_session(&project, "scribe");
    let editor = home.start_session(&project, "editor");
    let start = json!({"hook_event_name": "SessionStart", "source": "startup"});
    home.hook_as(&editor, &start);
    // A session in another project is out of reach, and never listed.
    let other = home.godel(&["workspaces", "make", "other", "/tmp", "--json"]);
    let other: Value = serde_json::from_slice(&other.stdout).unwrap();
    let other = other["path"].as_str().unwrap().to_owned();
    let stranger = home.start_session(&other, "stranger");

    let output = guide(&home, Some(&scribe));
    let _ = home.godel(&["workspaces", "end", &other]);
    assert!(output.status.success(), "{output:?}");
    let page = text(&output);
    assert!(page.lines().count() <= 40, "{page}");
    let line = |needle: &str| {
        page.lines()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("no {needle:?} in:\n{page}"))
            .to_owned()
    };
    assert!(line("  project ").contains("notes"), "{page}");
    assert!(line("  you ").contains("scribe"), "{page}");
    assert!(line("  you ").contains(&scribe), "{page}");
    let nearby = line("editor");
    assert!(
        nearby.contains(&editor) && nearby.contains("idle"),
        "{page}"
    );
    let report = format!("godel hub publish {scribe}/report '");
    assert!(page.contains(&report), "{page}");
    assert!(!page.contains("stranger"), "{page}");
    assert!(!page.contains(&stranger), "{page}");
}

#[test]
fn godel_guide_outside_a_session_says_so() {
    let home = Home::new();
    let output = guide(&home, None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("inside a godel session"), "{said}");
    // The user, at `/`, is in no session either.
    let user = guide(&home, Some("/"));
    assert_eq!(user.status.code(), Some(1), "{user:?}");
    assert!(user.stdout.is_empty(), "{user:?}");
    let bad = guide(&home, Some("not a path"));
    assert_eq!(bad.status.code(), Some(64), "{bad:?}");
}

#[test]
fn godel_guide_without_a_daemon_still_teaches() {
    let home = Home::new();
    let output = guide(&home, Some(SESSION));
    assert!(output.status.success(), "{output:?}");
    let page = text(&output);
    assert!(page.contains("godel hub publish /notes/report '"), "{page}");
}

#[test]
fn godel_help_names_the_guide() {
    let home = Home::new();
    let help = text(&home.godel(&["--help"]));
    assert!(help.contains("godel guide"), "{help}");
    // The bridge's verbs are its harness's.
    assert!(!help.contains("godel bridge"), "{help}");
}

/// An opencode session id, opencode's own shape.
const OWNED: &str = "ses_0123456789abcdefghijklmn";

impl Home {
    /// A stand-in `opencode` that records its arguments and the bridge's
    /// environment.
    fn opencode_agent(&self) -> PathBuf {
        let bin = self.dir.path().join("openbin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("opencode");
        let out = self.dir.path().display();
        let body = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > {out}/args\n\
             printf '%s' \"${{OPENCODE_CLI_CONFIG_CONTENT:-}}\" > {out}/config\n\
             printf '%s' \"${{GODEL_OPENCODE_SESSION:-}}\" > {out}/session\n"
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let deadline = Instant::now() + WAIT;
        let ran = loop {
            match Command::new(&script).stdin(Stdio::null()).status() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    assert!(Instant::now() < deadline, "the stand-in stayed busy");
                    std::thread::sleep(Duration::from_millis(10));
                }
                ran => break ran.unwrap(),
            }
        };
        assert!(ran.success());
        for name in ["args", "config", "session"] {
            std::fs::remove_file(self.dir.path().join(name)).unwrap();
        }
        bin
    }

    /// Runs `bridge opencode` with `bin` on `PATH`.
    fn opencode(&self, bin: &Path, session: Option<&str>, args: &[&str]) -> Output {
        let mut command = self.command();
        command
            .args(["bridge", "opencode"])
            .args(args)
            .env("PATH", bin);
        if let Some(session) = session {
            command.env("GODEL_PATH", session);
        }
        command.output().unwrap()
    }

    /// Keeps `id` as the session's conversation, as an opencode start would.
    fn conversation(&self, id: &str) {
        let topic = format!("{SESSION}/conversation");
        let schema = json!({"kind": "State", "shape": {"type": "object"}}).to_string();
        self.as_session(&["hub", "declare", &topic, &schema]);
        self.as_session(&[
            "hub",
            "publish",
            &topic,
            &json!({"session": id}).to_string(),
        ]);
    }
}

#[test]
fn opencode_execs_the_agent() {
    let mut home = Home::new();
    home.start();
    let bin = home.opencode_agent();
    assert!(
        home.opencode(&bin, Some(SESSION), &["--model", "x"])
            .status
            .success()
    );
    let args: Vec<String> = home.read("args").lines().map(str::to_owned).collect();
    assert_eq!(args[0], "--standalone");
    assert_eq!(args[1], "--session");
    assert!(args[2].starts_with("ses_"), "{args:?}");
    assert_eq!(&args[3..], ["--model", "x"]);
    assert_eq!(home.read("session"), args[2]);
}

#[test]
fn a_missing_opencode_exits_127() {
    let home = Home::new();
    let empty = home.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert_eq!(
        home.opencode(&empty, Some(SESSION), &[]).status.code(),
        Some(127)
    );
}

#[test]
fn opencode_runs_without_godel() {
    let home = Home::new();
    assert!(
        home.opencode(&home.opencode_agent(), None, &[])
            .status
            .success()
    );
    assert_eq!(home.read("config"), "");
    assert_eq!(home.read("session"), "");
}

#[test]
fn the_plugin_lands_in_the_runtime_dir() {
    let mut home = Home::new();
    home.start();
    assert!(
        home.opencode(&home.opencode_agent(), Some(SESSION), &[])
            .status
            .success()
    );
    let config: Value = serde_json::from_str(&home.read("config")).unwrap();
    let dir = PathBuf::from(config["plugins"][0].as_str().unwrap());
    assert!(
        dir.starts_with(home.dir.path().join("run")),
        "{}",
        dir.display()
    );
    let package: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap()).unwrap();
    assert_eq!(package["exports"]["./tui"], "./tui.js");
    assert!(
        std::fs::read_to_string(dir.join("tui.js"))
            .unwrap()
            .contains("GODEL_OPENCODE_SESSION")
    );
}

#[test]
fn opencode_resumes_its_session() {
    let mut home = Home::new();
    home.start();
    home.conversation(OWNED);
    assert!(
        home.opencode(&home.opencode_agent(), Some(SESSION), &[])
            .status
            .success()
    );
    assert_eq!(home.read("session"), OWNED);
    assert_eq!(
        home.read("args").lines().collect::<Vec<_>>(),
        ["--standalone", "--session", OWNED]
    );
}

#[test]
fn a_conversation_the_args_name_wins() {
    let mut home = Home::new();
    home.start();
    home.conversation(OWNED);
    assert!(
        home.opencode(&home.opencode_agent(), Some(SESSION), &["-c"])
            .status
            .success()
    );
    assert_eq!(
        home.read("args").lines().collect::<Vec<_>>(),
        ["--standalone", "-c"]
    );
    assert_eq!(home.read("session"), "");
}

#[test]
fn opencode_line_publishes_its_usage() {
    let mut home = Home::new();
    home.start();
    home.moment("SessionStart");
    let usage = json!({"agent": "opencode", "cost_usd": 0.25, "context_pct": 40.0});
    let shown = home.verb(Some(SESSION), "line", &usage);
    assert!(shown.status.success(), "{shown:?}");
    assert!(text(&shown).starts_with("/notes"), "{shown:?}");
    assert_eq!(home.latest("usage")["cost_usd"], json!(0.25));
    assert_eq!(home.latest("usage")["context_pct"], json!(40.0));
}

#[test]
fn a_run_that_owns_no_id_inherits_none() {
    let mut home = Home::new();
    home.start();
    let bin = home.opencode_agent();
    let output = home
        .command()
        .args(["bridge", "opencode", "-c"])
        .env("PATH", &bin)
        .env("GODEL_PATH", SESSION)
        .env("OPENCODE_CLI_CONFIG_CONTENT", "outer")
        .env("GODEL_OPENCODE_SESSION", "ses_outer")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(home.read("config"), "");
    assert_eq!(home.read("session"), "");
}

/// What a pi session file's first records look like, its first message last.
const PI_MESSAGE: &str = "{\"type\":\"session\",\"version\":3,\"id\":\"x\",\"cwd\":\"/\"}\n\
     {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n";

impl Home {
    fn pi(&self, bin: &Path, session: Option<&str>) -> Output {
        let mut command = self.command();
        command
            .args(["bridge", "pi", "--model", "x"])
            .env("PATH", bin);
        if let Some(session) = session {
            command.env("GODEL_PATH", session);
        }
        command.output().unwrap()
    }

    /// The extension `bridge pi` gave the stand-in, and the arguments after it.
    fn pi_given(&self) -> (PathBuf, Vec<String>) {
        let args = self.read("args");
        let args: Vec<String> = args.lines().map(str::to_owned).collect();
        assert_eq!(args[0], "-e", "{args:?}");
        (PathBuf::from(&args[1]), args[2..].to_vec())
    }

    /// Sends the pi extension's `event`, with the fields in `more`, as the
    /// session, and gives what the hook printed.
    fn pi_moment(&self, event: &str, more: Value) -> String {
        let mut input = json!({"agent": "pi", "event": event});
        for (key, value) in more.as_object().unwrap() {
            input[key] = value.clone();
        }
        let output = self.verb(Some(SESSION), "hook", &input);
        assert!(output.status.success(), "{output:?}");
        text(&output)
    }
}

#[test]
fn pi_execs_the_agent_with_its_extension() {
    let home = Home::new();
    let bin = home.agent_named("pi");
    let inside = home.pi(&bin, Some(SESSION));
    assert!(inside.status.success(), "{inside:?}");
    let (extension, rest) = home.pi_given();
    assert_eq!(rest, ["--model", "x"]);
    let name = extension.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("pi-") && name.ends_with(".js"), "{name}");
    let written = std::fs::read_to_string(&extension).unwrap();
    let program = serde_json::to_string(env!("CARGO_BIN_EXE_godel")).unwrap();
    assert!(written.contains(&program), "the extension runs this godel");
    assert!(
        extension.starts_with(home.dir.path().join("run").join("godel")),
        "{extension:?}"
    );
    // Outside a session pi runs as it is.
    let outside = home.pi(&bin, None);
    assert!(outside.status.success(), "{outside:?}");
    assert_eq!(home.read("args"), "--model\nx\n");
}

#[test]
fn a_missing_pi_exits_127() {
    let home = Home::new();
    let empty = home.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let output = home.pi(&empty, Some(SESSION));
    assert_eq!(output.status.code(), Some(127), "{output:?}");
}

#[test]
fn pi_moments_reach_the_real_hub() {
    let mut home = Home::new();
    home.start();
    let printed = home.pi_moment("session_start", json!({"reason": "startup"}));
    let answer: Value = serde_json::from_str(&printed).unwrap();
    assert!(
        answer["told"]
            .as_str()
            .is_some_and(|told| told.contains("You run in godel as /notes.")),
        "{printed}"
    );
    assert_eq!(home.latest("status"), json!({"state": "idle"}));

    assert_eq!(home.pi_moment("before_agent_start", json!({})), "");
    home.pi_moment("ui_prompt_start", json!({"title": "Allow?"}));
    assert_eq!(
        home.latest("status"),
        json!({"state": "waiting", "waiting_on": "Allow?", "worked": false})
    );
    home.pi_moment("tool_execution_end", json!({}));
    home.pi_moment("agent_settled", json!({"failed": false}));
    assert_eq!(
        home.latest("status"),
        json!({"state": "done", "report": "missing"})
    );
    home.pi_moment("before_agent_start", json!({}));
    home.pi_moment("agent_settled", json!({"failed": true}));
    assert_eq!(home.latest("status"), json!({"state": "failed"}));
    // A shutdown into another session ends nothing.
    home.pi_moment("session_shutdown", json!({"reason": "new"}));
    assert_eq!(home.latest("status"), json!({"state": "failed"}));
    home.pi_moment("session_shutdown", json!({"reason": "quit"}));
    assert_eq!(home.latest("status"), json!({"state": "ended"}));
}

#[test]
fn a_reopened_pi_session_resumes_its_conversation() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent_named("pi");
    let file = home.transcript_of("c1.jsonl", PI_MESSAGE);
    home.pi_moment(
        "session_start",
        json!({"session_id": C1, "session_file": file}),
    );
    assert_eq!(
        home.latest("conversation"),
        json!({"id": C1, "transcript": file, "resuming": false})
    );
    assert!(home.pi(&bin, Some(SESSION)).status.success());
    let resumed = file.to_str().unwrap();
    assert_eq!(home.pi_given().1, ["--session", resumed, "--model", "x"]);
    assert_eq!(home.latest("conversation")["resuming"], json!(true));

    // A resume pi refused, which fired no start, is not tried again.
    assert!(home.pi(&bin, Some(SESSION)).status.success());
    assert_eq!(home.pi_given().1, ["--model", "x"]);

    // A session file holding no message, in pi's shape, starts fresh; a
    // Claude Code transcript's message is none of pi's.
    let empty = home.transcript_of("c2.jsonl", MESSAGE);
    home.pi_moment(
        "before_agent_start",
        json!({"session_id": C2, "session_file": empty}),
    );
    assert!(home.pi(&bin, Some(SESSION)).status.success());
    assert_eq!(home.pi_given().1, ["--model", "x"]);
}

#[test]
fn pis_line_publishes_its_usage() {
    let mut home = Home::new();
    home.start();
    home.pi_moment("session_start", json!({}));
    let input = json!({"agent": "pi", "cost_usd": 0.75, "context_pct": 12.0});
    let output = home.verb(Some(SESSION), "line", &input);
    assert!(output.status.success(), "{output:?}");
    assert!(text(&output).contains("context 12%"), "{output:?}");
    assert_eq!(
        home.latest("usage"),
        json!({"cost_usd": 0.75, "context_pct": 12.0, "limit_5h": null, "limit_week": null})
    );
}

/// A stand-in pi for the extension, run by node: it loads the extension,
/// fires each event given in turn with a session context, and prints what
/// the extension did to pi.
const PI_HARNESS: &str = r#"
const [, , extension, id, file, steps] = process.argv;
const { default: load } = await import(extension);
const handlers = {};
const did = { sent: [], names: [], status: [], handlers: 0, on: [] };
let name;
const pi = {
  on: (event, handler) => { (handlers[event] ??= []).push(handler); did.handlers += 1; did.on.push(event); },
  sendMessage: (message) => did.sent.push(message),
  setSessionName: (given) => { name = given; did.names.push(given); },
  getSessionName: () => name,
};
const reply = (total) => ({ type: "message", message: { role: "assistant", usage: { cost: { total } } } });
const ctx = {
  hasUI: true,
  ui: { setStatus: (key, text) => did.status.push([key, text]) },
  sessionManager: { getSessionId: () => id, getSessionFile: () => file, getEntries: () => [reply(0.25), reply(0.5)] },
  getContextUsage: () => ({ percent: 12 }),
};
await load(pi);
for (const [event, payload] of JSON.parse(steps)) {
  for (const handler of handlers[event] ?? []) await handler(payload, ctx);
}
// A child a hung godel left would keep node waiting on its output.
process.stdout.write(JSON.stringify(did), () => process.exit(0));
"#;

impl Home {
    /// Runs the extension at `extension` in the stand-in pi, as `session`,
    /// through `steps`, and gives what it did to pi.
    fn in_pi(&self, extension: &Path, session: Option<&str>, steps: &Value) -> Value {
        let harness = self.dir.path().join("harness.mjs");
        std::fs::write(&harness, PI_HARNESS).unwrap();
        // node reads a `.mjs` file as a module wherever it lies.
        let module = self.dir.path().join("extension.mjs");
        std::fs::copy(extension, &module).unwrap();
        let file = self.transcript_of("pi.jsonl", PI_MESSAGE);
        let mut node = self.environment(Command::new("node"));
        node.arg(&harness)
            .arg(&module)
            .arg(C1)
            .arg(&file)
            .arg(steps.to_string())
            .env("PATH", std::env::var_os("PATH").unwrap());
        if let Some(session) = session {
            node.env("GODEL_PATH", session);
        }
        let output = node
            .output()
            .expect("node runs the stand-in pi; the tests need it on PATH");
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// The extension `bridge pi` writes for this godel.
    fn pi_extension(&self) -> PathBuf {
        let bin = self.agent_named("pi");
        assert!(self.pi(&bin, Some(SESSION)).status.success());
        self.pi_given().0
    }
}

#[test]
fn the_extension_carries_pis_events_to_the_hub() {
    let mut home = Home::new();
    home.start();
    let extension = home.pi_extension();
    let steps = json!([
        ["session_start", {"reason": "startup"}],
        ["before_agent_start", {"messageType": "custom"}],
        ["before_agent_start", {"messageType": "user"}],
        ["tool_execution_end", {"toolName": "bash", "isError": false}],
        ["message_end", {"message": {"role": "assistant", "usage": {"cost": {"total": 1.0}}}}],
        ["turn_end", {"outcome": "error"}],
        ["agent_settled", {"aborted": false}],
    ]);
    let did = home.in_pi(&extension, Some(SESSION), &steps);
    let sent = did["sent"].as_array().unwrap();
    assert_eq!(sent.len(), 1, "told once, at the start: {did}");
    assert_eq!(sent[0]["customType"], json!("godel"));
    assert_eq!(sent[0]["display"], json!(false));
    assert!(
        sent[0]["content"]
            .as_str()
            .unwrap()
            .contains("You run in godel as /notes."),
        "{did}"
    );
    let file = home.dir.path().join("pi.jsonl");
    assert_eq!(
        home.latest("conversation"),
        json!({"id": C1, "transcript": file, "resuming": false})
    );
    // The two replies the session holds, and the one that just ended, which
    // pi keeps only after its handlers.
    assert_eq!(home.latest("usage")["cost_usd"], json!(1.75));
    assert_eq!(home.latest("usage")["context_pct"], json!(12.0));
    let status = did["status"].as_array().unwrap();
    assert!(
        status
            .iter()
            .all(|set| set[0] == json!("godel") && set[1].as_str().unwrap().contains("/notes")),
        "{did}"
    );
    assert!(!status.is_empty(), "the footer is set: {did}");
    // The last turn's error fails the run.
    assert_eq!(home.latest("status"), json!({"state": "failed"}));

    // A prompt begins a turn, a tool works in it, and a run that settles
    // with no report since the prompt owes one: the report before it is the
    // last turn's.
    let report = json!({"summary": "s", "produced": "p", "checks": "c", "needs_you": ""});
    home.as_session(&["hub", "publish", "/notes/report", &report.to_string()]);
    let run = json!([
        ["before_agent_start", {"messageType": "user"}],
        ["tool_execution_end", {"toolName": "bash", "isError": false}],
        ["agent_settled", {"aborted": false}],
    ]);
    home.in_pi(&extension, Some(SESSION), &run);
    assert_eq!(
        home.latest("status"),
        json!({"state": "done", "report": "missing"})
    );

    // A dialog waits on the user, and a compaction tells the model again.
    let compacted = json!([
        ["ui_prompt_start", {"title": "Allow?", "kind": "confirm"}],
        ["session_compact", {"reason": "threshold"}],
    ]);
    let did = home.in_pi(&extension, Some(SESSION), &compacted);
    assert_eq!(
        home.latest("status"),
        json!({"state": "waiting", "waiting_on": "Allow?", "worked": false})
    );
    let sent = did["sent"].as_array().unwrap();
    assert_eq!(sent.len(), 1, "told again: {did}");
    assert!(
        sent[0]["content"]
            .as_str()
            .unwrap()
            .contains("You run in godel as"),
        "{did}"
    );

    let quit = json!([["session_shutdown", {"reason": "quit"}]]);
    home.in_pi(&extension, Some(SESSION), &quit);
    assert_eq!(home.latest("status"), json!({"state": "ended"}));
}

#[test]
fn the_extension_listens_to_every_event_it_reads() {
    let home = Home::new();
    let extension = home.pi_extension();
    let did = home.in_pi(&extension, Some(SESSION), &json!([]));
    let mut on: Vec<String> = serde_json::from_value(did["on"].clone()).unwrap();
    on.sort();
    // The events it sends, the turn whose error fails a run, and each reply's
    // usage.
    let mut read: Vec<String> = bridge::pi::EVENTS.map(str::to_owned).to_vec();
    read.extend(["turn_end".to_owned(), "message_end".to_owned()]);
    read.sort();
    assert_eq!(on, read);
}

#[test]
fn the_extension_names_the_session_after_its_label() {
    let mut home = Home::new();
    home.start();
    let project = home.make("proj");
    let session = home.start_session(&project, "s");
    let extension = home.pi_extension();
    let did = home.in_pi(&extension, Some(&session), &json!([["session_start", {}]]));
    assert_eq!(did["names"], json!(["proj/s"]), "{did}");
    let told = did["sent"][0]["content"].as_str().unwrap();
    assert!(told.contains("You run in godel as proj/s"), "{told}");
}

#[test]
fn the_extension_does_nothing_outside_godel() {
    let home = Home::new();
    let extension = home.pi_extension();
    for session in [None, Some("/")] {
        let did = home.in_pi(&extension, session, &json!([]));
        assert_eq!(did["handlers"], json!(0), "{session:?}: {did}");
    }
}

#[test]
fn a_hung_godel_never_holds_pi_up() {
    let home = Home::new();
    // A godel that answers only after the deadline, and leaves a child
    // holding its output as long: each ends by itself, so a run leaves none.
    let hung = home.dir.path().join("hung");
    std::fs::write(&hung, "#!/bin/sh\nsleep 8 &\nexec sleep 8\n").unwrap();
    std::fs::set_permissions(&hung, std::fs::Permissions::from_mode(0o755)).unwrap();
    let extension = home.dir.path().join("hung.js");
    std::fs::write(&extension, bridge::pi::extension(hung.to_str().unwrap())).unwrap();
    // Calls pi does not wait on queue up before a start it does: the start
    // waits one deadline, not one for each.
    let steps = json!([
        ["tool_execution_end", {}],
        ["tool_execution_end", {}],
        ["tool_execution_end", {}],
        ["tool_execution_end", {}],
        ["session_start", {}],
    ]);
    let began = Instant::now();
    let did = home.in_pi(&extension, Some(SESSION), &steps);
    let took = began.elapsed();
    // One 5 s deadline, against the 25 s that five in turn would take.
    assert!(took < Duration::from_secs(15), "{took:?}");
    assert_eq!(did["sent"], json!([]), "{did}");
}

/// A Codex rollout's first records, its first message last.
const CODEX_MESSAGE: &str = "{\"type\":\"session_meta\",\"payload\":{}}\n\
     {\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\"}}\n";

impl Home {
    fn codex(&self, bin: &Path, session: Option<&str>, args: &[&str]) -> Output {
        let mut command = self.command();
        command
            .args(["bridge", "codex"])
            .args(args)
            .env("PATH", bin);
        if let Some(session) = session {
            command.env("GODEL_PATH", session);
        }
        command.output().unwrap()
    }

    /// The arguments `bridge codex` gave the stand-in after its `-c`
    /// overrides, and the overrides.
    fn codex_given(&self) -> (Vec<String>, Vec<String>) {
        let args = self.read("args");
        let mut args: Vec<String> = args.lines().map(str::to_owned).collect();
        let mut config = Vec::new();
        while args.first().is_some_and(|arg| arg == "-c") {
            config.push(args.remove(1));
            args.remove(0);
        }
        (config, args)
    }

    /// Runs `bridge <verb> codex` as the session with Codex's hook input for
    /// `event`, with the fields in `more`, and gives what it printed.
    fn codex_hook(&self, verb: &str, event: &str, more: Value) -> String {
        let mut input = json!({"hook_event_name": event, "cwd": "/", "model": "gpt"});
        for (key, value) in more.as_object().unwrap() {
            input[key] = value.clone();
        }
        let mut child = self
            .command()
            .args(["bridge", verb, "codex"])
            .env("GODEL_PATH", SESSION)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.to_string().as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        text(&output)
    }
}

#[test]
fn codex_execs_the_agent_with_its_hooks() {
    let home = Home::new();
    let bin = home.agent_named("codex");
    let inside = home.codex(&bin, Some(SESSION), &["--model", "x"]);
    assert!(inside.status.success(), "{inside:?}");
    let (config, rest) = home.codex_given();
    assert_eq!(rest, ["--model", "x"]);
    assert!(
        config.iter().any(|c| c.starts_with("hooks.SessionStart=")),
        "{config:?}"
    );
    let program = env!("CARGO_BIN_EXE_godel");
    assert!(
        config
            .iter()
            .all(|c| c.contains(&format!("{program} bridge hook codex"))),
        "{config:?}"
    );
    // Outside a session Codex runs as it is.
    let outside = home.codex(&bin, None, &["--model", "x"]);
    assert!(outside.status.success(), "{outside:?}");
    assert_eq!(home.read("args"), "--model\nx\n");
}

#[test]
fn a_missing_codex_exits_127() {
    let home = Home::new();
    let empty = home.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let output = home.codex(&empty, Some(SESSION), &[]);
    assert_eq!(output.status.code(), Some(127), "{output:?}");
}

#[test]
fn codex_moments_reach_the_real_hub() {
    let mut home = Home::new();
    home.start();
    let printed = home.codex_hook("hook", "SessionStart", json!({"source": "startup"}));
    // Codex reads plain text as the model's context, and takes no title.
    assert!(printed.contains("You run in godel as /notes."), "{printed}");
    assert!(!printed.trim_start().starts_with('{'), "{printed}");
    assert_eq!(home.latest("status"), json!({"state": "idle"}));

    home.codex_hook("hook", "UserPromptSubmit", json!({"turn_id": "t1"}));
    home.codex_hook("hook", "PermissionRequest", json!({"tool_name": "Bash"}));
    assert_eq!(
        home.latest("status"),
        json!({"state": "waiting", "waiting_on": "Bash", "worked": false})
    );
    home.codex_hook("hook", "PostToolUse", json!({"tool_name": "Bash"}));
    assert_eq!(
        home.codex_hook("hook", "Stop", json!({"stop_hook_active": false})),
        ""
    );
    assert_eq!(
        home.latest("status"),
        json!({"state": "done", "report": "missing"})
    );
    home.codex_hook("hook", "UserPromptSubmit", json!({}));
    home.codex_hook("hook", "Interrupt", json!({}));
    assert_eq!(
        home.latest("status"),
        json!({"state": "done", "report": "ok"})
    );
    home.codex_hook("hook", "SessionEnd", json!({"reason": "other"}));
    assert_eq!(home.latest("status"), json!({"state": "ended"}));
}

#[test]
fn a_reopened_codex_session_resumes_its_conversation() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent_named("codex");
    let rollout = home.transcript_of("rollout.jsonl", CODEX_MESSAGE);
    home.codex_hook(
        "hook",
        "SessionStart",
        json!({"session_id": C1, "transcript_path": rollout}),
    );
    assert!(
        home.codex(&bin, Some(SESSION), &["--model", "x"])
            .status
            .success()
    );
    assert_eq!(home.codex_given().1, ["resume", C1, "--model", "x"]);
    assert_eq!(home.latest("conversation")["resuming"], json!(true));

    // A resume Codex refused, which fired no start, is not tried again.
    assert!(home.codex(&bin, Some(SESSION), &[]).status.success());
    assert!(home.codex_given().1.is_empty());

    // A subcommand of the user's own runs as given.
    home.codex_hook(
        "hook",
        "SessionStart",
        json!({"session_id": C1, "transcript_path": rollout}),
    );
    assert!(
        home.codex(&bin, Some(SESSION), &["exec", "hi"])
            .status
            .success()
    );
    assert_eq!(home.codex_given().1, ["exec", "hi"]);

    // A rollout holding no message, in Codex's shape, starts fresh; a Claude
    // Code transcript's message is none of Codex's.
    let empty = home.transcript_of("c2.jsonl", MESSAGE);
    home.codex_hook(
        "hook",
        "UserPromptSubmit",
        json!({"session_id": C2, "transcript_path": empty}),
    );
    assert!(home.codex(&bin, Some(SESSION), &[]).status.success());
    assert!(home.codex_given().1.is_empty());
}

#[test]
fn codexs_line_publishes_the_usage_its_rollout_holds() {
    let mut home = Home::new();
    home.start();
    home.codex_hook("hook", "SessionStart", json!({}));
    let count = json!({"type": "event_msg", "payload": {"type": "token_count",
        "info": {"last_token_usage": {"total_tokens": 12_000}, "model_context_window": 100_000},
        "rate_limits": {
            "primary": {"used_percent": 21.0, "window_minutes": 300},
            "secondary": {"used_percent": 3.0, "window_minutes": 10080}}}});
    let rollout = home.transcript_of("rollout.jsonl", &format!("{CODEX_MESSAGE}{count}\n"));
    let printed = home.codex_hook("line", "Stop", json!({"transcript_path": rollout}));
    // Codex reads a Stop hook's output, so the line prints nothing.
    assert_eq!(printed, "");
    assert_eq!(
        home.latest("usage"),
        json!({"cost_usd": null, "context_pct": 12.0, "limit_5h": 21.0, "limit_week": 3.0})
    );
    // A rollout with no usage in its tail leaves the known one.
    let none = home.transcript_of("none.jsonl", CODEX_MESSAGE);
    home.codex_hook("line", "Interrupt", json!({"transcript_path": none}));
    assert_eq!(home.latest("usage")["context_pct"], json!(12.0));

    // In a rollout longer than the part read, its last count is still found,
    // whatever character the read begins inside.
    let pad = format!("{{\"pad\":\"{}\"}}\n", "é".repeat(4_000));
    let long = format!(
        "{}{}\n",
        pad.repeat(200),
        count.to_string().replace("12000", "50000")
    );
    let rollout = home.transcript_of("long.jsonl", &long);
    home.codex_hook("line", "Stop", json!({"transcript_path": rollout}));
    assert_eq!(home.latest("usage")["context_pct"], json!(50.0));
}
