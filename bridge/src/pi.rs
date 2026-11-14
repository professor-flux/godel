//! pi through the bridge: its extension's text and the file that installs it,
//! the events it sends read as moments, its conversation and resume, and what
//! the hook prints for it.

use serde_json::{Map, Value, json};

use crate::conversation::named;
use crate::{Conversation, Moment};

/// The extension `godel install pi` writes, before its program is filled in.
const EXTENSION: &str = include_str!("pi.js");

/// What stands for the program in the extension's text, quoted as one JS
/// string.
pub const PROGRAM_MARK: &str = "\"@GODEL_PROGRAM@\"";

/// The first line of the file `godel install pi` writes: how godel knows the
/// file is its own, to replace or to remove.
const MARKER: &str =
    "// godel: written by `godel install pi`; `godel install pi --remove` deletes it";

/// The events the extension sends, each read by [`moment`].
pub const EVENTS: [&str; 7] = [
    "session_start",
    "session_compact",
    "before_agent_start",
    "ui_prompt_start",
    "tool_execution_end",
    "agent_settled",
    "session_shutdown",
];

/// The flags by which pi's arguments name a conversation of their own.
const NAMED: [&str; 8] = [
    "--session",
    "--session-id",
    "--continue",
    "-c",
    "--resume",
    "-r",
    "--fork",
    "--no-session",
];

/// The extension's text, running `program` for every moment.
pub fn extension(program: &str) -> String {
    let quoted = serde_json::to_string(program).unwrap_or_else(|_| "\"godel\"".to_owned());
    EXTENSION.replacen(PROGRAM_MARK, &quoted, 1)
}

/// The text of the file `godel install pi` writes, for the global extensions
/// folder: the marker line, then the extension running `program`.
pub fn installed(program: &str) -> String {
    format!("{MARKER}\n{}", extension(program))
}

/// Whether `text` is a file `godel install pi` wrote, by its first line.
pub fn is_installed(text: &str) -> bool {
    text.lines().next() == Some(MARKER)
}

/// Whether pi's arguments name a conversation of their own.
pub fn names_pi(args: &[String]) -> bool {
    named(args, &NAMED)
}

/// Whether a hook's input came from the pi extension.
pub fn is_pi(event: &Value) -> bool {
    event.get("agent").and_then(Value::as_str) == Some(crate::identity::PI)
}

/// The moment the pi extension sent; none for another event or agent.
pub fn moment(event: &Value) -> Option<Moment> {
    if !is_pi(event) {
        return None;
    }
    let field = |key: &str| event.get(key).and_then(Value::as_str);
    Some(match field("event")? {
        "session_start" => Moment::Started,
        "session_compact" => Moment::Compacted,
        "before_agent_start" => Moment::Prompted,
        "ui_prompt_start" => Moment::Asked {
            tool: field("title")
                .or(field("kind"))
                .unwrap_or("a dialog")
                .to_owned(),
        },
        "tool_execution_end" => Moment::Ran,
        "agent_settled" if event.get("failed").and_then(Value::as_bool) == Some(true) => {
            Moment::Stumbled
        }
        "agent_settled" => Moment::Stopped,
        // Any other shutdown is followed by the next session's start.
        "session_shutdown" if field("reason") == Some("quit") => Moment::Ended,
        _ => return None,
    })
}

/// The conversation the pi extension names: pi's session id and file. The
/// file is resumed by its path, so only an absolute one, which is never read
/// as a flag, is kept.
pub fn conversation(event: &Value) -> Option<Conversation> {
    if !is_pi(event) {
        return None;
    }
    let field = |key: &str| Some(event.get(key)?.as_str()?.to_owned());
    let file = field("session_file").filter(|file| file.starts_with('/'))?;
    Conversation::checked(field("session_id")?, file, false)
}

/// Whether a line of a pi session file is a message: a `message` record of
/// the user's or the assistant's.
pub fn is_message(line: &str) -> bool {
    let Ok(record) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    record.get("type").and_then(Value::as_str) == Some("message")
        && matches!(
            record.pointer("/message/role").and_then(Value::as_str),
            Some("user" | "assistant")
        )
}

/// The arguments that resume `conversation` in pi, by its file, which names
/// exactly the session checked to hold a message, unless `args` name one
/// already.
pub fn resumes(args: &[String], conversation: Option<&Conversation>) -> Vec<String> {
    match conversation {
        Some(Conversation::Claude { transcript, .. }) if !names_pi(args) => {
            vec!["--session".to_owned(), transcript.clone()]
        }
        _ => Vec::new(),
    }
}

/// What the hook prints for pi: one object holding what the model is told and
/// the title the session takes, or nothing where it has neither.
pub fn answer(told: Option<String>, title: Option<String>) -> Option<String> {
    let mut output = Map::new();
    if let Some(told) = told {
        output.insert("told".into(), json!(told));
    }
    if let Some(title) = title {
        output.insert("title".into(), json!(title));
    }
    (!output.is_empty()).then(|| Value::Object(output).to_string())
}
