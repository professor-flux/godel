//! opencode through the bridge: the events its TUI plugin forwards, read as the
//! moments the core knows, and only for the session the driver named.

use serde_json::{Map, Value, json};

use crate::{Conversation, Moment};

/// The plugin `godel bridge opencode` writes and loads, before its program is
/// filled in.
const PLUGIN: &str = include_str!("opencode.js");

/// What stands for the program in the plugin's text, quoted as one JS string.
pub const PROGRAM_MARK: &str = "\"@GODEL_PROGRAM@\"";

/// The events the plugin forwards, each read by [`moment`].
pub const EVENTS: [&str; 8] = [
    "session_started",
    "prompt",
    "permission_asked",
    "tool_end",
    "turn_end",
    "turn_failed",
    "compacted",
    "session_end",
];

/// Whether a hook's input came from the opencode plugin.
pub fn is_opencode(event: &Value) -> bool {
    event.get("agent").and_then(Value::as_str) == Some("opencode")
}

/// The moment the plugin sent, for the session `owned`; none for another
/// session's event, a child session's, or another agent's, so another TUI or a
/// subagent never moves this session's status.
pub fn moment(event: &Value, owned: &str) -> Option<Moment> {
    if !is_opencode(event) {
        return None;
    }
    let field = |key: &str| event.get(key).and_then(Value::as_str);
    if field("session") != Some(owned) {
        return None;
    }
    if event.get("parent").is_some_and(|parent| !parent.is_null()) {
        return None;
    }
    Some(match field("event")? {
        "session_started" => Moment::Started,
        "prompt" => Moment::Prompted,
        "permission_asked" => Moment::Asked {
            tool: field("tool").unwrap_or("a tool").to_owned(),
        },
        "tool_end" => Moment::Ran,
        "turn_end" => Moment::Stopped,
        "turn_failed" => Moment::Stumbled,
        "compacted" => Moment::Compacted,
        "session_end" => Moment::Ended,
        _ => return None,
    })
}

/// The conversation the plugin's event names: opencode's session, kept so a
/// reopened session resumes it. None for a child session's event, or an id that
/// is not opencode's shape.
pub fn conversation(event: &Value) -> Option<Conversation> {
    if !is_opencode(event) {
        return None;
    }
    if event.get("parent").is_some_and(|parent| !parent.is_null()) {
        return None;
    }
    let session = event.get("session")?.as_str()?;
    Conversation::held(&json!({ "session": session }))
}

/// The plugin's text, running `program` for every moment: the program is filled
/// in as one JS string, so a path with a quote or a backslash stays one word.
pub fn plugin(program: &str) -> String {
    let quoted = serde_json::to_string(program).unwrap_or_else(|_| "\"godel\"".to_owned());
    PLUGIN.replacen(PROGRAM_MARK, &quoted, 1)
}

/// The plugin's directory name, which follows its text, so two builds or two
/// programs never share one.
pub fn file_name(text: &str) -> String {
    // FNV-1a, which stays the same from one build of Rust to the next.
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("opencode-{hash:016x}")
}

/// What the hook prints for opencode: one object holding what the model is told
/// and the title the session takes, or nothing where it has neither.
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
