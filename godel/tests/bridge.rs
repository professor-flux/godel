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
            // Claude Code reads its settings there; the test's are in its home.
            .env_remove("CLAUDE_CONFIG_DIR")
            // Codex reads its hooks and finds its server there; the test's
            // are in its home.
            .env_remove("CODEX_HOME")
            // opencode reads its config folder from these; the test's is in its home.
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("XDG_CONFIG_HOME")
            // A test run from inside a godel session inherits it.
            .env_remove("CLAUDE_CODE_DISABLE_AUTO_MEMORY")
            .stdin(Stdio::null());
        // A test run from inside an agent inherits its id.
        for name in [
            "CLAUDE_CODE_SESSION_ID",
            "PI_SESSION_ID",
            "OPENCODE_SESSION_ID",
            "CODEX_SESSION_ID",
            "ANTIGRAVITY_CONVERSATION_ID",
            "ANTIGRAVITY_LS_ADDRESS",
            "ANTIGRAVITY_CSRF_TOKEN",
            "GODEL_AGY_HANDED",
        ] {
            command.env_remove(name);
        }
        command
    }

    fn godel(&self, words: &[&str]) -> Output {
        self.command().args(words).output().unwrap()
    }

    fn start(&mut self) {
        let daemon = self.command().arg("daemon").spawn().unwrap();
        self.daemon = Some(daemon);
        let deadline = Instant::now() + WAIT;
        while !self.godel(&["hub", "latest", "none"]).status.success()
            && !String::from_utf8_lossy(&self.godel(&["hub", "latest", "none"]).stderr)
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
        self.bridge(session, &[verb], input)
    }

    /// Runs `bridge <words>` as the session, or outside one, with `input` on
    /// stdin.
    fn bridge(&self, session: Option<&str>, words: &[&str], input: &Value) -> Output {
        let mut command = self.command();
        command
            .arg("bridge")
            .args(words)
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

    /// The arguments the stand-in agent was given, a fresh conversation's
    /// minted id read as `ID`.
    fn given(&self) -> Vec<String> {
        let args = self.read("args");
        let mut args: Vec<String> = args.lines().map(str::to_owned).collect();
        if args.first().is_some_and(|flag| flag == "--session-id") {
            assert!(is_uuid_v4(&args[1]), "{args:?}");
            args[1] = "ID".to_owned();
        }
        args
    }

    /// The value of the session's topic `name`, as the user reads it.
    fn latest(&self, name: &str) -> Value {
        let output = self.godel(&["hub", "latest", name, "--owner", SESSION, "--json"]);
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
        let topic = format!("memory/{name}");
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

    /// Installs godel's hooks into Claude Code's settings in the test's
    /// home, and gives the `SessionStart` hook's command and the status
    /// line's.
    fn installed(&self) -> (String, String) {
        let output = self.godel(&["install", "claude"]);
        assert!(output.status.success(), "{output:?}");
        let file = self.dir.path().join("home/.claude/settings.json");
        let settings: Value =
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let command = |value: &Value| value.as_str().unwrap().to_owned();
        (
            command(&settings["hooks"]["SessionStart"][0]["hooks"][0]["command"]),
            command(&settings["statusLine"]["command"]),
        )
    }

    /// The id `bridge claude` gave the stand-in agent for a fresh
    /// conversation.
    fn minted(&self) -> String {
        let args = self.read("args");
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args[0], "--session-id", "{args:?}");
        args[1].to_owned()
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
    home.as_session(&["hub", "publish", "report", &report.to_string()]);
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
    home.as_session(&["hub", "publish", "memory/animal", r#"{"deleted":true}"#]);
    let tasks = json!({"tasks": [{"title": "merge", "state": "todo"}]});
    home.as_session(&["hub", "publish", "tasks", &tasks.to_string()]);

    let told = text(&home.moment("SessionStart"));
    assert!(told.contains("teal"), "{told}");
    assert!(told.contains("merge"), "{told}");
    assert!(!told.contains("otter"), "{told}");
}

#[test]
fn a_session_writes_its_projects_memory_and_every_session_in_it_is_told() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let writer = home.start_session(&project, "scribe");
    let reader = home.start_session(&project, "editor");
    let as_writer = |words: &[&str]| {
        let output = home
            .command()
            .env("GODEL_PATH", &writer)
            .args(words)
            .output()
            .unwrap();
        assert!(output.status.success(), "{words:?}: {output:?}");
    };
    let schema = json!({"kind": "State", "shape": {"type": "object"}}).to_string();
    let memory = json!({"title": "build", "text": "run scripts/check.sh"}).to_string();
    as_writer(&[
        "hub",
        "declare",
        "memory/build",
        &schema,
        "--owner",
        &project,
    ]);
    as_writer(&[
        "hub",
        "publish",
        "memory/build",
        &memory,
        "--owner",
        &project,
    ]);

    let start = moment_of("SessionStart");
    let (_, told) = titled(&text(&home.verb(Some(&reader), "hook", &start)));
    let told = told.as_str().unwrap();
    assert!(
        told.contains(&format!(
            "Your project's memories (owner {project}):\n- memory/build: build: run scripts/check.sh"
        )),
        "{told}"
    );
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
    assert!(text(&line).is_empty(), "{line:?}");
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
    let refused = home.godel(&["hub", "latest", "status"]);
    assert!(!refused.status.success(), "{refused:?}");
}

#[test]
fn a_backgrounded_session_still_acts_as_itself() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let (hook, status_line) = home.installed();
    assert!(home.claude(&bin, Some(&session)).status.success());
    let id = home.minted();

    // A background job keeps the agent's settings, but not the session's
    // environment, which names another session here; the id in its input
    // names its own.
    let start = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": id});
    let (title, _) = titled(&text(&home.shell(&hook, Some(SESSION), &start)));
    assert_eq!(title, json!("notes/scribe"));
    let latest = |name: &str| {
        let read = home.godel(&["hub", "latest", name, "--owner", &session, "--json"]);
        assert!(read.status.success(), "{read:?}");
        let entry: Value = serde_json::from_slice(&read.stdout).unwrap();
        entry["value"].clone()
    };
    assert_eq!(latest("status"), json!({"state": "idle"}));

    let usage = json!({"session_id": id, "cost": {"total_cost_usd": 0.5}});
    let line = home.shell(&status_line, Some(SESSION), &usage);
    assert!(text(&line).is_empty(), "{line:?}");
    assert_eq!(latest("usage")["cost_usd"], json!(0.5));
    for name in ["status", "usage"] {
        let other = home.godel(&["hub", "latest", name, "--owner", SESSION]);
        assert!(!other.status.success(), "{other:?}");
    }
}

#[test]
fn the_installed_status_line_passes_through_and_publishes_usage() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "claude", C1);
    let file = home.dir.path().join("home/.claude/settings.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let theirs = json!({"statusLine": {"type": "command", "command": "printf 'mine'"}});
    std::fs::write(&file, theirs.to_string()).unwrap();
    let (hook, status_line) = home.installed();
    let start = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C1});
    home.shell(&hook, None, &start);

    let inside = json!({"session_id": C1, "context_window": {"used_percentage": 5}});
    let line = home.shell(&status_line, None, &inside);
    assert_eq!(text(&line), "mine");
    assert_eq!(home.latest_in(&session, "usage")["context_pct"], json!(5.0));

    let outside = json!({"session_id": C2, "context_window": {"used_percentage": 5}});
    let line = home.shell(&status_line, None, &outside);
    assert_eq!(text(&line), "mine");
}

#[test]
fn the_status_line_runs_theirs_when_daemon_is_down() {
    let home = Home::new();
    let input = json!({"session_id": C1, "context_window": {"used_percentage": 5}});
    let line = home.bridge(
        None,
        &["line", "--by-id", "claude", "--then", "printf 'mine'"],
        &input,
    );
    assert!(line.status.success(), "{line:?}");
    assert_eq!(text(&line), "mine");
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

/// Has `session` own the id `id` of `agent`.
fn own(home: &Home, session: &str, agent: &str, id: &str) {
    let identity = json!({"agent": agent, "id": id}).to_string();
    let owned = home
        .command()
        .env("GODEL_PATH", session)
        .args(["workspaces", "own", &identity])
        .output()
        .unwrap();
    assert!(owned.status.success(), "{owned:?}");
}

#[test]
fn a_hook_resolves_its_session_from_the_input_id() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "claude", C1);
    let start = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C1});
    let told = home.bridge(None, &["hook", "--by-id", "claude"], &start);
    assert!(told.status.success(), "{told:?}");
    let (title, _) = titled(&text(&told));
    assert_eq!(title, json!("notes/scribe"));
    let read = home.godel(&["hub", "latest", "status", "--owner", &session, "--json"]);
    assert!(read.status.success(), "{read:?}");
    let entry: Value = serde_json::from_slice(&read.stdout).unwrap();
    assert_eq!(entry["value"], json!({"state": "idle"}));
}

#[test]
fn a_hook_with_an_unknown_id_prints_nothing_and_exits_0() {
    let mut home = Home::new();
    home.start();
    let codex = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C2});
    let claude = moment_of("SessionStart");
    // `GODEL_PATH` names a session, and is never read.
    for (agent, input) in [("codex", &codex), ("claude", &claude), ("pi", &claude)] {
        let told = home.bridge(Some(SESSION), &["hook", "--by-id", agent], input);
        assert_eq!(told.status.code(), Some(0), "{told:?}");
        assert_eq!(text(&told), "", "{agent}");
    }
    let unnamed = home.bridge(Some(SESSION), &["hook", "--by-id"], &codex);
    assert_eq!(unnamed.status.code(), Some(0), "{unnamed:?}");
    assert_eq!(text(&unnamed), "");
    let status = home.godel(&["hub", "latest", "status", "--owner", SESSION]);
    assert!(!status.status.success(), "{status:?}");
}

/// Runs `bridge hook --by-id codex` with `input`, and how long it took once
/// it was reading its input, as `timed_moment` times it.
fn timed_by_id(home: &Home, input: &Value) -> (Output, Duration) {
    let mut child = home
        .command()
        .args(["bridge", "hook", "--by-id", "codex"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(&[b' '; PIPE_FILL]).unwrap();
    stdin.write_all(input.to_string().as_bytes()).unwrap();
    drop(stdin);
    let began = Instant::now();
    let output = child.wait_with_output().unwrap();
    (output, began.elapsed())
}

#[test]
fn a_hook_with_no_daemon_exits_0_within_a_second() {
    let home = Home::new();
    let start = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C1});
    let (output, took) = timed_by_id(&home, &start);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(text(&output), "");
    assert!(took < Duration::from_secs(1), "{took:?}");
}

/// A stand-in workspaces that answers `whose` with `/notes` after `delay`
/// and never answers anything else.
struct Slow {
    describe: wire::Describe,
    delay: Duration,
}

impl wire_rpc_socket::Handler for Slow {
    fn describe(&self) -> &wire::Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        _caller: wire::Path,
        _params: serde_json::Map<String, Value>,
    ) -> Result<wire_rpc_socket::Answer, wire::Fault> {
        if method != "whose" {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(self.delay).await;
        Ok(wire_rpc_socket::Answer::Value(json!(SESSION)))
    }
}

/// The build of the godel binary the tests run, as it reads its own.
fn godels_build() -> wire::Build {
    use std::os::unix::fs::MetadataExt as _;
    let exe = std::fs::metadata(env!("CARGO_BIN_EXE_godel")).unwrap();
    wire::Build(format!(
        "{}-{}.{}",
        exe.size(),
        exe.mtime(),
        exe.mtime_nsec()
    ))
}

/// Serves, in the home's runtime directory, a hub that takes connections and
/// never answers, and a workspaces that answers `whose` after `delay` where
/// one is given, or else takes connections and never answers.
fn hung_daemon(home: &Home, whose_after: Option<Duration>) -> tokio::runtime::Runtime {
    let dir = home.dir.path().join("run").join("godel");
    std::fs::create_dir_all(&dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let silent = |socket: PathBuf| async move {
        let listener = tokio::net::UnixListener::bind(socket).unwrap();
        let mut held = Vec::new();
        while let Ok((io, _)) = listener.accept().await {
            held.push(io);
        }
    };
    let _guard = runtime.enter();
    runtime.spawn(silent(dir.join("hub.sock")));
    match whose_after {
        Some(delay) => {
            let listener = tokio::net::UnixListener::bind(dir.join("workspaces.sock")).unwrap();
            let slow = Slow {
                describe: workspaces::calls::describe(),
                delay,
            };
            runtime.spawn(wire_rpc_socket::serve(
                listener,
                godels_build(),
                Arc::new(slow),
            ));
        }
        None => {
            runtime.spawn(silent(dir.join("workspaces.sock")));
        }
    }
    runtime
}

#[test]
fn a_by_id_hook_ends_within_codexs_limit_whatever_the_daemon_does() {
    // Codex ends a hook at 3 s, its login shell's start counted, so the hook
    // keeps a margin.
    let limit = Duration::from_millis(2800);
    let start = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C1});
    // Workspaces never answers.
    let home = Home::new();
    let _daemon = hung_daemon(&home, None);
    let (output, took) = timed_by_id(&home, &start);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(text(&output), "");
    assert!(took < limit, "{took:?}");
    // Workspaces answers whose late, and then nothing answers.
    let home = Home::new();
    let _daemon = hung_daemon(&home, Some(Duration::from_millis(950)));
    let (output, took) = timed_by_id(&home, &start);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(took < limit, "{took:?}");
}

#[test]
fn a_codex_hook_still_reads_godel_path() {
    let mut home = Home::new();
    home.start();
    // The input's id and the environment's are no session's; the hook's
    // `GODEL_PATH` still names its session.
    let start = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C2});
    let mut command = home.command();
    command
        .args(["bridge", "hook", "codex"])
        .env("GODEL_PATH", SESSION)
        .env("CODEX_SESSION_ID", C2)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(start.to_string().as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        text(&output).contains("You run in godel as /notes."),
        "{output:?}"
    );
    assert_eq!(home.latest("status"), json!({"state": "idle"}));
}

const C3: &str = "9b1c34f0-5a7e-4c2b-8d1e-3f6a2b7c8d90";

/// The session workspaces names the id `id` of `agent` under, or null.
fn whose(home: &Home, agent: &str, id: &str) -> Value {
    let identity = json!({"agent": agent, "id": id}).to_string();
    let found = home.godel(&["workspaces", "whose", &identity, "--json"]);
    assert!(found.status.success(), "{found:?}");
    serde_json::from_slice(&found.stdout).unwrap()
}

/// The folder of the project `make` made for `label`.
fn folder_of(home: &Home, label: &str) -> String {
    home.dir.path().join(label).to_str().unwrap().to_owned()
}

/// Runs `bridge hook --by-id <agent>` outside any session's `GODEL_PATH`,
/// and gives what it printed; it always exits 0.
fn by_id(home: &Home, agent: &str, input: &Value) -> String {
    let told = home.bridge(None, &["hook", "--by-id", agent], input);
    assert_eq!(told.status.code(), Some(0), "{told:?}");
    text(&told)
}

