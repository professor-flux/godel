//! The harness settings a session starts with.

use serde_json::{Map, Value, json};

use crate::{EVENTS, Session};

/// How long a hook may run, in seconds; the bridge's own deadline is shorter.
const HOOK_TIMEOUT: u64 = 5;

/// The variable and value that turn the harness's own memory off.
pub const AUTO_MEMORY_OFF: (&str, &str) = ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");

/// The settings that have the harness run `program` at every moment, as
/// `session`. Each command sets `GODEL_PATH` itself, so it acts as the session
/// wherever the settings go, whatever environment runs it.
pub fn settings(program: &str, session: &Session) -> Value {
    // The shell reads a word as an assignment only while its name and `=`
    // are unquoted, so only the value is quoted.
    let path = session.path().to_string();
    let runs = format!(
        "GODEL_PATH={} {}",
        shell_words::quote(&path),
        shell_words::quote(program)
    );
    let hook = json!([{"hooks": [{
        "type": "command",
        "command": format!("{runs} bridge hook"),
        "timeout": HOOK_TIMEOUT,
    }]}]);
    let hooks: Map<String, Value> = EVENTS
        .iter()
        .map(|event| ((*event).to_owned(), hook.clone()))
        .collect();
    json!({
        "hooks": hooks,
        "statusLine": {"type": "command", "command": format!("{runs} bridge line")},
    })
}
