//! The conversation a session runs, kept so a reopened session resumes it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The flags by which the agent's arguments name a conversation of their own.
const NAMED: [&str; 8] = [
    "--resume",
    "-r",
    "--continue",
    "-c",
    "--session-id",
    "--from-pr",
    "--teleport",
    "--cloud",
];

/// The agent's conversation: the id it resumes by, and the file it keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Conversation {
    /// The id the agent resumes it by.
    pub id: String,
    /// The file the agent keeps it in.
    pub transcript: String,
    /// Whether a resume of it was begun and has not yet started.
    #[serde(default)]
    pub resuming: bool,
}

impl Conversation {
    /// The conversation a hook's input names; none for a subagent's.
    pub fn read(event: &Value) -> Option<Conversation> {
        if event.get("agent_id").is_some() {
            return None;
        }
        let field = |key: &str| Some(event.get(key)?.as_str()?.to_owned());
        Conversation::checked(field("session_id")?, field("transcript_path")?, false)
    }

    /// The conversation a kept value holds, to resume: none where its shape is
    /// unknown, and none where a resume of it was begun and never started, so
    /// a conversation the agent refuses is not tried again.
    pub fn held(value: &Value) -> Option<Conversation> {
        let held: Conversation = serde_json::from_value(value.clone()).ok()?;
        let held = Conversation::checked(held.id, held.transcript, held.resuming)?;
        (!held.resuming).then_some(held)
    }

    /// The conversation marked as being resumed, which its start, a moment,
    /// keeps again.
    pub fn begun(&self) -> Conversation {
        Conversation {
            resuming: true,
            ..self.clone()
        }
    }

    /// Only the harness's own shape of id, a UUID, which is never read as a
    /// flag, a name or a search.
    pub(crate) fn checked(id: String, transcript: String, resuming: bool) -> Option<Conversation> {
        let groups: Vec<&str> = id.split('-').collect();
        let id_ok = groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
            && groups
                .iter()
                .all(|g| g.chars().all(|c| c.is_ascii_hexdigit()));
        (id_ok && !transcript.is_empty()).then_some(Conversation {
            id,
            transcript,
            resuming,
        })
    }
}

/// Whether a line of a transcript is a message, which a transcript must hold
/// for the agent to resume it.
pub fn is_message(line: &str) -> bool {
    let Ok(record) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    matches!(
        record.get("type").and_then(Value::as_str),
        Some("user" | "assistant")
    )
}

/// The arguments that resume `conversation`, unless `args` name one already.
pub fn resumes(args: &[String], conversation: Option<&Conversation>) -> Vec<String> {
    let names = |arg: &String| {
        NAMED
            .iter()
            .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
    };
    match conversation {
        Some(conversation) if !args.iter().any(names) => {
            vec!["--resume".to_owned(), conversation.id.clone()]
        }
        _ => Vec::new(),
    }
}