/// Has `session` hand its identity over, as the session.
fn hand(home: &Home, session: &str) {
    let handed = home
        .command()
        .env("GODEL_PATH", session)
        .args(["workspaces", "hand"])
        .output()
        .unwrap();
    assert!(handed.status.success(), "{handed:?}");
}

/// Claude Code's or Codex's input at the session's end, for `reason`.
fn ended(id: &str, reason: &str, cwd: &str) -> Value {
    json!({"hook_event_name": "SessionEnd", "session_id": id, "reason": reason, "cwd": cwd})
}

/// Claude Code's or Codex's input at the session's start, from `source`.
fn begun(id: &str, source: &str, cwd: &str, transcript: &Path) -> Value {
    json!({
        "hook_event_name": "SessionStart",
        "session_id": id,
        "source": source,
        "cwd": cwd,
        "transcript_path": transcript,
    })
}

#[test]
fn clear_hands_the_session_to_the_new_id() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "claude", C1);
    let transcript = home.transcript("new.jsonl");

    by_id(&home, "claude", &ended(C1, "clear", &folder));
    // Until it is taken, the old id still names the session.
    assert_eq!(whose(&home, "claude", C1), json!(session));
    // A fresh start is no handover.
    let fresh = by_id(&home, "claude", &begun(C3, "startup", &folder, &transcript));
    assert_eq!(fresh, "");
    assert_eq!(whose(&home, "claude", C3), Value::Null);

    let told = by_id(&home, "claude", &begun(C2, "clear", &folder, &transcript));
    assert!(
        told.contains(&format!("You run in godel as notes/scribe ({session}).")),
        "{told}"
    );
    assert_eq!(whose(&home, "claude", C1), Value::Null);
    assert_eq!(whose(&home, "claude", C2), json!(session));
    let read = home.godel(&[
        "hub",
        "latest",
        "conversation",
        "--owner",
        &session,
        "--json",
    ]);
    assert!(read.status.success(), "{read:?}");
    let entry: Value = serde_json::from_slice(&read.stdout).unwrap();
    assert_eq!(entry["value"]["id"], json!(C2));
    assert_eq!(entry["value"]["transcript"], json!(transcript));
}

#[test]
fn a_resume_inside_a_pane_hands_the_session_to_the_resumed_id() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "claude", C1);
    let transcript = home.transcript("resumed.jsonl");

    by_id(&home, "claude", &ended(C1, "resume", &folder));
    let told = by_id(&home, "claude", &begun(C2, "resume", &folder, &transcript));
    assert!(
        told.contains(&format!("You run in godel as notes/scribe ({session}).")),
        "{told}"
    );
    assert_eq!(whose(&home, "claude", C1), Value::Null);
    assert_eq!(whose(&home, "claude", C2), json!(session));
}

#[test]
fn a_start_in_another_folder_takes_nothing() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "claude", C1);
    let transcript = home.transcript("new.jsonl");

    by_id(&home, "claude", &ended(C1, "clear", &folder));
    let elsewhere = folder_of(&home, "elsewhere");
    let told = by_id(
        &home,
        "claude",
        &begun(C2, "clear", &elsewhere, &transcript),
    );
    assert_eq!(told, "");
    assert_eq!(whose(&home, "claude", C2), Value::Null);
    assert_eq!(whose(&home, "claude", C1), json!(session));
}

#[test]
fn a_fresh_start_with_no_handover_takes_nothing() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "claude", C1);
    let transcript = home.transcript("new.jsonl");

    // The session ends for another reason than a clear: it hands nothing.
    by_id(&home, "claude", &ended(C1, "prompt_input_exit", &folder));
    for source in ["clear", "resume", "startup", "compact"] {
        let told = by_id(&home, "claude", &begun(C2, source, &folder, &transcript));
        assert_eq!(told, "", "{source}");
        assert_eq!(whose(&home, "claude", C2), Value::Null, "{source}");
    }
    assert_eq!(whose(&home, "claude", C1), json!(session));
}

#[test]
fn a_resume_of_an_id_another_session_owns_moves_nothing() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let handing = home.start_session(&project, "scribe");
    let other = home.start_session(&project, "critic");
    let folder = folder_of(&home, "notes");
    own(&home, &handing, "claude", C1);
    own(&home, &other, "claude", C3);
    let transcript = home.transcript("other.jsonl");

    by_id(&home, "claude", &ended(C1, "resume", &folder));
    let told = by_id(&home, "claude", &begun(C3, "resume", &folder, &transcript));
    // It is the other session's conversation, so it runs as that session.
    assert!(
        told.contains(&format!("You run in godel as notes/critic ({other}).")),
        "{told}"
    );
    assert_eq!(whose(&home, "claude", C3), json!(other));
    assert_eq!(whose(&home, "claude", C1), json!(handing));
    // The handing session still takes the next clear's id.
    by_id(&home, "claude", &begun(C2, "clear", &folder, &transcript));
    assert_eq!(whose(&home, "claude", C2), json!(handing));
}

#[test]
fn codex_takes_a_handed_session_at_a_clear_or_resume_start() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "codex", C1);
    let transcript = home.transcript("rollout.jsonl");

    // Codex ends a session for one reason, `other`, whatever ends it: no
    // end of Codex's hands over.
    by_id(&home, "codex", &ended(C1, "other", &folder));
    let told = by_id(&home, "codex", &begun(C2, "clear", &folder, &transcript));
    assert_eq!(told, "");
    assert_eq!(whose(&home, "codex", C2), Value::Null);
    assert_eq!(whose(&home, "codex", C1), json!(session));

    for (source, id, held) in [("clear", C2, C1), ("resume", C3, C2)] {
        hand(&home, &session);
        let told = by_id(&home, "codex", &begun(id, source, &folder, &transcript));
        assert!(
            told.contains(&format!("You run in godel as notes/scribe ({session}).")),
            "{source}: {told}"
        );
        assert_eq!(whose(&home, "codex", id), json!(session), "{source}");
        assert_eq!(whose(&home, "codex", held), Value::Null, "{source}");
    }
    // A fork, which may leave its parent running, is not a handover.
    hand(&home, &session);
    let forked = by_id(&home, "codex", &begun(C1, "fork", &folder, &transcript));
    assert_eq!(forked, "");
    assert_eq!(whose(&home, "codex", C1), Value::Null);
    assert_eq!(whose(&home, "codex", C3), json!(session));
}

#[test]
fn claude_execs_the_agent() {
    let home = Home::new();
    let bin = home.agent();
    let inside = home.claude(&bin, Some(SESSION));
    assert!(inside.status.success(), "{inside:?}");
    // No settings are passed: godel's hooks are the user's own, installed.
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);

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

/// Whether `id` is a UUID of version 4, in its lowercase text.
fn is_uuid_v4(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && id
            .chars()
            .all(|c| c == '-' || c.is_ascii_digit() || ('a'..='f').contains(&c))
        && groups[2].starts_with('4')
        && groups[3].starts_with(['8', '9', 'a', 'b'])
}

impl Home {
    /// A stand-in `claude` that, as it starts, records its arguments and the
    /// session workspaces names the id it was given under.
    fn asking_agent(&self) -> PathBuf {
        self.asking_agent_named("claude")
    }

    /// `asking_agent` for the agent CLI `name`.
    fn asking_agent_named(&self, name: &str) -> PathBuf {
        let bin = self.agent_named(name);
        let out = self.dir.path().display();
        let godel = env!("CARGO_BIN_EXE_godel");
        // `printf`, as `sh`'s `echo` may read a backslash as an escape.
        let body = format!(
            r#"#!/bin/sh
for a in "$@"; do printf '%s\n' "$a"; done > {out}/args
'{godel}' workspaces whose "{{\"agent\":\"{name}\",\"id\":\"$2\"}}" --json > {out}/whose
"#
        );
        let partial = bin.join(format!("{name}.new"));
        std::fs::write(&partial, body).unwrap();
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&partial, bin.join(name)).unwrap();
        bin
    }
}

#[test]
fn a_new_claude_session_is_registered_before_claude_starts() {
    let mut home = Home::new();
    home.start();
    let bin = home.asking_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let launched = home.claude(&bin, Some(&session));
    assert!(launched.status.success(), "{launched:?}");
    let id = home.minted();
    assert!(is_uuid_v4(&id), "{id}");
    let seen: Value = serde_json::from_str(&home.read("whose")).unwrap();
    assert_eq!(seen, json!(session));
    assert_eq!(whose(&home, "claude", &id), json!(session));

    // A second start mints another.
    assert!(home.claude(&bin, Some(&session)).status.success());
    assert_ne!(home.minted(), id);
}

#[test]
fn a_resumed_claude_session_registers_the_kept_id() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let transcript = home.transcript("c1.jsonl");
    let input = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": C1,
        "transcript_path": transcript,
    });
    home.hook_as(&session, &input);
    assert_eq!(whose(&home, "claude", C1), Value::Null);
    assert!(home.claude(&bin, Some(&session)).status.success());
    assert_eq!(home.given(), ["--resume", C1, "--model", "x"]);
    assert_eq!(whose(&home, "claude", C1), json!(session));
}

#[test]
fn a_conversation_claudes_args_name_is_neither_minted_nor_registered() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let launched = home
        .command()
        .args(["bridge", "claude", "--session-id", C2])
        .env("PATH", &bin)
        .env("GODEL_PATH", &session)
        .output()
        .unwrap();
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(home.read("args"), format!("--session-id\n{C2}\n"));
    says_unregistered(&launched, "claude");
    assert_eq!(whose(&home, "claude", C2), Value::Null);
}

#[test]
fn a_forked_claude_session_resumes_the_kept_one_and_registers_nothing() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let launch = |home: &Home| {
        let launched = home
            .command()
            .args(["bridge", "claude", "--fork-session"])
            .env("PATH", &bin)
            .env("GODEL_PATH", &session)
            .output()
            .unwrap();
        assert!(launched.status.success(), "{launched:?}");
        says_unregistered(&launched, "claude");
    };
    // With nothing kept, the agent gets the flag alone, as Claude Code
    // forks only a resume.
    launch(&home);
    assert_eq!(home.read("args"), "--fork-session\n");

    let transcript = home.transcript("c1.jsonl");
    let input = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": C1,
        "transcript_path": transcript,
    });
    home.hook_as(&session, &input);
    launch(&home);
    // The fork runs under an id of Claude Code's drawing, so the kept one,
    // which the fork leaves, is not registered.
    assert_eq!(home.given(), ["--resume", C1, "--fork-session"]);
    assert_eq!(whose(&home, "claude", C1), Value::Null);
}

#[test]
fn an_id_that_cannot_be_registered_still_starts_claude() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let other = home.start_session(&project, "other");
    let transcript = home.transcript("c1.jsonl");
    let input = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": C1,
        "transcript_path": transcript,
    });
    home.hook_as(&session, &input);
    own(&home, &other, "claude", C1);
    home.installed();
    let launched = home.claude(&bin, Some(&session));
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(home.given(), ["--resume", C1, "--model", "x"]);
    let err = String::from_utf8_lossy(&launched.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(err.contains(C1), "{err}");
    assert_eq!(whose(&home, "claude", C1), json!(other));
    drop(home);

    // With no daemon at all.
    let home = Home::new();
    let bin = home.agent();
    home.installed();
    let launched = home.claude(&bin, Some(SESSION));
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
    let err = String::from_utf8_lossy(&launched.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
}

#[test]
fn claude_says_when_godels_hooks_are_not_installed() {
    let home = Home::new();
    let bin = home.agent();
    let warning = "godel's hooks are not installed for claude; run godel install claude";
    let launched = home.claude(&bin, Some(SESSION));
    assert!(launched.status.success(), "{launched:?}");
    let err = String::from_utf8_lossy(&launched.stderr);
    assert!(err.lines().any(|line| line == warning), "{err}");

    home.installed();
    let launched = home.claude(&bin, Some(SESSION));
    assert!(!String::from_utf8_lossy(&launched.stderr).contains(warning));

    // Outside a session nothing is said.
    let file = home.dir.path().join("home/.claude/settings.json");
    std::fs::remove_file(file).unwrap();
    let outside = home.claude(&bin, None);
    assert!(outside.stderr.is_empty(), "{outside:?}");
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
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);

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
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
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
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
}

