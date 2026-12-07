//! The agent ids a call or hook carries, and the session they name.

use bridge::identity::{Handover, Resolved, VARS, carried, handover, hooked, resolve};
use serde_json::{Value, json};
use wire::Path;

fn var(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

fn pair(agent: &str, id: &str) -> (String, String) {
    (agent.to_owned(), id.to_owned())
}

fn path(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

#[test]
fn the_variables_name_their_agents() {
    assert_eq!(
        VARS,
        [
            ("CLAUDE_CODE_SESSION_ID", "claude"),
            ("PI_SESSION_ID", "pi"),
            ("OPENCODE_SESSION_ID", "opencode"),
            ("CODEX_SESSION_ID", "codex"),
            ("ANTIGRAVITY_CONVERSATION_ID", "agy"),
        ]
    );
}

#[test]
fn an_empty_variable_is_no_id() {
    let vars = [
        var("CODEX_SESSION_ID", ""),
        var("PI_SESSION_ID", "  \t"),
        var("CLAUDE_CODE_SESSION_ID", "c1"),
        var("CODEX_THREAD_ID", "thread"),
        var("HOME", "/h"),
    ];
    assert_eq!(carried(&vars), vec![pair("claude", "c1")]);
    assert_eq!(resolve(&[]), Resolved::Root);
}

#[test]
fn codex_uses_the_root_session_not_the_thread() {
    let input = json!({"hook_event_name": "Stop", "session_id": "root", "thread_id": "t"});
    assert_eq!(hooked("codex", &input), Some(pair("codex", "root")));
    assert_eq!(hooked("claude", &input), Some(pair("claude", "root")));
}

#[test]
fn a_subagent_hook_carries_no_id() {
    let input = json!({"session_id": "root", "agent_id": "sub"});
    assert_eq!(hooked("codex", &input), None);
    assert_eq!(hooked("claude", &input), None);
}

#[test]
fn pi_and_opencode_send_a_session_field() {
    let input = json!({"session": "s1", "session_id": "other"});
    assert_eq!(hooked("pi", &input), Some(pair("pi", "s1")));
    assert_eq!(hooked("opencode", &input), Some(pair("opencode", "s1")));
    assert_eq!(hooked("pi", &json!({"session": " "})), None);
    assert_eq!(hooked("claude", &json!({"session_id": ""})), None);
    assert_eq!(hooked("other", &input), None);
}

#[test]
fn one_known_id_among_unknown_wins() {
    let found = [
        (pair("codex", "x"), None),
        (pair("claude", "c1"), Some(path("/a/b"))),
        (pair("pi", "p1"), Some(path("/a/b"))),
    ];
    assert_eq!(resolve(&found), Resolved::Session(path("/a/b")));
}

#[test]
fn two_sessions_are_refused() {
    let found = [
        (pair("claude", "c1"), Some(path("/a/b"))),
        (pair("codex", "x1"), Some(path("/a/c"))),
    ];
    assert!(matches!(resolve(&found), Resolved::Refused(_)));
}

#[test]
fn unknown_only_is_refused_and_names_the_id() {
    let found = [(pair("codex", "abc-123"), None)];
    let Resolved::Unowned(message) = resolve(&found) else {
        panic!("not unowned");
    };
    assert_eq!(
        message,
        "codex session abc-123 is not a godel session; run it from a godel pane"
    );
}

#[test]
fn nothing_carried_is_root() {
    assert_eq!(resolve(&[]), Resolved::Root);
}

fn takes(folder: &str) -> Option<Handover> {
    Some(Handover::Takes {
        folder: folder.to_owned(),
    })
}

#[test]
fn claude_hands_over_at_a_clear_or_a_resume() {
    let end =
        |reason: &str| json!({"hook_event_name": "SessionEnd", "reason": reason, "cwd": "/w"});
    assert_eq!(handover("claude", &end("clear")), Some(Handover::Hands));
    assert_eq!(handover("claude", &end("resume")), Some(Handover::Hands));
    for reason in ["logout", "prompt_input_exit", "other"] {
        assert_eq!(handover("claude", &end(reason)), None, "{reason}");
    }
}

#[test]
fn a_start_after_a_clear_or_a_resume_takes_in_its_folder() {
    let start =
        |source: &str| json!({"hook_event_name": "SessionStart", "source": source, "cwd": "/w"});
    for agent in ["claude", "codex"] {
        assert_eq!(handover(agent, &start("clear")), takes("/w"), "{agent}");
        assert_eq!(handover(agent, &start("resume")), takes("/w"), "{agent}");
        // A compact keeps its id; a fork may leave its parent running.
        for source in ["startup", "compact", "fork"] {
            assert_eq!(handover(agent, &start(source)), None, "{agent} {source}");
        }
    }
    let nowhere = json!({"hook_event_name": "SessionStart", "source": "clear"});
    assert_eq!(handover("claude", &nowhere), None);
}

#[test]
fn codex_ends_for_no_reason_that_hands_over() {
    // Codex gives every end the reason `other`.
    let end = json!({"hook_event_name": "SessionEnd", "reason": "other", "cwd": "/w"});
    assert_eq!(handover("codex", &end), None);
    let clear = json!({"hook_event_name": "SessionEnd", "reason": "clear", "cwd": "/w"});
    assert_eq!(handover("codex", &clear), None);
}

#[test]
fn a_pi_new_session_hands_over_by_its_old_id() {
    let start = |reason: &str, handed: Value| {
        json!({"agent": "pi", "event": "session_start", "reason": reason,
               "session": "new-id", "handed": handed})
    };
    assert_eq!(
        handover("pi", &start("new", json!("old-id"))),
        Some(Handover::Renames {
            from: "old-id".to_owned()
        })
    );
    // No old id, a blank one, or the same one, hands nothing over.
    for handed in [
        json!(null),
        json!(""),
        json!("  "),
        json!("new-id"),
        json!(7),
    ] {
        assert_eq!(
            handover("pi", &start("new", handed.clone())),
            None,
            "{handed}"
        );
    }
    // Only a `new` does: a start, a resume and a fork keep or leave theirs.
    for reason in ["startup", "reload", "resume", "fork"] {
        assert_eq!(
            handover("pi", &start(reason, json!("old-id"))),
            None,
            "{reason}"
        );
    }
    assert_eq!(handover("opencode", &start("new", json!("old-id"))), None);
    let other = json!({"agent": "pi", "event": "agent_settled", "handed": "old-id"});
    assert_eq!(handover("pi", &other), None);
}

#[test]
fn a_subagent_neither_hands_nor_takes() {
    let start =
        json!({"hook_event_name": "SessionStart", "source": "clear", "cwd": "/w", "agent_id": "a"});
    let end = json!({"hook_event_name": "SessionEnd", "reason": "clear", "agent_id": "a"});
    assert_eq!(handover("claude", &start), None);
    assert_eq!(handover("claude", &end), None);
}

#[test]
fn agy_hooks_carry_the_conversation_id_and_its_line_the_session_id() {
    let hook = json!({"hookEventName": "Stop", "conversationId": "a1", "cwd": "/w"});
    assert_eq!(hooked("agy", &hook), Some(pair("agy", "a1")));
    let line = json!({"session_id": "a1", "conversation_id": "a1"});
    assert_eq!(hooked("agy", &line), Some(pair("agy", "a1")));
    // The conversation's own id first, then the line's, then its old name.
    let apart = json!({"session_id": "old", "conversation_id": "a2"});
    assert_eq!(hooked("agy", &apart), Some(pair("agy", "a2")));
    let named = json!({"conversationId": "a3", "conversation_id": "a2", "session_id": "old"});
    assert_eq!(hooked("agy", &named), Some(pair("agy", "a3")));
    let old = json!({"session_id": "old"});
    assert_eq!(hooked("agy", &old), Some(pair("agy", "old")));
    // A subagent's hook names its own conversation under the root's.
    let sub = json!({"conversationId": "sub", "rootConversationId": "a1"});
    assert_eq!(hooked("agy", &sub), None);
    let own = json!({"conversationId": "a1", "rootConversationId": "a1"});
    assert_eq!(hooked("agy", &own), Some(pair("agy", "a1")));
    assert_eq!(hooked("agy", &json!({"conversationId": " "})), None);
}

#[test]
fn an_agy_start_renames_the_id_its_launcher_handed() {
    let start = |handed: Value| {
        json!({"hookEventName": "SessionStart", "conversationId": "a1", "cwd": "/w",
               "handed": handed})
    };
    assert_eq!(
        handover("agy", &start(json!("x1"))),
        Some(Handover::Renames {
            from: "x1".to_owned()
        })
    );
    // No id handed, a blank one, or the conversation's own, renames nothing:
    // a start is never taken by its folder.
    for handed in [json!(null), json!(""), json!(" "), json!("a1"), json!(7)] {
        assert_eq!(handover("agy", &start(handed.clone())), None, "{handed}");
    }
    let bare = json!({"hookEventName": "SessionStart", "conversationId": "a1", "cwd": "/w"});
    assert_eq!(handover("agy", &bare), None);
    let sub = json!({"hookEventName": "SessionStart", "conversationId": "s",
                     "rootConversationId": "a1", "handed": "x1"});
    assert_eq!(handover("agy", &sub), None);
    // A resumed conversation may send no start: its first moment of any kind
    // renames.
    for event in ["PreInvocation", "PostToolUse", "Stop"] {
        let other = json!({"hookEventName": event, "conversationId": "a1", "handed": "x1"});
        assert_eq!(
            handover("agy", &other),
            Some(Handover::Renames {
                from: "x1".to_owned()
            }),
            "{event}"
        );
    }
    let no_event = json!({"conversationId": "a1", "handed": "x1"});
    assert_eq!(handover("agy", &no_event), None);
}
