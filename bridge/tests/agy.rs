//! agy through the bridge: the plugin godel installs for it, its moments, its
//! conversation and resume, what the hook prints for it, and its status line.

use bridge::{Conversation, Moment, Usage, agy, line_by_id};
use serde_json::{Value, json};

const A1: &str = "af409bb7-c3cc-42b2-8a2e-9cf078fd9e8a";
const TRANSCRIPT: &str =
    "/h/.gemini/antigravity-cli/brain/a1/.system_generated/logs/transcript.jsonl";

fn hook(event: &str) -> Value {
    json!({"hookEventName": event, "conversationId": A1, "cwd": "/w",
           "transcriptPath": TRANSCRIPT, "modelName": "auto"})
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn every_agy_event_gives_its_moment() {
    let invocation = |n: Value| {
        let mut input = hook("PreInvocation");
        input["invocationNum"] = n;
        input
    };
    let stop = |reason: &str| {
        let mut input = hook("Stop");
        input["terminationReason"] = json!(reason);
        input
    };
    let cases = [
        (hook("SessionStart"), Some(Moment::Started)),
        // The first call of a turn: protojson leaves a zero out.
        (hook("PreInvocation"), Some(Moment::Prompted)),
        (invocation(json!(0)), Some(Moment::Prompted)),
        (invocation(json!(1)), None),
        // protojson may write an int64 as a string.
        (invocation(json!("0")), Some(Moment::Prompted)),
        (invocation(json!("1")), None),
        (invocation(json!("first")), None),
        (invocation(json!(true)), None),
        (invocation(json!(null)), None),
        (invocation(json!(7)), None),
        (hook("PostToolUse"), Some(Moment::Ran)),
        (stop("NO_TOOL_CALL"), Some(Moment::Stopped)),
        (stop("USER_CANCELED"), Some(Moment::Stopped)),
        (stop("MAX_INVOCATIONS"), Some(Moment::Stopped)),
        (hook("Stop"), Some(Moment::Stopped)),
        (stop("ERROR"), Some(Moment::Stumbled)),
        (hook("PostInvocation"), None),
        (hook("PreToolUse"), None),
    ];
    for (input, moment) in cases {
        assert_eq!(agy::moment(&input), moment, "{input}");
    }
}

#[test]
fn a_hook_carries_the_id_its_launcher_handed() {
    let start = hook("SessionStart");
    let carried = agy::with_handed(start.clone(), Some("x1".into()));
    assert_eq!(carried["handed"], json!("x1"));
    assert_eq!(carried["conversationId"], json!(A1));
    assert_eq!(agy::with_handed(start.clone(), None), start);
    assert_eq!(agy::HANDED, "GODEL_AGY_HANDED");
    // It is no agent's id variable, so the launcher's detach keeps it.
    assert!(
        !bridge::identity::VARS
            .iter()
            .any(|(name, _)| *name == agy::HANDED)
    );
}

#[test]
fn a_subagents_moment_moves_nothing() {
    for event in agy::EVENTS {
        let mut input = hook(event);
        input["conversationId"] = json!("sub");
        input["rootConversationId"] = json!(A1);
        assert_eq!(agy::moment(&input), None, "{event}");
        assert_eq!(agy::conversation(&input), None, "{event}");
    }
    let mut own = hook("PostToolUse");
    own["rootConversationId"] = json!(A1);
    assert_eq!(agy::moment(&own), Some(Moment::Ran));
}

#[test]
fn every_event_the_hooks_name_is_read() {
    for event in agy::EVENTS {
        assert!(agy::moment(&hook(event)).is_some(), "{event}");
    }
}

#[test]
fn the_hooks_run_this_godel_by_id_for_every_event() {
    let hooks = agy::hooks("/bin/my godel");
    let named = hooks["godel"].as_object().unwrap();
    assert_eq!(named.len(), agy::EVENTS.len());
    let handler = json!({
        "type": "command",
        "command": "'/bin/my godel' bridge hook --by-id agy",
        "timeout": 5,
    });
    for event in agy::EVENTS {
        let expected = if event == "PostToolUse" {
            json!([{"matcher": "*", "hooks": [handler]}])
        } else {
            json!([handler])
        };
        assert_eq!(named[event], expected, "{event}");
    }
    assert!(!hooks.to_string().contains("GODEL_PATH"));
}

#[test]
fn the_plugin_is_known_by_its_manifest() {
    let manifest: Value = serde_json::from_str(agy::MANIFEST).unwrap();
    assert_eq!(manifest["name"], json!("godel"));
    assert!(agy::is_installed(agy::MANIFEST));
    assert!(!agy::is_installed("{\"name\": \"godel\"}"));
    assert!(!agy::is_installed("not json"));
    // Known by its name and the description's mark, whatever else an older
    // godel wrote after it.
    let older =
        r#"{"name": "godel", "description": "godel: written by `godel install agy`; once"}"#;
    assert!(agy::is_installed(older));
    let renamed = r#"{"name": "mine", "description": "godel: written by `godel install agy`"}"#;
    assert!(!agy::is_installed(renamed));
    // A hooks.json holding only godel's named hook is godel's.
    assert!(agy::is_godels_hooks(&agy::hooks_text("/old/godel")));
    assert!(agy::is_godels_hooks("{\"godel\": {}}"));
    assert!(!agy::is_godels_hooks("{\"godel\": {}, \"mine\": {}}"));
    assert!(!agy::is_godels_hooks("{\"mine\": {}}"));
    assert!(!agy::is_godels_hooks("not json"));
}

#[test]
fn an_agy_conversation_is_its_id_and_transcript() {
    assert_eq!(
        agy::conversation(&hook("SessionStart")),
        Some(Conversation::Claude {
            id: A1.into(),
            transcript: TRANSCRIPT.into(),
            resuming: false,
        })
    );
    let mut no_uuid = hook("SessionStart");
    no_uuid["conversationId"] = json!("--continue");
    assert_eq!(agy::conversation(&no_uuid), None);
    let mut relative = hook("SessionStart");
    relative["transcriptPath"] = json!("brain/a1/transcript.jsonl");
    assert_eq!(agy::conversation(&relative), None);
}

#[test]
fn an_agy_message_is_a_user_input_or_a_planner_response() {
    assert!(agy::is_message(r#"{"type":"USER_INPUT","content":"hi"}"#));
    assert!(agy::is_message(
        r#"{"type":"PLANNER_RESPONSE","tool_calls":[]}"#
    ));
    assert!(!agy::is_message(
        r#"{"type":"SYSTEM_MESSAGE","content":"x"}"#
    ));
    assert!(!agy::is_message(r#"{"type":"GENERIC","content":"x"}"#));
    assert!(!agy::is_message(r#"{"type":"user"}"#));
    assert!(!agy::is_message("not json"));
}

#[test]
fn args_that_name_a_conversation_or_a_subcommand_are_agys_own() {
    for args in [
        &["--conversation", "x"][..],
        &["--conversation=x"],
        &["-r", "x"],
        &["--resume", "x"],
        &["--continue"],
        &["-c"],
        &["plugin", "list"],
        &["conversations", "list"],
        &["mcp", "list"],
        &["help"],
    ] {
        assert!(agy::names_agy(&words(args)), "{args:?}");
    }
    for args in [
        &[][..],
        &["--model", "m"],
        &["--mode", "plan"],
        &["-i", "fix this"],
        &["--prompt-interactive", "say plugin"],
    ] {
        assert!(!agy::names_agy(&words(args)), "{args:?}");
    }
}

#[test]
fn a_kept_agy_conversation_is_resumed_by_its_id() {
    let kept = Conversation::Claude {
        id: A1.into(),
        transcript: TRANSCRIPT.into(),
        resuming: false,
    };
    assert_eq!(
        agy::resumes(&[], Some(&kept)),
        words(&["--conversation", A1])
    );
    assert!(agy::resumes(&words(&["-c"]), Some(&kept)).is_empty());
    assert!(agy::resumes(&[], None).is_empty());
}

#[test]
fn what_the_hook_prints_for_agy_is_always_one_object() {
    let told: Value = serde_json::from_str(&agy::answer(Some("You run in godel".into()))).unwrap();
    assert_eq!(
        told,
        json!({"injectSteps": [{"systemMessage": {"systemMessage": "You run in godel"}}]})
    );
    assert_eq!(agy::answer(None), "{}");
}

#[test]
fn agys_status_line_gives_its_cost_and_context() {
    let line = json!({
        "session_id": A1, "conversation_id": A1,
        "context_window": {"used_percentage": 42.5, "context_window_size": 1000},
        "cost": {"total_usd": 0.75, "subagent_usd": 0.1, "estimated": true},
        "quota": {"weekly": {"remaining_fraction": 0.5}},
    });
    assert_eq!(
        agy::usage(&line),
        Usage {
            cost_usd: Some(0.75),
            context_pct: Some(42.5),
            limit_5h: None,
            limit_week: None,
        }
    );
    assert_eq!(agy::usage(&json!({})), Usage::default());
}

#[test]
fn a_confirmation_no_longer_pending_works_again() {
    let session = bridge::Session::new(wire::Path::parse("/p/s").unwrap()).unwrap();
    let entry = |value: Value| bridge::Entry { seq: 3, value };
    let waiting = entry(json!({"state": "waiting", "waiting_on": "a tool", "worked": true}));
    let (topic, value) = bridge::answered(&session, Some(&waiting)).unwrap();
    assert_eq!(topic.to_string(), "/p/s:status");
    assert_eq!(value, json!({"state": "working", "worked": true}));
    for other in [
        json!({"state": "working", "worked": false}),
        json!({"state": "done", "report": "ok"}),
        json!({"state": "unknown"}),
    ] {
        assert_eq!(
            bridge::answered(&session, Some(&entry(other.clone()))),
            None,
            "{other}"
        );
    }
    assert_eq!(bridge::answered(&session, None), None);
}

#[test]
fn a_pending_tool_confirmation_asks() {
    assert!(agy::asks(&json!({"tool_confirmation_pending": true})));
    assert!(!agy::asks(&json!({"tool_confirmation_pending": false})));
    assert!(!agy::asks(&json!({})));
}

#[test]
fn the_launch_settings_put_godels_line_in_front_of_the_users() {
    let program = "/bin/my godel";
    // The user's other settings go too, in case `--settings` replaces
    // rather than merges.
    let theirs = json!({
        "theme": "dark",
        "statusLine": {"command": "my-line 'x'", "padding": 2},
    });
    assert_eq!(
        agy::settings(program, Some(&theirs)),
        json!({"theme": "dark", "statusLine": {
            "type": "command",
            "command": line_by_id(program, "agy", Some("my-line 'x'")),
            "padding": 2,
            "enabled": true,
        }})
    );
    // A line the user turned off is not shown outside godel; stack_with_default
    // keeps agy's built-in status bar while godel silently reads stdin.
    let off = json!({"statusLine": {"command": "my-line", "enabled": false}});
    assert_eq!(
        agy::settings(program, Some(&off)),
        json!({"statusLine": {
            "type": "command",
            "command": line_by_id(program, "agy", None),
            "enabled": true,
            "stack_with_default": true,
        }})
    );
    assert_eq!(
        agy::settings(program, None),
        json!({"statusLine": {
            "type": "command",
            "command": line_by_id(program, "agy", None),
            "enabled": true,
            "stack_with_default": true,
        }})
    );
    // A line that is no object, or has no command, shows nothing of theirs.
    for line in [json!(true), json!({"padding": 1})] {
        let settings = json!({ "statusLine": line });
        assert_eq!(
            agy::settings(program, Some(&settings))["statusLine"]["command"],
            json!(line_by_id(program, "agy", None)),
            "{line}"
        );
    }
    // Settings that are no object are none.
    assert_eq!(
        agy::settings(program, Some(&json!([1]))),
        agy::settings(program, None)
    );
}

#[test]
fn args_that_set_settings_are_left_alone() {
    assert!(agy::sets_settings(&words(&["--settings", "{}"])));
    assert!(agy::sets_settings(&words(&["--settings=/f.json"])));
    assert!(!agy::sets_settings(&words(&["--model", "m"])));
}

#[test]
fn only_started_and_prompted_retitle_agy_and_codex() {
    let session = bridge::Session::new(wire::Path::parse("/p1/s1").unwrap()).unwrap();
    let place = bridge::Place {
        named: bridge::Named {
            project: Some("godel".to_owned()),
            label: "worker".to_owned(),
        },
        folder: String::new(),
        siblings: vec![],
    };
    for moment in [Moment::Started, Moment::Prompted] {
        let agy = bridge::said_agy(&session, &moment, None, Some(&place));
        assert_eq!(agy.stdout.as_deref(), Some("{}"), "{moment:?}");
        assert_eq!(agy.retitle.as_deref(), Some("godel/worker"), "{moment:?}");

        let codex = bridge::said_codex(&session, &moment, None, Some(&place));
        assert_eq!(codex.stdout, None, "{moment:?}");
        assert_eq!(codex.retitle.as_deref(), Some("godel/worker"), "{moment:?}");
    }
    for moment in [
        Moment::Ran,
        Moment::Stopped,
        Moment::Stumbled,
        Moment::Ended,
        Moment::Compacted,
    ] {
        let agy = bridge::said_agy(&session, &moment, None, Some(&place));
        assert_eq!(agy.stdout.as_deref(), Some("{}"), "{moment:?}");
        assert_eq!(agy.retitle, None, "{moment:?}");

        let codex = bridge::said_codex(&session, &moment, None, Some(&place));
        assert_eq!(codex.stdout, None, "{moment:?}");
        assert_eq!(codex.retitle, None, "{moment:?}");
    }
}
