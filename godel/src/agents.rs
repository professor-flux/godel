//! `godel install <agent>`: godel's hooks in an agent's own user config, the
//! same in every session, as pure edits of the config and one writer of it.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use bridge::identity::{AGY, CLAUDE, CODEX, OPENCODE, PI};
use bridge::{EVENTS, HOOK_TIMEOUT, codex, hook_by_id, is_hook, is_line, line_by_id};
use serde_json::{Map, Value, json};

/// The agents godel runs and installs into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    /// Claude Code.
    Claude,
    /// pi.
    Pi,
    /// opencode.
    Opencode,
    /// Codex CLI.
    Codex,
    /// agy, the Antigravity CLI.
    Agy,
}

impl Agent {
    /// The agent godel's commands name `name`.
    pub fn parse(name: &str) -> Option<Agent> {
        match name {
            CLAUDE => Some(Agent::Claude),
            PI => Some(Agent::Pi),
            OPENCODE => Some(Agent::Opencode),
            CODEX => Some(Agent::Codex),
            AGY => Some(Agent::Agy),
            _ => None,
        }
    }

    /// The name godel's commands and hooks give the agent.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => CLAUDE,
            Agent::Pi => PI,
            Agent::Opencode => OPENCODE,
            Agent::Codex => CODEX,
            Agent::Agy => AGY,
        }
    }

    /// What godel puts in the agent's config.
    pub fn what(self) -> &'static str {
        match self {
            Agent::Pi => "extension",
            Agent::Opencode | Agent::Agy => "plugin",
            Agent::Claude | Agent::Codex => "hooks",
        }
    }

    /// [`Agent::what`] with its verb: `is` or `are`, `was` or `were`.
    pub fn what_is(self, past: bool) -> &'static str {
        match (self, past) {
            (Agent::Pi | Agent::Opencode | Agent::Agy, false) => "is",
            (Agent::Pi | Agent::Opencode | Agent::Agy, true) => "was",
            (_, false) => "are",
            (_, true) => "were",
        }
    }

    /// What the agent calls a conversation.
    pub fn conversation(self) -> &'static str {
        match self {
            Agent::Codex => "thread",
            _ => "conversation",
        }
    }
}

/// Where godel keeps what it replaced in the settings: the user's status
/// line, under [`STATUS_LINE`].
const KEPT: &str = "godel";
const STATUS_LINE: &str = "statusLine";
const HOOKS: &str = "hooks";

/// Claude Code's user settings `current` with godel's hook added to every
/// moment, after the user's own and in place of any of godel's, and godel's
/// status line in place of theirs, which it shows outside godel and keeps
/// under `"godel"`. `exe` is the godel the commands run. Applied twice, it
/// changes nothing more.
pub fn claude_settings(current: &Value, exe: &str) -> Value {
    let Some(settings) = current.as_object() else {
        return current.clone();
    };
    let mut settings = settings.clone();
    let mut hooks = settings
        .get(HOOKS)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let godels = json!({"hooks": [{
        "type": "command",
        "command": hook_by_id(exe, CLAUDE),
        "timeout": HOOK_TIMEOUT,
    }]});
    for event in EVENTS {
        let entries = hooks.get(event).and_then(Value::as_array);
        let (mut entries, _) = without_godels(entries.map_or(&[], Vec::as_slice), is_godels);
        entries.push(godels.clone());
        hooks.insert(event.to_owned(), Value::Array(entries));
    }
    settings.insert(HOOKS.to_owned(), Value::Object(hooks));

    let theirs = match settings.get(STATUS_LINE) {
        Some(line) if is_godels_line(line) => kept_line(&settings).cloned(),
        other => other.cloned(),
    };
    let then = theirs
        .as_ref()
        .and_then(|line| line.get("command"))
        .and_then(Value::as_str);
    let mut line = theirs
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    line.insert("type".to_owned(), json!("command"));
    line.insert("command".to_owned(), json!(line_by_id(exe, CLAUDE, then)));
    settings.insert(STATUS_LINE.to_owned(), Value::Object(line));
    match theirs {
        Some(theirs) => {
            let mut kept = settings
                .get(KEPT)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            kept.insert(STATUS_LINE.to_owned(), theirs);
            settings.insert(KEPT.to_owned(), Value::Object(kept));
        }
        None => forget_line(&mut settings),
    }
    Value::Object(settings)
}

