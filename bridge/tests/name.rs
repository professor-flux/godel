//! The session's name in the agent, at the core's seam.

use bridge::{Failed, Moment, Named, Names, Session, answer, name, retitle, shown};
use serde_json::{Value, json};
use wire::Path;

fn named(project: Option<&str>, label: &str) -> Named {
    Named {
        label: label.to_owned(),
        project: project.map(str::to_owned),
    }
}

fn session() -> Session {
    Session::new(Path::parse("/p1/s1").expect("a path")).expect("a session")
}

/// A stand-in for workspaces, counting its calls.
struct Given {
    named: Result<Option<Named>, Failed>,
    calls: usize,
}

impl Names for Given {
    async fn named(&mut self, _: &Session) -> Result<Option<Named>, Failed> {
        self.calls += 1;
        self.named.clone()
    }
}

fn given(named: Result<Option<Named>, Failed>) -> Given {
    Given { named, calls: 0 }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
    }
}

fn printed(answer: Option<String>) -> Value {
    serde_json::from_str(&answer.expect("an answer")).expect("one JSON object")
}

#[test]
fn a_session_is_titled_by_its_project_and_label() {
    assert_eq!(named(Some("godel"), "main").title(), "godel/main");
    assert_eq!(named(None, "godel-main").title(), "godel-main");
}

#[test]
fn a_start_and_a_prompt_set_the_title() {
    let name = named(Some("godel"), "main");
    for moment in [Moment::Started, Moment::Prompted] {
        let set = retitle(&moment, Some(&name), None).expect("a title");
        assert_eq!(set.title(), "godel/main", "{moment:?}");
    }
}

#[test]
fn no_other_moment_sets_a_title() {
    let name = named(Some("godel"), "main");
    let others = [
        Moment::Compacted,
        Moment::Asked {
            tool: "Bash".into(),
        },
        Moment::Ran,
        Moment::Stopped,
        Moment::Stumbled,
        Moment::Ended,
    ];
    for moment in others {
        assert_eq!(retitle(&moment, Some(&name), None), None, "{moment:?}");
        let mut names = given(Ok(Some(name.clone())));
        assert_eq!(block_on(name_of(&mut names, &moment, None)), None);
        assert_eq!(names.calls, 0, "{moment:?} reads no name");
    }
}

async fn name_of(
    names: &mut Given,
    moment: &Moment,
    shown: Option<&str>,
) -> Option<bridge::Retitle> {
    name(names, &session(), moment, shown).await
}

#[test]
fn a_title_the_agent_shows_is_not_set_again() {
    let name = named(Some("godel"), "main");
    assert_eq!(
        retitle(&Moment::Prompted, Some(&name), Some("godel/main")),
        None
    );
    let set = retitle(&Moment::Prompted, Some(&name), Some("my own")).expect("a title");
    assert_eq!(set.title(), "godel/main");
}

#[test]
fn a_session_workspaces_does_not_name_keeps_its_title() {
    assert_eq!(retitle(&Moment::Started, None, None), None);
    for result in [Ok(None), Err(Failed("down".into()))] {
        let mut names = given(result);
        assert_eq!(block_on(name_of(&mut names, &Moment::Started, None)), None);
        assert_eq!(names.calls, 1);
    }
}

#[test]
fn the_shown_title_is_read_from_the_hook_input() {
    let event = json!({"hook_event_name": "UserPromptSubmit", "session_title": "a/b"});
    assert_eq!(shown(&event), Some("a/b"));
    assert_eq!(shown(&json!({"hook_event_name": "SessionStart"})), None);
}

#[test]
fn with_no_title_the_told_text_is_printed_as_it_is() {
    assert_eq!(answer(Some("rules".into()), None), Some("rules".into()));
    assert_eq!(answer(None, None), None);
}

#[test]
fn a_title_is_printed_as_one_hook_output_object() {
    let name = named(Some("godel"), "main \"quoted\"");
    let start = retitle(&Moment::Started, Some(&name), None);
    assert_eq!(
        printed(answer(Some("rules".into()), start)),
        json!({"hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": "rules",
            "sessionTitle": "godel/main \"quoted\"",
        }})
    );
    let prompt = retitle(&Moment::Prompted, Some(&name), None);
    assert_eq!(
        printed(answer(None, prompt)),
        json!({"hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "sessionTitle": "godel/main \"quoted\"",
        }})
    );
}
