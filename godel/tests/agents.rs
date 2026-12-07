//! `godel install <agent>`: the real binary, writing an agent's user config
//! in a home of the test's own.

#![allow(clippy::unwrap_used)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

/// The moments godel's hooks are installed for, each once.
const EVENTS: [&str; 8] = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "SessionEnd",
];
const USAGE: i32 = 64;
const FAILED: i32 = 2;

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        std::fs::create_dir(dir.path().join("run")).unwrap();
        Home { dir }
    }

    fn command(&self) -> Command {
        self.environment(Command::new(env!("CARGO_BIN_EXE_godel")))
    }

    /// `command` in the test's own environment, outside any session and any
    /// agent, with no daemon to reach.
    fn environment(&self, mut command: Command) -> Command {
        command
            .env("HOME", self.dir.path().join("home"))
            .env("XDG_RUNTIME_DIR", self.dir.path().join("run"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GODEL_PATH")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_DATA_HOME")
            .stdin(Stdio::null());
        for name in [
            "CLAUDE_CODE_SESSION_ID",
            "PI_SESSION_ID",
            "OPENCODE_SESSION_ID",
            "CODEX_SESSION_ID",
            "ANTIGRAVITY_CONVERSATION_ID",
        ] {
            command.env_remove(name);
        }
        command
    }

    fn godel(&self, words: &[&str]) -> Output {
        self.command().args(words).output().unwrap()
    }

    fn install(&self) -> Output {
        let output = self.godel(&["install", "claude"]);
        assert!(output.status.success(), "{output:?}");
        output
    }

    fn remove(&self) -> Output {
        let output = self.godel(&["install", "claude", "--remove"]);
        assert!(output.status.success(), "{output:?}");
        output
    }

    /// Claude Code's user settings, as it reads them with no
    /// `CLAUDE_CONFIG_DIR`.
    fn file(&self) -> PathBuf {
        self.dir.path().join("home/.claude/settings.json")
    }

    fn write(&self, settings: &Value) {
        self.write_text(&serde_json::to_string_pretty(settings).unwrap());
    }

    fn write_text(&self, text: &str) {
        std::fs::create_dir_all(self.file().parent().unwrap()).unwrap();
        std::fs::write(self.file(), text).unwrap();
    }

    fn read(&self) -> Value {
        read(&self.file())
    }

    /// Runs `line` as Claude Code runs a hook's command or its status line,
    /// with `sh -c`, and `input` on stdin.
    fn shell(&self, line: &str, input: &str) -> Output {
        let mut child = self
            .environment(Command::new("sh"))
            .args(["-c", line])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        child.wait_with_output().unwrap()
    }
}

fn read(file: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

/// The commands in an event's entries, in order.
fn commands(settings: &Value, event: &str) -> Vec<String> {
    settings["hooks"][event]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|entry| entry["hooks"].as_array().unwrap().iter())
        .map(|hook| hook["command"].as_str().unwrap().to_owned())
        .collect()
}

/// godel's own hook command, as `godel install claude` writes it.
fn godels_hook() -> String {
    format!("{} bridge hook --by-id claude", env!("CARGO_BIN_EXE_godel"))
}

/// Settings of a user who has hooks and a status line of their own.
fn theirs() -> Value {
    json!({
        "model": "opus",
        "permissions": {"allow": ["Bash(ls:*)"]},
        "hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": "say done"}]}],
            "PreToolUse": [{
                "matcher": "Bash",
                "hooks": [{"type": "command", "command": "check-bash", "timeout": 3}],
            }],
        },
        "statusLine": {"type": "command", "command": "printf 'it'\"'\"'s: '; cat", "padding": 1},
    })
}

#[test]
fn install_keeps_the_users_hooks_and_status_line() {
    let home = Home::new();
    let before = theirs();
    home.write(&before);
    home.install();
    let after = home.read();

    assert_eq!(after["model"], before["model"]);
    assert_eq!(after["permissions"], before["permissions"]);
    assert_eq!(after["hooks"]["PreToolUse"], before["hooks"]["PreToolUse"]);
    assert_eq!(commands(&after, "Stop"), ["say done", &godels_hook()]);
    for event in EVENTS {
        let godels: Vec<_> = settings_hooks(&after, event)
            .into_iter()
            .filter(|hook| hook["command"] == json!(godels_hook()))
            .collect();
        assert_eq!(godels.len(), 1, "{event}: {after}");
        assert_eq!(godels[0]["type"], json!("command"), "{event}");
        assert_eq!(godels[0]["timeout"], json!(5), "{event}");
    }
    let line = after["statusLine"]["command"].as_str().unwrap();
    let theirs = before["statusLine"]["command"].as_str().unwrap();
    assert!(
        line.starts_with(&format!(
            "{} bridge line --by-id claude --then ",
            env!("CARGO_BIN_EXE_godel")
        )),
        "{line}"
    );
    assert_eq!(after["statusLine"]["padding"], json!(1));
    assert_eq!(after["godel"]["statusLine"], before["statusLine"]);

    // Outside godel the user's own line prints, from the same input.
    let shown = home.shell(line, "{\"x\":1}");
    assert!(shown.status.success(), "{shown:?}");
    assert_eq!(String::from_utf8_lossy(&shown.stdout), "it's: {\"x\":1}");
    assert!(
        line.ends_with(&format!("--then {}", quoted(theirs))),
        "{line}"
    );
}