/// Claude Code's user settings `current` with godel's hooks and status line
/// taken out, and the user's own status line back: the inverse of
/// [`claude_settings`] on settings that held none of godel's.
pub fn claude_unsettings(current: &Value) -> Value {
    let Some(settings) = current.as_object() else {
        return current.clone();
    };
    let mut settings = settings.clone();
    unhook(&mut settings, is_godels);
    if settings.get(STATUS_LINE).is_some_and(is_godels_line) {
        match kept_line(&settings).cloned() {
            Some(theirs) => settings.insert(STATUS_LINE.to_owned(), theirs),
            None => settings.remove(STATUS_LINE),
        };
    }
    forget_line(&mut settings);
    Value::Object(settings)
}

/// Whether `current` already holds what [`claude_settings`] would make of
/// it, for `exe`.
pub fn claude_installed(current: &Value, exe: &str) -> bool {
    claude_settings(current, exe) == *current
}

/// `file`'s `hooks` without the hooks `is_godels` knows, and the moments and
/// the `hooks` they leave empty.
fn unhook(file: &mut Map<String, Value>, is_godels: fn(&Value) -> bool) {
    let Some(hooks) = file.get(HOOKS).and_then(Value::as_object) else {
        return;
    };
    let mut kept = Map::new();
    let mut emptied = false;
    for (event, entries) in hooks {
        let Some(list) = entries.as_array() else {
            kept.insert(event.clone(), entries.clone());
            continue;
        };
        match without_godels(list, is_godels) {
            (left, true) if left.is_empty() => emptied = true,
            (left, _) => {
                kept.insert(event.clone(), Value::Array(left));
            }
        }
    }
    if emptied && kept.is_empty() {
        file.remove(HOOKS);
    } else {
        file.insert(HOOKS.to_owned(), Value::Object(kept));
    }
}

/// `entries` of one moment without the hooks `is_godels` knows, and whether
/// any were there; an entry left with no hook goes too.
fn without_godels(entries: &[Value], is_godels: fn(&Value) -> bool) -> (Vec<Value>, bool) {
    let mut found = false;
    let mut kept = Vec::new();
    for entry in entries {
        let Some(hooks) = entry.get(HOOKS).and_then(Value::as_array) else {
            kept.push(entry.clone());
            continue;
        };
        let left: Vec<Value> = hooks
            .iter()
            .filter(|hook| !is_godels(hook))
            .cloned()
            .collect();
        if left.len() == hooks.len() {
            kept.push(entry.clone());
            continue;
        }
        found = true;
        if !left.is_empty() {
            let mut entry = entry.clone();
            entry[HOOKS] = Value::Array(left);
            kept.push(entry);
        }
    }
    (kept, found)
}

fn is_godels(hook: &Value) -> bool {
    hook.get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| is_hook(command, CLAUDE))
}

fn is_godels_line(line: &Value) -> bool {
    line.get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| is_line(command, CLAUDE))
}

/// The user's status line godel keeps, if it keeps one.
fn kept_line(settings: &Map<String, Value>) -> Option<&Value> {
    settings.get(KEPT)?.get(STATUS_LINE)
}

/// Drops the user's status line godel kept, and godel's key once it holds
/// nothing more.
fn forget_line(settings: &mut Map<String, Value>) {
    let Some(kept) = settings.get_mut(KEPT).and_then(Value::as_object_mut) else {
        return;
    };
    if kept.remove(STATUS_LINE).is_some() && kept.is_empty() {
        settings.remove(KEPT);
    }
}

/// What a write of an agent's config does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// [`claude_settings`], the extension written for pi, or the plugin
    /// written for opencode and listed.
    Install,
    /// [`claude_unsettings`], the extension taken away from pi, or the plugin
    /// taken away from opencode and unlisted.
    Remove,
}

/// The key of opencode's `cli.json` that lists the plugins its TUI loads.
const PLUGINS: &str = "plugins";
/// The folder of godel's plugin, in opencode's config folder.
const OPENCODE_PLUGIN: &str = "godel-opencode";

