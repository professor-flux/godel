//! The moments the harness reports.

use serde_json::Value;

/// The hook events the bridge listens to, each read by [`Moment::read`].
pub const EVENTS: [&str; 8] = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "SessionEnd",
];

/// One moment of the session's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moment {
    /// The session started, resumed, cleared or forked.
    Started,
    /// The conversation was compacted, which can fall mid-turn.
    Compacted,
    /// The user sent a message.
    Prompted,
    /// A tool's permission was asked for.
    Asked {
        /// The tool.
        tool: String,
    },
    /// A tool finished, or failed.
    Ran,
    /// The turn ended.
    Stopped,
    /// The turn ended in an API error.
    Stumbled,
    /// The session ended.
    Ended,
}

impl Moment {
    /// The moment in a hook's input; none for another event, or for a
    /// subagent's, so background work never moves the session's status.
    pub fn read(event: &Value) -> Option<Moment> {
        if event.get("agent_id").is_some() {
            return None;
        }
        let field = |key: &str| event.get(key).and_then(Value::as_str);
        Some(match field("hook_event_name")? {
            "SessionStart" if field("source") == Some("compact") => Moment::Compacted,
            "SessionStart" => Moment::Started,
            "UserPromptSubmit" => Moment::Prompted,
            "PermissionRequest" => Moment::Asked {
                tool: field("tool_name")?.to_owned(),
            },
            "PostToolUse" | "PostToolUseFailure" => Moment::Ran,
            "Stop" => Moment::Stopped,
            "StopFailure" => Moment::Stumbled,
            "SessionEnd" => Moment::Ended,
            _ => return None,
        })
    }
}
