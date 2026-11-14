//! The conversation a session runs, kept so a reopened session resumes it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The flags by which Claude Code's arguments name a conversation of their own.
const CLAUDE_NAMED: [&str; 8] = [
    "--resume",
    "-r",
    "--continue",
    "-c",
    "--session-id",
    "--from-pr",
    "--teleport",
    "--cloud",
];

/// The flag by which Claude Code's arguments fork the conversation resumed.
const CLAUDE_FORKS: &str = "--fork-session";

/// The flags by which opencode's arguments name a conversation of their own.
const OPENCODE_NAMED: [&str; 5] = ["--session", "-s", "--continue", "-c", "--fork"];

/// How many characters follow `ses_` in an opencode session id.
const OPENCODE: usize = 24;

/// The agent's conversation: what a reopened session resumes. A session runs
/// one harness, so the shape says which flags resume it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Conversation {
    /// Claude Code's or pi's, which share its shape: the id it resumes by,
    /// and the file it keeps.
    Claude {
        /// The id the agent resumes it by.
        id: String,
        /// The file the agent keeps it in.
        transcript: String,
        /// Whether a resume of it was begun and has not yet started.
        #[serde(default)]
        resuming: bool,
    },
    /// opencode's: the session id it resumes by, which it keeps itself.
    Opencode {
        /// The session the agent resumes.
        session: String,
    },
}

impl Conversation {
    /// The conversation a Claude Code hook's input names; none for a
    /// subagent's.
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
        match held {
            Conversation::Claude {
                id,
                transcript,
                resuming,
            } => (!resuming)
                .then(|| Conversation::checked(id, transcript, false))
                .flatten(),
            Conversation::Opencode { session } => Conversation::opencode(session),
        }
    }

    /// The conversation marked as being resumed, which its start, a moment,
    /// keeps again. opencode has no mark: it creates a session it was given an
    /// unknown id for, so there is no refusal to guard against.
    pub fn begun(&self) -> Option<Conversation> {
        match self {
            Conversation::Claude { .. } => Some(Conversation::Claude {
                id: self.id().to_owned(),
                transcript: self.transcript().to_owned(),
                resuming: true,
            }),
            Conversation::Opencode { .. } => None,
        }
    }

    /// The id the conversation is resumed by.
    pub fn id(&self) -> &str {
        match self {
            Conversation::Claude { id, .. } => id,
            Conversation::Opencode { session } => session,
        }
    }

    /// The file Claude Code keeps it in; none for opencode's, which it keeps
    /// itself.
    pub fn transcript(&self) -> &str {
        match self {
            Conversation::Claude { transcript, .. } => transcript,
            _ => "",
        }
    }

    /// Only Claude Code's and pi's own shape of id, a UUID, which is never read as a
    /// flag, a name or a search.
    pub(crate) fn checked(id: String, transcript: String, resuming: bool) -> Option<Conversation> {
        let groups: Vec<&str> = id.split('-').collect();
        let id_ok = groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
            && groups
                .iter()
                .all(|g| g.chars().all(|c| c.is_ascii_hexdigit()));
        (id_ok && !transcript.is_empty()).then_some(Conversation::Claude {
            id,
            transcript,
            resuming,
        })
    }

    /// Only opencode's own shape of id, `ses_` and 24 alphanumerics, so a value
    /// in a session's reach is never read as a flag.
    fn opencode(session: String) -> Option<Conversation> {
        let rest = session.strip_prefix("ses_")?;
        (rest.len() == OPENCODE && rest.chars().all(|c| c.is_ascii_alphanumeric()))
            .then_some(Conversation::Opencode { session })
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
    match conversation {
        Some(Conversation::Claude { id, .. }) if !named(args, &CLAUDE_NAMED) => {
            vec!["--resume".to_owned(), id.clone()]
        }
        Some(Conversation::Opencode { session }) if !named(args, &OPENCODE_NAMED) => {
            vec!["--session".to_owned(), session.clone()]
        }
        _ => Vec::new(),
    }
}

/// Whether `args` name a Claude Code conversation of their own, which the
/// bridge leaves alone: it neither picks nor registers an id for that run.
pub fn names_claude(args: &[String]) -> bool {
    named(args, &CLAUDE_NAMED)
}

/// Whether `args` have Claude Code fork the conversation it resumes, so it
/// runs under a new id of its own drawing.
pub fn forks_claude(args: &[String]) -> bool {
    named(args, &[CLAUDE_FORKS])
}

/// Whether `args` name an opencode conversation of their own, which the bridge
/// leaves alone: it owns no id for that run, so it publishes nothing.
pub fn names_opencode(args: &[String]) -> bool {
    named(args, &OPENCODE_NAMED)
}

/// Whether `args` hold one of `flags`, alone or with its value after `=`.
pub(crate) fn named(args: &[String], flags: &[&str]) -> bool {
    args.iter().any(|arg| {
        flags
            .iter()
            .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
    })
}