#[test]
fn a_new_session_starts_fresh() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent();
    assert!(home.claude(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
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
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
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
    assert!(page.contains("godel hub publish report '"), "{page}");
    let shared = format!("' --owner {project}\n");
    assert!(page.contains(&shared), "{page}");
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
fn godel_guide_names_the_session_its_agent_id_names() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let scribe = home.start_session(&project, "scribe");
    own(&home, &scribe, "pi", "pi-1");
    let named = home
        .command()
        .env("PI_SESSION_ID", "pi-1")
        .arg("guide")
        .output()
        .unwrap();
    assert!(named.status.success(), "{named:?}");
    // The page is the session's: its project is the one it names.
    let shared = format!("' --owner {project}\n");
    assert!(text(&named).contains(&shared), "{named:?}");
    assert!(
        text(&named).contains(&format!("you      scribe  {scribe}")),
        "{named:?}"
    );
    let unknown = home
        .command()
        .env("PI_SESSION_ID", "pi-2")
        .arg("guide")
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    let said = String::from_utf8_lossy(&unknown.stderr);
    assert!(
        said.contains("pi session pi-2 is not a godel session; run it from a godel pane"),
        "{said}"
    );
}

#[test]
fn godel_guide_without_a_daemon_still_teaches() {
    let home = Home::new();
    let output = guide(&home, Some(SESSION));
    assert!(output.status.success(), "{output:?}");
    let page = text(&output);
    assert!(page.contains("godel hub publish report '"), "{page}");
    assert!(page.contains("godel guide for /notes."), "{page}");
}

#[test]
fn godel_help_names_the_guide_and_screen() {
    let home = Home::new();
    let help = text(&home.godel(&["--help"]));
    assert!(help.contains("godel guide"), "{help}");
    assert!(help.contains("godel screen <path>"), "{help}");
    // The bridge's verbs are its harness's.
    assert!(!help.contains("godel bridge"), "{help}");
}

/// An opencode session id, opencode's own shape.
const OWNED: &str = "ses_0123456789abcdefghijklmn";
const OTHER: &str = "ses_abcdefghijklmnopqrstuvwx";
const THIRD: &str = "ses_ZYXWVUTSRQPONMLKJIHGFEDC";

impl Home {
    /// A stand-in `opencode` that records its arguments and the environment
    /// godel might give it, and, as it starts, the session workspaces names
    /// the id after `--session` under.
    fn opencode_agent(&self) -> PathBuf {
        let bin = self.dir.path().join("openbin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("opencode");
        let out = self.dir.path().display();
        let godel = env!("CARGO_BIN_EXE_godel");
        let body = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > {out}/args\n\
             printf '%s' \"${{OPENCODE_CLI_CONFIG_CONTENT:-}}\" > {out}/config\n\
             printf '%s' \"${{GODEL_OPENCODE_SESSION:-}}\" > {out}/session\n\
             if [ \"$1\" = --session ]; then '{godel}' workspaces whose \
             \"{{\\\"agent\\\":\\\"opencode\\\",\\\"id\\\":\\\"$2\\\"}}\" --json > {out}/whose 2>/dev/null; fi\nexit 0\n"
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
        for name in ["args", "config", "session", "whose"] {
            let _ = std::fs::remove_file(self.dir.path().join(name));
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

    /// Installs godel's plugin for opencode into the test's home, and gives
    /// the `tui.js` it wrote.
    fn opencode_installed(&self) -> PathBuf {
        let output = self.godel(&["install", "opencode"]);
        assert!(output.status.success(), "{output:?}");
        self.dir
            .path()
            .join("home/.config/opencode/godel-opencode/tui.js")
    }

    /// Keeps `id` as the conversation of `session`, as an opencode start would.
    fn kept_by(&self, session: &str, id: &str) {
        let schema = json!({"kind": "State", "shape": {"type": "object"}}).to_string();
        let declared = self
            .command()
            .env("GODEL_PATH", session)
            .args(["hub", "declare", "conversation", &schema])
            .output()
            .unwrap();
        assert!(declared.status.success(), "{declared:?}");
        let published = self
            .command()
            .env("GODEL_PATH", session)
            .args([
                "hub",
                "publish",
                "conversation",
                &json!({"session": id}).to_string(),
            ])
            .output()
            .unwrap();
        assert!(published.status.success(), "{published:?}");
    }
}

#[test]
fn opencode_execs_the_agent_under_an_id_it_registered() {
    let mut home = Home::new();
    home.start();
    let bin = home.opencode_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    home.opencode_installed();
    let inside = home.opencode(&bin, Some(&session), &["--model", "x"]);
    assert!(inside.status.success(), "{inside:?}");
    let args: Vec<String> = home.read("args").lines().map(str::to_owned).collect();
    // A shared server: no private one, and no config of the launcher's own.
    assert_eq!(args[0], "--session", "{args:?}");
    let id = args[1].clone();
    assert!(id.starts_with("ses_") && id.len() == 28, "{id}");
    assert_eq!(&args[2..], ["--model", "x"]);
    assert_eq!(home.read("config"), "");
    assert_eq!(home.read("session"), "");
    // The session answered to the id as opencode started.
    let seen: Value = serde_json::from_str(&home.read("whose")).unwrap();
    assert_eq!(seen, json!(session));
    assert_eq!(whose(&home, "opencode", &id), json!(session));
    assert!(inside.stderr.is_empty(), "{inside:?}");

    // A second start mints another.
    assert!(home.opencode(&bin, Some(&session), &[]).status.success());
    assert_ne!(home.read("args").lines().nth(1).unwrap(), id);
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
    let outside = home.opencode(&home.opencode_agent(), None, &["--model", "x"]);
    assert!(outside.status.success(), "{outside:?}");
    assert_eq!(home.read("args"), "--model\nx\n");
    assert_eq!(home.read("config"), "");
    assert_eq!(home.read("session"), "");
    assert!(outside.stderr.is_empty(), "{outside:?}");
}

#[test]
fn a_resumed_opencode_session_registers_the_kept_id() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    home.kept_by(&session, OWNED);
    home.opencode_installed();
    let launched = home.opencode(&home.opencode_agent(), Some(&session), &[]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(
        home.read("args").lines().collect::<Vec<_>>(),
        ["--session", OWNED]
    );
    assert_eq!(whose(&home, "opencode", OWNED), json!(session));
    assert!(launched.stderr.is_empty(), "{launched:?}");
}

#[test]
fn a_conversation_opencodes_args_name_is_neither_minted_nor_registered() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    home.kept_by(&session, OWNED);
    home.opencode_installed();
    let bin = home.opencode_agent();
    for named in [
        &["-c"][..],
        &["--continue"],
        &["--session", OTHER],
        &["-s", OTHER],
        &["--fork", "-s", OTHER],
    ] {
        let launched = home.opencode(&bin, Some(&session), named);
        assert!(launched.status.success(), "{named:?}: {launched:?}");
        let want: String = named.iter().map(|word| format!("{word}\n")).collect();
        assert_eq!(home.read("args"), want);
        says_unregistered(&launched, "opencode");
        assert_eq!(whose(&home, "opencode", OTHER), Value::Null);
        assert_eq!(whose(&home, "opencode", OWNED), Value::Null);
    }
}

#[test]
fn an_id_that_cannot_be_registered_still_starts_opencode() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let other = home.start_session(&project, "other");
    home.kept_by(&session, OWNED);
    own(&home, &other, "opencode", OWNED);
    home.opencode_installed();
    let launched = home.opencode(&home.opencode_agent(), Some(&session), &["--model", "x"]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(
        home.read("args").lines().collect::<Vec<_>>(),
        ["--session", OWNED, "--model", "x"]
    );
    let err = String::from_utf8_lossy(&launched.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(err.contains(OWNED), "{err}");
    assert_eq!(whose(&home, "opencode", OWNED), json!(other));
    drop(home);

    // With no daemon at all.
    let home = Home::new();
    home.opencode_installed();
    let launched = home.opencode(&home.opencode_agent(), Some(SESSION), &[]);
    assert!(launched.status.success(), "{launched:?}");
    assert!(home.read("args").starts_with("--session\nses_"));
    let err = String::from_utf8_lossy(&launched.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
}

#[test]
fn opencode_says_when_godels_plugin_is_not_installed() {
    let home = Home::new();
    let bin = home.opencode_agent();
    let warning = "godel's plugin is not installed for opencode; run godel install opencode";
    let launched = home.opencode(&bin, Some(SESSION), &[]);
    assert!(launched.status.success(), "{launched:?}");
    let err = String::from_utf8_lossy(&launched.stderr);
    assert!(err.lines().any(|line| line == warning), "{err}");

    let file = home.opencode_installed();
    let launched = home.opencode(&bin, Some(SESSION), &[]);
    assert!(!String::from_utf8_lossy(&launched.stderr).contains(warning));

    // Another godel's plugin is not this one's, and a plugin no `cli.json`
    // lists is not loaded.
    std::fs::write(&file, bridge::opencode::installed("/elsewhere/godel")).unwrap();
    let launched = home.opencode(&bin, Some(SESSION), &[]);
    assert!(String::from_utf8_lossy(&launched.stderr).contains(warning));
    home.opencode_installed();
    let cli = home.dir.path().join("home/.config/opencode/cli.json");
    std::fs::write(&cli, "{}\n").unwrap();
    let launched = home.opencode(&bin, Some(SESSION), &[]);
    assert!(String::from_utf8_lossy(&launched.stderr).contains(warning));

    // Outside a session nothing is said.
    let outside = home.opencode(&bin, None, &[]);
    assert!(outside.stderr.is_empty(), "{outside:?}");
}

#[test]
fn opencode_line_publishes_its_usage() {
    let mut home = Home::new();
    home.start();
    home.moment("SessionStart");
    let usage = json!({"agent": "opencode", "cost_usd": 0.25, "context_pct": 40.0});
    let shown = home.verb(Some(SESSION), "line", &usage);
    assert!(shown.status.success(), "{shown:?}");
    assert!(text(&shown).is_empty(), "{shown:?}");
    assert_eq!(home.latest("usage")["cost_usd"], json!(0.25));
    assert_eq!(home.latest("usage")["context_pct"], json!(40.0));
}

/// Stands in for opencode's TUI: loads each plugin in `plugins`, each with a
/// context of its own, and plays `steps` to them all. A step is `route` (the
/// session the TUI shows, or null), `event` (a server event, its type and
/// data), `pause` or `end` (the TUI exits, which runs each plugin's cleanup).
/// The TUI is started as `opencode --session <launched>` where `launched` is
/// not empty. `roots` names the main session of each child. A start text is
/// refused for a session until its `session.created`, where `late` is set.
const OPENCODE_HARNESS: &str = r#"
const [, , plugins, launched, steps, roots, late] = process.argv;
process.argv = [process.argv[0], "opencode", ...(launched ? ["--session", launched] : [])];
const did = { sent: [], titles: [] };
const made = new Set();
const main = JSON.parse(roots);
let route = { type: "home" };
const handlers = [];
const cleanups = [];
for (const [index, path] of JSON.parse(plugins).entries()) {
  const { default: plugin } = await import(path);
  const ctx = {
    ui: { router: { current: () => route } },
    client: {
      session: {
        synthetic: async ({ sessionID, text }) => {
          if (late === "late" && !made.has(sessionID)) throw new Error("no such session");
          did.sent.push({ from: index, session: sessionID, text });
        },
        update: async ({ sessionID, title }) => { did.titles.push({ from: index, session: sessionID, title }); },
      },
    },
    data: {
      listen: (handler) => { handlers.push(handler); return () => {}; },
      session: { root: (id) => main[id] ?? id, get: () => undefined },
      location: { default: () => ({}), model: { sync: async () => {}, list: () => [] } },
    },
  };
  cleanups.push(await plugin.setup(ctx));
}
for (const [kind, one, two] of JSON.parse(steps)) {
  if (kind === "route") route = one === null ? { type: "home" } : { type: "session", sessionID: one };
  if (kind === "pause") await new Promise((resolve) => setTimeout(resolve, 1000));
  if (kind === "end") {
    for (const cleanup of cleanups) await cleanup?.();
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
  if (kind === "event") {
    if (one === "session.created") made.add(two.sessionID);
    for (const handler of handlers) await handler({ details: { type: one, data: two } });
  }
}
// A child a hung godel left would keep node waiting on its output.
process.stdout.write(JSON.stringify(did), () => process.exit(0));
"#;

impl Home {
    /// Runs the plugins at `plugins`, each a `tui.js`, in the stand-in TUI,
    /// started on `launched` where it is not empty, through `steps`, and
    /// gives what they did to opencode. The TUI inherits `env`, and `options`
    /// are the main session of each child, and `late` for a start text that
    /// is refused until its session is created.
    fn in_opencode(
        &self,
        plugins: &[&Path],
        launched: &str,
        env: &[(&str, &str)],
        steps: &Value,
        options: (&Value, &str),
    ) -> Value {
        let harness = self.dir.path().join("oc-harness.mjs");
        std::fs::write(&harness, OPENCODE_HARNESS).unwrap();
        // The plugin imports opencode's own package, which the stand-in gives.
        let loaded: Vec<String> = plugins
            .iter()
            .enumerate()
            .map(|(index, plugin)| {
                let dir = self.dir.path().join(format!("oc-plugin-{index}"));
                let modules = dir.join("node_modules/@opencode/plugin");
                std::fs::create_dir_all(&modules).unwrap();
                std::fs::write(dir.join("package.json"), r#"{"type":"module"}"#).unwrap();
                std::fs::write(
                    modules.join("package.json"),
                    r#"{"name":"@opencode/plugin","type":"module","exports":{"./tui":"./tui.js"}}"#,
                )
                .unwrap();
                std::fs::write(
                    modules.join("tui.js"),
                    "export const Plugin = { define: (plugin) => plugin };\n",
                )
                .unwrap();
                std::fs::copy(plugin, dir.join("tui.js")).unwrap();
                dir.join("tui.js").to_str().unwrap().to_owned()
            })
            .collect();
        let mut node = self.environment(Command::new("node"));
        node.arg(&harness)
            .arg(serde_json::to_string(&loaded).unwrap())
            .arg(launched)
            .arg(steps.to_string())
            .arg(options.0.to_string())
            .arg(options.1)
            .env("PATH", std::env::var_os("PATH").unwrap());
        for (name, value) in env {
            node.env(name, value);
        }
        let output = node
            .output()
            .expect("node runs the stand-in opencode; the tests need it on PATH");
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// A godel that records every call the plugin makes, in `log` as one line
    /// of its words and one of its input, and answers a hook with `answer`.
    fn recording_godel(&self, answer: &str) -> PathBuf {
        let fake = self.dir.path().join("fake");
        let out = self.dir.path().display();
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {out}/log\n\
                 printf '%s\\n' \"$(cat)\" >> {out}/log\n\
                 env > {out}/env\n\
                 if [ \"$2\" = hook ]; then printf '%s' '{answer}'; fi\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        fake
    }

    /// The calls `recording_godel` recorded: each its words and its input.
    fn calls(&self) -> Vec<(String, Value)> {
        let Ok(log) = std::fs::read_to_string(self.dir.path().join("log")) else {
            return Vec::new();
        };
        let lines: Vec<&str> = log.lines().collect();
        lines
            .chunks(2)
            .map(|call| (call[0].to_owned(), serde_json::from_str(call[1]).unwrap()))
            .collect()
    }

    /// A plugin text running `program`, written to a file of its own.
    fn plugin_running(&self, program: &Path) -> PathBuf {
        let file = self.dir.path().join("plugin-under-test.js");
        std::fs::write(
            &file,
            bridge::opencode::installed(program.to_str().unwrap()),
        )
        .unwrap();
        file
    }
}

/// A server event of `kind` for `session`, as the plugin is told it.
fn happens(kind: &str, session: &str, more: Value) -> Value {
    let mut data = json!({"sessionID": session});
    for (key, value) in more.as_object().unwrap() {
        data[key] = value.clone();
    }
    json!(["event", kind, data])
}

fn user_prompt(session: &str) -> Value {
    happens(
        "session.inbox.enqueued",
        session,
        json!({"item": {"type": "user"}}),
    )
}

#[test]
fn opencode_moments_carry_their_session() {
    let home = Home::new();
    let plugin = home.plugin_running(&home.recording_godel(""));
    let steps = json!([
        user_prompt(OWNED),
        happens("session.usage.updated", OWNED, json!({"cost": 0.5})),
        happens("session.execution.succeeded", OWNED, json!({})),
        // A child session, and a session of another TUI's, whose events are
        // the server's too.
        happens("session.tool.success", OTHER, json!({})),
    ]);
    // The TUI inherits a path and an id of an outer session; the plugin reads
    // neither.
    let env = [
        ("GODEL_PATH", "/elsewhere"),
        ("GODEL_OPENCODE_SESSION", OTHER),
    ];
    home.in_opencode(&[&plugin], OWNED, &env, &steps, (&json!({}), ""));
    let calls = home.calls();
    let words: Vec<&str> = calls.iter().map(|(words, _)| words.as_str()).collect();
    // The start, the prompt and the turn's end are the by-id hook's, and the
    // line is the by-id line's.
    assert_eq!(
        words,
        [
            "bridge hook --by-id opencode",
            "bridge hook --by-id opencode",
            "bridge hook --by-id opencode",
            "bridge line --by-id opencode",
        ]
    );
    let events: Vec<_> = calls[..3]
        .iter()
        .map(|(_, input)| input["event"].as_str().unwrap())
        .collect();
    assert_eq!(events, ["session_started", "prompt", "turn_end"]);
    for (_, input) in &calls {
        assert_eq!(input["agent"], json!("opencode"), "{input}");
        assert_eq!(input["session"], json!(OWNED), "{input}");
    }
    assert_eq!(calls[3].1["cost_usd"], json!(0.5));
}

#[test]
fn a_plugin_reports_only_the_sessions_its_tui_hosts() {
    let home = Home::new();
    let plugin = home.plugin_running(&home.recording_godel(""));
    let steps = json!([
        // Another terminal's session on the same server: not this TUI's.
        user_prompt(OTHER),
        happens("session.execution.succeeded", OTHER, json!({})),
        // A subagent of the TUI's own session, the way a main one's events go.
        happens("session.tool.success", "ses_child", json!({})),
        // Until this TUI shows it, as it does by opening it.
        ["route", OTHER],
        user_prompt(OTHER),
        // A session of no kind: an event that names none.
        ["event", "session.error", {}],
    ]);
    let roots = json!({"ses_child": OWNED});
    home.in_opencode(&[&plugin], OWNED, &[], &steps, (&roots, ""));
    let seen: Vec<(String, String)> = home
        .calls()
        .into_iter()
        .map(|(_, input)| {
            (
                input["session"].as_str().unwrap().to_owned(),
                input["event"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (OWNED.to_owned(), "session_started".to_owned()),
            ("ses_child".to_owned(), "tool_end".to_owned()),
            (OTHER.to_owned(), "session_started".to_owned()),
            (OTHER.to_owned(), "prompt".to_owned()),
        ]
    );
}

#[test]
fn a_start_text_waits_for_a_fresh_session_to_exist() {
    let home = Home::new();
    let plugin = home.plugin_running(&home.recording_godel(r#"{"told":"hello","title":"t"}"#));
    // The TUI starts on an id that opencode has not created yet.
    let steps = json!([
        user_prompt(OWNED),
        happens("session.created", OWNED, json!({})),
        happens("session.created", OWNED, json!({})),
        happens("session.renamed", OWNED, json!({"title": "something else"})),
    ]);
    let did = home.in_opencode(&[&plugin], OWNED, &[], &steps, (&json!({}), "late"));
    let sent = did["sent"].as_array().unwrap();
    assert_eq!(
        sent.len(),
        1,
        "told once, when the session was there: {did}"
    );
    assert_eq!(sent[0]["text"], json!("hello"));
    // The label is the session's title, again after opencode names it.
    assert_eq!(did["titles"].as_array().unwrap().len(), 3, "{did}");
}

#[test]
fn two_sessions_on_one_server_resolve_apart() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let first = home.start_session(&project, "one");
    let second = home.start_session(&project, "two");
    let third = home.start_session(&project, "three");
    own(&home, &first, "opencode", OWNED);
    own(&home, &second, "opencode", OTHER);
    own(&home, &third, "opencode", THIRD);
    let plugin = home.opencode_installed();
    // One TUI, one plugin, for the session it started on and the one it was
    // then taken to; a third session of the server's is another TUI's.
    let steps = json!([
        user_prompt(OWNED),
        happens("session.usage.updated", OWNED, json!({"cost": 0.5})),
        happens("session.execution.succeeded", OWNED, json!({})),
        ["route", OTHER],
        user_prompt(OTHER),
        happens("session.usage.updated", OTHER, json!({"cost": 0.25})),
        user_prompt(THIRD),
    ]);
    let did = home.in_opencode(&[&plugin], OWNED, &[], &steps, (&json!({}), ""));
    assert_eq!(home.latest_in(&second, "status")["state"], json!("working"));
    assert_ne!(
        home.latest_in(&first, "status")["state"],
        json!("working"),
        "its turn ended"
    );
    assert_eq!(home.latest_in(&first, "usage")["cost_usd"], json!(0.5));
    // Each session was told its own place, once, as itself.
    let sent = did["sent"].as_array().unwrap();
    assert_eq!(sent.len(), 2, "{did}");
    for (told, session, label) in [(0, OWNED, "notes/one"), (1, OTHER, "notes/two")] {
        assert_eq!(sent[told]["session"], json!(session), "{did}");
        let text = sent[told]["text"].as_str().unwrap();
        assert!(
            text.contains(&format!("You run in godel as {label} (")),
            "{text}"
        );
    }
    // The conversations kept are each its own, and the third was never started.
    assert_eq!(
        home.latest_in(&first, "conversation")["session"],
        json!(OWNED)
    );
    assert_eq!(
        home.latest_in(&second, "conversation")["session"],
        json!(OTHER)
    );
    let unhosted = home.godel(&["hub", "latest", "status", "--owner", &third, "--json"]);
    assert!(
        !unhosted.status.success()
            || serde_json::from_slice::<Value>(&unhosted.stdout)
                .unwrap()
                .get("value")
                .is_none_or(Value::is_null),
        "{unhosted:?}"
    );
}

#[test]
fn the_plugin_does_nothing_for_an_opencode_godel_does_not_own() {
    let mut home = Home::new();
    home.start();
    let plugin = home.opencode_installed();
    let steps = json!([
        user_prompt(OWNED),
        happens("session.execution.succeeded", OWNED, json!({})),
    ]);
    // An inherited path is no session of the plugin's, and the id is no one's.
    let env = [("GODEL_PATH", SESSION)];
    let did = home.in_opencode(&[&plugin], OWNED, &env, &steps, (&json!({}), ""));
    assert_eq!(did["sent"], json!([]), "{did}");
    let status = home.godel(&["hub", "latest", "status", "--owner", SESSION, "--json"]);
    assert!(
        !status.status.success()
            || serde_json::from_slice::<Value>(&status.stdout)
                .unwrap()
                .get("value")
                .is_none_or(Value::is_null),
        "{status:?}"
    );
    drop(home);

    // With no daemon at all, in the time of a start.
    let home = Home::new();
    let plugin = home.opencode_installed();
    let started = Instant::now();
    let did = home.in_opencode(&[&plugin], OWNED, &[], &steps, (&json!({}), ""));
    assert_eq!(did["sent"], json!([]), "{did}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn an_opencode_plugin_started_before_the_upgrade_still_reaches_the_hub() {
    let mut home = Home::new();
    home.start();
    // The plugin a launch wrote before the upgrade, as it was: it reads
    // `GODEL_PATH` and `GODEL_OPENCODE_SESSION`, speaks to the bare hook, and
    // is the only plugin its private server loads.
    let old = home.dir.path().join("opencode-old.js");
    let program = serde_json::to_string(env!("CARGO_BIN_EXE_godel")).unwrap();
    let text =
        include_str!("fixtures/opencode-launch.js").replacen("\"@GODEL_PROGRAM@\"", &program, 1);
    std::fs::write(&old, text).unwrap();
    let steps = json!([user_prompt(OWNED)]);
    let env = [("GODEL_PATH", SESSION), ("GODEL_OPENCODE_SESSION", OWNED)];
    let did = home.in_opencode(&[&old], "", &env, &steps, (&json!({}), ""));
    let told = did["sent"][0]["text"].as_str().unwrap();
    assert!(told.contains("You run in godel as /notes."), "{did}");
    assert_eq!(home.latest("status")["state"], json!("working"));

    // With the global plugin loaded beside it, which that session's id does
    // not belong to, the moment is told once: the old plugin by its path, the
    // new by an id godel does not own, which it ignores.
    let new = home.opencode_installed();
    let steps = json!([
        user_prompt(OWNED),
        happens("session.execution.succeeded", OWNED, json!({})),
    ]);
    let both = home.in_opencode(&[&old, &new], OWNED, &env, &steps, (&json!({}), ""));
    let from: Vec<u64> = both["sent"]
        .as_array()
        .unwrap()
        .iter()
        .map(|sent| sent["from"].as_u64().unwrap())
        .collect();
    assert_eq!(from, [0], "only the old plugin tells: {both}");
    assert_eq!(home.latest("status")["state"], json!("done"));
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

    /// Installs godel's extension for pi into the test's home.
    fn pi_installed(&self) {
        let output = self.godel(&["install", "pi"]);
        assert!(output.status.success(), "{output:?}");
    }

    /// Sends the pi extension's `event`, with the fields in `more`, as the
    /// session, and gives what the hook printed.
    fn pi_moment(&self, event: &str, more: Value) -> String {
        self.pi_moment_as(SESSION, event, more)
    }

    /// `pi_moment` as `session`, through the hook a session launched before
    /// the upgrade has, which reads its path.
    fn pi_moment_as(&self, session: &str, event: &str, more: Value) -> String {
        let mut input = json!({"agent": "pi", "event": event});
        for (key, value) in more.as_object().unwrap() {
            input[key] = value.clone();
        }
        let output = self.verb(Some(session), "hook", &input);
        assert!(output.status.success(), "{output:?}");
        text(&output)
    }
}

#[test]
fn pi_execs_the_agent_under_an_id_it_registered() {
    let mut home = Home::new();
    home.start();
    let bin = home.asking_agent_named("pi");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    home.pi_installed();
    let inside = home.pi(&bin, Some(&session));
    assert!(inside.status.success(), "{inside:?}");
    // No `-e`: the extension is pi's own, installed once.
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
    let id = home.minted();
    assert!(is_uuid_v4(&id), "{id}");
    // The session answered to the id as pi started.
    let seen: Value = serde_json::from_str(&home.read("whose")).unwrap();
    assert_eq!(seen, json!(session));
    assert_eq!(whose(&home, "pi", &id), json!(session));
    assert!(inside.stderr.is_empty(), "{inside:?}");

    // A second start mints another.
    assert!(home.pi(&bin, Some(&session)).status.success());
    assert_ne!(home.minted(), id);

    // Outside a session pi runs as it is.
    let outside = home.pi(&bin, None);
    assert!(outside.status.success(), "{outside:?}");
    assert_eq!(home.read("args"), "--model\nx\n");
    assert!(outside.stderr.is_empty(), "{outside:?}");
}

#[test]
fn a_conversation_pis_args_name_is_neither_minted_nor_registered() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent_named("pi");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    home.pi_installed();
    for named in [
        &["--session-id", C2][..],
        &["--session", "/s/c.jsonl"],
        &["--continue"],
        &["--resume"],
        &["--fork", "/s/c.jsonl"],
    ] {
        let launched = home
            .command()
            .args(["bridge", "pi"])
            .args(named)
            .env("PATH", &bin)
            .env("GODEL_PATH", &session)
            .output()
            .unwrap();
        assert!(launched.status.success(), "{named:?}: {launched:?}");
        let want: String = named.iter().map(|word| format!("{word}\n")).collect();
        assert_eq!(home.read("args"), want);
        says_unregistered(&launched, "pi");
        assert_eq!(whose(&home, "pi", C2), Value::Null);
    }
}

#[test]
fn an_id_that_cannot_be_registered_still_starts_pi() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent_named("pi");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let other = home.start_session(&project, "other");
    let file = home.transcript_of("c1.jsonl", PI_MESSAGE);
    home.pi_moment_as(
        &session,
        "session_start",
        json!({"session_id": C1, "session_file": file}),
    );
    own(&home, &other, "pi", C1);
    home.pi_installed();
    let launched = home.pi(&bin, Some(&session));
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(
        home.given(),
        ["--session", file.to_str().unwrap(), "--model", "x"]
    );
    let err = String::from_utf8_lossy(&launched.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(err.contains(C1), "{err}");
    assert_eq!(whose(&home, "pi", C1), json!(other));
    drop(home);

    // With no daemon at all.
    let home = Home::new();
    let bin = home.agent_named("pi");
    home.pi_installed();
    let launched = home.pi(&bin, Some(SESSION));
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
    let err = String::from_utf8_lossy(&launched.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
}

#[test]
fn pi_says_when_godels_extension_is_not_installed() {
    let home = Home::new();
    let bin = home.agent_named("pi");
    let warning = "godel's extension is not installed for pi; run godel install pi";
    let launched = home.pi(&bin, Some(SESSION));
    assert!(launched.status.success(), "{launched:?}");
    let err = String::from_utf8_lossy(&launched.stderr);
    assert!(err.lines().any(|line| line == warning), "{err}");

    home.pi_installed();
    let launched = home.pi(&bin, Some(SESSION));
    assert!(!String::from_utf8_lossy(&launched.stderr).contains(warning));

    // Another godel's extension is not this one's.
    let file = home.dir.path().join("home/.pi/agent/extensions/godel.ts");
    std::fs::write(&file, bridge::pi::installed("/elsewhere/godel")).unwrap();
    let launched = home.pi(&bin, Some(SESSION));
    assert!(String::from_utf8_lossy(&launched.stderr).contains(warning));

    // Outside a session nothing is said.
    std::fs::remove_file(file).unwrap();
    let outside = home.pi(&bin, None);
    assert!(outside.stderr.is_empty(), "{outside:?}");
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
    home.pi_installed();
    assert!(home.pi(&bin, Some(SESSION)).status.success());
    let resumed = file.to_str().unwrap();
    assert_eq!(home.given(), ["--session", resumed, "--model", "x"]);
    assert_eq!(home.latest("conversation")["resuming"], json!(true));

    // A resume pi refused, which fired no start, is not tried again; it
    // starts under a new id.
    assert!(home.pi(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);

    // A session file holding no message, in pi's shape, starts fresh; a
    // Claude Code transcript's message is none of pi's.
    let empty = home.transcript_of("c2.jsonl", MESSAGE);
    home.pi_moment(
        "before_agent_start",
        json!({"session_id": C2, "session_file": empty}),
    );
    assert!(home.pi(&bin, Some(SESSION)).status.success());
    assert_eq!(home.given(), ["--session-id", "ID", "--model", "x"]);
}

#[test]
fn pis_line_publishes_its_usage() {
    let mut home = Home::new();
    home.start();
    home.pi_moment("session_start", json!({}));
    let input = json!({"agent": "pi", "cost_usd": 0.75, "context_pct": 12.0});
    let output = home.verb(Some(SESSION), "line", &input);
    assert!(output.status.success(), "{output:?}");
    assert!(text(&output).is_empty(), "{output:?}");
    assert_eq!(
        home.latest("usage"),
        json!({"cost_usd": 0.75, "context_pct": 12.0, "limit_5h": null, "limit_week": null})
    );
}

/// A stand-in pi for the extension, run by node: it loads the extension,
/// fires each event given in turn with a session context, and prints what
/// the extension did to pi. A step that names an id as its third word is a
/// switch to a new session, as pi's `/new` makes it: the extension is loaded
/// afresh, as pi loads it for each session, and the id is the new session's.
const PI_HARNESS: &str = r#"
const [, , extension, first, file, steps] = process.argv;
const { default: load } = await import(extension);
let handlers = {};
const did = { sent: [], names: [], status: [], handlers: 0, on: [] };
let name;
let id = first;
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
for (const [event, payload, next] of JSON.parse(steps)) {
  if (next !== undefined) {
    id = next;
    handlers = {};
    await load(pi);
  }
  if (event === "pause") await new Promise((resolve) => setTimeout(resolve, 1000));
  for (const handler of handlers[event] ?? []) await handler(payload, ctx);
}
// A child a hung godel left would keep node waiting on its output.
process.stdout.write(JSON.stringify(did), () => process.exit(0));
"#;

impl Home {
    /// Runs the extension at `extension` in the stand-in pi, as the pi
    /// session `id`, through `steps`, and gives what it did to pi. `path` is
    /// the `GODEL_PATH` pi inherits, if any.
    fn in_pi(&self, extension: &Path, id: &str, path: Option<&str>, steps: &Value) -> Value {
        let harness = self.dir.path().join("harness.mjs");
        std::fs::write(&harness, PI_HARNESS).unwrap();
        // node reads a `.mjs` file as a module wherever it lies.
        let module = self.dir.path().join("extension.mjs");
        std::fs::copy(extension, &module).unwrap();
        let file = self.transcript_of("pi.jsonl", PI_MESSAGE);
        let mut node = self.environment(Command::new("node"));
        node.arg(&harness)
            .arg(&module)
            .arg(id)
            .arg(&file)
            .arg(steps.to_string())
            .env("PATH", std::env::var_os("PATH").unwrap());
        if let Some(path) = path {
            node.env("GODEL_PATH", path);
        }
        let output = node
            .output()
            .expect("node runs the stand-in pi; the tests need it on PATH");
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// The extension `godel install pi` writes for this godel.
    fn pi_extension(&self) -> PathBuf {
        self.pi_installed();
        self.dir.path().join("home/.pi/agent/extensions/godel.ts")
    }

    /// `latest` of the topic `name` of `session`.
    fn latest_in(&self, session: &str, name: &str) -> Value {
        let output = self.godel(&["hub", "latest", name, "--owner", session, "--json"]);
        assert!(output.status.success(), "{output:?}");
        let entry: Value = serde_json::from_slice(&output.stdout).unwrap();
        entry["value"].clone()
    }

    /// A session of the project `notes`, as the pi session `id`, with an
    /// extension installed.
    fn pi_session(&mut self, id: &str) -> (String, PathBuf) {
        let project = self.make("notes");
        let session = self.start_session(&project, "scribe");
        own(self, &session, "pi", id);
        let extension = self.pi_extension();
        (session, extension)
    }
}

#[test]
fn pi_moments_carry_the_pi_session() {
    let home = Home::new();
    // A godel that records what the extension runs it with.
    let fake = home.dir.path().join("fake");
    let out = home.dir.path().display();
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {out}/words-$2\ncat > {out}/input-$2\n\
             env > {out}/env\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let extension = home.dir.path().join("fake.ts");
    std::fs::write(&extension, bridge::pi::installed(fake.to_str().unwrap())).unwrap();
    let steps = json!([["session_start", {"reason": "startup"}]]);
    home.in_pi(&extension, C1, None, &steps);
    // The hook is the by-id one, for pi, however the extension was started.
    assert!(
        home.read("words-hook")
            .starts_with("bridge\nhook\n--by-id\npi\n")
    );
    let input: Value = serde_json::from_str(&home.read("input-hook")).unwrap();
    assert_eq!(input["agent"], json!("pi"));
    assert_eq!(input["event"], json!("session_start"));
    assert_eq!(input["session"], json!(C1));
    assert_eq!(input["session_id"], json!(C1));
    assert_eq!(input.get("handed"), None, "{input}");
    // It names no `GODEL_PATH` of its own.
    let env = home.read("env");
    assert!(
        !env.lines().any(|line| line.starts_with("GODEL_PATH=")),
        "{env}"
    );

    // Every one of them carries it: a call that has no context of its own,
    // after one that had, and the status line's, which is `line --by-id pi`.
    let steps = json!([
        ["session_start", {}],
        ["tool_execution_end", {}],
        ["agent_settled", {}],
    ]);
    home.in_pi(&extension, C2, None, &steps);
    let input: Value = serde_json::from_str(&home.read("input-hook")).unwrap();
    assert_eq!(input["event"], json!("agent_settled"));
    assert_eq!(input["session"], json!(C2));
    let steps = json!([
        ["session_start", {}],
        ["message_end", {"message": {"role": "assistant"}}],
        // The line is not waited for, so the stand-in waits for it.
        ["pause", {}],
    ]);
    home.in_pi(&extension, C2, None, &steps);
    assert!(
        home.read("words-line")
            .starts_with("bridge\nline\n--by-id\npi\n")
    );
    let input: Value = serde_json::from_str(&home.read("input-line")).unwrap();
    assert_eq!(input["session"], json!(C2));
}

#[test]
fn a_pi_new_session_hands_over_by_its_old_id() {
    let mut home = Home::new();
    home.start();
    let (session, extension) = home.pi_session(C1);
    // pi's `/new` shuts the first session down and loads the extension afresh
    // for the second, which holds no memory of the first.
    let steps = json!([
        ["session_start", {"reason": "startup"}],
        ["session_start", {"reason": "new"}, C2],
        ["before_agent_start", {"messageType": "user"}],
    ]);
    let did = home.in_pi(&extension, C1, None, &steps);
    assert_eq!(whose(&home, "pi", C2), json!(session));
    assert_eq!(whose(&home, "pi", C1), Value::Null, "the old id is let go");
    // The new conversation goes on as the session: told again, and working.
    assert_eq!(did["sent"].as_array().unwrap().len(), 2, "{did}");
    assert_eq!(
        home.latest_in(&session, "status")["state"],
        json!("working")
    );

    // A start that is not a `new` hands nothing over, and a new session whose
    // old id godel does not know takes nothing.
    let strange = json!([["session_start", {"reason": "startup"}, "other"]]);
    home.in_pi(&extension, C2, None, &strange);
    assert_eq!(whose(&home, "pi", "other"), Value::Null);
    let steps = json!([
        ["session_start", {"reason": "startup"}, "unknown"],
        ["session_start", {"reason": "new"}, "next"],
    ]);
    let did = home.in_pi(&extension, "unknown", None, &steps);
    assert_eq!(did["sent"], json!([]), "{did}");
    assert_eq!(whose(&home, "pi", "next"), Value::Null);
    assert_eq!(whose(&home, "pi", C2), json!(session));
}

#[test]
fn the_extension_carries_pis_events_to_the_hub() {
    let mut home = Home::new();
    home.start();
    let (session, extension) = home.pi_session(C1);
    let steps = json!([
        ["session_start", {"reason": "startup"}],
        ["before_agent_start", {"messageType": "custom"}],
        ["before_agent_start", {"messageType": "user"}],
        ["tool_execution_end", {"toolName": "bash", "isError": false}],
        ["message_end", {"message": {"role": "assistant", "usage": {"cost": {"total": 1.0}}}}],
        ["turn_end", {"outcome": "error"}],
        ["agent_settled", {"aborted": false}],
    ]);
    let did = home.in_pi(&extension, C1, None, &steps);
    let sent = did["sent"].as_array().unwrap();
    assert_eq!(sent.len(), 1, "told once, at the start: {did}");
    assert_eq!(sent[0]["customType"], json!("godel"));
    assert_eq!(sent[0]["display"], json!(false));
    assert!(
        sent[0]["content"]
            .as_str()
            .unwrap()
            .contains("You run in godel as notes/scribe"),
        "{did}"
    );
    let file = home.dir.path().join("pi.jsonl");
    assert_eq!(
        home.latest_in(&session, "conversation"),
        json!({"id": C1, "transcript": file, "resuming": false})
    );
    // The two replies the session holds, and the one that just ended, which
    // pi keeps only after its handlers.
    assert_eq!(home.latest_in(&session, "usage")["cost_usd"], json!(1.75));
    assert_eq!(
        home.latest_in(&session, "usage")["context_pct"],
        json!(12.0)
    );
    assert_eq!(did["status"], json!([]), "pi's footer is untouched: {did}");
    // The last turn's error fails the run.
    assert_eq!(
        home.latest_in(&session, "status"),
        json!({"state": "failed"})
    );

    // A prompt begins a turn, a tool works in it, and a run that settles
    // with no report since the prompt owes one: the report before it is the
    // last turn's.
    let report = json!({"summary": "s", "produced": "p", "checks": "c", "needs_you": ""});
    let output = home
        .command()
        .env("GODEL_PATH", &session)
        .args(["hub", "publish", "report", &report.to_string()])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let run = json!([
        ["before_agent_start", {"messageType": "user"}],
        ["tool_execution_end", {"toolName": "bash", "isError": false}],
        ["agent_settled", {"aborted": false}],
    ]);
    home.in_pi(&extension, C1, None, &run);
    assert_eq!(
        home.latest_in(&session, "status"),
        json!({"state": "done", "report": "missing"})
    );

    // A dialog waits on the user, and a compaction tells the model again.
    let compacted = json!([
        ["ui_prompt_start", {"title": "Allow?", "kind": "confirm"}],
        ["session_compact", {"reason": "threshold"}],
    ]);
    let did = home.in_pi(&extension, C1, None, &compacted);
    assert_eq!(
        home.latest_in(&session, "status"),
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
    home.in_pi(&extension, C1, None, &quit);
    assert_eq!(
        home.latest_in(&session, "status"),
        json!({"state": "ended"})
    );
}

#[test]
fn the_extension_listens_to_every_event_it_reads() {
    let home = Home::new();
    let extension = home.pi_extension();
    let did = home.in_pi(&extension, C1, None, &json!([]));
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
    own(&home, &session, "pi", C1);
    let extension = home.pi_extension();
    let did = home.in_pi(&extension, C1, None, &json!([["session_start", {}]]));
    assert_eq!(did["names"], json!(["proj/s"]), "{did}");
    let told = did["sent"][0]["content"].as_str().unwrap();
    assert!(told.contains("You run in godel as proj/s"), "{told}");
}

#[test]
fn the_extension_does_nothing_for_a_pi_godel_does_not_own() {
    let mut home = Home::new();
    home.start();
    let (session, extension) = home.pi_session(C1);
    // An id godel does not know, in a pi that inherited a session's path: the
    // path is no business of the installed extension's.
    let steps = json!([
        ["session_start", {"reason": "startup"}],
        ["before_agent_start", {"messageType": "user"}],
        ["agent_settled", {}],
    ]);
    let did = home.in_pi(&extension, C2, Some(&session), &steps);
    assert_eq!(did["sent"], json!([]), "{did}");
    assert_eq!(did["names"], json!([]), "{did}");
    assert_eq!(did["status"], json!([]), "{did}");
    let status = home.godel(&["hub", "latest", "status", "--owner", &session, "--json"]);
    assert!(
        !status.status.success(),
        "nothing was published: {status:?}"
    );

    // Nor with no daemon at all.
    let home = Home::new();
    let extension = home.pi_extension();
    let did = home.in_pi(&extension, C1, None, &json!([["session_start", {}]]));
    assert_eq!(did["sent"], json!([]), "{did}");
}

#[test]
fn an_extension_started_before_the_upgrade_still_reaches_the_hub() {
    let mut home = Home::new();
    home.start();
    // The extension a launch wrote before the upgrade, as it was: it reads
    // `GODEL_PATH`, speaks to the bare hook, and sends no session.
    let old = home.dir.path().join("pi-old.js");
    let program = serde_json::to_string(env!("CARGO_BIN_EXE_godel")).unwrap();
    let text = include_str!("fixtures/pi-launch.js").replacen("\"@GODEL_PROGRAM@\"", &program, 1);
    std::fs::write(&old, text).unwrap();
    let steps = json!([
        ["session_start", {"reason": "startup"}],
        ["before_agent_start", {"messageType": "user"}],
    ]);
    let did = home.in_pi(&old, C1, Some(SESSION), &steps);
    let told = did["sent"][0]["content"].as_str().unwrap();
    assert!(told.contains("You run in godel as /notes."), "{did}");
    assert_eq!(home.latest("status")["state"], json!("working"));

    // With the global extension installed beside it, in a session that now
    // owns the id, each moment is told once: the old extension by its path,
    // the new by the id, and neither stands in for the other.
    let project = home.make("proj");
    let session = home.start_session(&project, "s");
    own(&home, &session, "pi", C1);
    let new = home.pi_extension();
    let by_id = home.in_pi(&new, C1, Some(&session), &json!([["session_start", {}]]));
    assert_eq!(by_id["sent"].as_array().unwrap().len(), 1, "{by_id}");
    let by_path = home.in_pi(&old, C1, Some("/notes"), &json!([["session_start", {}]]));
    assert_eq!(by_path["sent"].as_array().unwrap().len(), 1, "{by_path}");
    assert_eq!(home.latest_in(&session, "status")["state"], json!("idle"));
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
    std::fs::write(&extension, bridge::pi::installed(hung.to_str().unwrap())).unwrap();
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
    let did = home.in_pi(&extension, C1, None, &steps);
    let took = began.elapsed();
    // One 5 s deadline, against the 25 s that five in turn would take.
    assert!(took < Duration::from_secs(15), "{took:?}");
    assert_eq!(did["sent"], json!([]), "{did}");
}

#[test]
fn a_resumed_pi_session_registers_the_kept_id() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent_named("pi");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let file = home.transcript_of("c1.jsonl", PI_MESSAGE);
    home.pi_moment_as(
        &session,
        "session_start",
        json!({"session_id": C1, "session_file": file}),
    );
    assert_eq!(whose(&home, "pi", C1), Value::Null);
    home.pi_installed();
    assert!(home.pi(&bin, Some(&session)).status.success());
    assert_eq!(
        home.given(),
        ["--session", file.to_str().unwrap(), "--model", "x"]
    );
    assert_eq!(whose(&home, "pi", C1), json!(session));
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

    /// The arguments `bridge codex` gave the stand-in.
    fn codex_given(&self) -> Vec<String> {
        self.read("args").lines().map(str::to_owned).collect()
    }

    /// Where codex's shared server listens, in the test's home.
    fn codex_socket(&self) -> PathBuf {
        self.dir
            .path()
            .join("home/.codex/app-server-control/app-server-control.sock")
    }

    /// Serves codex's shared server in the test's home, where it hands out the
    /// thread `T1`; what it was asked is in the file `server`, a line for
    /// each request, `<method> <params>`.
    fn codex_server(&self) {
        let socket = self.codex_socket();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let log = self.dir.path().join("server");
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = log.clone();
                std::thread::spawn(move || serve_codex(stream, &log));
            }
        });
    }

    /// Installs godel's hooks into codex's `hooks.json` in the test's home.
    fn codex_installed(&self) -> Output {
        let output = self.godel(&["install", "codex"]);
        assert!(output.status.success(), "{output:?}");
        output
    }

    /// Runs `bridge <verb> codex` as the session with Codex's hook input for
    /// `event`, with the fields in `more`, and gives what it printed.
    fn codex_hook(&self, verb: &str, event: &str, more: Value) -> String {
        self.codex_hook_in(SESSION, verb, event, more)
    }

    /// `codex_hook` as `session`.
    fn codex_hook_in(&self, session: &str, verb: &str, event: &str, more: Value) -> String {
        let mut input = json!({"hook_event_name": event, "cwd": "/", "model": "gpt"});
        for (key, value) in more.as_object().unwrap() {
            input[key] = value.clone();
        }
        let mut child = self
            .command()
            .args(["bridge", verb, "codex"])
            .env("GODEL_PATH", session)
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
fn a_new_codex_session_is_registered_and_resumed_by_id() {
    let mut home = Home::new();
    home.start();
    home.codex_server();
    home.codex_installed();
    let bin = home.asking_agent_named("codex");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let launched = home.codex(&bin, Some(&session), &["--model", "x"]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(text_of(&launched.stderr), "");
    assert_eq!(home.codex_given(), ["resume", T1, "--model", "x"]);
    // Codex, as it starts, already finds its session by the thread's id.
    let seen: Value = serde_json::from_str(&home.read("whose")).unwrap();
    assert_eq!(seen, json!(session));
    assert_eq!(whose(&home, "codex", T1), json!(session));
    // The thread was started in the session's folder and named as godel
    // shows the session.
    let asked = asked(&home);
    let methods: Vec<&str> = asked.iter().map(|(method, _)| method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "thread/start",
            "thread/name/set"
        ]
    );
    assert_eq!(asked[2].1, json!({"cwd": folder_of(&home, "notes")}));
    assert_eq!(asked[3].1, json!({"threadId": T1, "name": "notes/scribe"}));
}

#[test]
fn a_codex_prompt_is_resumed_in_the_new_thread() {
    let mut home = Home::new();
    home.start();
    home.codex_server();
    home.codex_installed();
    let bin = home.agent_named("codex");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let launched = home.codex(&bin, Some(&session), &["-m", "x", "some prompt"]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(home.codex_given(), ["resume", T1, "-m", "x", "some prompt"]);
    assert_eq!(whose(&home, "codex", T1), json!(session));
}

#[test]
fn the_codex_launcher_passes_no_config_overrides() {
    let mut home = Home::new();
    home.start();
    home.codex_installed();
    let bin = home.agent_named("codex");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    // With the shared server, and without it.
    for served in [false, true] {
        if served {
            home.codex_server();
        }
        let launched = home.codex(&bin, Some(&session), &["--model", "x"]);
        assert!(launched.status.success(), "{launched:?}");
        let given = home.codex_given();
        assert!(given.contains(&"x".to_owned()), "{given:?}");
        for arg in &given {
            assert!(
                arg != "-c" && arg != "--config" && !arg.contains("hooks"),
                "{given:?}"
            );
        }
    }
}

#[test]
fn a_codex_that_finds_no_server_runs_as_it_is_and_says_so() {
    let mut home = Home::new();
    home.start();
    home.codex_installed();
    let bin = home.asking_agent_named("codex");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let launched = home.codex(&bin, Some(&session), &["--model", "x"]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(home.codex_given(), ["--model", "x"]);
    let said = text_of(&launched.stderr);
    assert!(
        said.lines()
            .any(|line| line
                == "codex's shared server is not reachable; this session runs unregistered, and its godel calls do not act as the session"),
        "{said}"
    );
    assert_eq!(whose(&home, "codex", T1), Value::Null);
}

#[test]
fn codex_says_when_godels_hooks_are_not_installed() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent_named("codex");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let note = "godel's hooks are not installed for codex; run godel install codex";
    let before = home.codex(&bin, Some(&session), &[]);
    assert!(before.status.success(), "{before:?}");
    assert!(text_of(&before.stderr).contains(note), "{before:?}");
    home.codex_installed();
    let after = home.codex(&bin, Some(&session), &[]);
    assert!(!text_of(&after.stderr).contains(note), "{after:?}");
    // Outside a session there is nothing to install for.
    let outside = home.codex(&bin, None, &[]);
    assert_eq!(text_of(&outside.stderr), "");
}

#[test]
fn a_codex_whose_args_name_a_thread_starts_and_registers_none() {
    let mut home = Home::new();
    home.start();
    home.codex_server();
    home.codex_installed();
    let bin = home.agent_named("codex");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    for args in [&["resume", "--last"][..], &["fork", C2], &["exec", "hi"]] {
        let launched = home.codex(&bin, Some(&session), args);
        assert!(launched.status.success(), "{launched:?}");
        assert_eq!(home.codex_given(), args);
        says_unregistered(&launched, "codex");
    }
    assert_eq!(asked(&home), []);
    assert_eq!(whose(&home, "codex", C2), Value::Null);
    assert_eq!(whose(&home, "codex", T1), Value::Null);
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
fn a_reopened_codex_session_resumes_its_conversation_and_registers_it() {
    let mut home = Home::new();
    home.start();
    home.codex_installed();
    let bin = home.agent_named("codex");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let rollout = home.transcript_of("rollout.jsonl", CODEX_MESSAGE);
    let start = json!({"session_id": C1, "transcript_path": rollout});
    // As a session started before the upgrade sent it, by GODEL_PATH.
    home.codex_hook_in(&session, "hook", "SessionStart", start.clone());
    assert_eq!(whose(&home, "codex", C1), Value::Null);
    let launched = home.codex(&bin, Some(&session), &["--model", "x"]);
    assert!(launched.status.success(), "{launched:?}");
    // No server was there to start a thread, and none was needed.
    assert_eq!(text_of(&launched.stderr), "");
    assert_eq!(home.codex_given(), ["resume", C1, "--model", "x"]);
    assert_eq!(whose(&home, "codex", C1), json!(session));
    assert_eq!(
        home.latest_in(&session, "conversation")["resuming"],
        json!(true)
    );

    // A resume Codex refused, which fired no start, is not tried again: the
    // session starts a thread of its own.
    home.codex_server();
    assert!(home.codex(&bin, Some(&session), &[]).status.success());
    assert_eq!(home.codex_given(), ["resume", T1]);
    assert_eq!(asked(&home).len(), 4);

    // A rollout holding no message, in Codex's shape, starts fresh; a Claude
    // Code transcript's message is none of Codex's.
    let empty = home.transcript_of("c2.jsonl", MESSAGE);
    home.codex_hook_in(
        &session,
        "hook",
        "UserPromptSubmit",
        json!({"session_id": C2, "transcript_path": empty}),
    );
    assert!(home.codex(&bin, Some(&session), &[]).status.success());
    assert_eq!(home.codex_given(), ["resume", T1]);
    // 4 calls for the first start_thread, 3 for UserPromptSubmit's out-of-band
    // thread/name/set, and 4 for the second start_thread.
    let calls = asked(&home);
    assert_eq!(calls.len(), 11);
    assert_eq!(calls[6].0, "thread/name/set");
    assert_eq!(calls[6].1["threadId"], json!(C2));
}

/// Runs `bridge line --by-id codex` outside any session, with `input` on
/// stdin, and gives what it printed; it always exits 0.
fn codex_line_by_id(home: &Home, extra: &[&str], input: &Value) -> String {
    let mut child = home
        .command()
        .args(["bridge", "line", "--by-id", "codex"])
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.to_string().as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    text(&output)
}

#[test]
fn codexs_installed_line_publishes_the_rollouts_usage_and_prints_nothing() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "codex", C1);
    let count = json!({"type": "event_msg", "payload": {"type": "token_count",
        "info": {"last_token_usage": {"total_tokens": 12_000}, "model_context_window": 100_000},
        "rate_limits": {
            "primary": {"used_percent": 21.0, "window_minutes": 300},
            "secondary": {"used_percent": 3.0, "window_minutes": 10080}}}});
    let rollout = home.transcript_of("rollout.jsonl", &format!("{CODEX_MESSAGE}{count}\n"));
    let stop = |id: &str, event: &str| json!({"hook_event_name": event, "session_id": id, "transcript_path": rollout});
    // The session's topics are declared by its start.
    by_id(
        &home,
        "codex",
        &json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C1}),
    );
    // An id no session owns publishes nothing, prints nothing, and does not
    // run a `--then` of a user's.
    let unowned = codex_line_by_id(&home, &["--then", "echo theirs"], &stop(C2, "Stop"));
    assert_eq!(unowned, "");
    assert_eq!(home.latest_in(&session, "usage"), Value::Null);

    for event in ["Stop", "Interrupt"] {
        let printed = codex_line_by_id(&home, &[], &stop(C1, event));
        assert_eq!(printed, "", "{event}");
        assert_eq!(
            home.latest_in(&session, "usage"),
            json!({"cost_usd": null, "context_pct": 12.0, "limit_5h": 21.0, "limit_week": 3.0}),
            "{event}"
        );
    }
    // A rollout with no usage in it leaves the known one.
    let none = home.transcript_of("none.jsonl", CODEX_MESSAGE);
    let input = json!({"hook_event_name": "Stop", "session_id": C1, "transcript_path": none});
    assert_eq!(
        codex_line_by_id(&home, &["--then", "echo theirs"], &input),
        ""
    );
    assert_eq!(
        home.latest_in(&session, "usage")["context_pct"],
        json!(12.0)
    );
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

/// The thread the fake shared server starts.
const T1: &str = "019a1d01-6441-75d3-9f12-ccece89962c3";

/// One client of the fake shared server of codex's: the WebSocket upgrade,
/// then JSON-RPC in masked text frames, each request answered and logged.
fn serve_codex(mut stream: std::os::unix::net::UnixStream, log: &Path) {
    use std::io::{BufRead as _, BufReader, Read as _};
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
    }
    let upgraded =
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
    stream.write_all(upgraded.as_bytes()).unwrap();
    let reply = |stream: &mut std::os::unix::net::UnixStream, id: &Value, result: Value| {
        let text = json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
        assert!(text.len() < 126);
        let mut out = vec![0x81, text.len() as u8];
        out.extend_from_slice(text.as_bytes());
        stream.write_all(&out).unwrap();
    };
    loop {
        let mut head = [0u8; 2];
        if reader.read_exact(&mut head).is_err() {
            return;
        }
        let mut length = usize::from(head[1] & 0x7f);
        if length == 126 {
            let mut more = [0u8; 2];
            reader.read_exact(&mut more).unwrap();
            length = usize::from(u16::from_be_bytes(more));
        }
        let mut mask = [0u8; 4];
        reader.read_exact(&mut mask).unwrap();
        let mut payload = vec![0u8; length];
        reader.read_exact(&mut payload).unwrap();
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
        if head[0] & 0x0f != 1 {
            continue;
        }
        let request: Value = serde_json::from_slice(&payload).unwrap();
        let method = request["method"].as_str().unwrap();
        let mut logged = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .unwrap();
        writeln!(logged, "{method} {}", request["params"]).unwrap();
        match method {
            "initialize" => reply(&mut stream, &request["id"], json!({"userAgent": "fake"})),
            "thread/start" => reply(&mut stream, &request["id"], json!({"thread": {"id": T1}})),
            "thread/name/set" => reply(&mut stream, &request["id"], json!({})),
            _ => {}
        }
    }
}

/// How the shared server was asked, one `method params` line per request;
/// empty where it was never reached.
fn asked(home: &Home) -> Vec<(String, Value)> {
    let Ok(text) = std::fs::read_to_string(home.dir.path().join("server")) else {
        return Vec::new();
    };
    text.lines()
        .map(|line| {
            let (method, params) = line.split_once(' ').unwrap();
            (method.to_owned(), serde_json::from_str(params).unwrap())
        })
        .collect()
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn an_agent_never_inherits_godel_path() {
    let mut home = Home::new();
    home.start();
    home.codex_server();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let ids = [
        "CLAUDE_CODE_SESSION_ID",
        "PI_SESSION_ID",
        "OPENCODE_SESSION_ID",
        "CODEX_SESSION_ID",
        "ANTIGRAVITY_CONVERSATION_ID",
    ];
    for agent in ["claude", "pi", "opencode", "codex", "agy"] {
        let bin = home.dir.path().join(format!("{agent}-bin"));
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join(agent);
        let record = home.dir.path().join(format!("{agent}.env"));
        let partial = bin.join(format!("{agent}.new"));
        std::fs::write(
            &partial,
            format!("#!/bin/sh\n/usr/bin/env > {}\n", record.display()),
        )
        .unwrap();
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&partial, &script).unwrap();

        let mut command = home.command();
        command
            .args(["bridge", agent])
            .env("PATH", &bin)
            .env("GODEL_PATH", &session);
        for name in ids {
            command.env(name, "stray");
        }
        let launched = command.output().unwrap();
        assert!(launched.status.success(), "{agent}: {launched:?}");
        let seen = std::fs::read_to_string(&record).unwrap();
        for line in seen.lines() {
            let name = line.split('=').next().unwrap();
            assert!(
                name != "GODEL_PATH" && !ids.contains(&name),
                "{agent} inherited {line}"
            );
        }
    }
}

/// That a launcher, whose arguments name a conversation of their own, said
/// once that it runs unregistered, and that the agent's godel calls do not act
/// as the session.
fn says_unregistered(launched: &Output, agent: &str) {
    let said = text_of(&launched.stderr);
    let lines: Vec<&str> = said
        .lines()
        .filter(|line| line.contains("this session runs unregistered"))
        .collect();
    assert_eq!(lines.len(), 1, "{said}");
    assert!(lines[0].contains(agent), "{said}");
    assert!(
        lines[0].contains("its godel calls do not act as the session"),
        "{said}"
    );
}

#[test]
fn godel_guide_board_needs_no_daemon() {
    // Past finding its caller, the board page reads neither part.
    let home = Home::new();
    let output = home
        .command()
        .args(["guide", "board"])
        .env("GODEL_PATH", SESSION)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let page = text(&output);
    assert!(
        page.contains("godel hub subscribe --owner /notes --json\n"),
        "{page}"
    );
}

#[test]
fn godel_guide_board_gives_calls_that_start_end_and_restart_a_board() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let scribe = home.start_session(&project, "scribe");
    let as_scribe = |words: &[&str]| {
        home.command()
            .args(words)
            .env("GODEL_PATH", &scribe)
            .output()
            .unwrap()
    };
    let output = as_scribe(&["guide", "board"]);
    assert!(output.status.success(), "{output:?}");
    let page = text(&output);
    let subscribe = format!("    godel hub subscribe --owner {project} --json\n");
    assert!(page.contains(&subscribe), "{page}");
    // The start call, pasted as printed by the session, starts a plain
    // process in the project; only the program it runs is the board's own.
    let start = page
        .lines()
        .find(|line| line.trim_start().starts_with("godel workspaces start "))
        .unwrap_or_else(|| panic!("no start call in:\n{page}"));
    let [head, value, " ", kind, ""] = start.split('\'').collect::<Vec<_>>()[..] else {
        panic!("the start call quotes only its command and kind: {start}");
    };
    let value: Value = serde_json::from_str(value).expect("a command");
    assert_eq!(value["argv"][0], "python3", "{start}");
    let command = json!({"argv": ["sleep", "30"], "env": []}).to_string();
    let mut words: Vec<&str> = head.split_whitespace().skip(1).collect();
    words.extend([command.as_str(), kind, "--json"]);
    let started = as_scribe(&words);
    assert!(started.status.success(), "{started:?}");
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let board = started["path"].as_str().expect("a path").to_owned();
    assert!(
        board.starts_with(&format!("{project}/")) && !board.starts_with(&scribe),
        "{board}"
    );
    // The board, calling as itself, reads the whole project.
    let mut reader = home
        .command()
        .args(subscribe.split_whitespace().skip(1))
        .env("GODEL_PATH", &board)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let lines = std::io::BufReader::new(reader.stdout.take().unwrap());
    let live = std::io::BufRead::lines(lines)
        .map_while(Result::ok)
        .any(|line| line.starts_with("{\"Live\""));
    let _ = reader.kill();
    let read = reader.wait_with_output().unwrap();
    assert!(live, "{}", String::from_utf8_lossy(&read.stderr));
    // The session looks at the board it started, with the page's own call.
    // No view shows the project's tab here, so it sees the start size, 24 by
    // 80, which the page says is not yet the pane's.
    let look = page
        .lines()
        .find(|line| line.starts_with("    godel screen "))
        .unwrap_or_else(|| panic!("no look call in:\n{page}"));
    let looked = |at: &str| {
        let look = look.replace("BOARD_PATH", at);
        as_scribe(&look.split_whitespace().skip(1).collect::<Vec<_>>())
    };
    let shown = looked(&board);
    assert!(shown.status.success(), "{shown:?}");
    let shown = text(&shown);
    assert_eq!(shown.lines().next(), Some("24x80"), "{shown}");
    assert_eq!(shown.lines().count(), 25, "{shown}");
    // Once a view shows the tab, its resize gives the board its pane's size,
    // and the next look sees that size.
    let resized = home.godel(&["workspaces", "resize", &board, r#"{"rows":37,"cols":65}"#]);
    assert!(resized.status.success(), "{resized:?}");
    let shown = text(&looked(&board));
    assert_eq!(shown.lines().next(), Some("37x65"), "{shown}");
    assert_eq!(shown.lines().count(), 38, "{shown}");
    // To change it: end it at that path, and start it again the same way,
    // which prints a new path; the old one shows nothing.
    assert!(
        page.contains("    godel workspaces end BOARD_PATH\n"),
        "{page}"
    );
    let ended = as_scribe(&["workspaces", "end", &board]);
    assert!(ended.status.success(), "{ended:?}");
    let again = as_scribe(&words);
    assert!(again.status.success(), "{again:?}");
    let again: Value = serde_json::from_slice(&again.stdout).unwrap();
    let again = again["path"].as_str().expect("a path").to_owned();
    assert_ne!(again, board);
    assert_eq!(looked(&board).status.code(), Some(1));
    let shown = text(&looked(&again));
    assert_eq!(shown.lines().next(), Some("24x80"), "{shown}");
    let _ = home.godel(&["workspaces", "end", &again]);
}

/// agy's conversation ids, UUIDs.
const A1: &str = "af409bb7-c3cc-42b2-8a2e-9cf078fd9e8a";
const A2: &str = "2ab68cb9-9ab0-4c3f-a085-f919d38f2bf2";
/// An agy transcript's first records, its first message last.
const AGY_MESSAGE: &str = "{\"type\":\"SYSTEM_MESSAGE\",\"content\":\"x\"}\n\
     {\"type\":\"USER_INPUT\",\"content\":\"hi\"}\n";

impl Home {
    fn agy(&self, bin: &Path, session: Option<&str>, args: &[&str]) -> Output {
        let mut command = self.command();
        command.args(["bridge", "agy"]).args(args).env("PATH", bin);
        if let Some(session) = session {
            command.env("GODEL_PATH", session);
        }
        command.output().unwrap()
    }

    /// Installs godel's plugin for agy in the test's home.
    fn agy_installed(&self) {
        let output = self.godel(&["install", "agy"]);
        assert!(output.status.success(), "{output:?}");
    }

    /// The arguments `bridge agy` gave the stand-in, the settings it passed
    /// read as `SETTINGS` and given apart.
    fn agy_given(&self) -> (Vec<String>, Option<Value>) {
        let mut args: Vec<String> = self.read("args").lines().map(str::to_owned).collect();
        let at = args.iter().position(|arg| arg == "--settings");
        let settings = at.map(|at| {
            let value = serde_json::from_str(&args[at + 1]).unwrap();
            args[at + 1] = "SETTINGS".to_owned();
            value
        });
        (args, settings)
    }
}

/// agy's hook input for `event` in the conversation `id`, run in `cwd`.
fn agy_hook(event: &str, id: &str, cwd: &str, transcript: &Path) -> Value {
    json!({
        "hookEventName": event,
        "conversationId": id,
        "cwd": cwd,
        "transcriptPath": transcript,
        "modelName": "auto",
        "workspacePaths": [cwd],
    })
}

impl Home {
    /// A stand-in `agy` that records its arguments, and the id its launcher
    /// handed it in `GODEL_AGY_HANDED`, or none, in the file `handed`.
    fn agy_agent(&self) -> PathBuf {
        let bin = self.agent_named("agy");
        let out = self.dir.path().display();
        let body = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > {out}/args\n\
             printf '%s' \"${{GODEL_AGY_HANDED-none}}\" > {out}/handed\n"
        );
        let partial = bin.join("agy.new");
        std::fs::write(&partial, body).unwrap();
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&partial, bin.join("agy")).unwrap();
        bin
    }

    /// The id the last `bridge agy` handed the stand-in, or `none`.
    fn agy_handed(&self) -> String {
        self.read("handed")
    }
}

/// Runs `bridge hook --by-id agy` outside any session's `GODEL_PATH`, as a
/// hook of the agy its launcher handed `handed`, or of one with none, and
/// gives what it printed; it always exits 0.
fn agy_by_id(home: &Home, handed: Option<&str>, input: &Value) -> String {
    let mut command = home.command();
    command
        .args(["bridge", "hook", "--by-id", "agy"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(handed) = handed {
        command.env("GODEL_AGY_HANDED", handed);
    }
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.to_string().as_bytes()).unwrap();
    drop(stdin);
    let told = child.wait_with_output().unwrap();
    assert_eq!(told.status.code(), Some(0), "{told:?}");
    text(&told)
}

#[test]
fn a_new_agy_session_is_renamed_by_the_id_its_launcher_handed() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    let launched = home.agy(&bin, Some(&session), &["--model", "x"]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(text_of(&launched.stderr), "");
    let (args, settings) = home.agy_given();
    assert_eq!(args, ["--settings", "SETTINGS", "--model", "x"]);
    let exe = env!("CARGO_BIN_EXE_godel");
    assert_eq!(
        settings.unwrap()["statusLine"]["command"],
        json!(format!("{exe} bridge line --by-id agy"))
    );
    // The session owns the id it handed agy, which no conversation has.
    let handed = home.agy_handed();
    assert!(is_uuid_v4(&handed), "{handed}");
    assert_eq!(whose(&home, "agy", &handed), json!(session));
    // agy draws the conversation's id itself: its start, carrying the id
    // handed, renames the session to it.
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    let start = agy_hook("SessionStart", A1, &folder, &transcript);
    let told = agy_by_id(&home, Some(&handed), &start);
    let told: Value = serde_json::from_str(&told).unwrap();
    let message = told["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap();
    assert!(
        message.contains(&format!("You run in godel as notes/scribe ({session}).")),
        "{message}"
    );
    assert_eq!(whose(&home, "agy", A1), json!(session));
    assert_eq!(whose(&home, "agy", &handed), Value::Null);
    assert_eq!(home.latest_in(&session, "status"), json!({"state": "idle"}));
    assert_eq!(
        home.latest_in(&session, "conversation"),
        json!({"id": A1, "transcript": transcript, "resuming": false})
    );
    // A later start in the same agy, as after its `/clear`, names an id no
    // session owns any more, and moves nothing.
    let cleared = agy_hook("SessionStart", A2, &folder, &transcript);
    assert_eq!(agy_by_id(&home, Some(&handed), &cleared), "{}");
    assert_eq!(whose(&home, "agy", A2), Value::Null);
    assert_eq!(whose(&home, "agy", A1), json!(session));
}

#[test]
fn two_new_agy_sessions_in_one_folder_each_keep_their_own() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let first = home.start_session(&project, "one");
    let second = home.start_session(&project, "two");
    let folder = folder_of(&home, "notes");
    assert!(home.agy(&bin, Some(&first), &[]).status.success());
    let first_handed = home.agy_handed();
    // The second is launched and has not started yet.
    assert!(home.agy(&bin, Some(&second), &[]).status.success());
    let second_handed = home.agy_handed();
    assert_ne!(first_handed, second_handed);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    // A start with no id handed, as a plain agy's in the same folder, takes
    // nothing while both wait.
    let stranger = agy_hook("SessionStart", A2, &folder, &transcript);
    assert_eq!(agy_by_id(&home, None, &stranger), "{}");
    assert_eq!(whose(&home, "agy", A2), Value::Null);
    // The first's start goes to the first, whatever else waits beside it.
    let start = agy_hook("SessionStart", A1, &folder, &transcript);
    agy_by_id(&home, Some(&first_handed), &start);
    assert_eq!(whose(&home, "agy", A1), json!(first));
    assert_eq!(whose(&home, "agy", &second_handed), json!(second));
}

#[test]
fn a_relaunch_after_a_lost_start_still_tracks() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let lost = home.agy_handed();
    // The first run never sent its start; the next launch hands another id.
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let handed = home.agy_handed();
    assert_ne!(lost, handed);
    assert_eq!(whose(&home, "agy", &lost), Value::Null);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    let start = agy_hook("SessionStart", A1, &folder, &transcript);
    agy_by_id(&home, Some(&handed), &start);
    assert_eq!(whose(&home, "agy", A1), json!(session));
}

#[test]
fn a_reopened_agy_session_resumes_its_conversation_by_id() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    agy_by_id(
        &home,
        None,
        &agy_hook("PreInvocation", A1, &folder, &transcript),
    );
    let launched = home.agy(&bin, Some(&session), &[]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(text_of(&launched.stderr), "");
    let (args, _) = home.agy_given();
    assert_eq!(args, ["--conversation", A1, "--settings", "SETTINGS"]);
    // agy is handed a token of this launch alone, never the kept id, which
    // its first moment, a start or not, takes back.
    let handed = home.agy_handed();
    assert!(is_uuid_v4(&handed) && handed != A1, "{handed}");
    assert_eq!(whose(&home, "agy", &handed), json!(session));
    // agy starts afresh for an id it does not know, so no resume is marked.
    assert_eq!(
        home.latest_in(&session, "conversation")["resuming"],
        json!(false)
    );
    agy_by_id(
        &home,
        Some(&handed),
        &agy_hook("PreInvocation", A1, &folder, &transcript),
    );
    assert_eq!(whose(&home, "agy", A1), json!(session));
    assert_eq!(whose(&home, "agy", &handed), Value::Null);

    // An agy the agent starts from its shell inherits the token, which is
    // spent: its start leaves the session on its own conversation.
    let child = agy_hook("SessionStart", A2, &folder, &transcript);
    assert_eq!(agy_by_id(&home, Some(&handed), &child), "{}");
    assert_eq!(whose(&home, "agy", A2), Value::Null);
    assert_eq!(whose(&home, "agy", A1), json!(session));

    // A transcript with no message of agy's starts fresh.
    let empty = home.transcript_of("a2.jsonl", MESSAGE);
    agy_by_id(&home, None, &agy_hook("PreInvocation", A1, &folder, &empty));
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let (args, _) = home.agy_given();
    assert_eq!(args, ["--settings", "SETTINGS"]);
}

#[test]
fn a_resume_agy_forgot_renames_the_session_to_agys_new_id() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    agy_by_id(
        &home,
        None,
        &agy_hook("PreInvocation", A1, &folder, &transcript),
    );
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let handed = home.agy_handed();
    // agy no longer knows A1, and starts A2 in its place.
    let start = agy_hook("SessionStart", A2, &folder, &transcript);
    agy_by_id(&home, Some(&handed), &start);
    assert_eq!(whose(&home, "agy", A2), json!(session));
}

#[test]
fn a_new_or_resume_inside_a_resumed_agy_moves_nothing() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    agy_by_id(
        &home,
        None,
        &agy_hook("PreInvocation", A1, &folder, &transcript),
    );
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let handed = home.agy_handed();
    // The resumed conversation's start takes the token back.
    agy_by_id(
        &home,
        Some(&handed),
        &agy_hook("SessionStart", A1, &folder, &transcript),
    );
    // A `/new` in the same agy starts A2 with the same token, now spent.
    agy_by_id(
        &home,
        Some(&handed),
        &agy_hook("SessionStart", A2, &folder, &transcript),
    );
    assert_eq!(whose(&home, "agy", A2), Value::Null);
    assert_eq!(whose(&home, "agy", A1), json!(session));
}

#[test]
fn of_two_moments_with_one_token_one_alone_renames() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let handed = home.agy_handed();
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    let said = std::thread::scope(|scope| {
        let runs: Vec<_> = [A1, A2]
            .into_iter()
            .map(|id| {
                let (home, handed, transcript) = (&home, &handed, &transcript);
                let start = agy_hook("SessionStart", id, &folder, transcript);
                scope.spawn(move || agy_by_id(home, Some(handed), &start))
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().unwrap())
            .collect::<Vec<_>>()
    });
    let won = [A1, A2].map(|id| whose(&home, "agy", id) == json!(session));
    assert_eq!(won.iter().filter(|won| **won).count(), 1, "{said:?}");
    // The other is told nothing, and names no session.
    let lost = if won[0] { 1 } else { 0 };
    assert_eq!(said[lost], "{}");
    assert_eq!(whose(&home, "agy", [A1, A2][lost]), Value::Null);
    assert_eq!(whose(&home, "agy", &handed), Value::Null);
}

#[test]
fn a_token_whose_launch_ended_unspent_claims_nothing() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    // A session whose process, as agy's would, ends with no moment.
    let command = json!({"argv": ["true"], "env": []}).to_string();
    let started = home.godel(&[
        "workspaces",
        "start",
        &project,
        "scribe",
        &command,
        r#""Session""#,
        "--json",
    ]);
    assert!(started.status.success(), "{started:?}");
    let process: Value = serde_json::from_slice(&started.stdout).unwrap();
    let session = process["path"].as_str().unwrap().to_owned();
    let folder = folder_of(&home, "notes");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    agy_by_id(
        &home,
        None,
        &agy_hook("PreInvocation", A1, &folder, &transcript),
    );
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let handed = home.agy_handed();
    let deadline = Instant::now() + WAIT;
    while !text_of(&home.godel(&["screen", &session]).stdout)
        .lines()
        .next()
        .is_some_and(|line| line.contains("exited"))
    {
        assert!(Instant::now() < deadline, "the session never ended");
        std::thread::sleep(Duration::from_millis(50));
    }
    // A moment carrying the unspent token, as a later agy's, claims nothing.
    let late = agy_hook("SessionStart", A2, &folder, &transcript);
    assert_eq!(agy_by_id(&home, Some(&handed), &late), "{}");
    assert_eq!(whose(&home, "agy", A2), Value::Null);
    // The kept conversation is still what the next launch resumes.
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let (args, _) = home.agy_given();
    assert_eq!(args, ["--conversation", A1, "--settings", "SETTINGS"]);
}

#[test]
fn a_nested_agy_launcher_drops_an_inherited_token() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    // As the agent's shell runs it: the token inherited, and a session or none.
    for words in [&["--conversation", A2][..], &["plugin", "list"], &[]] {
        for godel_path in [Some(session.as_str()), None] {
            let mut command = home.command();
            command
                .args(["bridge", "agy"])
                .args(words)
                .env("PATH", &bin)
                .env("GODEL_AGY_HANDED", "inherited");
            if let Some(path) = godel_path {
                command.env("GODEL_PATH", path);
            }
            assert!(command.output().unwrap().status.success());
            assert_ne!(home.agy_handed(), "inherited", "{words:?} {godel_path:?}");
        }
    }
    assert_eq!(whose(&home, "agy", A2), Value::Null);
}

#[test]
fn an_agy_without_godels_plugin_registers_nothing_and_says_so() {
    let mut home = Home::new();
    home.start();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let launched = home.agy(&bin, Some(&session), &[]);
    assert!(launched.status.success(), "{launched:?}");
    let said = text_of(&launched.stderr);
    assert_eq!(
        said,
        "godel's plugin is not installed for agy; run godel install agy\n"
    );
    assert_eq!(home.agy_handed(), "none");
}

#[test]
fn an_agy_session_godel_cannot_name_says_so() {
    // No daemon: the id handed cannot be owned.
    let home = Home::new();
    home.agy_installed();
    let bin = home.agy_agent();
    let launched = home.agy(&bin, Some(SESSION), &[]);
    assert!(launched.status.success(), "{launched:?}");
    let said = text_of(&launched.stderr);
    assert!(
        said.contains("godel cannot name /notes by agy's conversation"),
        "{said}"
    );
    assert_eq!(home.agy_handed(), "none");
}

#[test]
fn agy_moments_reach_the_real_hub() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    let hook = |event: &str, more: Value| {
        let mut input = agy_hook(event, A1, "/", &transcript);
        for (key, value) in more.as_object().unwrap() {
            input[key] = value.clone();
        }
        by_id(&home, "agy", &input)
    };
    let status = || home.latest_in(&session, "status");
    assert!(hook("SessionStart", json!({})).contains("injectSteps"));
    assert_eq!(status(), json!({"state": "idle"}));
    assert_eq!(hook("PreInvocation", json!({"initialNumSteps": 3})), "{}");
    assert_eq!(status(), json!({"state": "working", "worked": false}));
    hook("PostToolUse", json!({"toolCall": {"name": "run_command"}}));
    assert_eq!(status(), json!({"state": "working", "worked": true}));
    // A later model call in the same turn is no new prompt.
    hook("PreInvocation", json!({"invocationNum": 2}));
    assert_eq!(status(), json!({"state": "working", "worked": true}));
    assert_eq!(
        hook("Stop", json!({"terminationReason": "NO_TOOL_CALL"})),
        "{}"
    );
    assert_eq!(status(), json!({"state": "done", "report": "missing"}));
    hook("PreInvocation", json!({"invocationNum": 0}));
    hook(
        "Stop",
        json!({"terminationReason": "ERROR", "error": "quota"}),
    );
    assert_eq!(status(), json!({"state": "failed"}));
    // A subagent's moments move nothing.
    hook(
        "PreInvocation",
        json!({"conversationId": A2, "rootConversationId": A1}),
    );
    assert_eq!(status(), json!({"state": "failed"}));
}

#[test]
fn an_agy_hook_outside_godel_prints_an_empty_object() {
    let mut home = Home::new();
    home.start();
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    for event in ["SessionStart", "PreInvocation", "PostToolUse", "Stop"] {
        let input = agy_hook(event, A1, "/", &transcript);
        assert_eq!(by_id(&home, "agy", &input), "{}", "{event}");
    }
    // No daemon at all.
    let alone = Home::new();
    let input = agy_hook("Stop", A1, "/", &transcript);
    assert_eq!(by_id(&alone, "agy", &input), "{}");
}

/// Runs `bridge line --by-id agy [extra…]` outside any session, with `input`
/// on stdin, and gives what it printed; it always exits 0.
fn agy_line(home: &Home, extra: &[&str], input: &Value) -> String {
    let mut words = vec!["line", "--by-id", "agy"];
    words.extend(extra);
    let shown = home.bridge(None, &words, input);
    assert_eq!(shown.status.code(), Some(0), "{shown:?}");
    text(&shown)
}

#[test]
fn agys_line_publishes_its_usage_and_a_pending_confirmation_waits() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "agy", A1);
    // A turn begins, which declares the session's topics.
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    by_id(
        &home,
        "agy",
        &agy_hook("PreInvocation", A1, "/", &transcript),
    );
    let mut input = json!({
        "session_id": A1,
        "conversation_id": A1,
        "context_window": {"used_percentage": 40.0},
        "cost": {"total_usd": 0.25, "estimated": true},
        "agent_state": "working",
    });
    let shown = agy_line(&home, &["--then", "echo theirs"], &input);
    assert_eq!(shown, "theirs\n");
    assert_eq!(home.latest_in(&session, "usage")["cost_usd"], json!(0.25));
    assert_eq!(
        home.latest_in(&session, "usage")["context_pct"],
        json!(40.0)
    );
    assert_eq!(
        home.latest_in(&session, "status"),
        json!({"state": "working", "worked": false})
    );

    // A tool waits for the user.
    input["tool_confirmation_pending"] = json!(true);
    agy_line(&home, &[], &input);
    assert_eq!(
        home.latest_in(&session, "status"),
        json!({"state": "waiting", "waiting_on": "a tool", "worked": false})
    );
    // The confirmation answered, the turn works again.
    input["tool_confirmation_pending"] = json!(false);
    agy_line(&home, &[], &input);
    assert_eq!(
        home.latest_in(&session, "status"),
        json!({"state": "working", "worked": false})
    );
    // A line found by its conversation's id, whatever its session_id says.
    input["session_id"] = json!("stale");
    input["cost"] = json!({"total_usd": 0.5});
    agy_line(&home, &[], &input);
    assert_eq!(home.latest_in(&session, "usage")["cost_usd"], json!(0.5));

    // Outside godel, the user's own line.
    input["session_id"] = json!(A2);
    input["conversation_id"] = json!(A2);
    assert_eq!(
        agy_line(&home, &["--then", "echo theirs"], &input),
        "theirs\n"
    );
}

#[test]
fn the_agy_launcher_shows_the_users_line_outside_godel() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let settings = home.dir.path().join("home/.gemini/antigravity-cli");
    std::fs::create_dir_all(&settings).unwrap();
    let theirs = json!({"statusLine": {"command": "my-line 'x'", "padding": 1}, "theme": "dark"});
    std::fs::write(settings.join("settings.json"), theirs.to_string()).unwrap();
    let bin = home.agent_named("agy");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    assert!(home.agy(&bin, Some(&session), &[]).status.success());
    let (_, given) = home.agy_given();
    let exe = env!("CARGO_BIN_EXE_godel");
    assert_eq!(
        given.unwrap(),
        json!({"theme": "dark", "statusLine": {
            "type": "command",
            "command": format!("{exe} bridge line --by-id agy --then 'my-line '\\''x'\\'''"),
            "padding": 1,
            "enabled": true,
        }})
    );
    // The user's own file is left as it was.
    let kept: Value =
        serde_json::from_str(&std::fs::read_to_string(settings.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(kept, theirs);

    // Settings that are no JSON give agy none of the user's, and it is said.
    std::fs::write(settings.join("settings.json"), "{ not json").unwrap();
    let launched = home.agy(&bin, Some(&session), &[]);
    assert!(launched.status.success(), "{launched:?}");
    let said = text_of(&launched.stderr);
    assert_eq!(said.lines().count(), 1, "{said}");
    assert!(
        said.contains("settings.json") && said.contains("none of the user's settings"),
        "{said}"
    );
    let (_, given) = home.agy_given();
    assert_eq!(
        given.unwrap(),
        json!({"statusLine": {
            "type": "command",
            "command": format!("{exe} bridge line --by-id agy"),
            "enabled": true,
            "stack_with_default": true,
        }})
    );
}

#[test]
fn agy_hook_calls_update_conversation_on_start_and_prompt() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let mut bodies = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = None;
            loop {
                let n = stream.read(&mut chunk).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let head = String::from_utf8_lossy(&buf[..pos]);
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse::<usize>().ok();
                        }
                    }
                }
                if let (Some(end), Some(len)) = (header_end, content_len)
                    && buf.len() >= end + len
                {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
            let raw = String::from_utf8(buf).unwrap();
            let (_, body) = raw.split_once("\r\n\r\n").unwrap();
            bodies.push(serde_json::from_str::<Value>(body).unwrap());
        }
        bodies
    });

    for event in ["SessionStart", "PreInvocation"] {
        let input = agy_hook(event, A1, "/", &transcript);
        let mut command = home.command();
        command
            .args(["bridge", "hook", "--by-id", "agy"])
            .env("ANTIGRAVITY_LS_ADDRESS", &addr)
            .env("ANTIGRAVITY_CSRF_TOKEN", "tok")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        if event == "SessionStart" {
            assert!(text(&out).contains("injectSteps"), "{out:?}");
        } else {
            assert_eq!(text(&out), "{}");
        }
    }

    let bodies = server.join().unwrap();
    assert_eq!(
        bodies,
        vec![
            json!({"conversationId": A1, "annotations": {"title": "notes/scribe"}}),
            json!({"conversationId": A1, "annotations": {"title": "notes/scribe"}}),
        ]
    );
}

