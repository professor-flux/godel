//! pi through the bridge: its events read as moments, its conversation, its
//! resume, what the hook prints for it, its usage and its extension's text.

use bridge::{Conversation, Moment, Usage, pi};
use serde_json::{Value, json};

const C1: &str = "0c72da8c-b336-4d38-9d45-ecde1d4decd9";

fn sent(event: &str) -> Value {
    json!({"agent": "pi", "event": event})
}

fn with(event: &str, key: &str, value: Value) -> Value {
    let mut input = sent(event);
    input[key] = value;
    input
}

#[test]
fn every_pi_event_gives_its_moment() {
    let cases = [
        (sent("session_start"), Some(Moment::Started)),
        (
            with("session_start", "reason", json!("resume")),
            Some(Moment::Started),
        ),
        (sent("session_compact"), Some(Moment::Compacted)),
        (sent("before_agent_start"), Some(Moment::Prompted)),
        (
            with("ui_prompt_start", "title", json!("Allow rm?")),
            Some(Moment::Asked {
                tool: "Allow rm?".into(),
            }),
        ),
        (sent("tool_execution_end"), Some(Moment::Ran)),
        (sent("agent_settled"), Some(Moment::Stopped)),
        (
            with("agent_settled", "failed", json!(false)),
            Some(Moment::Stopped),
        ),
        (
            with("agent_settled", "failed", json!(true)),
            Some(Moment::Stumbled),
        ),
        (
            with("session_shutdown", "reason", json!("quit")),
            Some(Moment::Ended),
        ),
    ];
    for (input, moment) in cases {
        assert_eq!(pi::moment(&input), moment, "{input}");
    }
}

#[test]
fn a_dialog_with_no_title_waits_on_its_kind() {
    let input = with("ui_prompt_start", "kind", json!("confirm"));
    assert_eq!(
        pi::moment(&input),
        Some(Moment::Asked {
            tool: "confirm".into()
        })
    );
    assert_eq!(
        pi::moment(&sent("ui_prompt_start")),
        Some(Moment::Asked {
            tool: "a dialog".into()
        })
    );
}

#[test]
fn a_shutdown_into_another_session_ends_nothing() {
    for reason in ["new", "resume", "fork", "reload"] {
        let input = with("session_shutdown", "reason", json!(reason));
        assert_eq!(pi::moment(&input), None, "{reason}");
    }
    assert_eq!(pi::moment(&sent("session_shutdown")), None);
}

#[test]
fn another_event_or_another_agent_is_no_pi_moment() {
    assert_eq!(pi::moment(&sent("agent_end")), None);
    assert_eq!(pi::moment(&json!({"agent": "pi"})), None);
    let claude = json!({"hook_event_name": "SessionStart", "source": "startup"});
    assert!(!pi::is_pi(&claude));
    assert_eq!(pi::moment(&claude), None);
    // And a pi moment is no Claude Code one.
    assert!(pi::is_pi(&sent("session_start")));
    assert_eq!(Moment::read(&sent("session_start")), None);
}

#[test]
fn a_pi_conversation_is_its_session_id_and_file() {
    let mut input = sent("session_start");
    input["session_id"] = json!(C1);
    input["session_file"] = json!("/s/c1.jsonl");
    assert_eq!(
        pi::conversation(&input),
        Some(Conversation::Claude {
            id: C1.into(),
            transcript: "/s/c1.jsonl".into(),
            resuming: false,
        })
    );
    // An id that is no UUID, a file that is not absolute, or no file, is none.
    input["session_id"] = json!("--fork");
    assert_eq!(pi::conversation(&input), None);
    input["session_id"] = json!(C1);
    input["session_file"] = json!("--fork");
    assert_eq!(pi::conversation(&input), None);
    input["session_file"] = json!("s/c1.jsonl");
    assert_eq!(pi::conversation(&input), None);
    input["session_id"] = json!(C1);
    input["session_file"] = Value::Null;
    assert_eq!(pi::conversation(&input), None);
    assert_eq!(pi::conversation(&sent("session_start")), None);
}

#[test]
fn a_pi_message_is_a_user_or_assistant_record() {
    let header = r#"{"type":"session","version":3,"id":"x","cwd":"/"}"#;
    let user = r#"{"type":"message","message":{"role":"user","content":"hi"}}"#;
    let assistant = r#"{"type":"message","message":{"role":"assistant","content":[]}}"#;
    let system = r#"{"type":"message","message":{"role":"system","content":"s"}}"#;
    let tool = r#"{"type":"message","message":{"role":"toolResult","content":[]}}"#;
    let claude = r#"{"type":"user","message":{}}"#;
    assert!(pi::is_message(user));
    assert!(pi::is_message(assistant));
    for line in [header, system, tool, claude, "not json", ""] {
        assert!(!pi::is_message(line), "{line}");
    }
}

