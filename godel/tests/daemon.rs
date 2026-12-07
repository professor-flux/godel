//! The real binary, in a home and runtime directory of its own, on the
//! user's real service manager.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);
/// The label of the one process a test runs, directly under `/`.
const KEPT: &str = "kept";
/// The variables an agent passes its own session id in.
const AGENT_IDS: [&str; 5] = [
    "CLAUDE_CODE_SESSION_ID",
    "PI_SESSION_ID",
    "OPENCODE_SESSION_ID",
    "CODEX_SESSION_ID",
    "ANTIGRAVITY_CONVERSATION_ID",
];

/// A throwaway home; its `daemon` is stopped when it drops.
struct Home {
    dir: tempfile::TempDir,
    daemon: Option<Child>,
    /// The path workspaces drew for the process the test started.
    kept: Option<String>,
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
            kept: None,
            made: Vec::new(),
        }
    }

    fn run_dir(&self) -> PathBuf {
        self.dir.path().join("run")
    }

    fn command(&self) -> Command {
        self.command_of(Path::new(env!("CARGO_BIN_EXE_godel")))
    }

    /// A command of the binary at `program`, in this home.
    fn command_of(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env("XDG_RUNTIME_DIR", self.run_dir())
            .env("HOME", self.dir.path().join("home"))
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("GODEL_PATH")
            .stdin(Stdio::null());
        // A test run from inside an agent inherits its id.
        for name in AGENT_IDS {
            command.env_remove(name);
        }
        command
    }

    /// Makes a project and a session in it, and gives the session's path.
    fn start_session(&mut self, label: &str) -> String {
        let folder = self.dir.path().join(label);
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.to_str().unwrap();
        let made = self.godel(&["workspaces", "make", label, folder, "--json"]);
        assert_eq!(code(&made), Some(0), "{made:?}");
        let project: serde_json::Value = serde_json::from_slice(&made.stdout).unwrap();
        let project = project["path"].as_str().unwrap().to_owned();
        let command = r#"{"argv":["sleep","300"],"env":[]}"#;
        let words = [
            "workspaces",
            "start",
            &project,
            "agent",
            command,
            r#""Session""#,
            "--json",
        ];
        let started = self.godel(&words);
        assert_eq!(code(&started), Some(0), "{started:?}");
        self.made.push(project);
        let process: serde_json::Value = serde_json::from_slice(&started.stdout).unwrap();
        process["path"].as_str().unwrap().to_owned()
    }

    /// Has `session` own the id `id` of `agent`.
    fn own(&self, session: &str, agent: &str, id: &str) {
        let identity = serde_json::json!({"agent": agent, "id": id}).to_string();
        let owned = self
            .command()
            .env("GODEL_PATH", session)
            .args(["workspaces", "own", &identity])
            .output()
            .unwrap();
        assert_eq!(code(&owned), Some(0), "{owned:?}");
    }

    /// Runs `words` with the variables `vars` set.
    fn carrying(&self, vars: &[(&str, &str)], words: &[&str]) -> Output {
        let mut command = self.command();
        for (name, value) in vars {
            command.env(name, value);
        }
        command.args(words).output().unwrap()
    }

    fn godel(&self, words: &[&str]) -> Output {
        self.command().args(words).output().unwrap()
    }

    /// Starts the daemon and waits until the last of its parts answers.
    fn start(&mut self) {
        let daemon = self.command().arg("daemon").spawn().unwrap();
        self.daemon = Some(daemon);
        let deadline = Instant::now() + WAIT;
        while !self.godel(&["mux", "view", "main"]).status.success() {
            assert!(Instant::now() < deadline, "the daemon never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Starts `command` as a plain process labelled `KEPT` directly under
    /// `/`, and gives the path workspaces drew for it.
    fn start_kept(&mut self, command: &str) -> String {
        let words = [
            "workspaces",
            "start",
            "/",
            KEPT,
            command,
            r#""Plain""#,
            "--json",
        ];
        let started = self.godel(&words);
        assert_eq!(code(&started), Some(0), "{started:?}");
        let process: serde_json::Value = serde_json::from_slice(&started.stdout).unwrap();
        let path = process["path"].as_str().unwrap().to_owned();
        self.kept = Some(path.clone());
        path
    }

    fn stop(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            daemon.kill().unwrap();
            daemon.wait().unwrap();
        }
    }

    /// The first thing `workspaces watch /` gives.
    fn first_watched(&self) -> String {
        let mut watch = self
            .command()
            .args(["workspaces", "watch", "/", "--json"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(watch.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        watch.kill().unwrap();
        watch.wait().unwrap();
        line
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // A failed test must leave no holder in the user's real slice.
        if let (Some(_), Some(kept)) = (&self.daemon, &self.kept) {
            let _ = self.command().args(["workspaces", "end", kept]).output();
        }
        if self.daemon.is_some() {
            for made in &self.made {
                let _ = self.command().args(["workspaces", "end", made]).output();
            }
        }
        self.stop();
    }
}

/// A copy of the godel at `from` at `to`, its time set to `when`, so a
/// build of its own. It is run once before it is returned: on Linux, a file
/// that a test running alongside may still hold open for writing, as a
/// fork between its copy and its exec holds it, will not run ("text file
/// busy") until that handle is gone.
fn copy_of(from: impl AsRef<Path>, to: &Path, when: std::time::SystemTime) {
    std::fs::copy(from, to).unwrap();
    std::fs::File::open(to).unwrap().set_modified(when).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        match Command::new(to).arg("--version").output() {
            Err(error) if error.raw_os_error() == Some(26) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            ran => {
                ran.unwrap();
                return;
            }
        }
    }
}

fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

/// Whether the process `pid` runs.
fn running(pid: &str) -> bool {
    Command::new("ps")
        .args(["-p", pid])
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

#[test]
fn every_part_gets_its_socket() {
    let mut home = Home::new();
    home.start();
    for part in ["hub", "workspaces", "mux"] {
        let socket = home.run_dir().join("godel").join(format!("{part}.sock"));
        assert!(exists(&socket), "no socket for {part}");
    }
}

#[test]
fn a_second_daemon_leaves_the_first_alone() {
    let mut home = Home::new();
    home.start();
    let second = home.godel(&["daemon"]);
    assert!(!second.status.success());
    assert_eq!(code(&home.godel(&["mux", "view", "main"])), Some(0));
}

#[test]
fn a_process_and_its_view_outlive_the_daemon() {
    let mut home = Home::new();
    home.start();
    let kept = home.start_kept(r#"{"argv":["sleep","300"],"env":[]}"#);
    let opened = home.godel(&["mux", "open", "main", &kept]);
    assert_eq!(code(&opened), Some(0), "{opened:?}");
    let arrangement = serde_json::json!({
        "tiled": {"Across": [
            [2, {"Pane": kept}],
            [1, {"Down": [[1, {"Pane": format!("{kept}/a")}], [1, {"Pane": format!("{kept}/b")}]]}],
        ]},
        "floating": [{"path": format!("{kept}/f"), "row": 1, "col": 2, "rows": 3, "cols": 4}],
        "hidden": [format!("{kept}/h")],
    });
    let words = ["mux", "arrange", "main", &kept, &arrangement.to_string()];
    let arranged = home.godel(&words);
    assert_eq!(code(&arranged), Some(0), "{arranged:?}");

    home.stop();
    home.start();

    let watched = home.first_watched();
    assert!(watched.contains(&kept), "{watched}");
    assert!(watched.contains("Running"), "{watched}");
    let view = home.godel(&["mux", "view", "main", "--json"]);
    let view: serde_json::Value = serde_json::from_slice(&view.stdout).unwrap();
    assert_eq!(view["tabs"][0]["path"], kept.as_str(), "{view}");
    assert_eq!(view["tabs"][0]["arrangement"], arrangement, "{view}");
    assert_eq!(code(&home.godel(&["workspaces", "end", &kept])), Some(0));
}

#[test]
fn a_process_whose_holder_died_comes_back_saved() {
    let mut home = Home::new();
    home.start();
    let pid_file = home.dir.path().join("holder");
    let script = format!("echo $PPID > {}; exec sleep 300", pid_file.display());
    let command = serde_json::json!({"argv": ["sh", "-c", script], "env": []}).to_string();
    let kept = home.start_kept(&command);
    let deadline = Instant::now() + WAIT;
    let holder = loop {
        match std::fs::read_to_string(&pid_file) {
            Ok(pid) if pid.ends_with('\n') => break pid.trim().to_owned(),
            _ => assert!(Instant::now() < deadline, "the process never ran"),
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    home.stop();
    let killed = Command::new("kill").args(["-9", &holder]).status().unwrap();
    assert!(killed.success());
    let gone = Instant::now() + WAIT;
    while running(&holder) {
        assert!(Instant::now() < gone, "the holder never died");
        std::thread::sleep(Duration::from_millis(20));
    }
    home.start();

    let watched = home.first_watched();
    assert!(watched.contains("Saved"), "{watched}");
    // A saved process has no screen to look at, so a look is refused as an
    // attach is.
    let attach = home.godel(&["workspaces", "attach", &kept]);
    assert_eq!(code(&attach), Some(1), "{attach:?}");
    let screen = home.godel(&["screen", &kept]);
    assert_eq!(code(&screen), Some(1), "{screen:?}");
    assert_eq!(code(&home.godel(&["workspaces", "run", &kept])), Some(0));
    let watched = home.first_watched();
    assert!(watched.contains("Running"), "{watched}");
    assert_eq!(code(&home.godel(&["workspaces", "end", &kept])), Some(0));
}

#[test]
fn exit_codes_are_as_wire_says() {
    let mut home = Home::new();
    assert_eq!(code(&home.godel(&["mux", "view", "main"])), Some(3));
    home.start();
    assert_eq!(code(&home.godel(&["workspaces", "end", "/none"])), Some(1));
    assert_eq!(code(&home.godel(&["hub", "nothing"])), Some(64));
    let bad = home.godel(&[
        "workspaces",
        "start",
        "/",
        "bad",
        r#"{"argv":[]}"#,
        r#""Plain""#,
    ]);
    assert_eq!(code(&bad), Some(64));
    assert_eq!(code(&home.godel(&["--help"])), Some(0));
    let caller = home
        .command()
        .env("GODEL_PATH", "not a path")
        .args(["mux", "view", "main"])
        .output()
        .unwrap();
    assert_eq!(code(&caller), Some(64));
}

#[test]
fn a_reader_that_leaves_ends_a_call_cleanly() {
    let home = Home::new();
    let mut help = home
        .command()
        .arg("--help")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(help.stdout.take());
    assert_eq!(help.wait().unwrap().code(), Some(0));
}

#[test]
fn a_plain_process_calls_as_godel_path() {
    let mut home = Home::new();
    home.start();
    let kept = home.start_kept(r#"{"argv":["sleep","300"],"env":[]}"#);
    let outsider = home
        .command()
        .env("GODEL_PATH", "/other")
        .args(["workspaces", "end", &kept])
        .output()
        .unwrap();
    assert_eq!(code(&outsider), Some(1), "{outsider:?}");
    assert_eq!(code(&home.godel(&["workspaces", "end", &kept])), Some(0));
}

#[test]
fn an_owned_agent_id_calls_as_its_session() {
    let mut home = Home::new();
    home.start();
    let session = home.start_session("notes");
    home.own(&session, "codex", "th-1");
    // `hand` is made only by the session itself: as `/` it is refused.
    assert_eq!(code(&home.godel(&["workspaces", "hand"])), Some(1));
    let handed = home.carrying(&[("CODEX_SESSION_ID", "th-1")], &["workspaces", "hand"]);
    assert_eq!(code(&handed), Some(0), "{handed:?}");
    // The id wins over a `GODEL_PATH` that names another path.
    let named = home.carrying(
        &[("CODEX_SESSION_ID", "th-1"), ("GODEL_PATH", "/other")],
        &["workspaces", "hand"],
    );
    assert_eq!(code(&named), Some(0), "{named:?}");
}

#[test]
fn an_unknown_agent_id_is_refused_not_root() {
    let mut home = Home::new();
    home.start();
    let kept = home.start_kept(r#"{"argv":["sleep","300"],"env":[]}"#);
    let refused = home.carrying(
        &[("CODEX_SESSION_ID", "th-unknown")],
        &["workspaces", "end", &kept],
    );
    assert_eq!(code(&refused), Some(1), "{refused:?}");
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(
        said.contains("codex") && said.contains("th-unknown"),
        "{said}"
    );
    assert!(said.contains("not a godel session"), "{said}");
    // Nothing was ended: the root still ends it.
    assert_eq!(code(&home.godel(&["workspaces", "end", &kept])), Some(0));
}

#[test]
fn an_unknown_agent_id_calls_as_godel_path_where_it_is_set() {
    let mut home = Home::new();
    home.start();
    let kept = home.start_kept(r#"{"argv":["sleep","300"],"env":[]}"#);
    let vars = [("CODEX_SESSION_ID", "th-unknown"), ("GODEL_PATH", "/other")];
    let outsider = home.carrying(&vars, &["workspaces", "end", &kept]);
    assert_eq!(code(&outsider), Some(1), "{outsider:?}");
    let said = String::from_utf8_lossy(&outsider.stderr);
    assert!(!said.contains("not a godel session"), "{said}");
    let vars = [("CODEX_SESSION_ID", "th-unknown"), ("GODEL_PATH", "/")];
    let root = home.carrying(&vars, &["workspaces", "end", &kept]);
    assert_eq!(code(&root), Some(0), "{root:?}");
}

#[test]
fn ids_of_two_sessions_are_refused() {
    let mut home = Home::new();
    home.start();
    let one = home.start_session("one");
    let two = home.start_session("two");
    home.own(&one, "claude", "c-1");
    home.own(&two, "codex", "th-2");
    let vars = [
        ("CLAUDE_CODE_SESSION_ID", "c-1"),
        ("CODEX_SESSION_ID", "th-2"),
        ("GODEL_PATH", "/"),
    ];
    let refused = home.carrying(&vars, &["workspaces", "whose", r#"{"agent":"x","id":"y"}"#]);
    assert_eq!(code(&refused), Some(1), "{refused:?}");
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains(&one) && said.contains(&two), "{said}");
}

#[test]
fn no_agent_id_calls_as_root() {
    let mut home = Home::new();
    home.start();
    let kept = home.start_kept(r#"{"argv":["sleep","300"],"env":[]}"#);
    // Empty ids are no ids.
    let vars = [("CODEX_SESSION_ID", ""), ("CLAUDE_CODE_SESSION_ID", " ")];
    let ended = home.carrying(&vars, &["workspaces", "end", &kept]);
    assert_eq!(code(&ended), Some(0), "{ended:?}");
}

#[test]
fn an_agent_id_with_no_daemon_finds_no_daemon() {
    let home = Home::new();
    let called = home.carrying(&[("CODEX_SESSION_ID", "th-1")], &["mux", "view", "main"]);
    assert_eq!(code(&called), Some(3), "{called:?}");
}

#[test]
fn a_caller_of_another_build_makes_no_call() {
    let mut home = Home::new();
    home.start();
    let other = home.dir.path().join("godel");
    // A build is its file's size and time, and a copy on macOS keeps the
    // time.
    let then = std::time::SystemTime::now() - Duration::from_secs(3600);
    copy_of(env!("CARGO_BIN_EXE_godel"), &other, then);
    let answered = home
        .command_of(&other)
        .args(["mux", "view", "main"])
        .output()
        .unwrap();
    assert_eq!(code(&answered), Some(3), "{answered:?}");
}

#[test]
fn a_refused_caller_is_told_which_godel_the_daemon_runs_and_how_to_switch() {
    let mut home = Home::new();
    home.start();
    let other = home.dir.path().join("godel");
    let then = std::time::SystemTime::now() - Duration::from_secs(3600);
    copy_of(env!("CARGO_BIN_EXE_godel"), &other, then);
    let ours = other.display().to_string();
    let theirs = env!("CARGO_BIN_EXE_godel");
    let version = format!("godel {}", env!("CARGO_PKG_VERSION"));
    // A call and `godel screen` are refused alike: exit 3, and the same
    // facts. What a call says is returned.
    let refused = |home: &Home| {
        let mut said = Vec::new();
        for words in [&["mux", "view", "main"][..], &["screen", "/x"][..]] {
            let out = home.command_of(&other).args(words).output().unwrap();
            assert_eq!(code(&out), Some(3), "{words:?}: {out:?}");
            let text = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(
                text.contains(&format!("this godel:   {ours}, {version}"))
                    && text.contains("fix: run"),
                "{words:?}: {text}"
            );
            said.push(text);
        }
        said.remove(0)
    };
    // No service file names the daemon's binary: this one is named, and
    // the fix.
    let said = refused(&home);
    assert!(said.contains(&ours) && said.contains(&version), "{said}");
    assert!(said.contains(&format!("{ours} install")), "{said}");
    assert!(said.contains("no service file"), "{said}");
    // The service file names another binary: both are named, each with its
    // version.
    let (file, text) = if cfg!(target_os = "macos") {
        (
            "home/Library/LaunchAgents/godel.plist",
            include_str!("../godel.plist"),
        )
    } else {
        (
            "home/.config/systemd/user/godel.service",
            include_str!("../godel.service"),
        )
    };
    let file = home.dir.path().join(file);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let names = |exe: &str| {
        let home_dir = home.dir.path().join("home");
        std::fs::write(
            &file,
            text.replace("@GODEL@", exe)
                .replace("@BIN@", "/bin")
                .replace("@HOME@", &home_dir.display().to_string()),
        )
        .unwrap();
    };
    names(theirs);
    let said = refused(&home);
    assert!(said.contains(&ours) && said.contains(theirs), "{said}");
    assert_eq!(said.matches(&version).count(), 2, "{said}");
    assert!(
        said.contains("run `<path> install` with the godel you want to use")
            && said.contains(&format!("{ours} install")),
        "{said}"
    );
    // It names another binary whose file was replaced since the daemon
    // started: that file's version now is not the daemon's, so none is
    // given for it, and its own install restarts the daemon on it.
    let replaced = home.dir.path().join("replaced");
    copy_of(theirs, &replaced, then - Duration::from_secs(3600));
    let replaced = replaced.display().to_string();
    names(&replaced);
    let said = refused(&home);
    assert!(
        said.contains(&format!(
            "older build of {replaced}, from before that file was replaced"
        )),
        "{said}"
    );
    assert_eq!(said.matches(&version).count(), 1, "{said}");
    assert!(
        said.contains(&format!("{replaced} install")) && said.contains(&format!("{ours} install")),
        "{said}"
    );
    // It names this very file, replaced since the daemon started.
    names(&ours);
    let said = refused(&home);
    assert!(
        said.contains("older build") && said.contains(&format!("{ours} install")),
        "{said}"
    );
}

#[test]
fn a_view_of_another_build_says_which_godel_and_the_fix() {
    use std::io::Read;
    let mut home = Home::new();
    home.start();
    let other = home.dir.path().join("godel");
    let then = std::time::SystemTime::now() - Duration::from_secs(3600);
    copy_of(env!("CARGO_BIN_EXE_godel"), &other, then);
    // The view needs a terminal before it reaches the daemon.
    let (pty, pts) = pty_process::blocking::open().unwrap();
    pty.resize(pty_process::Size::new(24, 200)).unwrap();
    let mut child = pty_process::blocking::Command::new(&other)
        .env("XDG_RUNTIME_DIR", home.run_dir())
        .env("HOME", home.dir.path().join("home"))
        .env("TERM", "xterm-256color")
        .env_remove("GODEL_PATH")
        .current_dir(home.dir.path())
        .spawn(pts)
        .unwrap();
    let mut pty = std::fs::File::from(std::os::fd::OwnedFd::from(pty));
    let (sender, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut shown = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = pty.read(&mut buf) {
            if n == 0 {
                break;
            }
            shown.extend_from_slice(&buf[..n]);
            let _ = sender.send(String::from_utf8_lossy(&shown).into_owned());
        }
    });
    let deadline = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the view never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut shown = String::new();
    while let Ok(more) = read.recv_timeout(Duration::from_millis(500)) {
        shown = more;
    }
    let ours = other.display().to_string();
    assert!(
        shown.contains(&format!("{ours} install")) && shown.contains("this godel:"),
        "{shown}"
    );
    // Refused as a call is: no daemon it can use.
    assert_eq!(child.wait().unwrap().code(), Some(3), "{shown}");
}

#[test]
fn only_the_user_reads_the_store() {
    let mut home = Home::new();
    home.start();
    let state = if cfg!(target_os = "macos") {
        "home/Library/Application Support/godel"
    } else {
        "home/.local/state/godel"
    };
    let dir = home.dir.path().join(state);
    let mode = std::fs::metadata(dir).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");
}

#[test]
fn a_part_is_never_a_view() {
    let home = Home::new();
    let refused = home.godel(&["view", "bridge"]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("not a view"), "{stderr}");
}

#[test]
fn a_bare_word_is_no_view() {
    let home = Home::new();
    for words in [&["work"][..], &["view"], &["view", "a", "b"]] {
        let refused = home.godel(words);
        assert_eq!(code(&refused), Some(64), "{words:?}");
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(stderr.contains("godel view <name>"), "{words:?}: {stderr}");
        assert!(
            stderr.contains("godel screen <path>"),
            "{words:?}: {stderr}"
        );
    }
}

#[test]
fn godel_view_opens_the_named_view() {
    // No terminal here, so the frontend fails; the reader took the name.
    let home = Home::new();
    let opened = home.godel(&["view", "work"]);
    assert_ne!(code(&opened), Some(64));
    let stderr = String::from_utf8_lossy(&opened.stderr);
    assert!(!stderr.contains("usage"), "{stderr}");
}

#[test]
fn only_the_user_reaches_the_sockets() {
    let mut home = Home::new();
    home.start();
    let mode = std::fs::metadata(home.run_dir().join("godel"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700, "{mode:o}");
}

#[test]
fn a_long_runtime_dir_is_refused() {
    let home = Home::new();
    let base = home.dir.path().display().to_string();
    let long = format!("{base}/{}", "r".repeat(99 - base.len()));
    assert_eq!(long.len(), 100);
    std::fs::create_dir(&long).unwrap();
    let mut daemon = home
        .command()
        .env("XDG_RUNTIME_DIR", &long)
        .arg("daemon")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + WAIT;
    let status = loop {
        if let Some(status) = daemon.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            daemon.kill().unwrap();
            panic!("a daemon with a runtime directory too long kept running");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut said = String::new();
    std::io::Read::read_to_string(&mut daemon.stderr.take().unwrap(), &mut said).unwrap();
    assert!(!status.success());
    let limit = if cfg!(target_os = "macos") {
        "103"
    } else {
        "107"
    };
    assert!(said.contains("too long") && said.contains(limit), "{said}");
}

#[test]
fn screen_prints_a_process_s_size_and_text() {
    let mut home = Home::new();
    home.start();
    // Colour, a cursor move and trailing spaces, on a 6 by 30 terminal.
    let script = "printf '\\033[31mred\\033[0m   \\r\\nwide \\344\\270\\255 \\033[3;5Hthird'; exec sleep 300";
    let command = serde_json::json!({"argv": ["sh", "-c", script], "env": []}).to_string();
    let words = [
        "workspaces",
        "start",
        "/",
        KEPT,
        &command,
        r#""Plain""#,
        "--size",
        r#"{"rows":6,"cols":30}"#,
        "--json",
    ];
    let started = home.godel(&words);
    assert_eq!(code(&started), Some(0), "{started:?}");
    let process: serde_json::Value = serde_json::from_slice(&started.stdout).unwrap();
    let kept = process["path"].as_str().unwrap().to_owned();
    home.kept = Some(kept.clone());

    let want = "6x30\nred\nwide \u{4e2d}\n    third\n\n\n\n";
    let deadline = Instant::now() + WAIT;
    loop {
        let shown = home.godel(&["screen", &kept]);
        assert_eq!(code(&shown), Some(0), "{shown:?}");
        let text = String::from_utf8(shown.stdout).unwrap();
        if text == want {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the screen never showed: {text:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn screen_answers_as_attach_does() {
    let mut home = Home::new();
    assert_eq!(code(&home.godel(&["screen", "/none"])), Some(3));
    home.start();
    let kept = home.start_kept(r#"{"argv":["sleep","300"],"env":[]}"#);
    // Reach is attach's: a caller in another project reads neither.
    let as_outsider = |words: &[&str]| {
        home.command()
            .env("GODEL_PATH", "/other/inner")
            .args(words)
            .output()
            .unwrap()
    };
    let attach = as_outsider(&["workspaces", "attach", &kept]);
    assert_eq!(code(&attach), Some(1), "{attach:?}");
    let screen = as_outsider(&["screen", &kept]);
    assert_eq!(code(&screen), Some(1), "{screen:?}");
    assert_eq!(code(&home.godel(&["screen", &kept])), Some(0));
    assert_eq!(code(&home.godel(&["screen", "/none"])), Some(1));
    assert_eq!(code(&home.godel(&["screen", "not a path"])), Some(64));
    assert_eq!(code(&home.godel(&["screen"])), Some(64));
}

#[test]
fn screen_help_prints_its_usage() {
    let home = Home::new();
    let short = home.godel(&["screen", "-h"]);
    let help = home.godel(&["screen", "--help"]);
    assert_eq!(code(&help), Some(0), "{help:?}");
    assert_eq!(code(&short), Some(0), "{short:?}");
    assert_eq!(short.stdout, help.stdout);
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.starts_with("usage: godel screen <path>\n"), "{help}");
    for said in [
        "ROWSxCOLS exited CODE",
        "ROWSxCOLS exited signal N",
        "2 failed or no screen",
    ] {
        assert!(help.contains(said), "{said}: {help}");
    }
}

#[test]
fn screen_says_whether_the_process_runs() {
    let mut home = Home::new();
    home.start();
    // A look ends once it has the screen: it never waits for a running
    // process to end its attach.
    let running = home.start_kept(r#"{"argv":["sh","-c","printf up; exec sleep 300"],"env":[]}"#);
    let deadline = Instant::now() + WAIT;
    loop {
        let shown = home.godel(&["screen", &running]);
        assert_eq!(code(&shown), Some(0), "{shown:?}");
        let text = String::from_utf8(shown.stdout).unwrap();
        if text.starts_with("24x80\nup\n") {
            break;
        }
        assert!(Instant::now() < deadline, "never up: {text:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = home.godel(&["workspaces", "end", &running]);
    for (script, head) in [
        ("printf down; exit 3", "24x80 exited 3\ndown\n"),
        ("printf down; kill -9 $$", "24x80 exited signal 9\ndown\n"),
    ] {
        let command = serde_json::json!({"argv": ["sh", "-c", script], "env": []}).to_string();
        let exited = home.start_kept(&command);
        let deadline = Instant::now() + WAIT;
        loop {
            let shown = home.godel(&["screen", &exited]);
            assert_eq!(code(&shown), Some(0), "{shown:?}");
            let text = String::from_utf8(shown.stdout).unwrap();
            if text.starts_with(head) {
                assert_eq!(text.lines().count(), 25, "{text}");
                break;
            }
            assert!(Instant::now() < deadline, "never {head:?}: {text:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = home.godel(&["workspaces", "end", &exited]);
    }
}
