//! A session's identity: the agent that runs in it and the id that agent
//! gave the conversation, as the agent itself reports them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 1 to [`MAX_WORD`] printable ASCII characters, none of them white space.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Word(String);

/// The most characters a word has.
const MAX_WORD: usize = 128;

impl Word {
    fn new(text: &str) -> Option<Word> {
        let fits =
            (1..=MAX_WORD).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic());
        fits.then(|| Word(text.to_owned()))
    }
}

/// What names a session to the agent in it: the pair of the agent's name
/// and the id of its conversation. A pair belongs to at most one session.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "Pair", into = "Pair")]
pub struct Identity {
    agent: Word,
    id: Word,
}

impl Identity {
    /// The identity of `agent` and `id`, or none if either is empty, longer
    /// than 128 characters, or holds anything but printable ASCII without
    /// white space.
    pub fn new(agent: &str, id: &str) -> Option<Identity> {
        Some(Identity {
            agent: Word::new(agent)?,
            id: Word::new(id)?,
        })
    }

    /// The agent's name.
    pub fn agent(&self) -> &str {
        &self.agent.0
    }

    /// The id of the agent's conversation.
    pub fn id(&self) -> &str {
        &self.id.0
    }
}

/// An identity as the wire carries it: `{"agent": …, "id": …}`.
#[derive(Serialize, Deserialize)]
struct Pair {
    agent: String,
    id: String,
}

/// An object of two words, inline where it is used.
impl JsonSchema for Identity {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Identity".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let word = serde_json::json!({
            "type": "string",
            "minLength": 1,
            "maxLength": MAX_WORD,
            "pattern": "^[!-~]+$",
        });
        schemars::json_schema!({
            "type": "object",
            "properties": {"agent": word, "id": word},
            "required": ["agent", "id"],
        })
    }
}

impl TryFrom<Pair> for Identity {
    type Error = String;

    fn try_from(pair: Pair) -> Result<Identity, String> {
        Identity::new(&pair.agent, &pair.id).ok_or_else(|| {
            format!(
                "an identity is an agent and an id, each 1 to {MAX_WORD} printable characters without white space"
            )
        })
    }
}

impl From<Identity> for Pair {
    fn from(identity: Identity) -> Pair {
        Pair {
            agent: identity.agent.0,
            id: identity.id.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_printable_ascii_without_white_space() {
        assert!(Identity::new("claude", "3f2a-9c").is_some());
        assert!(Identity::new("pi", &"x".repeat(128)).is_some());
        for bad in [
            "",
            "a b",
            "a\tb",
            "a\nb",
            "\u{e9}",
            "a\u{7f}",
            &"x".repeat(129),
        ] {
            assert!(Identity::new(bad, "id").is_none(), "{bad:?} is an agent");
            assert!(Identity::new("agent", bad).is_none(), "{bad:?} is an id");
        }
    }
}
