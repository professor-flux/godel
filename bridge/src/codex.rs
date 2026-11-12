//! Codex CLI through the bridge: the hooks it is started with, its moments, its
//! conversation and resume, what the hook prints for it, and its usage.

use serde_json::Value;

use crate::{Conversation, Moment, Usage};

/// The hook events `godel bridge codex` has Codex run the hook at, each read by
/// [`moment`].
pub const EVENTS: [&str; 7] = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "Stop",
    "Interrupt",
    "SessionEnd",
];

/// What the hook and the line are told they run for, after their verb.
pub const AGENT: &str = "codex";

/// How long a hook may run, in seconds: the most Codex allows a session's end
/// and an interrupt, so it warns of no clamp; the bridge's own deadline is
/// shorter.
const HOOK_TIMEOUT: u64 = 3;

/// How many of a rollout's last bytes are read for its usage; Codex records it
/// after every model request.
pub const TAIL: u64 = 1 << 20;

/// The `-c` overrides that have Codex run `program` at every moment. The
/// commands carry no session: each is the same in every session, so the user
/// trusts them once in Codex's `/hooks`, which keys its trust to a hook's
/// text. The hook reads the session from `GODEL_PATH`, which Codex passes on.
pub fn config(program: &str) -> Vec<String> {
    let runs = shell_words::quote(program);
    let handler = |verb: &str| {
        let command = format!("{runs} bridge {verb} {AGENT}");
        let command = serde_json::to_string(&command).unwrap_or_default();
        format!("{{type=\"command\",command={command},timeout={HOOK_TIMEOUT}}}")
    };
    EVENTS
        .iter()
        .map(|event| {
            // A turn's end, or its interrupt, carries the usage.
            let handlers = if matches!(*event, "Stop" | "Interrupt") {
                format!("{},{}", handler("hook"), handler("line"))
            } else {
                handler("hook")
            };
            format!("hooks.{event}=[{{hooks=[{handlers}]}}]")
        })
        .collect()
}

/// The moment in a Codex hook's input: as Claude Code's, whose names Codex
/// shares, and an interrupted turn as one that ended.
pub fn moment(event: &Value) -> Option<Moment> {
    if event.get("agent_id").is_some() {
        return None;
    }
    match event.get("hook_event_name").and_then(Value::as_str)? {
        "Interrupt" => Some(Moment::Stopped),
        _ => Moment::read(event),
    }
}

/// The conversation a Codex hook's input names: its session id, a UUID, and
/// its rollout file, which Codex names only once it has written one.
pub fn conversation(event: &Value) -> Option<Conversation> {
    Conversation::read(event)
}

/// Whether a line of a Codex rollout is a message: a `message` item of the
/// user's or the assistant's.
pub fn is_message(line: &str) -> bool {
    let Ok(record) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    record.get("type").and_then(Value::as_str) == Some("response_item")
        && record.pointer("/payload/type").and_then(Value::as_str) == Some("message")
        && matches!(
            record.pointer("/payload/role").and_then(Value::as_str),
            Some("user" | "assistant")
        )
}

/// The arguments that resume `conversation` in Codex, `resume <id>` first,
/// unless `args` begin with a word of their own: a subcommand, such as `resume`
/// or `exec`, which names its own run, or a prompt.
pub fn resumes(args: &[String], conversation: Option<&Conversation>) -> Vec<String> {
    let own = args.first().is_some_and(|first| !first.starts_with('-'));
    match conversation {
        Some(Conversation::Claude { id, .. }) if !own => vec!["resume".to_owned(), id.clone()],
        _ => Vec::new(),
    }
}

/// The usage in a rollout's last records: the last `token_count` event's
/// share of the context window, and the plan limits by their window; none
/// where no `token_count` is among them, so a known usage is not blanked.
pub fn usage(tail: &str) -> Option<Usage> {
    let last = tail
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|record| {
            record.pointer("/payload/type").and_then(Value::as_str) == Some("token_count")
        });
    let record = last?;
    let number = |pointer: &str| record.pointer(pointer).and_then(Value::as_f64);
    let context_pct = match (
        number("/payload/info/last_token_usage/total_tokens"),
        number("/payload/info/model_context_window"),
    ) {
        (Some(used), Some(window)) if window > 0.0 => Some((used * 100.0 / window).round()),
        _ => None,
    };
    let limit = |minutes: f64| {
        ["primary", "secondary"].iter().find_map(|name| {
            let window = number(&format!("/payload/rate_limits/{name}/window_minutes"))?;
            (window == minutes)
                .then(|| number(&format!("/payload/rate_limits/{name}/used_percent")))
                .flatten()
        })
    };
    Some(Usage {
        cost_usd: None,
        context_pct,
        limit_5h: limit(300.0),
        limit_week: limit(10_080.0),
    })
}