/// opencode's config folder: `OPENCODE_CONFIG_DIR` where it is set, else
/// `opencode` in `XDG_CONFIG_HOME`, else `~/.config/opencode`.
pub fn opencode_dir() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(dir) = set("OPENCODE_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    let config = match set("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => directories::BaseDirs::new()?.home_dir().join(".config"),
    };
    Some(config.join("opencode"))
}

/// What godel puts in opencode's config folder `dir`: the `cli.json` that
/// lists its plugins, and the folder its plugin is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opencode {
    /// The file opencode's TUI reads its plugins from.
    pub cli: PathBuf,
    /// The plugin's folder: its `tui.js` and its `package.json`.
    pub plugin: PathBuf,
}

impl Opencode {
    /// The files in the config folder `dir`.
    pub fn in_dir(dir: &Path) -> Opencode {
        Opencode {
            cli: dir.join("cli.json"),
            plugin: dir.join(OPENCODE_PLUGIN),
        }
    }

    /// The files in opencode's own config folder.
    pub fn found() -> Option<Opencode> {
        opencode_dir().map(|dir| Opencode::in_dir(&dir))
    }

    /// The entry that lists the plugin: the folder's path, as opencode loads
    /// a plugin folder by it.
    fn entry(&self) -> Value {
        Value::String(self.plugin.to_string_lossy().into_owned())
    }

    fn tui(&self) -> PathBuf {
        self.plugin.join("tui.js")
    }

    fn package(&self) -> PathBuf {
        self.plugin.join("package.json")
    }
}

/// `cli.json`'s settings `current` with godel's plugin listed, after the
/// user's own, and once. A list that is not there is made.
pub fn opencode_plugins(current: &Value, entry: &Value) -> Value {
    let Some(settings) = current.as_object() else {
        return current.clone();
    };
    let mut settings = settings.clone();
    let mut list = settings
        .get(PLUGINS)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !list.contains(entry) {
        list.push(entry.clone());
    }
    settings.insert(PLUGINS.to_owned(), Value::Array(list));
    Value::Object(settings)
}

/// `cli.json`'s settings `current` without godel's plugin: exactly its
/// entry goes, wherever it stands and however often it is listed, and a list
/// that was left empty by it goes too.
pub fn opencode_unplugins(current: &Value, entry: &Value) -> Value {
    let Some(settings) = current.as_object() else {
        return current.clone();
    };
    let mut settings = settings.clone();
    if let Some(list) = settings.get(PLUGINS).and_then(Value::as_array) {
        let left: Vec<Value> = list.iter().filter(|held| *held != entry).cloned().collect();
        if left.len() != list.len() {
            if left.is_empty() {
                settings.remove(PLUGINS);
            } else {
                settings.insert(PLUGINS.to_owned(), Value::Array(left));
            }
        }
    }
    Value::Object(settings)
}

/// What in `cli.json`'s `settings` an edit would have to overwrite: a
/// `plugins` that is no list.
fn unexpected_cli(settings: &Value) -> Option<String> {
    settings
        .get(PLUGINS)
        .is_some_and(|list| !list.is_array())
        .then(|| format!("\"{PLUGINS}\" that is no list"))
}

/// Whether `file` holds `want` and nothing else.
fn holds(file: &Path, want: &str) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| text == want)
}

/// Whether opencode's TUI loads godel's plugin, as `exe` installs it: the
/// plugin's files are as written for `exe`, and `cli.json` lists its folder.
pub fn opencode_ready(files: &Opencode, exe: &str) -> bool {
    let listed = matches!(
        read_object(&files.cli, unexpected_cli),
        Ok(Some(settings)) if settings
            .get(PLUGINS)
            .and_then(Value::as_array)
            .is_some_and(|list| list.contains(&files.entry()))
    );
    listed
        && holds(&files.tui(), &bridge::opencode::installed(exe))
        && holds(&files.package(), bridge::opencode::PACKAGE)
}

