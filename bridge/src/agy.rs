//! agy, the Antigravity CLI, through the bridge: the plugin godel installs
//! for it, its hooks read as moments, its conversation and resume, what the
//! hook prints for it, and its status line.

use serde_json::{Map, Value, json};

use crate::conversation::named;
use crate::{Conversation, HOOK_TIMEOUT, Moment, Usage, hook_by_id, line_by_id};

/// What the hook and the line are told they run for, after their verb.
pub const AGENT: &str = crate::identity::AGY;

/// The hook events godel's plugin runs its hook at, each read by [`moment`].
pub const EVENTS: [&str; 4] = ["SessionStart", "PreInvocation", "PostToolUse", "Stop"];

/// The folder of godel's plugin, in agy's plugins folder, and the name its
/// hooks go under.
pub const PLUGIN: &str = "godel";

/// The plugin's manifest, `plugin.json`: its description is how godel knows
/// the folder is its own, to replace or to remove.
pub const MANIFEST: &str = "{\n  \"name\": \"godel\",\n  \"version\": \"1.0.0\",\n  \"description\": \"godel: written by `godel install agy`; `godel install agy --remove` deletes it\"\n}\n";

/// The flags by which agy's arguments name a conversation of their own.
const NAMED: [&str; 5] = ["--conversation", "-r", "--resume", "--continue", "-c"];

/// agy's subcommands: a run that begins with one is not the interactive
/// session the bridge resumes a conversation in.
const SUBCOMMANDS: [&str; 16] = [
    "acp",
    "agent",
    "agents",
    "changelog",
    "conversations",
    "help",
    "install",
    "mcp",
    "mic-serve",
    "models",
    "plugin",
    "plugins",
    "remote-control",
    "update",
    "usage",
    "version",
];

/// The variable the launcher passes agy the id it had the session own in,
/// which agy's hooks inherit; no agent's id variable, so it stays with agy.
pub const HANDED: &str = "GODEL_AGY_HANDED";

/// `event`, a hook's input, with `handed`, the id the hook's agy was handed
/// by its launcher, as its `handed` field, where there is one.
pub fn with_handed(mut event: Value, handed: Option<String>) -> Value {
    if let (Some(handed), Some(fields)) = (handed, event.as_object_mut()) {
        fields.insert("handed".to_owned(), Value::String(handed));
    }
    event
}

/// The flag that gives agy settings for one run.
const SETTINGS: &str = "--settings";

/// What the tool name `waiting_on` reads where agy does not say which tool
/// waits.
const A_TOOL: &str = "a tool";

/// Whether `event`, a hook's input or a status line's, is a subagent's: it
/// names a root conversation other than its own.
fn is_subagents(event: &Value) -> bool {
    let field = |key: &str| event.get(key).and_then(Value::as_str);
    field("rootConversationId").is_some_and(|root| field("conversationId") != Some(root))
}

/// The `hooks.json` of godel's plugin: its hook, the same in every session,
/// at every event in [`EVENTS`], under the hook name `godel`. A tool's event
/// matches every tool.
pub fn hooks(program: &str) -> Value {
    let handler = json!({
        "type": "command",
        "command": hook_by_id(program, AGENT),
        "timeout": HOOK_TIMEOUT,
    });
    let events: Map<String, Value> = EVENTS
        .iter()
        .map(|event| {
            let handlers = if *event == "PostToolUse" {
                json!([{"matcher": "*", "hooks": [handler]}])
            } else {
                json!([handler])
            };
            ((*event).to_owned(), handlers)
        })
        .collect();
    json!({ PLUGIN: events })
}

/// The text of the `hooks.json` `godel install agy` writes.
pub fn hooks_text(program: &str) -> String {
    serde_json::to_string_pretty(&hooks(program)).unwrap_or_default() + "\n"
}

/// What every `plugin.json` `godel install agy` writes begins its
/// description with, whatever the build.
const MARK: &str = "godel: written by `godel install agy`";

/// Whether `text` is a `plugin.json` `godel install agy` wrote: named
/// `godel`, its description beginning with the mark.
pub fn is_installed(text: &str) -> bool {
    let Ok(found) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    found.get("name").and_then(Value::as_str) == Some(PLUGIN)
        && found
            .get("description")
            .and_then(Value::as_str)
            .is_some_and(|description| description.starts_with(MARK))
}

/// Whether `text` is a `hooks.json` of godel's: an object holding only the
/// hook named `godel`.
pub fn is_godels_hooks(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|hooks| hooks.as_object().cloned())
        .is_some_and(|hooks| hooks.len() == 1 && hooks.contains_key(PLUGIN))
}

