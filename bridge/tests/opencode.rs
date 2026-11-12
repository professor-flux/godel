//! opencode's events, read as the bridge's moments.

use bridge::Conversation;
use bridge::Moment;
use bridge::opencode::{
    EVENTS, PROGRAM_MARK, answer, conversation, file_name, is_opencode, moment, plugin,
};
use serde_json::{Value, json};

/// The session the plugin was started for.
const OWNED: &str = "ses_0123456789abcdefghijklmn";

fn at(event: &str) -> Value {
    json!({"agent": "opencode", "event": event, "session": OWNED, "parent": null})
}

#[test]
fn only_opencodes_events_are_opencodes() {
    assert!(is_opencode(&at("prompt")));
    assert!(!is_opencode(&json!({"agent": "claude", "event": "prompt"})));
    assert!(!is_opencode(&json!({"event": "prompt"})));
}

#[test]
fn the_events_map_to_their_moments() {
    assert_eq!(moment(&at("session_started"), OWNED), Some(Moment::Started));
    assert_eq!(moment(&at("prompt"), OWNED), Some(Moment::Prompted));
    assert_eq!(
        moment(&at("permission_asked"), OWNED),
        Some(Moment::Asked {
            tool: "a tool".into()
        })
    );
    assert_eq!(moment(&at("tool_end"), OWNED), Some(Moment::Ran));
    assert_eq!(moment(&at("turn_end"), OWNED), Some(Moment::Stopped));
    assert_eq!(moment(&at("turn_failed"), OWNED), Some(Moment::Stumbled));
    assert_eq!(moment(&at("compacted"), OWNED), Some(Moment::Compacted));
    assert_eq!(moment(&at("session_end"), OWNED), Some(Moment::Ended));
}

#[test]
fn a_permission_names_its_tool() {
    let event = json!({"agent":"opencode","event":"permission_asked","session":OWNED,"parent":null,"tool":"bash"});
    assert_eq!(
        moment(&event, OWNED),
        Some(Moment::Asked {
            tool: "bash".into()
        })
    );
}

#[test]
fn another_session_moves_nothing() {
    let event = json!({"agent":"opencode","event":"turn_end","session":"ses_other","parent":null});
    assert_eq!(moment(&event, OWNED), None);
}

#[test]
fn a_child_session_moves_nothing() {
    let event = json!({"agent":"opencode","event":"turn_end","session":OWNED,"parent":OWNED});
    assert_eq!(moment(&event, OWNED), None);
}

#[test]
fn an_unknown_event_reads_as_none() {
    assert_eq!(moment(&at("something_else"), OWNED), None);
}

#[test]
fn another_agents_event_reads_as_none() {
    let event = json!({"agent":"claude","event":"turn_end","session":OWNED,"parent":null});
    assert_eq!(moment(&event, OWNED), None);
}

#[test]
fn the_event_gives_its_conversation() {
    let event = at("session_started");
    assert_eq!(
        conversation(&event),
        Some(Conversation::Opencode {
            session: OWNED.into()
        })
    );
    let child =
        json!({"agent":"opencode","event":"session_started","session":OWNED,"parent":"ses_p"});
    assert_eq!(conversation(&child), None);
    let bad =
        json!({"agent":"opencode","event":"session_started","session":"ses_short","parent":null});
    assert_eq!(conversation(&bad), None);
}

#[test]
fn the_plugin_runs_the_given_program() {
    let text = plugin("/h/bin/godel");
    assert!(
        text.contains(r#""/h/bin/godel""#),
        "the program is quoted once"
    );
    assert!(!text.contains(PROGRAM_MARK));
}

#[test]
fn the_plugin_name_follows_its_text() {
    assert_eq!(file_name("a"), file_name("a"));
    assert_ne!(file_name("a"), file_name("b"));
}

#[test]
fn the_answer_holds_what_is_told_and_the_title() {
    let shown: Value =
        serde_json::from_str(&answer(Some("told".into()), Some("t".into())).expect("an answer"))
            .expect("JSON");
    assert_eq!(shown, json!({"told": "told", "title": "t"}));
    assert_eq!(answer(None, None), None);
    let only_title: Value =
        serde_json::from_str(&answer(None, Some("t".into())).expect("an answer")).expect("JSON");
    assert_eq!(only_title, json!({"title": "t"}));
}

#[test]
fn the_plugin_needs_a_session() {
    let text = plugin("godel");
    assert!(text.contains(r#"if (!session || session === "/" || !owned)"#));
    assert!(
        text.contains("process.env.GODEL_PATH")
            && text.contains("process.env.GODEL_OPENCODE_SESSION")
    );
}

#[test]
fn the_plugin_forwards_every_moment() {
    let text = plugin("godel");
    for event in EVENTS {
        assert!(text.contains(event), "{event}");
    }
    assert!(
        text.contains(r#"event: "session_end""#),
        "cleanup ends the session"
    );
}

#[test]
fn the_plugin_bounds_every_call() {
    let text = plugin("godel");
    assert!(text.contains("DEADLINE_MS = 5000"));
    assert!(
        text.contains("}, DEADLINE_MS)"),
        "the timer uses the deadline"
    );
    assert!(text.contains(r#"child.kill("SIGKILL")"#));
}

#[test]
fn the_plugin_undoes_a_rename() {
    let text = plugin("godel");
    assert!(text.contains("session.renamed"));
    assert!(text.contains("data.title !== title"));
    assert!(text.contains("await name(title)"));
}
