//! The harness settings a session starts with.

use serde_json::{Map, Value, json};

use crate::EVENTS;

/// How long a hook may run, in seconds; the bridge's own deadline is shorter.
const HOOK_TIMEOUT: u64 = 5;

/// The variable and value that turn the harness's own memory off.
pub const AUTO_MEMORY_OFF: (&str, &str) = ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");

/// The settings that have the harness run `program` at every moment.
pub fn settings(program: &str) -> Value {
    let program = shell_words::quote(program);
    let hook = json!([{"hooks": [{
        "type": "command",
        "command": format!("{program} bridge hook"),
        "timeout": HOOK_TIMEOUT,
    }]}]);
    let hooks: Map<String, Value> = EVENTS
        .iter()
        .map(|event| ((*event).to_owned(), hook.clone()))
        .collect();
    json!({
        "hooks": hooks,
        "statusLine": {"type": "command", "command": format!("{program} bridge line")},
    })
}
