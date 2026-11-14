//! opencode's events, read as the bridge's moments.

use bridge::Conversation;
use bridge::Moment;
use bridge::opencode::{
    EVENTS, PACKAGE, PROGRAM_MARK, answer, conversation, installed, is_installed, is_opencode,
    moment, plugin,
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
    assert_eq!(
        moment(&at("session_started"), Some(OWNED)),
        Some(Moment::Started)
    );
    assert_eq!(moment(&at("prompt"), Some(OWNED)), Some(Moment::Prompted));
    assert_eq!(
        moment(&at("permission_asked"), Some(OWNED)),
        Some(Moment::Asked {
            tool: "a tool".into()
        })
    );
    assert_eq!(moment(&at("tool_end"), Some(OWNED)), Some(Moment::Ran));
    assert_eq!(moment(&at("turn_end"), Some(OWNED)), Some(Moment::Stopped));
    assert_eq!(
        moment(&at("turn_failed"), Some(OWNED)),
        Some(Moment::Stumbled)
    );
    assert_eq!(
        moment(&at("compacted"), Some(OWNED)),
        Some(Moment::Compacted)
    );
    assert_eq!(moment(&at("session_end"), Some(OWNED)), Some(Moment::Ended));
}

#[test]
fn a_permission_names_its_tool() {
    let event = json!({"agent":"opencode","event":"permission_asked","session":OWNED,"parent":null,"tool":"bash"});
    assert_eq!(
        moment(&event, Some(OWNED)),
        Some(Moment::Asked {
            tool: "bash".into()
        })
    );
}

#[test]
fn another_session_moves_nothing() {
    let event = json!({"agent":"opencode","event":"turn_end","session":"ses_other","parent":null});
    assert_eq!(moment(&event, Some(OWNED)), None);
}

#[test]
fn a_child_session_moves_nothing() {
    let event = json!({"agent":"opencode","event":"turn_end","session":OWNED,"parent":OWNED});
    assert_eq!(moment(&event, Some(OWNED)), None);
}

#[test]
fn an_unknown_event_reads_as_none() {
    assert_eq!(moment(&at("something_else"), Some(OWNED)), None);
}

#[test]
fn another_agents_event_reads_as_none() {
    let event = json!({"agent":"claude","event":"turn_end","session":OWNED,"parent":null});
    assert_eq!(moment(&event, Some(OWNED)), None);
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
fn a_moment_with_no_owner_is_the_sessions_its_id_names() {
    // The by-id hook has found the session by the event's own id, so no other
    // is asked for; a child's or another agent's is still none.
    let other = json!({"agent":"opencode","event":"turn_end","session":"ses_other","parent":null});
    assert_eq!(moment(&other, None), Some(Moment::Stopped));
    assert_eq!(moment(&other, Some(OWNED)), None);
    let child = json!({"agent":"opencode","event":"turn_end","session":OWNED,"parent":OWNED});
    assert_eq!(moment(&child, None), None);
    let agent = json!({"agent":"claude","event":"turn_end","session":OWNED,"parent":null});
    assert_eq!(moment(&agent, None), None);
}

#[test]
fn the_installed_plugin_is_marked_and_the_package_exposes_it() {
    let text = installed("/h/bin/godel");
    assert!(is_installed(&text));
    assert!(text.contains(r#""/h/bin/godel""#));
    assert!(!is_installed(&plugin("/h/bin/godel")));
    assert!(!is_installed("// someone else's\n"));
    let package: Value = serde_json::from_str(PACKAGE).unwrap();
    assert_eq!(package["exports"]["./tui"], "./tui.js");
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
fn the_plugin_reads_no_godel_variable_and_asks_by_id() {
    let text = plugin("godel");
    assert!(!text.contains("GODEL_PATH"));
    assert!(!text.contains("GODEL_OPENCODE_SESSION"));
    assert!(!text.contains("process.env"));
    assert!(text.contains(r#"["bridge", verb, "--by-id", "opencode"]"#));
}

#[test]
fn the_plugin_reports_only_sessions_its_tui_hosts() {
    let text = plugin("godel");
    assert!(text.contains("!ours(at)"));
    assert!(text.contains("ctx.ui.router.current()"));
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
    assert!(text.contains("data.title !== held.title"));
    assert!(text.contains("await name(at, held.title)"));
}