/// `text` as one word of `sh`'s, in single quotes.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Every hook of an event's entries.
fn settings_hooks(settings: &Value, event: &str) -> Vec<Value> {
    settings["hooks"][event]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|entry| entry["hooks"].as_array().unwrap().clone())
        .collect()
}

#[test]
fn install_twice_adds_nothing() {
    let home = Home::new();
    home.write(&theirs());
    home.install();
    let once = std::fs::read_to_string(home.file()).unwrap();
    home.install();
    assert_eq!(std::fs::read_to_string(home.file()).unwrap(), once);
}

#[test]
fn remove_restores_the_file_exactly() {
    let shapes = [
        theirs(),
        json!({}),
        json!({"model": "opus"}),
        json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]}}),
        json!({"statusLine": {"type": "command", "command": "my-line"}}),
    ];
    for before in shapes {
        let home = Home::new();
        home.write(&before);
        home.install();
        assert_ne!(home.read(), before);
        home.remove();
        assert_eq!(home.read(), before);
        // A second remove finds nothing of godel's.
        home.remove();
        assert_eq!(home.read(), before);
    }
}

#[test]
fn an_install_replaces_godels_hook_from_another_place() {
    let home = Home::new();
    let old = json!({"type": "command", "command": "/old/bin/godel bridge hook", "timeout": 5});
    let before = json!({"hooks": {"Stop": [{"hooks": [old]}]}});
    home.write(&before);
    home.install();
    let after = home.read();
    assert_eq!(commands(&after, "Stop"), [godels_hook()]);
    home.remove();
    assert_eq!(home.read(), json!({}));
}

#[test]
fn the_status_line_outside_godel_prints_the_users_line() {
    let home = Home::new();
    home.write(&json!({"statusLine": {"type": "command", "command": "printf 'mine '; cat"}}));
    home.install();
    let line = home.read()["statusLine"]["command"]
        .as_str()
        .unwrap()
        .to_owned();
    // An id godel does not know, and no daemon at all: the user's line.
    let input = json!({"session_id": "0c72da8c-b336-4d38-9d45-ecde1d4decd9", "cost": {}});
    let shown = home.shell(&line, &input.to_string());
    assert!(shown.status.success(), "{shown:?}");
    assert_eq!(
        String::from_utf8_lossy(&shown.stdout),
        format!("mine {input}")
    );

    // With no line of the user's, nothing prints outside godel.
    let bare = Home::new();
    bare.install();
    let line = bare.read()["statusLine"]["command"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!line.contains("--then"), "{line}");
    let shown = bare.shell(&line, &input.to_string());
    assert!(shown.status.success(), "{shown:?}");
    assert!(shown.stdout.is_empty(), "{shown:?}");
}

#[test]
fn a_missing_file_is_made() {
    let home = Home::new();
    home.install();
    let made = home.read();
    for event in EVENTS {
        assert_eq!(commands(&made, event), [godels_hook()], "{event}");
    }
    assert!(made.get("godel").is_none(), "{made}");
    home.remove();
    assert_eq!(home.read(), json!({}));
}

