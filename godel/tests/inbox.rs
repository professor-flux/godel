//! `godel inbox`, the real binary against a daemon in a home of its own.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);
/// The variables an agent passes its own session id in.
const AGENT_IDS: [&str; 4] = [
    "CLAUDE_CODE_SESSION_ID",
    "PI_SESSION_ID",
    "OPENCODE_SESSION_ID",
    "CODEX_SESSION_ID",
];

/// A throwaway home; its daemon is stopped when it drops.
struct Home {
    dir: tempfile::TempDir,
    daemon: Option<Child>,
    /// The projects the test made, ended when the test ends.
    made: Vec<String>,
}

impl Home {
    fn new() -> Home {
        // In `/tmp`, so a holder's socket path fits.
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let run = dir.path().join("run");
        std::fs::create_dir(&run).unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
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
            made: Vec::new(),
        }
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
        for name in AGENT_IDS {
            command.env_remove(name);
        }
        command
    }

    fn godel(&self, words: &[&str]) -> Output {
        self.command().args(words).output().unwrap()
    }

    /// `words` as the process at `path`.
    fn as_path(&self, path: &str, words: &[&str]) -> Output {
        self.command()
            .env("GODEL_PATH", path)
            .args(words)
            .output()
            .unwrap()
    }

    fn started() -> Home {
        let mut home = Home::new();
        let daemon = home.command().arg("daemon").spawn().unwrap();
        home.daemon = Some(daemon);
        let deadline = Instant::now() + WAIT;
        while !home.godel(&["mux", "view", "main"]).status.success() {
            assert!(Instant::now() < deadline, "the daemon never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
        home
    }

    /// Makes a project and gives its path.
    fn project(&mut self, label: &str) -> String {
        let folder = self.dir.path().join(label);
        std::fs::create_dir_all(&folder).unwrap();
        let made = self.godel(&[
            "workspaces",
            "make",
            label,
            folder.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(code(&made), Some(0), "{made:?}");
        let made: serde_json::Value = serde_json::from_slice(&made.stdout).unwrap();
        let path = made["path"].as_str().unwrap().to_owned();
        self.made.push(path.clone());
        path
    }

    /// Adds `text` as the user and gives the item's id.
    fn add(&self, text: &str) -> String {
        let added = self.godel(&["inbox", "add", text]);
        assert_eq!(code(&added), Some(0), "{added:?}");
        out(&added).trim().to_owned()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if self.daemon.is_some() {
            for made in &self.made {
                let _ = self.command().args(["workspaces", "end", made]).output();
            }
        }
        if let Some(mut daemon) = self.daemon.take() {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn add_then_list_shows_the_item() {
    let home = Home::started();
    let id = home.add("read https://example.com/a later");
    assert!(id.starts_with("t-"), "{id}");
    let listed = home.godel(&["inbox", "list"]);
    assert_eq!(code(&listed), Some(0), "{listed:?}");
    let line = out(&listed);
    assert!(line.contains(&id), "{line}");
    assert!(line.contains("terminal"), "{line}");
    assert!(line.contains("read https://example.com/a later"), "{line}");
    let json = home.godel(&["inbox", "list", "--json"]);
    let rows: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let row = &rows[0];
    assert_eq!(row["id"], id.as_str());
    assert_eq!(row["item"]["links"][0], "https://example.com/a");
}

#[test]
fn send_moves_it_to_the_project() {
    let mut home = Home::started();
    let project = home.project("alpha");
    let id = home.add("a note");
    let sent = home.godel(&["inbox", "send", &id, &project]);
    assert_eq!(code(&sent), Some(0), "{sent:?}");
    assert!(!out(&home.godel(&["inbox", "list"])).contains(&id));
    let name = format!("inbox/{id}");
    let latest = home.godel(&["hub", "latest", &name, "--owner", &project, "--json"]);
    assert_eq!(code(&latest), Some(0), "{latest:?}");
    let latest = out(&latest);
    assert!(latest.contains("\"new\""), "{latest}");
}

#[test]
fn send_to_a_path_that_is_no_project_is_refused() {
    let home = Home::started();
    let id = home.add("a note");
    let sent = home.godel(&["inbox", "send", &id, "/nowhere"]);
    assert_eq!(code(&sent), Some(1), "{sent:?}");
    assert!(err(&sent).contains("no project at /nowhere"), "{sent:?}");
    assert!(out(&home.godel(&["inbox", "list"])).contains(&id));
}

#[test]
fn done_marks_the_projects_item() {
    let mut home = Home::started();
    let project = home.project("alpha");
    let id = home.add("a note");
    assert_eq!(
        code(&home.godel(&["inbox", "send", &id, &project])),
        Some(0)
    );
    let session = home.session(&project);
    let listed = home.as_path(&session, &["inbox", "list"]);
    assert!(out(&listed).contains(&id), "{listed:?}");
    let done = home.as_path(&session, &["inbox", "done", &id]);
    assert_eq!(code(&done), Some(0), "{done:?}");
    let name = format!("inbox/{id}");
    let latest = home.godel(&["hub", "latest", &name, "--owner", &project, "--json"]);
    assert!(out(&latest).contains("\"done\""), "{latest:?}");
    let listed = home.as_path(&session, &["inbox", "list"]);
    assert!(!out(&listed).contains(&id), "{listed:?}");
    // Outside a project there is nothing to mark.
    let refused = home.godel(&["inbox", "done", &id]);
    assert_eq!(code(&refused), Some(1), "{refused:?}");
}

#[test]
fn a_session_lists_only_its_project() {
    let mut home = Home::started();
    let alpha = home.project("alpha");
    let beta = home.project("beta");
    let id = home.add("a note");
    assert_eq!(code(&home.godel(&["inbox", "send", &id, &alpha])), Some(0));
    let other = home.session(&beta);
    let listed = home.as_path(&other, &["inbox", "list"]);
    assert_eq!(code(&listed), Some(0), "{listed:?}");
    assert_eq!(out(&listed).trim(), "", "{listed:?}");
    let own = home.session(&alpha);
    assert!(out(&home.as_path(&own, &["inbox", "list"])).contains(&id));
}

#[test]
fn usage_is_printed_for_a_bad_verb() {
    let home = Home::new();
    for words in [
        &["inbox"][..],
        &["inbox", "frobnicate"],
        &["inbox", "add"],
        &["inbox", "send", "x"],
    ] {
        let run = home.godel(words);
        assert_eq!(code(&run), Some(64), "{words:?}: {run:?}");
        assert!(err(&run).contains("usage: godel inbox"), "{run:?}");
    }
}

impl Home {
    /// Starts a session in `project` and gives its path.
    fn session(&self, project: &str) -> String {
        let command = r#"{"argv":["sleep","300"],"env":[]}"#;
        let started = self.godel(&[
            "workspaces",
            "start",
            project,
            "agent",
            command,
            r#""Session""#,
            "--json",
        ]);
        assert_eq!(code(&started), Some(0), "{started:?}");
        let process: serde_json::Value = serde_json::from_slice(&started.stdout).unwrap();
        process["path"].as_str().unwrap().to_owned()
    }
}

#[test]
fn the_intake_runs_only_as_a_godel_process_with_its_config() {
    let home = Home::started();
    let config = home.dir.path().join("telegram.json");
    let config = config.to_str().unwrap();
    let words = ["inbox", "intake", "telegram", "--config", config];
    let as_root = home.godel(&words);
    assert_eq!(code(&as_root), Some(1), "{as_root:?}");
    assert!(
        err(&as_root).contains("run me as a godel process: godel inbox setup telegram"),
        "{as_root:?}"
    );
    let missing = home.as_path("/a1b2c3d4", &words);
    assert_eq!(code(&missing), Some(1), "{missing:?}");
    assert!(err(&missing).contains("no config file"), "{missing:?}");
    // A config that allows no chat would drop every message: it is refused.
    std::fs::write(config, r#"{"token": "1:a", "chats": []}"#).unwrap();
    std::fs::set_permissions(config, std::fs::Permissions::from_mode(0o600)).unwrap();
    let none = home.as_path("/a1b2c3d4", &words);
    assert_eq!(code(&none), Some(1), "{none:?}");
    assert!(
        err(&none).contains("no chat is allowed: run godel inbox setup telegram"),
        "{none:?}"
    );
}

#[test]
fn setup_refuses_while_an_intake_exists() {
    let mut home = Home::started();
    let started = home.godel(&[
        "workspaces",
        "start",
        "/",
        "inbox",
        r#"{"argv":["sleep","300"],"env":[]}"#,
        r#""Plain""#,
        "--json",
    ]);
    assert_eq!(code(&started), Some(0), "{started:?}");
    let process: serde_json::Value = serde_json::from_slice(&started.stdout).unwrap();
    let path = process["path"].as_str().unwrap().to_owned();
    home.made.push(path.clone());
    let config = home.dir.path().join("home/.config/godel/telegram.json");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, r#"{"token":"1:a","chats":[77]}"#).unwrap();

    let setup = home.godel(&["inbox", "setup", "telegram"]);
    assert_eq!(code(&setup), Some(1), "{setup:?}");
    assert!(
        err(&setup).contains(&format!("end it first: godel workspaces end {path}")),
        "{setup:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        r#"{"token":"1:a","chats":[77]}"#
    );
}

impl Home {
    /// Marks the user's item `id` as a cut send to `to`, as a send that
    /// stopped after `Sending` leaves it.
    fn cut_send(&self, id: &str, to: &str) {
        let listed = self.godel(&["inbox", "list", "--json"]);
        let rows: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap();
        let sending = serde_json::json!({"sending": {"item": row["item"], "to": to}});
        let name = format!("intake/{id}");
        let published = self.godel(&["hub", "publish", &name, &sending.to_string()]);
        assert_eq!(code(&published), Some(0), "{published:?}");
    }

    fn end(&self, path: &str) {
        let ended = self.godel(&["workspaces", "end", path]);
        assert_eq!(code(&ended), Some(0), "{ended:?}");
    }
}

#[test]
fn a_send_stuck_to_an_ended_project_is_released() {
    let mut home = Home::started();
    let gone = home.project("gone");
    let beta = home.project("beta");
    let sent = home.add("to beta");
    let dropped = home.add("to nowhere");
    let kept = home.add("to the live one");
    home.cut_send(&sent, &gone);
    home.cut_send(&dropped, &gone);
    home.cut_send(&kept, &beta);
    home.end(&gone);

    let send = home.godel(&["inbox", "send", &sent, &beta]);
    assert_eq!(code(&send), Some(0), "{send:?}");
    let name = format!("inbox/{sent}");
    let latest = home.godel(&["hub", "latest", &name, "--owner", &beta, "--json"]);
    assert!(out(&latest).contains("\"new\""), "{latest:?}");

    let dismiss = home.godel(&["inbox", "dismiss", &dropped]);
    assert_eq!(code(&dismiss), Some(0), "{dismiss:?}");
    let listed = out(&home.godel(&["inbox", "list"]));
    assert!(!listed.contains(&sent), "{listed}");
    assert!(!listed.contains(&dropped), "{listed}");

    // A send to a project still in the tree is not released.
    let refused = home.godel(&["inbox", "dismiss", &kept]);
    assert_eq!(code(&refused), Some(1), "{refused:?}");
    assert!(
        err(&refused).contains(&format!("finish sending to {beta} first")),
        "{refused:?}"
    );
}