/// Applies `edit` to godel's plugin for opencode, for `exe`: whether it
/// changed anything. Where `cli.json` is no JSON object (a comment is not
/// JSON), has a `plugins` that is no list, or the plugin's `tui.js` is not
/// godel's, by its first line, nothing is changed. An install writes the
/// plugin before it lists it, each file whole beside its place, synced and
/// renamed there, so opencode never loads half of one; a remove unlists it
/// before it takes the files away, and the folder with them if it is left
/// empty.
pub fn edit_opencode(files: &Opencode, edit: Edit, exe: &str) -> Result<bool, String> {
    let cli = std::fs::canonicalize(&files.cli).unwrap_or_else(|_| files.cli.clone());
    let held = read_object(&cli, unexpected_cli)?;
    let tui = files.tui();
    let theirs = match std::fs::read_to_string(&tui) {
        Ok(text) if !bridge::opencode::is_installed(&text) => {
            return Err(format!(
                "{} is not godel's plugin, and is left as it is",
                tui.display()
            ));
        }
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{} cannot be read: {e}", tui.display())),
    };
    let entry = files.entry();
    let current = held.clone().unwrap_or_else(|| json!({}));
    let mut changed = false;
    match edit {
        Edit::Install => {
            let text = bridge::opencode::installed(exe);
            for (file, text) in [
                (&tui, text.as_str()),
                (&files.package(), bridge::opencode::PACKAGE),
            ] {
                if !holds(file, text) {
                    write_whole(file, text)
                        .map_err(|e| format!("{} cannot be written: {e}", file.display()))?;
                    changed = true;
                }
            }
            let listed = opencode_plugins(&current, &entry);
            if held.as_ref() != Some(&listed) {
                write_json(&cli, &listed)?;
                changed = true;
            }
        }
        Edit::Remove => {
            let unlisted = opencode_unplugins(&current, &entry);
            if held.is_some() && held.as_ref() != Some(&unlisted) {
                write_json(&cli, &unlisted)?;
                changed = true;
            }
            if theirs.is_some() {
                std::fs::remove_file(&tui)
                    .map_err(|e| format!("{} cannot be removed: {e}", tui.display()))?;
                changed = true;
            }
            if holds(&files.package(), bridge::opencode::PACKAGE) {
                std::fs::remove_file(files.package())
                    .map_err(|e| format!("{} cannot be removed: {e}", files.package().display()))?;
                changed = true;
            }
            // Only an empty folder goes; one the user put files in stays.
            let _ = std::fs::remove_dir(&files.plugin);
        }
    }
    Ok(changed)
}

/// Writes `value` to `file`, pretty, as one whole file.
fn write_json(file: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())? + "\n";
    write_whole(file, &text).map_err(|e| format!("{} cannot be written: {e}", file.display()))
}

/// The file godel's extension is, in pi's global extensions folder.
const PI_EXTENSION: &str = "extensions/godel.ts";

/// The file pi loads godel's extension from: in the folder
/// `PI_CODING_AGENT_DIR` names where it is set, else in `~/.pi/agent`.
pub fn pi_file() -> Option<PathBuf> {
    let home = || Some(directories::BaseDirs::new()?.home_dir().to_owned());
    let dir = match std::env::var("PI_CODING_AGENT_DIR")
        .ok()
        .filter(|dir| !dir.is_empty())
    {
        // pi reads a leading `~` as the home folder.
        Some(dir) if dir == "~" => home()?,
        Some(dir) if dir.starts_with("~/") => home()?.join(&dir[2..]),
        Some(dir) => PathBuf::from(dir),
        None => home()?.join(".pi/agent"),
    };
    Some(dir.join(PI_EXTENSION))
}

/// Whether `file` is godel's extension for pi, as `exe` installs it.
pub fn pi_ready(file: &Path, exe: &str) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| text == bridge::pi::installed(exe))
}

/// Applies `edit` to pi's extension `file`, for `exe`: whether it changed.
/// A file that is not godel's, by its first line, is an error and is left as
/// it is. An install is written whole beside the file, synced and renamed
/// over it, so pi never loads half of it; through a link, the file it names
/// changes. A remove deletes the file, or the link.
pub fn edit_pi(file: &Path, edit: Edit, exe: &str) -> Result<bool, String> {
    let target = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let held = match std::fs::read_to_string(&target) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{} cannot be read: {e}", file.display())),
    };
    if held
        .as_deref()
        .is_some_and(|text| !bridge::pi::is_installed(text))
    {
        return Err(format!(
            "{} is not godel's extension, and is left as it is",
            file.display()
        ));
    }
    match (edit, held) {
        (Edit::Remove, None) => Ok(false),
        (Edit::Remove, Some(_)) => std::fs::remove_file(file)
            .map(|()| true)
            .map_err(|e| format!("{} cannot be removed: {e}", file.display())),
        (Edit::Install, held) => {
            let text = bridge::pi::installed(exe);
            if held.as_deref() == Some(text.as_str()) {
                return Ok(false);
            }
            write_whole(&target, &text)
                .map_err(|e| format!("{} cannot be written: {e}", file.display()))?;
            Ok(true)
        }
    }
}

