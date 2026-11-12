//! Codex through the bridge: the hooks it starts with, its moments, its
//! conversation, its resume, its rollout's messages and its usage.

use bridge::{Conversation, Moment, Usage, codex};
use serde_json::{Value, json};

const C1: &str = "019a1d01-6441-75d3-9f12-ccece89962c3";

fn hook(event: &str) -> Value {
    json!({"hook_event_name": event, "session_id": C1, "cwd": "/w", "model": "gpt"})
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn every_codex_event_gives_its_moment() {
    let mut compact = hook("SessionStart");
    compact["source"] = json!("compact");
    let mut asked = hook("PermissionRequest");
    asked["tool_name"] = json!("Bash");
    let cases = [
        (hook("SessionStart"), Some(Moment::Started)),
        (compact, Some(Moment::Compacted)),
        (hook("UserPromptSubmit"), Some(Moment::Prompted)),
        (
            asked,
            Some(Moment::Asked {
                tool: "Bash".into(),
            }),
        ),
        (hook("PostToolUse"), Some(Moment::Ran)),
        (hook("Stop"), Some(Moment::Stopped)),
        (hook("Interrupt"), Some(Moment::Stopped)),
        (hook("SessionEnd"), Some(Moment::Ended)),
        (hook("PreModelRequest"), None),
    ];
    for (input, moment) in cases {
        assert_eq!(codex::moment(&input), moment, "{input}");
    }
}

#[test]
fn a_subagents_moment_moves_nothing() {
    let mut input = hook("Interrupt");
    input["agent_id"] = json!("a1");
    assert_eq!(codex::moment(&input), None);
}

#[test]
fn every_event_the_hooks_name_is_read() {
    for event in codex::EVENTS {
        let mut input = hook(event);
        input["tool_name"] = json!("Bash");
        assert!(codex::moment(&input).is_some(), "{event}");
    }
}

#[test]
fn the_hooks_run_this_godel_the_same_in_every_session() {
    let config = codex::config("/bin/my godel");
    assert_eq!(config.len(), codex::EVENTS.len());
    for (line, event) in config.iter().zip(codex::EVENTS) {
        assert!(
            line.starts_with(&format!("hooks.{event}=[{{hooks=[")),
            "{line}"
        );
        assert!(
            line.contains(r#"command="'/bin/my godel' bridge hook codex""#),
            "{line}"
        );
        assert!(!line.contains("GODEL_PATH"), "{line}");
        // The most Codex allows a session's end, so it warns of no clamp.
        assert!(line.contains("timeout=3}"), "{line}");
        let carries_usage = line.contains(r#"command="'/bin/my godel' bridge line codex""#);
        assert_eq!(
            carries_usage,
            matches!(event, "Stop" | "Interrupt"),
            "{line}"
        );
    }
    // The same program gives the same text, which Codex's trust is keyed to.
    assert_eq!(config, codex::config("/bin/my godel"));
}

#[test]
fn a_program_with_a_quote_stays_one_word() {
    let config = codex::config(r#"/bin/a"b\c"#);
    // A TOML basic string escapes `"` and `\` as JSON's does.
    let (_, quoted) = config[0].split_once("command=").unwrap();
    let (quoted, _) = quoted.split_once(",timeout=").unwrap();
    let command: String = serde_json::from_str(quoted).unwrap();
    assert_eq!(
        shell_words::split(&command).unwrap(),
        [r#"/bin/a"b\c"#, "bridge", "hook", "codex"]
    );
}

#[test]
fn a_codex_conversation_is_its_session_and_rollout() {
    let mut input = hook("SessionStart");
    input["transcript_path"] = json!("/r/rollout.jsonl");
    assert_eq!(
        codex::conversation(&input),
        Some(Conversation::Claude {
            id: C1.into(),
            transcript: "/r/rollout.jsonl".into(),
            resuming: false,
        })
    );
    // Before Codex writes its rollout it names none.
    input["transcript_path"] = Value::Null;
    assert_eq!(codex::conversation(&input), None);
}

#[test]
fn a_rollout_message_is_the_users_or_the_assistants() {
    let item = |role: &str| {
        json!({"type": "response_item", "payload": {"type": "message", "role": role}}).to_string()
    };
    assert!(codex::is_message(&item("user")));
    assert!(codex::is_message(&item("assistant")));
    assert!(!codex::is_message(&item("developer")));
    assert!(!codex::is_message(
        r#"{"type":"session_meta","payload":{}}"#
    ));
    // A Claude Code transcript's message is none of Codex's.
    assert!(!codex::is_message(r#"{"type":"user","message":{}}"#));
    assert!(!codex::is_message("not json"));
}

#[test]
fn a_kept_conversation_resumes_unless_the_args_name_their_own() {
    let kept = Conversation::Claude {
        id: C1.into(),
        transcript: "/r/rollout.jsonl".into(),
        resuming: false,
    };
    assert_eq!(codex::resumes(&[], Some(&kept)), ["resume", C1]);
    assert_eq!(
        codex::resumes(&words(&["-m", "o3"]), Some(&kept)),
        ["resume", C1]
    );
    for own in [
        &["resume", "--last"][..],
        &["exec", "hi"],
        &["fork"],
        &["a prompt"],
    ] {
        assert!(
            codex::resumes(&words(own), Some(&kept)).is_empty(),
            "{own:?}"
        );
    }
    assert!(codex::resumes(&[], None).is_empty());
    let opencode = Conversation::held(&json!({"session": "ses_0123456789abcdefABCDEFGH"}));
    assert!(codex::resumes(&[], opencode.as_ref()).is_empty());
}

fn token_count(used: u64, window: u64, limits: Value) -> String {
    json!({"type": "event_msg", "payload": {"type": "token_count",
        "info": {"last_token_usage": {"total_tokens": used}, "model_context_window": window},
        "rate_limits": limits}})
    .to_string()
}

#[test]
fn the_last_token_count_gives_the_usage() {
    let limits = json!({
        "primary": {"used_percent": 21.0, "window_minutes": 300},
        "secondary": {"used_percent": 3.0, "window_minutes": 10080},
    });
    let tail = [
        token_count(1_000, 100_000, json!({})),
        r#"{"type":"response_item","payload":{"type":"message","role":"assistant"}}"#.to_owned(),
        token_count(47_500, 475_000, limits),
        "half a li".to_owned(),
    ]
    .join("\n");
    assert_eq!(
        codex::usage(&tail),
        Some(Usage {
            cost_usd: None,
            context_pct: Some(10.0),
            limit_5h: Some(21.0),
            limit_week: Some(3.0),
        })
    );
}

#[test]
fn limits_are_read_by_their_window_not_their_place() {
    let limits = json!({
        "primary": {"used_percent": 3.0, "window_minutes": 10080},
        "secondary": {"used_percent": 21.0, "window_minutes": 300},
    });
    let usage = codex::usage(&token_count(0, 0, limits)).unwrap();
    assert_eq!((usage.limit_5h, usage.limit_week), (Some(21.0), Some(3.0)));
    // No window to share gives no share.
    assert_eq!(usage.context_pct, None);
}

#[test]
fn a_rollout_with_no_token_count_gives_no_usage() {
    assert_eq!(codex::usage(""), None);
    assert_eq!(codex::usage("{\"type\":\"session_meta\"}\n"), None);
}