#[test]
fn agy_retitle_degrades_cleanly_without_ls_env() {
    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    for (event, expected_substring) in [("SessionStart", "injectSteps"), ("PreInvocation", "{}")] {
        let input = agy_hook(event, A1, "/", &transcript);
        let mut command = home.command();
        command
            .args(["bridge", "hook", "--by-id", "agy"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(text(&out).contains(expected_substring), "{event}: {out:?}");
    }
}

#[test]
fn agy_retitle_does_not_drop_start_text_when_ls_hangs() {
    use std::net::TcpListener;

    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "agy", A1);
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let _server = std::thread::spawn(move || {
        let Ok((_stream, _)) = listener.accept() else {
            return;
        };
        // Hold the connection open past BY_ID_BUDGET without replying.
        std::thread::sleep(Duration::from_secs(5));
    });

    let input = agy_hook("SessionStart", A1, "/", &transcript);
    let mut command = home.command();
    command
        .args(["bridge", "hook", "--by-id", "agy"])
        .env("ANTIGRAVITY_LS_ADDRESS", &addr)
        .env("ANTIGRAVITY_CSRF_TOKEN", "tok")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        text(&out).contains("injectSteps"),
        "hung retitle must not drop SessionStart stdout: {out:?}"
    );
}

#[test]
fn codex_retitle_does_not_drop_start_text_when_server_hangs() {
    use std::os::unix::net::UnixListener;

    let mut home = Home::new();
    home.start();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    own(&home, &session, "codex", C1);

    let sock_dir = home.dir.path().join("home/.codex/app-server-control");
    std::fs::create_dir_all(&sock_dir).unwrap();
    let listener = UnixListener::bind(sock_dir.join("app-server-control.sock")).unwrap();
    let _server = std::thread::spawn(move || {
        let Ok((_stream, _)) = listener.accept() else {
            return;
        };
        // Hold the connection open past BY_ID_BUDGET (2.5s) without replying.
        std::thread::sleep(Duration::from_secs(6));
    });

    let start = json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": C1});
    let started = std::time::Instant::now();
    let out = home.bridge(None, &["hook", "--by-id", "codex"], &start);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "hung codex retitle exceeded BY_ID_BUDGET: {:?}",
        started.elapsed()
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        text(&out).contains("You run in godel as notes/scribe"),
        "hung codex retitle must not drop SessionStart stdout: {out:?}"
    );
}

