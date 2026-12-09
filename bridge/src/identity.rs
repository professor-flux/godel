//! The ids an agent carries: which agent a call or hook comes from, by the
//! agent's own session id, and the godel session those ids name. Pure: the
//! caller reads the environment and asks workspaces whose each id is.

use serde_json::Value;
use wire::Path;

/// The agents godel knows, as its commands and hooks name them.
pub const CLAUDE: &str = "claude";
/// See [`CLAUDE`].
pub const PI: &str = "pi";
/// See [`CLAUDE`].
pub const OPENCODE: &str = "opencode";
/// See [`CLAUDE`].
pub const CODEX: &str = "codex";
/// See [`CLAUDE`]: agy, the Antigravity CLI.
pub const AGY: &str = "agy";

/// Each variable an agent's session id is passed in, and the agent it names.
pub const VARS: [(&str, &str); 5] = [
    ("CLAUDE_CODE_SESSION_ID", CLAUDE),
    ("PI_SESSION_ID", PI),
    ("OPENCODE_SESSION_ID", OPENCODE),
    ("CODEX_SESSION_ID", CODEX),
    ("ANTIGRAVITY_CONVERSATION_ID", AGY),
];

/// An id that is not empty or blank.
fn id(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| text.to_owned())
}

/// The `(agent, id)` pairs `vars` carry; an empty or blank value is no id.
pub fn carried(vars: &[(String, String)]) -> Vec<(String, String)> {
    VARS.iter()
        .filter_map(|(name, agent)| {
            let (_, value) = vars.iter().find(|(key, _)| key == name)?;
            Some(((*agent).to_owned(), id(value)?))
        })
        .collect()
}

/// The `(agent, id)` a hook's input carries for `agent`: Claude Code's and
/// Codex's `session_id`, none from a subagent's event; pi's and opencode's
/// `session`, which godel's own extension and plugin send; agy's
/// `conversationId` in a hook, none from a subagent's, and in a status line
/// its `conversation_id`, else `session_id`.
pub fn hooked(agent: &str, input: &Value) -> Option<(String, String)> {
    let key = match agent {
        AGY => {
            let field = |key: &str| input.get(key).and_then(Value::as_str);
            let own = field("conversationId");
            if field("rootConversationId").is_some_and(|root| own != Some(root)) {
                return None;
            }
            let found = id(own.or(field("conversation_id")).or(field("session_id"))?)?;
            return Some((agent.to_owned(), found));
        }
        CLAUDE | CODEX => {
            if input.get("agent_id").is_some() {
                return None;
            }
            "session_id"
        }
        PI | OPENCODE => "session",
        _ => return None,
    };
    let found = id(input.get(key)?.as_str()?)?;
    Some((agent.to_owned(), found))
}

/// What a hook's event does to the godel session the agent's id names: the
/// agent leaves one conversation for another in the same place, and the
/// session goes on as the new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handover {
    /// The conversation ends for another in its place: Claude Code's end at
    /// a `clear` or a `resume`. The session hands its id over.
    Hands,
    /// A conversation starts in place of another: Claude Code's and Codex's
    /// start from a `clear` or a `resume`. The one session
    /// handing over an id of the agent's in `folder` takes its id.
    Takes {
        /// Where the conversation runs.
        folder: String,
    },
    /// pi's start from a `new`, which says the id its previous conversation
    /// held, and agy's first moment, which says the token its launcher had the
    /// session own, as agy draws a conversation's id itself: the session that
    /// id names takes the new one in its place, and the old names nothing.
    Renames {
        /// The id the session was under.
        from: String,
    },
}

/// What `input`, a hook's of `agent`, hands over or takes; none for another
/// event, a subagent's, a compact, which keeps its id, or a fork, which may
/// leave its parent running. Codex ends every session for the reason
/// `other`, so no end of its hands over.
pub fn handover(agent: &str, input: &Value) -> Option<Handover> {
    if input.get("agent_id").is_some() {
        return None;
    }
    let field = |key: &str| input.get(key).and_then(Value::as_str);
    let takes = || {
        Some(Handover::Takes {
            folder: field("cwd")?.to_owned(),
        })
    };
    let anew = |label: Option<&str>| matches!(label, Some("clear" | "resume"));
    match agent {
        CLAUDE | CODEX => match field("hook_event_name")? {
            "SessionEnd" if agent == CLAUDE && anew(field("reason")) => Some(Handover::Hands),
            "SessionStart" if anew(field("source")) => takes(),
            _ => None,
        },
        AGY if field("hookEventName").is_some()
            && field("rootConversationId")
                .is_none_or(|root| field("conversationId") == Some(root)) =>
        {
            let from = id(field("handed")?)?;
            (field("conversationId") != Some(from.as_str())).then_some(Handover::Renames { from })
        }
        PI if field("event") == Some("session_start") && field("reason") == Some("new") => {
            let from = id(field("handed")?)?;
            (field("session") != Some(from.as_str())).then_some(Handover::Renames { from })
        }
        _ => None,
    }
}

/// The session the ids an agent carries name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// Every id godel knows names this session.
    Session(Path),
    /// Ids were carried and none is godel's, with the message that says so.
    /// The caller may still fall back to a path it was given.
    Unowned(String),
    /// Ids godel knows name different sessions, with the message that says so.
    Refused(String),
    /// No id was carried: a plain process, acting as the root.
    Root,
}

/// The session `found` names: each carried pair with the session godel keeps
/// it under, if any.
pub fn resolve(found: &[((String, String), Option<Path>)]) -> Resolved {
    let Some(((agent, first), _)) = found.first() else {
        return Resolved::Root;
    };
    let mut known = found
        .iter()
        .filter_map(|(pair, session)| Some((pair, session.as_ref()?)));
    let Some((first_pair, session)) = known.next() else {
        return Resolved::Unowned(format!(
            "{agent} session {first} is not a godel session; run it from a godel pane"
        ));
    };
    if let Some((other, elsewhere)) = known.find(|(_, other)| *other != session) {
        return Resolved::Refused(format!(
            "{} session {} is {elsewhere}, but {} session {} is {session}",
            other.0, other.1, first_pair.0, first_pair.1
        ));
    }
    Resolved::Session(session.clone())
}