/// The moment in an agy hook's input; none for another event, or a
/// subagent's. The first model call of a turn, `invocationNum` 0, which
/// protojson leaves out, is the user's prompt; a turn ended by an error has
/// stumbled, and any other end, the user's cancel too, has stopped.
pub fn moment(event: &Value) -> Option<Moment> {
    if is_subagents(event) {
        return None;
    }
    let field = |key: &str| event.get(key).and_then(Value::as_str);
    Some(match field("hookEventName")? {
        "SessionStart" => Moment::Started,
        "PreInvocation" => {
            // protojson leaves a zero out, and may write an int64 as a
            // string; anything else is no first call.
            let call = match event.get("invocationNum") {
                None => Some(0),
                Some(Value::Number(n)) => n.as_u64(),
                Some(Value::String(s)) => s.parse::<u64>().ok(),
                Some(_) => None,
            };
            if call != Some(0) {
                return None;
            }
            Moment::Prompted
        }
        "PostToolUse" => Moment::Ran,
        "Stop" if field("terminationReason") == Some("ERROR") => Moment::Stumbled,
        "Stop" => Moment::Stopped,
        _ => return None,
    })
}

/// The conversation an agy hook's input names: its id, a UUID, and its
/// transcript, an absolute path; none for a subagent's.
pub fn conversation(event: &Value) -> Option<Conversation> {
    if is_subagents(event) {
        return None;
    }
    let field = |key: &str| Some(event.get(key)?.as_str()?.to_owned());
    let transcript = field("transcriptPath").filter(|path| path.starts_with('/'))?;
    Conversation::checked(field("conversationId")?, transcript, false)
}

/// Whether a line of an agy transcript is a message: the user's input or the
/// model's response.
pub fn is_message(line: &str) -> bool {
    let Ok(record) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    matches!(
        record.get("type").and_then(Value::as_str),
        Some("USER_INPUT" | "PLANNER_RESPONSE")
    )
}

/// Whether agy's arguments name a conversation of their own, or are no
/// interactive run: a subcommand as their first word.
pub fn names_agy(args: &[String]) -> bool {
    named(args, &NAMED) || runs_subcommand(args)
}

/// Whether agy's arguments begin with a subcommand, which runs no session.
pub fn runs_subcommand(args: &[String]) -> bool {
    args.first()
        .is_some_and(|first| SUBCOMMANDS.contains(&first.as_str()))
}

/// The arguments that resume `conversation` in agy, unless `args` name one.
pub fn resumes(args: &[String], conversation: Option<&Conversation>) -> Vec<String> {
    match conversation {
        Some(Conversation::Claude { id, .. }) if !names_agy(args) => {
            vec!["--conversation".to_owned(), id.clone()]
        }
        _ => Vec::new(),
    }
}

/// What the hook prints for agy: one JSON object always, since agy reads a
/// hook's output as one; what the model is told goes in as a system message.
pub fn answer(told: Option<String>) -> String {
    match told {
        Some(told) => {
            json!({"injectSteps": [{"systemMessage": {"systemMessage": told}}]}).to_string()
        }
        None => "{}".to_owned(),
    }
}

/// The usage in agy's status line input: its estimated cost and the share of
/// the context window used. Its quota names no window, so the plan limits
/// stay absent.
pub fn usage(line: &Value) -> Usage {
    let number = |pointer: &str| line.pointer(pointer).and_then(Value::as_f64);
    Usage {
        cost_usd: number("/cost/total_usd"),
        context_pct: number("/context_window/used_percentage"),
        limit_5h: None,
        limit_week: None,
    }
}

/// Whether agy's status line input says a tool waits for the user's
/// confirmation.
pub fn asks(line: &Value) -> bool {
    line.get("tool_confirmation_pending")
        .and_then(Value::as_bool)
        == Some(true)
}

/// The moment a status line input that [`asks`] gives.
pub fn asked() -> Moment {
    Moment::Asked {
        tool: A_TOOL.to_owned(),
    }
}

/// Whether `args` give agy settings of their own, which the launcher leaves
/// to them.
pub fn sets_settings(args: &[String]) -> bool {
    named(args, &[SETTINGS])
}

/// The key of agy's settings that holds the status line.
const STATUS_LINE: &str = "statusLine";

/// The settings the launcher gives agy for one run: the user's settings
/// `theirs`, every key, since agy does not say whether `--settings` merges
/// with them or replaces them, with godel's status line, run by `program`, in
/// place of theirs. The user's line keeps its other keys, and its command, run
/// with `sh -c`, is forwarded via `--then` unless the user turned it off; when
/// no user command is forwarded, `stack_with_default` is set so agy keeps its
/// built-in status bar while godel silently reads stdin.
pub fn settings(program: &str, theirs: Option<&Value>) -> Value {
    let mut settings = theirs
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut line = settings
        .get(STATUS_LINE)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let on = line.get("enabled").and_then(Value::as_bool) != Some(false);
    let then = line
        .get("command")
        .and_then(Value::as_str)
        .filter(|_| on)
        .map(str::to_owned);
    line.insert("type".to_owned(), json!("command"));
    line.insert(
        "command".to_owned(),
        json!(line_by_id(program, AGENT, then.as_deref())),
    );
    line.insert("enabled".to_owned(), json!(true));
    if then.is_none() {
        line.insert("stack_with_default".to_owned(), json!(true));
    }
    settings.insert(STATUS_LINE.to_owned(), Value::Object(line));
    Value::Object(settings)
}

/// The settings flag and its value for [`settings`].
pub fn settings_args(program: &str, theirs: Option<&Value>) -> [String; 2] {
    [SETTINGS.to_owned(), settings(program, theirs).to_string()]
}