#[test]
fn a_conversation_agys_args_name_is_neither_handed_nor_registered() {
    let mut home = Home::new();
    home.start();
    home.agy_installed();
    let bin = home.agy_agent();
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let folder = folder_of(&home, "notes");
    for args in [&["--conversation", A2][..], &["-c"], &["plugin", "list"]] {
        let launched = home.agy(&bin, Some(&session), args);
        assert!(launched.status.success(), "{launched:?}");
        let (given, _) = home.agy_given();
        assert_eq!(given, args, "{args:?}");
        if args[0] == "plugin" {
            // A subcommand is no session of agy's: nothing to say.
            assert_eq!(text_of(&launched.stderr), "", "{args:?}");
        } else {
            says_unregistered(&launched, "agy");
        }
        assert_eq!(home.agy_handed(), "none", "{args:?}");
    }
    // Not even that the plugin is missing.
    std::fs::remove_dir_all(home.dir.path().join("home/.gemini/config/plugins/godel")).unwrap();
    let launched = home.agy(&bin, Some(&session), &["mcp", "list"]);
    assert_eq!(text_of(&launched.stderr), "");
    home.agy_installed();
    assert_eq!(whose(&home, "agy", A2), Value::Null);

    // Settings of the user's own are theirs: godel adds none, and the
    // session still goes on as the conversation agy starts.
    let launched = home.agy(&bin, Some(&session), &["--settings", "{}"]);
    assert!(launched.status.success(), "{launched:?}");
    assert_eq!(text_of(&launched.stderr), "");
    assert_eq!(
        home.agy_given(),
        (words(&["--settings", "SETTINGS"]), Some(json!({})))
    );
    let transcript = home.transcript_of("a1.jsonl", AGY_MESSAGE);
    let start = agy_hook("SessionStart", A1, &folder, &transcript);
    agy_by_id(&home, Some(&home.agy_handed()), &start);
    assert_eq!(whose(&home, "agy", A1), json!(session));
}