/// The file Claude Code reads its user settings from: in `CLAUDE_CONFIG_DIR`
/// where it is set, else in `~/.claude`.
pub fn claude_file() -> Option<PathBuf> {
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => directories::BaseDirs::new()?.home_dir().join(".claude"),
    };
    Some(dir.join("settings.json"))
}

/// Claude Code's settings in `file`: none where there is no file, an error
/// where it cannot be read, holds no JSON object, or holds a shape an edit
/// would have to overwrite.
fn read(file: &Path) -> Result<Option<Value>, String> {
    read_object(file, unexpected)
}

/// The JSON object in `file`: none where there is no file, an error where it
/// cannot be read, is no JSON (a comment is none), holds no object, or holds
/// what `unexpected` names.
fn read_object(
    file: &Path,
    unexpected: fn(&Value) -> Option<String>,
) -> Result<Option<Value>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} cannot be read: {e}", file.display())),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(value) if value.is_object() => match unexpected(&value) {
            None => Ok(Some(value)),
            Some(what) => Err(format!(
                "{} holds {what}, which godel cannot edit; it is left as it is",
                file.display()
            )),
        },
        Ok(_) => Err(format!(
            "{} holds no JSON object; it is left as it is",
            file.display()
        )),
        Err(e) => Err(format!(
            "{} is not valid JSON ({e}); it is left as it is",
            file.display()
        )),
    }
}

/// What in `settings` has a shape an edit would have to overwrite, so that a
/// remove could not bring it back: `hooks` that is no object, a moment's
/// hooks that are no list, or `godel` that is no object.
fn unexpected(settings: &Value) -> Option<String> {
    unexpected_hooks(settings, &EVENTS).or_else(|| {
        settings
            .get(KEPT)
            .is_some_and(|kept| !kept.is_object())
            .then(|| format!("\"{KEPT}\" that is no object"))
    })
}

/// What in the `hooks` of `settings` has a shape an edit of the moments
/// `events` would have to overwrite.
fn unexpected_hooks(settings: &Value, events: &[&str]) -> Option<String> {
    let hooks = settings.get(HOOKS);
    if hooks.is_some_and(|hooks| !hooks.is_object()) {
        return Some(format!("\"{HOOKS}\" that is no object"));
    }
    events
        .iter()
        .find(|event| {
            hooks
                .and_then(|hooks| hooks.get(**event))
                .is_some_and(|entries| !entries.is_array())
        })
        .map(|event| format!("\"{HOOKS}\".\"{event}\" that is no list"))
}

/// Whether the settings in `file` hold godel's hooks and status line as
/// `exe` installs them.
pub fn claude_ready(file: &Path, exe: &str) -> bool {
    matches!(read(file), Ok(Some(settings)) if claude_installed(&settings, exe))
}

/// Applies `edit` to the settings in `file`, for `exe`: whether it changed
/// them. A file that holds no JSON object is left as it is. A link is written
/// through, so the file it names changes; the new text is written whole
/// beside it and renamed over it, so Claude Code never reads half of it.
pub fn edit_claude(file: &Path, edit: Edit, exe: &str) -> Result<bool, String> {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let held = read(&file)?;
    let current = held.clone().unwrap_or_else(|| json!({}));
    let changed = match edit {
        Edit::Install => claude_settings(&current, exe),
        Edit::Remove => claude_unsettings(&current),
    };
    if held.as_ref() == Some(&changed) || (held.is_none() && edit == Edit::Remove) {
        return Ok(false);
    }
    write_json(&file, &changed)?;
    Ok(true)
}

