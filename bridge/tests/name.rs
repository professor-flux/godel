//! The session's name in the agent, at the core's seam.

use bridge::{
    Entry, Failed, Held, Moment, Named, Names, Place, Session, answer, place, retitle, said, shown,
};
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

fn placed(named: Named) -> Place {
    Place {
        named,
        folder: "/tmp".into(),
        siblings: Vec::new(),
    }
}

/// A stand-in for workspaces, counting its calls.
struct Given {
    place: Result<Option<Place>, Failed>,
    calls: usize,
}

impl Names for Given {
    async fn place(&mut self, _: &Session) -> Result<Option<Place>, Failed> {
        self.calls += 1;
        self.place.clone()
    }
}

fn given(place: Result<Option<Place>, Failed>) -> Given {
    Given { place, calls: 0 }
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
    assert_eq!(retitle(&Moment::Compacted, Some(&name), None), None);
    let others = [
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
        let mut names = given(Ok(Some(placed(name.clone()))));
        assert_eq!(block_on(place_of(&mut names, &moment)), None);
        assert_eq!(names.calls, 0, "{moment:?} reads no name");
    }
}

#[test]
fn a_start_a_compaction_and_a_prompt_read_the_name() {
    let name = placed(named(Some("godel"), "main"));
    for moment in [Moment::Started, Moment::Compacted, Moment::Prompted] {
        let mut names = given(Ok(Some(name.clone())));
        assert_eq!(block_on(place_of(&mut names, &moment)), Some(name.clone()));
        assert_eq!(names.calls, 1, "{moment:?}");
    }
}

async fn place_of(names: &mut Given, moment: &Moment) -> Option<Place> {
    place(names, &session(), moment).await
}

#[test]
fn what_is_told_names_the_session_even_where_its_title_is_shown() {
    let place = placed(named(Some("godel"), "main"));
    let held = Held {
        tasks: Some(Entry {
            seq: 1,
            value: json!({"tasks": []}),
        }),
        ..Held::default()
    };
    let shown = Some("godel/main");
    let told = said(
        &session(),
        &Moment::Started,
        Some(&held),
        Some(&place),
        shown,
    );
    assert_eq!(told.retitle, None);
    let told = told.stdout.expect("told");
    assert!(
        told.starts_with("You run in godel as godel/main (/p1/s1)."),
        "{told}"
    );
    assert!(told.contains("Your tasks"), "{told}");
    let unnamed = said(&session(), &Moment::Started, Some(&held), None, None);
    assert!(
        unnamed
            .stdout
            .expect("told")
            .starts_with("You run in godel as /p1/s1.")
    );
}

#[test]
fn a_start_both_tells_and_titles() {
    let place = placed(named(Some("godel"), "main"));
    let held = Held::default();
    let both = said(
        &session(),
        &Moment::Started,
        Some(&held),
        Some(&place),
        None,
    );
    assert_eq!(both.retitle, None);
    let both = printed(both.stdout);
    let specific = &both["hookSpecificOutput"];
    assert_eq!(specific["sessionTitle"], json!("godel/main"));
    let told = specific["additionalContext"].as_str().expect("told");
    assert!(told.starts_with("You run in godel as godel/main"), "{told}");
    // A prompt titles, and tells nothing.
    let prompt = printed(said(&session(), &Moment::Prompted, None, Some(&place), None).stdout);
    assert_eq!(
        prompt["hookSpecificOutput"]["additionalContext"],
        Value::Null
    );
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
        assert_eq!(block_on(place_of(&mut names, &Moment::Started)), None);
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