#[test]
fn agy_says_when_godels_plugin_is_not_installed() {
    let mut home = Home::new();
    home.start();
    let bin = home.agent_named("agy");
    let project = home.make("notes");
    let session = home.start_session(&project, "scribe");
    let note = "godel's plugin is not installed for agy; run godel install agy";
    let before = home.agy(&bin, Some(&session), &[]);
    assert!(before.status.success(), "{before:?}");
    assert!(text_of(&before.stderr).contains(note), "{before:?}");
    home.agy_installed();
    let after = home.agy(&bin, Some(&session), &[]);
    assert!(!text_of(&after.stderr).contains(note), "{after:?}");
}

#[test]
fn agy_runs_unchanged_outside_godel() {
    let home = Home::new();
    let bin = home.agent_named("agy");
    let outside = home.agy(&bin, None, &["--model", "x"]);
    assert!(outside.status.success(), "{outside:?}");
    assert_eq!(text_of(&outside.stderr), "");
    assert_eq!(home.agy_given(), (words(&["--model", "x"]), None));
}

#[test]
fn a_missing_agy_exits_127() {
    let home = Home::new();
    let empty = home.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let output = home.agy(&empty, Some(SESSION), &[]);
    assert_eq!(output.status.code(), Some(127), "{output:?}");
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}