/// Writes `text` to `file` whole, beside it, and renames it there, keeping
/// the old file's permissions.
fn write_whole(file: &Path, text: &str) -> std::io::Result<()> {
    let dir = file
        .parent()
        .ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("settings.json");
    let partial = dir.join(format!(".{name}.godel-{}", std::process::id()));
    let written = (|| {
        let mut out = std::fs::File::create(&partial)?;
        out.write_all(text.as_bytes())?;
        if let Ok(meta) = std::fs::metadata(file) {
            out.set_permissions(meta.permissions())?;
        }
        // On disk before it takes the file's name, so a crash leaves the old
        // file or the new one whole.
        out.sync_all()?;
        std::fs::rename(&partial, file)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// Codex's folder: `CODEX_HOME` where it is set and not empty, else `~/.codex`.
pub fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME").filter(|home| !home.is_empty()) {
        Some(home) => Some(PathBuf::from(home)),
        None => Some(directories::BaseDirs::new()?.home_dir().join(".codex")),
    }
}

/// The file Codex reads its user hooks from.
pub fn codex_file() -> Option<PathBuf> {
    Some(codex_home()?.join("hooks.json"))
}

/// Codex's user hooks `current` with godel's handlers added to every moment
/// it reads, after the user's own and in place of any of godel's. The file
/// is Codex's `HooksFile`: a `hooks` object whose events hold matcher groups,
/// each with its `hooks`. Applied twice, it changes nothing more.
pub fn codex_hooks(current: &Value, exe: &str) -> Value {
    let Some(file) = current.as_object() else {
        return current.clone();
    };
    let mut file = file.clone();
    let mut hooks = file
        .get(HOOKS)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (event, commands) in codex::handlers(exe) {
        let entries = hooks.get(event).and_then(Value::as_array);
        let (mut entries, _) = without_godels(entries.map_or(&[], Vec::as_slice), is_codex_godels);
        let handlers: Vec<Value> = commands
            .iter()
            .map(|command| {
                json!({"type": "command", "command": command, "timeout": codex::HOOK_TIMEOUT})
            })
            .collect();
        entries.push(json!({"hooks": handlers}));
        hooks.insert(event.to_owned(), Value::Array(entries));
    }
    file.insert(HOOKS.to_owned(), Value::Object(hooks));
    Value::Object(file)
}

/// Codex's user hooks `current` with godel's handlers taken out, and the
/// moments and `hooks` they leave empty: the inverse of [`codex_hooks`] on
/// hooks that held none of godel's.
pub fn codex_unhooks(current: &Value) -> Value {
    let Some(file) = current.as_object() else {
        return current.clone();
    };
    let mut file = file.clone();
    unhook(&mut file, is_codex_godels);
    Value::Object(file)
}

fn is_codex_godels(hook: &Value) -> bool {
    hook.get("command")
        .and_then(Value::as_str)
        .is_some_and(codex::is_godels)
}

/// Whether `current` already holds what [`codex_hooks`] would make of it.
pub fn codex_installed(current: &Value, exe: &str) -> bool {
    codex_hooks(current, exe) == *current
}

/// Whether the hooks in `file` hold godel's handlers as `exe` installs them.
pub fn codex_ready(file: &Path, exe: &str) -> bool {
    matches!(read_object(file, unexpected_codex), Ok(Some(hooks)) if codex_installed(&hooks, exe))
}

fn unexpected_codex(file: &Value) -> Option<String> {
    unexpected_hooks(file, &codex::EVENTS)
}

/// Applies `edit` to the hooks in `file`, for `exe`: whether it changed them.
/// A file that holds no JSON object, or a `hooks` of the wrong type, is left
/// as it is. A remove writes back what remains, `{}` where nothing does, and
/// never deletes the file.
pub fn edit_codex(file: &Path, edit: Edit, exe: &str) -> Result<bool, String> {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let held = read_object(&file, unexpected_codex)?;
    let current = held.clone().unwrap_or_else(|| json!({}));
    let changed = match edit {
        Edit::Install => codex_hooks(&current, exe),
        Edit::Remove => codex_unhooks(&current),
    };
    if held.as_ref() == Some(&changed) || (held.is_none() && edit == Edit::Remove) {
        return Ok(false);
    }
    write_json(&file, &changed)?;
    Ok(true)
}

/// agy's folder in the home: its user settings and its global config are
/// in it.
fn gemini() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.home_dir().join(".gemini"))
}