#[test]
fn a_file_that_is_no_json_is_left_alone() {
    let home = Home::new();
    let text = "{\"model\": \"opus\",, // mine\n";
    home.write_text(text);
    for words in [
        &["install", "claude"][..],
        &["install", "claude", "--remove"],
    ] {
        let output = home.godel(words);
        assert_eq!(output.status.code(), Some(FAILED), "{output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("settings.json"), "{err}");
        assert_eq!(std::fs::read_to_string(home.file()).unwrap(), text);
    }
    let entries: Vec<_> = std::fs::read_dir(home.file().parent().unwrap())
        .unwrap()
        .collect();
    assert_eq!(entries.len(), 1, "a file left beside it: {entries:?}");
}

/// Asserts install and remove both refuse `before`, a shape godel cannot
/// edit without losing it, and leave its file as it was.
fn left_alone(before: &Value) {
    let home = Home::new();
    let text = serde_json::to_string_pretty(before).unwrap();
    home.write_text(&text);
    for words in [
        &["install", "claude"][..],
        &["install", "claude", "--remove"],
    ] {
        let output = home.godel(words);
        assert_eq!(output.status.code(), Some(FAILED), "{before}: {output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("cannot edit"), "{err}");
        assert_eq!(std::fs::read_to_string(home.file()).unwrap(), text);
    }
}

#[test]
fn hooks_that_are_no_object_are_left_alone() {
    left_alone(&json!({"hooks": ["mine"]}));
}

#[test]
fn a_moments_hooks_that_are_no_list_are_left_alone() {
    left_alone(&json!({
        "hooks": {"Stop": {"hooks": [{"type": "command", "command": "say done"}]}},
    }));
}

#[test]
fn a_godel_key_that_is_no_object_is_left_alone() {
    left_alone(&json!({
        "godel": "mine",
        "statusLine": {"type": "command", "command": "my-line"},
    }));
}

#[test]
fn claude_config_dir_names_the_file() {
    let home = Home::new();
    let config = home.dir.path().join("elsewhere");
    let output = home
        .command()
        .env("CLAUDE_CONFIG_DIR", &config)
        .args(["install", "claude"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let made = read(&config.join("settings.json"));
    assert_eq!(commands(&made, "Stop"), [godels_hook()]);
    assert!(!home.file().exists());
}

#[test]
fn a_linked_file_is_written_through_its_link() {
    let home = Home::new();
    let real = home.dir.path().join("dotfiles.json");
    std::fs::write(&real, "{\"model\": \"opus\"}").unwrap();
    std::fs::create_dir_all(home.file().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, home.file()).unwrap();
    home.install();
    assert!(home.file().symlink_metadata().unwrap().is_symlink());
    assert_eq!(commands(&read(&real), "Stop"), [godels_hook()]);
}

#[test]
fn an_agent_godel_does_not_know_is_a_usage_error() {
    let home = Home::new();
    let output = home.godel(&["install", "nobody"]);
    assert_eq!(output.status.code(), Some(USAGE), "{output:?}");
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(!home.file().exists());
}

impl Home {
    /// pi's global extension, as pi reads it with no `PI_CODING_AGENT_DIR`.
    fn extension(&self) -> PathBuf {
        self.dir.path().join("home/.pi/agent/extensions/godel.ts")
    }

    /// Every file in `dir` and below it, as paths below it.
    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![dir.to_owned()];
        while let Some(next) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&next) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    found.push(path.strip_prefix(dir).unwrap().to_owned());
                }
            }
        }
        found.sort();
        found
    }
}

#[test]
fn install_pi_writes_and_removes_the_extension() {
    let home = Home::new();
    let installed = home.godel(&["install", "pi"]);
    assert!(installed.status.success(), "{installed:?}");
    let file = home.extension();
    let text = std::fs::read_to_string(&file).unwrap();
    let exe = serde_json::to_string(env!("CARGO_BIN_EXE_godel")).unwrap();
    assert!(text.contains(&exe), "the extension runs this godel");
    assert!(text.contains("--by-id"), "{text}");
    assert!(!text.contains("GODEL_PATH"));
    assert!(bridge::pi::is_installed(&text), "its first line marks it");
    // Written whole: no partial file is left beside it for pi to load.
    assert_eq!(
        Home::files(file.parent().unwrap()),
        [PathBuf::from("godel.ts")]
    );
    let out = String::from_utf8_lossy(&installed.stdout);
    assert_eq!(out.lines().count(), 1, "{out}");

    // Twice changes nothing, and says so.
    let again = home.godel(&["install", "pi"]);
    assert!(again.status.success(), "{again:?}");
    assert!(String::from_utf8_lossy(&again.stdout).contains("already"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);

    // Another godel's extension of the same marker is replaced.
    let old = format!("{}\n// older\n", text.lines().next().unwrap());
    std::fs::write(&file, old).unwrap();
    assert!(home.godel(&["install", "pi"]).status.success());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);

    let removed = home.godel(&["install", "pi", "--remove"]);
    assert!(removed.status.success(), "{removed:?}");
    assert!(!file.exists());
    // Nothing of the folder pi owns is taken but the file.
    assert!(file.parent().unwrap().is_dir());
    let gone = home.godel(&["install", "pi", "--remove"]);
    assert!(gone.status.success(), "{gone:?}");
    assert!(String::from_utf8_lossy(&gone.stdout).contains("not installed"));
}