fn kept() -> Conversation {
    Conversation::Claude {
        id: C1.into(),
        transcript: "/s/c1.jsonl".into(),
        resuming: false,
    }
}

#[test]
fn a_kept_pi_conversation_is_resumed_by_its_session() {
    let args: Vec<String> = vec!["--model".into(), "x".into()];
    assert_eq!(
        pi::resumes(&args, Some(&kept())),
        ["--session", "/s/c1.jsonl"]
    );
    assert!(pi::resumes(&args, None).is_empty());
}

#[test]
fn a_conversation_pis_args_name_wins() {
    let named = [
        "--session",
        "--session=/s/x.jsonl",
        "--session-id",
        "--continue",
        "-c",
        "--resume",
        "-r",
        "--fork",
        "--no-session",
    ];
    for flag in named {
        let args = vec![flag.to_owned(), "y".to_owned()];
        assert!(pi::resumes(&args, Some(&kept())).is_empty(), "{flag}");
    }
}

#[test]
fn what_the_hook_prints_for_pi_is_one_object() {
    assert_eq!(pi::answer(None, None), None);
    let told: Value = serde_json::from_str(&pi::answer(Some("rules".into()), None).unwrap())
        .expect("one JSON object");
    assert_eq!(told, json!({"told": "rules"}));
    let both: Value =
        serde_json::from_str(&pi::answer(Some("rules".into()), Some("godel/main".into())).unwrap())
            .expect("one JSON object");
    assert_eq!(both, json!({"told": "rules", "title": "godel/main"}));
    let title: Value =
        serde_json::from_str(&pi::answer(None, Some("godel/main".into())).unwrap()).unwrap();
    assert_eq!(title, json!({"title": "godel/main"}));
}

#[test]
fn pis_usage_is_its_cost_and_context() {
    let input = json!({"agent": "pi", "cost_usd": 0.42, "context_pct": 17.5});
    assert_eq!(
        Usage::read_sent(&input),
        Usage {
            cost_usd: Some(0.42),
            context_pct: Some(17.5),
            limit_5h: None,
            limit_week: None,
        }
    );
    assert_eq!(Usage::read_sent(&json!({"agent": "pi"})), Usage::default());
}

#[test]
fn the_extension_runs_the_program_it_names() {
    let program = r#"/opt/my "godel"/bin/godel"#;
    let text = pi::extension(program);
    let quoted = serde_json::to_string(program).unwrap();
    assert!(text.contains(&quoted), "the program is one JS string");
    assert!(!text.contains(pi::PROGRAM_MARK), "the mark is filled");
    assert!(text.contains("export default function"));
}

#[test]
fn the_installed_extension_is_marked_and_reads_no_godel_path() {
    let text = pi::installed("/opt/godel");
    assert!(pi::is_installed(&text));
    assert!(text.contains("\"/opt/godel\""), "the program is filled");
    assert!(!text.contains(pi::PROGRAM_MARK));
    assert!(text.contains("--by-id"), "it speaks for the id it reads");
    assert!(
        !text.contains("GODEL_PATH"),
        "it never reads the session's path"
    );
    // What godel did not write is not godel's, whatever it says.
    for other in [
        "",
        "export default function () {}\n",
        "  // godel: a user's own",
    ] {
        assert!(!pi::is_installed(other), "{other:?}");
    }
    // The marker is the first line, so a user's edit below it stays godel's
    // to replace, and a file with the marker later is not.
    assert!(!pi::is_installed(&format!("// mine\n{text}")));
}

#[test]
fn arguments_that_name_a_conversation_are_pis_own() {
    let said = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    for named in [
        &["--session", "f"][..],
        &["--session=f"],
        &["--session-id", "x"],
        &["--continue"],
        &["-c"],
        &["--resume"],
        &["-r"],
        &["--fork", "f"],
        &["--no-session"],
    ] {
        assert!(pi::names_pi(&said(named)), "{named:?}");
    }
    assert!(!pi::names_pi(&said(&["--model", "x", "hello"])));
    assert!(!pi::names_pi(&[]));
}

#[test]
fn the_extension_leaves_pis_footer_alone() {
    assert!(!pi::extension("/bin/godel").contains("setStatus"));
}