/// The folder of godel's plugin for agy, in the plugins folder of agy's
/// global config, which agy loads in every run.
pub fn agy_dir() -> Option<PathBuf> {
    Some(gemini()?.join("config/plugins").join(bridge::agy::PLUGIN))
}

/// The file agy reads its user settings from, where the user's own status
/// line is.
pub fn agy_settings_file() -> Option<PathBuf> {
    Some(gemini()?.join("antigravity-cli/settings.json"))
}

/// The user's agy settings in `file`: none where there is no file, an error
/// where it cannot be read or holds no JSON object. Only read, never written.
pub fn agy_settings(file: &Path) -> Result<Option<Value>, String> {
    read_object(file, |_| None)
}

/// Whether the plugin in `dir` is godel's as `exe` installs it.
pub fn agy_ready(dir: &Path, exe: &str) -> bool {
    holds(&dir.join("plugin.json"), bridge::agy::MANIFEST)
        && holds(&dir.join("hooks.json"), &bridge::agy::hooks_text(exe))
}

/// Applies `edit` to godel's plugin for agy in `dir`, for `exe`: whether it
/// changed anything. A `plugin.json` there that is not godel's, by its
/// description, is an error and the folder is left as it is. An install
/// writes `hooks.json` before `plugin.json`, which makes the folder a plugin,
/// each whole beside its place, synced and renamed there, so agy never loads
/// half of one; a remove takes `plugin.json` away first, and the folder with
/// the files if it is left empty.
pub fn edit_agy(dir: &Path, edit: Edit, exe: &str) -> Result<bool, String> {
    edit_agy_with(dir, edit, exe, &mut write_whole)
}

