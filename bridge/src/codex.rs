//! Codex CLI through the bridge: the hooks godel installs for it, its
//! moments, its conversation and resume, what the hook prints for it, and its
//! usage.

use serde_json::Value;

use crate::{Conversation, Moment, Usage, hook_by_id, is_hook, is_line, line_by_id};

/// The hook events godel installs its hook at in Codex, each read by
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
pub const AGENT: &str = crate::identity::CODEX;

/// How long a hook may run, in seconds: the most Codex allows a session's end
/// and an interrupt, so it warns of no clamp; the bridge's own deadline is
/// shorter.
pub const HOOK_TIMEOUT: u64 = 3;

/// How many of a rollout's last bytes are read for its usage; Codex records it
/// after every model request.
pub const TAIL: u64 = 1 << 20;

/// What Codex runs at every moment, by event: godel's hook, and at a turn's
/// end or its interrupt, which carry the usage, its line. The commands carry
/// no session: each is the same in every session, so the user trusts them
/// once in Codex's `/hooks`, which keys its trust to a hook's text. Each finds
/// its session from the id in its input.
pub fn handlers(program: &str) -> Vec<(&'static str, Vec<String>)> {
    EVENTS
        .iter()
        .map(|event| {
            let mut commands = vec![hook_by_id(program, AGENT)];
            if matches!(*event, "Stop" | "Interrupt") {
                commands.push(line_by_id(program, AGENT, None));
            }
            (*event, commands)
        })
        .collect()
}

/// Whether `command` is godel's hook or line for Codex, run by a program at
/// any absolute path: the form [`handlers`] gives, or the launch-time form
/// that finds its session by `GODEL_PATH`.
pub fn is_godels(command: &str) -> bool {
    if is_hook(command, AGENT) || is_line(command, AGENT) {
        return true;
    }
    let Ok(words) = shell_words::split(command) else {
        return false;
    };
    match words.as_slice() {
        [program, a, verb, agent] => {
            program.starts_with('/')
                && a == "bridge"
                && matches!(verb.as_str(), "hook" | "line")
                && agent == AGENT
        }
        _ => false,
    }
}

/// Codex's subcommands, and their aliases: a run that begins with one is not
/// the interactive session the bridge resumes a thread in.
const SUBCOMMANDS: [&str; 30] = [
    "agents",
    "exec",
    "e",
    "review",
    "login",
    "logout",
    "mcp",
    "plugin",
    "app-server",
    "remote-control",
    "app",
    "completion",
    "update",
    "doctor",
    "sandbox",
    "debug",
    "apply",
    "a",
    "resume",
    "queue",
    "archive",
    "delete",
    "migrate-rollouts",
    "migrate-nfs-db",
    "unarchive",
    "fork",
    "cloud",
    "exec-server",
    "features",
    "help",
];

/// Codex's top-level options that take their value as the next argument.
const WITH_VALUE: [&str; 19] = [
    "-c",
    "--config",
    "--enable",
    "--disable",
    "--remote",
    "--remote-auth-token-env",
    "-i",
    "--image",
    "-m",
    "--model",
    "--local-provider",
    "-p",
    "--profile",
    "-s",
    "--sandbox",
    "-C",
    "--cd",
    "--add-dir",
    "-a",
];

/// Whether `args` name a thread of Codex's own, or are no interactive run: a
/// `resume`, a `fork` or `--last` anywhere, or a subcommand as the first
/// word that is no option or an option's value. A prompt is none of these:
/// `codex resume <id> <prompt>` takes it. The bridge leaves such a run alone,
/// starting no thread and registering none.
pub fn names_codex(args: &[String]) -> bool {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "resume" | "fork" | "--last"))
    {
        return true;
    }
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg.starts_with('-') {
            if WITH_VALUE.contains(&arg.as_str()) {
                rest.next();
            }
            continue;
        }
        return SUBCOMMANDS.contains(&arg.as_str());
    }
    false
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
