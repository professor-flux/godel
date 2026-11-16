//! The conversation a session runs, kept so a reopened session resumes it.

use bridge::{
    Conversation, Moment, Session, forks_claude, is_message, kept, names_claude, names_opencode,
    resumes,
};
use serde_json::json;
use wire::Path;

const ID: &str = "0c72da8c-b336-4d38-9d45-ecde1d4decd9";
const TRANSCRIPT: &str = "/home/u/.claude/projects/-w/0c72da8c.jsonl";

fn session() -> Session {
    Session::new(Path::parse("/notes").expect("a path")).expect("a session")
}

fn conversation() -> Conversation {
    Conversation::Claude {
        id: ID.into(),
        transcript: TRANSCRIPT.into(),
        resuming: false,
    }
}

/// An opencode session id, opencode's own shape.
const OPENED: &str = "ses_0123456789abcdefghijklmn";

fn opened() -> Conversation {
    Conversation::Opencode {
        session: OPENED.into(),
    }
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn a_hook_names_its_conversation() {
    let event = json!({
        "hook_event_name": "SessionStart",
        "session_id": ID,
        "transcript_path": TRANSCRIPT,
    });
    assert_eq!(Conversation::read(&event), Some(conversation()));
    assert_eq!(Conversation::read(&json!({"session_id": ID})), None);
    assert_eq!(
        Conversation::read(&json!({"transcript_path": TRANSCRIPT})),
        None
    );
}

#[test]
fn a_subagents_conversation_is_not_the_sessions() {
    let event = json!({
        "session_id": ID,
        "transcript_path": TRANSCRIPT,
        "agent_id": "a1",
    });
    assert_eq!(Conversation::read(&event), None);
}

#[test]
fn an_id_that_is_no_id_is_refused() {
    for id in [
        "",
        "--model",
        "-x",
        "a b",
        "a;b",
        "../a",
        "c1",
        "0c72da8cb3364d389d45ecde1d4decd9",
        "0c72da8c-b336-4d38-9d45-ecde1d4decdz",
        "-0c72da8-b336-4d38-9d45-ecde1d4decd9",
        "0c72da8c-b336-4d38-9d45-ecde1d4decd9-0",
    ] {
        let event = json!({"session_id": id, "transcript_path": TRANSCRIPT});
        assert_eq!(Conversation::read(&event), None, "{id:?}");
        let held = json!({"id": id, "transcript": TRANSCRIPT});
        assert_eq!(Conversation::held(&held), None, "{id:?}");
    }
    let event = json!({"session_id": ID, "transcript_path": ""});
    assert_eq!(Conversation::read(&event), None);
}

#[test]
fn a_held_conversation_reads_back() {
    let value = serde_json::to_value(conversation()).expect("a value");
    assert_eq!(
        value,
        json!({"id": ID, "transcript": TRANSCRIPT, "resuming": false})
    );
    assert_eq!(Conversation::held(&value), Some(conversation()));
    assert_eq!(Conversation::held(&json!({"id": ID})), None);
    let without = json!({"id": ID, "transcript": TRANSCRIPT});
    assert_eq!(Conversation::held(&without), Some(conversation()));
}

#[test]
fn a_start_and_a_prompt_keep_the_conversation() {
    let conversation = conversation();
    for moment in [Moment::Started, Moment::Prompted] {
        let (topic, value) = kept(&session(), &moment, Some(&conversation)).expect("kept");
        assert_eq!(topic.to_string(), "/notes:conversation", "{moment:?}");
        assert_eq!(
            value,
            json!({"id": ID, "transcript": TRANSCRIPT, "resuming": false})
        );
    }
    assert_eq!(kept(&session(), &Moment::Started, None), None);
}

#[test]
fn only_a_start_and_a_prompt_keep_it() {
    let conversation = conversation();
    for moment in [
        Moment::Compacted,
        Moment::Asked {
            tool: "Bash".into(),
        },
        Moment::Ran,
        Moment::Stopped,
        Moment::Stumbled,
        Moment::Ended,
    ] {
        assert_eq!(
            kept(&session(), &moment, Some(&conversation)),
            None,
            "{moment:?}"
        );
    }
}

#[test]
fn a_kept_conversation_is_resumed() {
    let conversation = conversation();
    assert_eq!(resumes(&[], Some(&conversation)), ["--resume", ID]);
    assert_eq!(
        resumes(&words(&["--model", "x"]), Some(&conversation)),
        ["--resume", ID]
    );
    assert!(resumes(&[], None).is_empty());
}

#[test]
fn a_conversation_the_args_name_wins() {
    let conversation = conversation();
    for args in [
        &["--resume"][..],
        &["--resume", "b"],
        &["--resume=b"],
        &["-r"],
        &["--continue"],
        &["-c"],
        &["--session-id", "b"],
        &["--session-id=b"],
        &["--from-pr", "7"],
        &["--teleport"],
        &["--teleport=s1"],
        &["--cloud", "s1"],
        &["--model", "x", "-c"],
    ] {
        assert!(
            resumes(&words(args), Some(&conversation)).is_empty(),
            "{args:?}"
        );
    }
}

#[test]
fn the_conversation_is_declared() {
    let declared: Vec<_> = bridge::declares(&session())
        .into_iter()
        .map(|(topic, _)| topic.to_string())
        .collect();
    assert!(
        declared.contains(&"/notes:conversation".to_owned()),
        "{declared:?}"
    );
    assert_eq!(session().conversation().to_string(), "/notes:conversation");
    // Every topic the bridge declares is the session's own.
    for (topic, _) in bridge::declares(&session()) {
        assert_eq!(topic.owner.to_string(), "/notes", "{topic}");
    }
}

#[test]
fn a_begun_resume_is_not_tried_again() {
    let begun = serde_json::to_value(conversation().begun().expect("begun")).expect("a value");
    assert_eq!(begun["resuming"], json!(true));
    assert_eq!(Conversation::held(&begun), None);
}

#[test]
fn keeping_a_conversation_ends_its_resume() {
    let begun = conversation().begun();
    let event = json!({"session_id": ID, "transcript_path": TRANSCRIPT});
    let read = Conversation::read(&event).expect("read");
    assert!(matches!(
        read,
        Conversation::Claude {
            resuming: false,
            ..
        }
    ));
    let (_, value) = kept(&session(), &Moment::Started, Some(&read)).expect("kept");
    assert_eq!(Conversation::held(&value).and_then(|c| c.begun()), begun);
}

#[test]
fn a_held_opencode_session_reads_back() {
    let value = serde_json::to_value(opened()).expect("a value");
    assert_eq!(value, json!({"session": OPENED}));
    assert_eq!(Conversation::held(&value), Some(opened()));
    assert_eq!(opened().begun(), None);
}

#[test]
fn an_opencode_id_that_is_no_id_is_refused() {
    for id in [
        "",
        "ses_",
        "--session",
        "0123456789abcdefghijklmn",
        "ses_0123456789abcdefghijklm",
        "ses_0123456789abcdefghijklmno",
        "ses_0123456789abcdefghijkl!",
        "ses_0123456789abcdefghijklm ",
        "xes_0123456789abcdefghijklmn",
    ] {
        assert_eq!(Conversation::held(&json!({"session": id})), None, "{id:?}");
    }
}

#[test]
fn an_opencode_session_is_resumed_by_session() {
    assert_eq!(resumes(&[], Some(&opened())), ["--session", OPENED]);
    for args in [
        &["--session"][..],
        &["--session", "ses_x"],
        &["--session=ses_x"],
        &["-s", "ses_x"],
        &["--continue"],
        &["-c"],
        &["--fork"],
    ] {
        assert!(
            resumes(&words(args), Some(&opened())).is_empty(),
            "{args:?}"
        );
    }
}

#[test]
fn a_message_is_a_user_or_assistant_record() {
    assert!(is_message(r#"{"type":"user","message":{}}"#));
    assert!(is_message(r#"{"type": "assistant"}"#));
    for line in [
        r#"{"type":"permission-mode"}"#,
        r#"{"type":"file-history-snapshot"}"#,
        "{}",
        "",
        "user",
        r#"{"kind":"user"}"#,
    ] {
        assert!(!is_message(line), "{line:?}");
    }
}

#[test]
fn opencodes_own_flags_are_recognised() {
    assert!(names_opencode(&words(&["-c"])));
    assert!(names_opencode(&words(&["--session", "ses_x"])));
    assert!(names_opencode(&words(&["--session=x"])));
    assert!(!names_opencode(&words(&["--model", "x"])));
}

#[test]
fn claudes_own_flags_are_recognised() {
    for named in [
        &["--resume"][..],
        &["-r", "x"],
        &["--continue"],
        &["-c"],
        &["--session-id", ID],
        &["--session-id=x"],
        &["--from-pr", "1"],
        &["--teleport"],
        &["--cloud"],
    ] {
        assert!(names_claude(&words(named)), "{named:?}");
    }
    assert!(!names_claude(&words(&["--model", "x"])));
    assert!(!names_claude(&words(&[])));
}

#[test]
fn claudes_fork_flag_is_recognised() {
    assert!(forks_claude(&words(&["--fork-session"])));
    assert!(forks_claude(&words(&["--model", "x", "--fork-session"])));
    assert!(!forks_claude(&words(&["--model", "x"])));
    // A fork names no conversation: it forks the one resumed.
    assert!(!names_claude(&words(&["--fork-session"])));
}