/// [`edit_agy`], each file written by `write`.
fn edit_agy_with(
    dir: &Path,
    edit: Edit,
    exe: &str,
    write: &mut dyn FnMut(&Path, &str) -> std::io::Result<()>,
) -> Result<bool, String> {
    let manifest = dir.join("plugin.json");
    let hooks = dir.join("hooks.json");
    match std::fs::read_to_string(&manifest) {
        Ok(text) if !bridge::agy::is_installed(&text) => {
            return Err(format!(
                "{} is not godel's plugin, and is left as it is",
                manifest.display()
            ));
        }
        Ok(_) => {}
        // With no manifest, a hooks.json there must be godel's alone.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::read_to_string(&hooks) {
                Ok(text) if !bridge::agy::is_godels_hooks(&text) => {
                    return Err(format!(
                        "{} is not godel's hooks, and is left as it is",
                        hooks.display()
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{} cannot be read: {e}", hooks.display())),
            }
        }
        Err(e) => return Err(format!("{} cannot be read: {e}", manifest.display())),
    }
    let mut changed = false;
    match edit {
        Edit::Install => {
            let text = bridge::agy::hooks_text(exe);
            for (file, text) in [(&hooks, text.as_str()), (&manifest, bridge::agy::MANIFEST)] {
                if !holds(file, text) {
                    write(file, text)
                        .map_err(|e| format!("{} cannot be written: {e}", file.display()))?;
                    changed = true;
                }
            }
        }
        Edit::Remove => {
            for file in [&manifest, &hooks] {
                match std::fs::remove_file(file) {
                    Ok(()) => changed = true,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("{} cannot be removed: {e}", file.display())),
                }
            }
            // Only an empty folder goes; one the user put files in stays.
            let _ = std::fs::remove_dir(dir);
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/opt/my godel";

    fn shapes() -> Vec<Value> {
        let theirs = json!({"type": "command", "command": "say done"});
        vec![
            json!({}),
            json!({"model": "opus"}),
            json!({"statusLine": {"type": "command", "command": "echo 'it''s'", "padding": 0}}),
            json!({"hooks": {"Stop": [{"hooks": [theirs]}]}}),
            json!({
                "hooks": {
                    "Stop": [{"hooks": [theirs]}, {"matcher": "x", "hooks": [theirs]}],
                    "PreToolUse": [{"matcher": "Bash", "hooks": [theirs]}],
                    "SessionStart": [{"hooks": [theirs, theirs]}],
                },
                "statusLine": {"type": "command", "command": "my-line"},
                "godel": {"other": 1},
                "env": {"A": "1"},
            }),
        ]
    }

    #[test]
    fn unsettings_undo_settings() {
        for shape in shapes() {
            let installed = claude_settings(&shape, EXE);
            assert_ne!(installed, shape);
            assert_eq!(claude_unsettings(&installed), shape, "{installed}");
        }
    }

    #[test]
    fn settings_twice_are_settings_once() {
        for shape in shapes() {
            let once = claude_settings(&shape, EXE);
            assert_eq!(claude_settings(&once, EXE), once);
            assert!(claude_installed(&once, EXE));
            assert!(!claude_installed(&shape, EXE));
            // Another godel's hooks are not this one's.
            assert!(!claude_installed(&once, "/elsewhere/godel"));
        }
    }

    #[test]
    fn godels_entry_from_another_place_is_replaced_not_added() {
        let godels = |exe: &str| json!({"type": "command", "command": hook_by_id(exe, "claude")});
        let theirs = json!({"type": "command", "command": "say done"});
        let launch_time = json!({"type": "command", "command": "/old/godel bridge hook"});
        let current = json!({
            "hooks": {
                "Stop": [{"hooks": [theirs, godels("/old/godel")]}, {"hooks": [launch_time]}],
            },
        });
        let installed = claude_settings(&current, EXE);
        let stop = installed["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2, "{installed}");
        assert_eq!(stop[0], json!({"hooks": [theirs]}));
        assert_eq!(
            stop[1]["hooks"][0]["command"],
            json!(hook_by_id(EXE, "claude"))
        );
        // With godel's entry gone, the user's own is what is left.
        let left = json!({"hooks": {"Stop": [{"hooks": [theirs]}]}});
        assert_eq!(claude_unsettings(&installed), left);
        assert_eq!(claude_unsettings(&current), left);
    }

    #[test]
    fn the_users_line_is_shown_outside_godel_and_kept() {
        let theirs = json!({"type": "command", "command": "my-line 'x'", "padding": 2});
        let installed = claude_settings(&json!({"statusLine": theirs}), EXE);
        assert_eq!(
            installed["statusLine"],
            json!({
                "type": "command",
                "command": line_by_id(EXE, "claude", Some("my-line 'x'")),
                "padding": 2,
            })
        );
        assert_eq!(installed["godel"]["statusLine"], theirs);

        // A line the user set since is the one kept next.
        let mut changed = installed.clone();
        changed["statusLine"] = json!({"type": "command", "command": "newer"});
        let again = claude_settings(&changed, EXE);
        assert_eq!(again["godel"]["statusLine"], changed["statusLine"]);
        assert_eq!(
            claude_unsettings(&again)["statusLine"],
            changed["statusLine"]
        );

        let none = claude_settings(&json!({}), EXE);
        assert_eq!(
            none["statusLine"]["command"],
            json!(line_by_id(EXE, "claude", None))
        );
        assert!(none.get("godel").is_none(), "{none}");
    }

    #[test]
    fn agys_hooks_are_written_before_the_manifest_that_makes_them_a_plugin() {
        #![allow(clippy::unwrap_used)]
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("godel");
        let name = |file: &Path| file.file_name().unwrap().to_string_lossy().into_owned();
        let mut order = Vec::new();
        let mut record = |file: &Path, text: &str| {
            order.push(name(file));
            write_whole(file, text)
        };
        assert_eq!(
            edit_agy_with(&plugin, Edit::Install, EXE, &mut record),
            Ok(true)
        );
        assert_eq!(order, ["hooks.json", "plugin.json"]);

        // A hooks.json that cannot be written leaves no manifest: agy loads
        // no half plugin.
        let other = dir.path().join("other");
        let mut tried = Vec::new();
        let mut failing = |file: &Path, _: &str| {
            tried.push(name(file));
            Err(std::io::Error::other("disk full"))
        };
        assert!(edit_agy_with(&other, Edit::Install, EXE, &mut failing).is_err());
        assert_eq!(tried, ["hooks.json"]);
        assert!(!other.join("plugin.json").exists());
    }
}