#[test]
fn pi_coding_agent_dir_names_the_folder() {
    let home = Home::new();
    let dir = home.dir.path().join("elsewhere");
    let run = |words: &[&str]| {
        let output = home
            .command()
            .args(words)
            .env("PI_CODING_AGENT_DIR", &dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    run(&["install", "pi"]);
    assert!(dir.join("extensions/godel.ts").is_file());
    assert!(!home.extension().exists());
    run(&["install", "pi", "--remove"]);
    assert!(!dir.join("extensions/godel.ts").exists());
}

#[test]
fn a_file_that_is_not_godels_is_never_replaced_or_removed() {
    let home = Home::new();
    let file = home.extension();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let theirs = "export default function () {}\n";
    std::fs::write(&file, theirs).unwrap();
    for words in [&["install", "pi"][..], &["install", "pi", "--remove"]] {
        let output = home.godel(words);
        assert_eq!(output.status.code(), Some(FAILED), "{words:?}: {output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("godel.ts"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), theirs);
        assert_eq!(
            Home::files(file.parent().unwrap()),
            [PathBuf::from("godel.ts")]
        );
    }
}

impl Home {
    /// opencode's config folder, as opencode reads it with neither
    /// `OPENCODE_CONFIG_DIR` nor `XDG_CONFIG_HOME`.
    fn opencode_dir(&self) -> PathBuf {
        self.dir.path().join("home/.config/opencode")
    }

    /// The file opencode's TUI lists its plugins in.
    fn cli_file(&self) -> PathBuf {
        self.opencode_dir().join("cli.json")
    }

    /// The folder godel's plugin is installed in.
    fn plugin_dir(&self) -> PathBuf {
        self.opencode_dir().join("godel-opencode")
    }

    fn write_cli(&self, text: &str) {
        std::fs::create_dir_all(self.opencode_dir()).unwrap();
        std::fs::write(self.cli_file(), text).unwrap();
    }

    fn opencode_ok(&self, words: &[&str]) -> String {
        let output = self.godel(words);
        assert!(output.status.success(), "{words:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

/// A `cli.json` of a user's, in the form godel writes one in.
fn theirs_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap() + "\n"
}

#[test]
fn install_opencode_edits_and_restores_the_config() {
    let home = Home::new();
    let user = json!({
        "$schema": "https://opencode.ai/v2/cli.json",
        "theme": {"name": "gruvbox"},
        "plugins": ["opencode.example", {"package": "@x/y", "options": {"compact": true}}],
    });
    let before = theirs_pretty(&user);
    home.write_cli(&before);

    let out = home.opencode_ok(&["install", "opencode"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    let dir = home.plugin_dir();
    let installed: Value =
        serde_json::from_str(&std::fs::read_to_string(home.cli_file()).unwrap()).unwrap();
    // Every other key stays, the user's entries stay in order, godel's follows.
    let mut want = user.clone();
    want["plugins"]
        .as_array_mut()
        .unwrap()
        .push(json!(dir.to_str().unwrap()));
    assert_eq!(installed, want);

    // The plugin is two files beside each other: the marked plugin that runs
    // this godel by id, and the package that exposes it as the TUI part.
    let text = std::fs::read_to_string(dir.join("tui.js")).unwrap();
    assert!(
        bridge::opencode::is_installed(&text),
        "its first line marks it"
    );
    assert!(text.contains(&serde_json::to_string(env!("CARGO_BIN_EXE_godel")).unwrap()));
    assert!(text.contains("--by-id"));
    assert!(!text.contains("GODEL_PATH"));
    assert_eq!(
        std::fs::read_to_string(dir.join("package.json")).unwrap(),
        bridge::opencode::PACKAGE
    );
    // Written whole: no partial file is left for opencode to read.
    assert_eq!(
        Home::files(&dir),
        [PathBuf::from("package.json"), PathBuf::from("tui.js")]
    );

    // Twice adds nothing, and says so.
    let again = home.opencode_ok(&["install", "opencode"]);
    assert!(again.contains("already"), "{again}");
    let twice: Value =
        serde_json::from_str(&std::fs::read_to_string(home.cli_file()).unwrap()).unwrap();
    assert_eq!(twice, want);

    // The remove takes exactly godel's entry and files, and gives back the
    // user's file as it was, byte for byte.
    home.opencode_ok(&["install", "opencode", "--remove"]);
    assert_eq!(std::fs::read_to_string(home.cli_file()).unwrap(), before);
    assert!(!dir.exists(), "its folder goes with its files");
    let gone = home.opencode_ok(&["install", "opencode", "--remove"]);
    assert!(gone.contains("not installed"), "{gone}");
    assert_eq!(std::fs::read_to_string(home.cli_file()).unwrap(), before);
}

#[test]
fn a_list_godel_made_goes_when_it_empties_and_theirs_stays() {
    let home = Home::new();
    // No file: made with the list, and what is left is an empty object.
    home.opencode_ok(&["install", "opencode"]);
    let made: Value =
        serde_json::from_str(&std::fs::read_to_string(home.cli_file()).unwrap()).unwrap();
    assert_eq!(
        made,
        json!({"plugins": [home.plugin_dir().to_str().unwrap()]})
    );
    home.opencode_ok(&["install", "opencode", "--remove"]);
    assert_eq!(read(&home.cli_file()), json!({}));

    // A file without the key gets it, and loses it again.
    let before = theirs_pretty(&json!({"theme": {"name": "x"}}));
    home.write_cli(&before);
    home.opencode_ok(&["install", "opencode"]);
    home.opencode_ok(&["install", "opencode", "--remove"]);
    assert_eq!(std::fs::read_to_string(home.cli_file()).unwrap(), before);

    // Godel's entry is taken out, and the user's others stay; godel's entry
    // from the same folder written twice by hand goes both times.
    let dir = home.plugin_dir();
    let entry = json!(dir.to_str().unwrap());
    let user = json!({"plugins": ["a", entry, "b", entry]});
    home.write_cli(&theirs_pretty(&user));
    home.opencode_ok(&["install", "opencode", "--remove"]);
    assert_eq!(read(&home.cli_file()), json!({"plugins": ["a", "b"]}));
}

/// Asserts install and remove both refuse the `cli.json` holding `text`, with
/// exit 2 and one line on standard error that names the file, and leave it
/// as it was and write no plugin.
fn refused(text: &str, says: &str) {
    let home = Home::new();
    home.write_cli(text);
    for words in [
        &["install", "opencode"][..],
        &["install", "opencode", "--remove"],
    ] {
        let output = home.godel(words);
        assert_eq!(output.status.code(), Some(FAILED), "{text}: {output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("cli.json") && err.contains(says), "{err}");
        assert_eq!(std::fs::read_to_string(home.cli_file()).unwrap(), text);
    }
    assert!(!home.plugin_dir().exists(), "a plugin written for no entry");
    let entries: Vec<_> = std::fs::read_dir(home.opencode_dir()).unwrap().collect();
    assert_eq!(entries.len(), 1, "a file left beside it: {entries:?}");
}

#[test]
fn a_cli_json_with_comments_is_left_alone() {
    refused(
        "{\n  // mine\n  \"theme\": {\"name\": \"x\"}\n}\n",
        "not valid JSON",
    );
    refused(
        "{\"theme\": 1, /* mine */ \"plugins\": []}",
        "not valid JSON",
    );
}

#[test]
fn a_cli_json_that_is_no_json_is_left_alone() {
    refused("{\"plugins\": [\"a\",],}\n", "not valid JSON");
    refused("plugins: []\n", "not valid JSON");
    refused("[\"plugins\"]\n", "no JSON object");
    refused("", "not valid JSON");
}

#[test]
fn a_plugins_key_that_is_no_list_is_left_alone() {
    for value in [json!({"a": 1}), json!("godel"), json!(null), json!(3)] {
        refused(
            &theirs_pretty(&json!({"theme": 1, "plugins": value})),
            "cannot edit",
        );
    }
}

#[test]
fn a_plugin_folder_that_is_not_godels_is_never_replaced_or_removed() {
    let home = Home::new();
    let before = theirs_pretty(&json!({"plugins": []}));
    home.write_cli(&before);
    let dir = home.plugin_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let theirs = "export default {};\n";
    std::fs::write(dir.join("tui.js"), theirs).unwrap();
    for words in [
        &["install", "opencode"][..],
        &["install", "opencode", "--remove"],
    ] {
        let output = home.godel(words);
        assert_eq!(output.status.code(), Some(FAILED), "{words:?}: {output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("tui.js"), "{err}");
        assert_eq!(std::fs::read_to_string(dir.join("tui.js")).unwrap(), theirs);
        assert_eq!(std::fs::read_to_string(home.cli_file()).unwrap(), before);
        assert_eq!(Home::files(&dir), [PathBuf::from("tui.js")]);
    }
}

#[test]
fn opencodes_config_folder_follows_its_own_variables() {
    let home = Home::new();
    let run = |words: &[&str], vars: &[(&str, &Path)]| {
        let mut command = home.command();
        command.args(words);
        for (name, value) in vars {
            command.env(name, value);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{words:?}: {output:?}");
    };
    // OPENCODE_CONFIG_DIR is the folder itself, and wins over XDG_CONFIG_HOME.
    let named = home.dir.path().join("named");
    let xdg = home.dir.path().join("xdg");
    run(
        &["install", "opencode"],
        &[("OPENCODE_CONFIG_DIR", &named), ("XDG_CONFIG_HOME", &xdg)],
    );
    assert!(named.join("cli.json").is_file());
    assert!(named.join("godel-opencode/tui.js").is_file());
    assert!(!xdg.exists() && !home.opencode_dir().exists());
    // XDG_CONFIG_HOME holds opencode's folder, named opencode.
    run(&["install", "opencode"], &[("XDG_CONFIG_HOME", &xdg)]);
    assert!(xdg.join("opencode/cli.json").is_file());
    assert!(!home.opencode_dir().exists());
    run(
        &["install", "opencode", "--remove"],
        &[("XDG_CONFIG_HOME", &xdg)],
    );
    assert!(!xdg.join("opencode/godel-opencode").exists());
    run(
        &["install", "opencode", "--remove"],
        &[("OPENCODE_CONFIG_DIR", &named)],
    );
    assert!(!named.join("godel-opencode").exists());
}

/// The moments godel's hooks are installed for in codex, each once.
const CODEX_EVENTS: [&str; 7] = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "Stop",
    "Interrupt",
    "SessionEnd",
];

const TRUST: &str = "Open codex and trust godel's hooks once in /hooks.\n";

impl Home {
    /// Codex's hooks, as it reads them with no `CODEX_HOME`.
    fn codex_file(&self) -> PathBuf {
        self.dir.path().join("home/.codex/hooks.json")
    }

    fn codex(&self, words: &[&str]) -> Output {
        self.godel(words)
    }

    fn write_codex(&self, text: &str) {
        std::fs::create_dir_all(self.codex_file().parent().unwrap()).unwrap();
        std::fs::write(self.codex_file(), text).unwrap();
    }
}

/// godel's own handler, as `godel install codex` writes it.
fn codex_hook(verb: &str) -> String {
    format!(
        "{} bridge {verb} --by-id codex",
        env!("CARGO_BIN_EXE_godel")
    )
}

/// The hooks of a user of codex with a hook of their own.
fn codex_theirs() -> Value {
    json!({
        "description": "mine",
        "hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": "say done", "timeout": 9}]}],
            "PreToolUse": [{
                "matcher": "Bash",
                "hooks": [{"type": "command", "command": "check-bash"}],
            }],
        },
    })
}

#[test]
fn install_codex_keeps_the_users_hooks_json() {
    let home = Home::new();
    let before = codex_theirs();
    home.write_codex(&serde_json::to_string_pretty(&before).unwrap());
    let output = home.codex(&["install", "codex"]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).ends_with(TRUST),
        "{output:?}"
    );
    let after = read(&home.codex_file());

    assert_eq!(after["description"], before["description"]);
    assert_eq!(after["hooks"]["PreToolUse"], before["hooks"]["PreToolUse"]);
    assert_eq!(
        commands(&after, "Stop"),
        ["say done", &codex_hook("hook"), &codex_hook("line")]
    );
    for event in CODEX_EVENTS {
        let ours: Vec<_> = settings_hooks(&after, event)
            .into_iter()
            .filter(|hook| hook["command"].as_str().unwrap().contains("--by-id codex"))
            .collect();
        let carries_usage = matches!(event, "Stop" | "Interrupt");
        assert_eq!(ours.len(), 1 + usize::from(carries_usage), "{event}");
        assert!(ours.iter().all(|hook| hook["type"] == json!("command")));
        assert!(
            ours.iter().all(|hook| hook["timeout"] == json!(3)),
            "{event}"
        );
        assert_eq!(ours[0]["command"], json!(codex_hook("hook")), "{event}");
    }

    // A second install adds nothing, and says nothing changed.
    let bytes = std::fs::read(home.codex_file()).unwrap();
    let again = home.codex(&["install", "codex"]);
    assert!(again.status.success(), "{again:?}");
    assert_eq!(std::fs::read(home.codex_file()).unwrap(), bytes);

    // Remove gives the user's file back.
    let removed = home.codex(&["install", "codex", "--remove"]);
    assert!(removed.status.success(), "{removed:?}");
    assert!(
        !String::from_utf8_lossy(&removed.stdout).contains("trust"),
        "{removed:?}"
    );
    assert_eq!(read(&home.codex_file()), before);
    assert!(
        home.codex(&["install", "codex", "--remove"])
            .status
            .success()
    );
    assert_eq!(read(&home.codex_file()), before);
}

#[test]
fn install_codex_replaces_godels_handlers_from_another_form_or_place() {
    let home = Home::new();
    let old = json!({"hooks": {
        "Stop": [{"hooks": [
            {"type": "command", "command": "/old/place/godel bridge hook codex", "timeout": 3},
            {"type": "command", "command": "/old/place/godel bridge line --by-id codex"},
            {"type": "command", "command": "say done"},
        ]}],
        "SessionStart": [{"hooks": [
            {"type": "command", "command": "/old/place/godel bridge hook --by-id codex"},
        ]}],
    }});
    home.write_codex(&old.to_string());
    assert!(home.codex(&["install", "codex"]).status.success());
    let after = read(&home.codex_file());
    assert_eq!(
        commands(&after, "Stop"),
        ["say done", &codex_hook("hook"), &codex_hook("line")]
    );
    assert_eq!(commands(&after, "SessionStart"), [codex_hook("hook")]);
    assert_eq!(after["hooks"]["Stop"].as_array().unwrap().len(), 2);
}

#[test]
fn a_remove_never_deletes_hooks_json() {
    let home = Home::new();
    home.write_codex("{}");
    assert!(home.codex(&["install", "codex"]).status.success());
    let file = read(&home.codex_file());
    assert_eq!(file["hooks"].as_object().unwrap().len(), CODEX_EVENTS.len());
    assert!(
        home.codex(&["install", "codex", "--remove"])
            .status
            .success()
    );
    assert_eq!(read(&home.codex_file()), json!({}));
    // Where godel made the file, a remove leaves it too, holding nothing.
    std::fs::remove_file(home.codex_file()).unwrap();
    assert!(home.codex(&["install", "codex"]).status.success());
    assert!(
        home.codex(&["install", "codex", "--remove"])
            .status
            .success()
    );
    assert_eq!(read(&home.codex_file()), json!({}));
    // Removing with no file is no error and makes none.
    std::fs::remove_file(home.codex_file()).unwrap();
    assert!(
        home.codex(&["install", "codex", "--remove"])
            .status
            .success()
    );
    assert!(!home.codex_file().exists());
}

#[test]
fn a_hooks_json_that_is_no_hooks_file_is_left_alone() {
    let home = Home::new();
    for text in [
        "not json",
        "[]",
        r#"{"hooks": []}"#,
        r#"{"hooks": {"Stop": {"hooks": []}}}"#,
        r#"{"hooks": {"SessionStart": "x"}}"#,
    ] {
        home.write_codex(text);
        for words in [&["install", "codex"][..], &["install", "codex", "--remove"]] {
            let output = home.codex(words);
            assert_eq!(output.status.code(), Some(FAILED), "{text}: {output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            let err = String::from_utf8_lossy(&output.stderr);
            assert_eq!(err.lines().count(), 1, "{err}");
            assert_eq!(std::fs::read_to_string(home.codex_file()).unwrap(), text);
        }
    }
    let left: Vec<_> = std::fs::read_dir(home.codex_file().parent().unwrap())
        .unwrap()
        .collect();
    assert_eq!(left.len(), 1);
}

#[test]
fn codex_home_names_the_folder() {
    let home = Home::new();
    let elsewhere = home.dir.path().join("elsewhere");
    let output = home
        .command()
        .args(["install", "codex"])
        .env("CODEX_HOME", &elsewhere)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(elsewhere.join("hooks.json").exists());
    assert!(!home.codex_file().exists());
}

impl Home {
    /// The folder of godel's plugin for agy, in the test's home.
    fn agy_plugin(&self) -> PathBuf {
        self.dir.path().join("home/.gemini/config/plugins/godel")
    }
}

#[test]
fn install_agy_writes_and_removes_the_plugin() {
    let home = Home::new();
    let dir = home.agy_plugin();
    let installed = home.godel(&["install", "agy"]);
    assert!(installed.status.success(), "{installed:?}");
    assert_eq!(
        String::from_utf8_lossy(&installed.stdout),
        format!("godel's plugin is installed for agy in {}\n", dir.display())
    );
    assert_eq!(
        Home::files(&dir),
        [PathBuf::from("hooks.json"), PathBuf::from("plugin.json")]
    );
    let manifest = read(&dir.join("plugin.json"));
    assert_eq!(manifest["name"], json!("godel"));
    let hooks = read(&dir.join("hooks.json"));
    let handler = json!({
        "type": "command",
        "command": format!("{} bridge hook --by-id agy", env!("CARGO_BIN_EXE_godel")),
        "timeout": 5,
    });
    for event in ["SessionStart", "PreInvocation", "Stop"] {
        assert_eq!(hooks["godel"][event], json!([handler]), "{event}");
    }
    assert_eq!(
        hooks["godel"]["PostToolUse"],
        json!([{"matcher": "*", "hooks": [handler]}])
    );
    assert_eq!(hooks["godel"].as_object().unwrap().len(), 4);

    let again = home.godel(&["install", "agy"]);
    assert!(again.status.success(), "{again:?}");
    assert!(String::from_utf8_lossy(&again.stdout).contains("already installed"));

    let removed = home.godel(&["install", "agy", "--remove"]);
    assert!(removed.status.success(), "{removed:?}");
    assert!(String::from_utf8_lossy(&removed.stdout).contains("removed for agy"));
    assert!(!dir.exists());
    // The plugins folder agy reads stays.
    assert!(dir.parent().unwrap().exists());
    let none = home.godel(&["install", "agy", "--remove"]);
    assert!(none.status.success(), "{none:?}");
    assert!(String::from_utf8_lossy(&none.stdout).contains("not installed"));
}

#[test]
fn an_agy_plugin_folder_that_is_not_godels_is_never_replaced_or_removed() {
    let home = Home::new();
    let dir = home.agy_plugin();
    std::fs::create_dir_all(&dir).unwrap();
    let theirs = "{\"name\": \"godel\"}\n";
    std::fs::write(dir.join("plugin.json"), theirs).unwrap();
    for words in [&["install", "agy"][..], &["install", "agy", "--remove"]] {
        let output = home.godel(words);
        assert_eq!(output.status.code(), Some(FAILED), "{words:?}: {output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("plugin.json"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("plugin.json")).unwrap(),
            theirs
        );
        assert_eq!(Home::files(&dir), [PathBuf::from("plugin.json")]);
    }
}

#[test]
fn a_hooks_json_that_is_not_godels_is_never_replaced_or_removed() {
    let home = Home::new();
    let dir = home.agy_plugin();
    std::fs::create_dir_all(&dir).unwrap();
    let theirs = "{\"mine\": {\"Stop\": []}}\n";
    std::fs::write(dir.join("hooks.json"), theirs).unwrap();
    for words in [&["install", "agy"][..], &["install", "agy", "--remove"]] {
        let output = home.godel(words);
        assert_eq!(output.status.code(), Some(FAILED), "{words:?}: {output:?}");
        let err = String::from_utf8_lossy(&output.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("hooks.json"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("hooks.json")).unwrap(),
            theirs
        );
        assert_eq!(Home::files(&dir), [PathBuf::from("hooks.json")]);
    }
}

#[test]
fn an_older_godel_plugin_for_agy_is_upgraded() {
    let home = Home::new();
    let dir = home.agy_plugin();
    std::fs::create_dir_all(&dir).unwrap();
    let older =
        "{\"name\": \"godel\", \"description\": \"godel: written by `godel install agy`; once\"}";
    std::fs::write(dir.join("plugin.json"), older).unwrap();
    std::fs::write(dir.join("hooks.json"), "{\"godel\": {}}").unwrap();
    let output = home.godel(&["install", "agy"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join("plugin.json")).unwrap(),
        bridge::agy::MANIFEST
    );
    let hooks = read(&dir.join("hooks.json"));
    assert_eq!(hooks["godel"].as_object().unwrap().len(), 4);
}

#[test]
fn the_agy_plugin_is_marked_last_and_unmarked_first() {
    // The folder cannot be written: the install fails, and leaves no partial
    // file and no plugin.json marking a half plugin. (The order itself is
    // the unit test `agys_hooks_are_written_before_the_manifest_that_makes_them_a_plugin`.)
    use std::os::unix::fs::PermissionsExt as _;
    let home = Home::new();
    let dir = home.agy_plugin();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let output = home.godel(&["install", "agy"]);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(output.status.code(), Some(FAILED), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("hooks.json"),
        "{output:?}"
    );
    assert_eq!(Home::files(&dir), Vec::<PathBuf>::new());
    // Written whole: no partial file is left beside them.
    let home = Home::new();
    let dir = home.agy_plugin();
    assert!(home.godel(&["install", "agy"]).status.success());
    assert_eq!(
        Home::files(&dir),
        [PathBuf::from("hooks.json"), PathBuf::from("plugin.json")]
    );
    // hooks.json cannot be removed: plugin.json, which makes the folder a
    // plugin, is already gone.
    std::fs::remove_file(dir.join("hooks.json")).unwrap();
    std::fs::create_dir(dir.join("hooks.json")).unwrap();
    std::fs::write(dir.join("hooks.json/held"), "x").unwrap();
    let output = home.godel(&["install", "agy", "--remove"]);
    assert_eq!(output.status.code(), Some(FAILED), "{output:?}");
    assert!(!dir.join("plugin.json").exists());
}

#[test]
fn a_file_the_user_put_in_the_agy_plugin_folder_stays() {
    let home = Home::new();
    let dir = home.agy_plugin();
    assert!(home.godel(&["install", "agy"]).status.success());
    std::fs::write(dir.join("notes.md"), "mine\n").unwrap();
    assert!(home.godel(&["install", "agy", "--remove"]).status.success());
    assert_eq!(Home::files(&dir), [PathBuf::from("notes.md")]);
}
