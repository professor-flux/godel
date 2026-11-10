//! `godel guide`'s page, and what it reads, at the core's seam.

use std::collections::BTreeMap;

use bridge::{
    Entry, Failed, Mark, Named, Names, Place, Session, Sibling, Status, Topics, guide, page, rules,
};
use serde_json::{Value, json};
use wire::Path;

/// The most lines the guide may print: one page.
const PAGE: usize = 40;

fn path(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn session_at(text: &str) -> Session {
    Session::new(path(text)).expect("a session")
}

fn session() -> Session {
    session_at("/p1/s1")
}

fn sibling(at: &str, label: &str, running: bool) -> Sibling {
    Sibling {
        session: session_at(at),
        label: label.to_owned(),
        running,
    }
}

fn place(siblings: Vec<Sibling>) -> Place {
    Place {
        named: Named {
            label: "main".into(),
            project: Some("godel".into()),
        },
        folder: "/home/u/godel".into(),
        siblings,
    }
}

fn statuses(of: &[(&str, Status)]) -> BTreeMap<Path, Status> {
    of.iter()
        .map(|(at, status)| (path(at), status.clone()))
        .collect()
}

/// The line of the page that holds `text`.
fn line_of<'a>(page: &'a str, text: &str) -> &'a str {
    page.lines()
        .find(|line| line.contains(text))
        .unwrap_or_else(|| panic!("no line holds {text:?}:\n{page}"))
}

#[test]
fn the_guide_shows_where_you_are_and_who_is_nearby() {
    let place = place(vec![
        sibling("/p1/s0", "church-mux", true),
        sibling("/p1/s2", "docs", false),
        sibling("/p1/s3", "fresh", true),
        sibling("/p1/s4", "late", true),
    ]);
    let held = statuses(&[
        ("/p1/s0", Status::Working { worked: true }),
        (
            "/p1/s4",
            Status::Done {
                report: Mark::Missing,
            },
        ),
    ]);
    let page = page(&session(), Some(&place), &held);
    let project = line_of(&page, "  project ");
    assert!(
        project.contains("godel") && project.contains("/p1"),
        "{page}"
    );
    let you = line_of(&page, "  you ");
    assert!(you.contains("main") && you.contains("/p1/s1"), "{page}");
    assert!(line_of(&page, "folder").contains("/home/u/godel"), "{page}");
    let church = line_of(&page, "church-mux");
    assert!(
        church.contains("/p1/s0") && church.contains("working"),
        "{church}"
    );
    assert!(line_of(&page, "docs").contains("stopped"), "{page}");
    assert!(line_of(&page, "fresh").contains("running"), "{page}");
    assert!(line_of(&page, "late").contains("no report"), "{page}");
}

#[test]
fn the_guide_fits_one_page_however_many_are_nearby() {
    let many = (0..50)
        .map(|n| sibling(&format!("/p1/x{n:02}"), &format!("s{n:02}"), n % 5 != 0))
        .collect();
    let page = page(&session(), Some(&place(many)), &BTreeMap::new());
    assert!(
        page.lines().count() <= PAGE,
        "{}:\n{page}",
        page.lines().count()
    );
    // Running ones first, by label; the rest are counted.
    assert!(page.contains("s01"), "{page}");
    assert!(!page.contains("s00"), "{page}");
    assert!(line_of(&page, "more").contains("42"), "{page}");
}

#[test]
fn the_guide_with_no_one_nearby_says_so() {
    let page = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    assert!(page.contains("none"), "{page}");
    assert!(page.lines().count() <= PAGE);
}

#[test]
fn the_guides_commands_use_the_callers_path() {
    let page = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    for command in [
        "godel hub publish /p1/s1/report '{\"summary\"",
        "godel hub publish /p1/s1/tasks '{\"tasks\"",
        "godel hub declare /p1/s1/memory/NAME '{\"kind\":\"State\"",
        "godel hub publish /p1/s1/memory/NAME '{\"title\"",
        "godel hub publish /p1/s1/memory/NAME '{\"deleted\":true}'",
        "godel hub declare /p1/s1/facts/NAME '{\"kind\":\"State\"",
        "godel hub publish /p1/s1/facts/NAME '{",
    ] {
        assert!(page.contains(command), "{command}:\n{page}");
    }
    assert!(!page.contains("{{"), "{page}");
    assert!(page.contains("godel hub --help"), "{page}");
    assert!(page.contains("godel workspaces --help"), "{page}");
}

#[test]
fn each_call_line_is_only_the_call() {
    let page = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    let calls: Vec<_> = page
        .lines()
        .filter(|line| line.starts_with("    godel hub "))
        .collect();
    assert_eq!(calls.len(), 7, "{page}");
    for call in calls {
        let words = shell_words::split(call).expect("words");
        assert_eq!(words.len(), 5, "{call}");
        assert!(words[4].starts_with('{'), "{call}");
        // A shell reads `<` and `>` outside quotes as redirects, so a call
        // pasted with its placeholder unfilled must not write a stray file.
        assert!(!words[3].contains(['<', '>']), "{call}");
    }
}

#[test]
fn no_call_in_the_guide_holds_a_shell_redirect() {
    let nearby = vec![sibling("/p1/s2", "editor", true)];
    let page = page(&session(), Some(&place(nearby)), &BTreeMap::new());
    assert!(page.contains("godel hub latest "), "{page}");
    let calls: Vec<_> = page
        .lines()
        .filter(|line| line.contains("godel hub "))
        .collect();
    assert!(calls.len() > 7, "{page}");
    for call in calls {
        // Pasted unfilled, a placeholder in `<` and `>` is a shell redirect.
        let from = call.find("godel hub ").expect("a call");
        let words = shell_words::split(&call[from..]).expect("words");
        // Every word but a JSON value, which the page always quotes, is a
        // path or a call's name.
        for word in words.iter().filter(|word| !word.starts_with('{')) {
            assert!(!word.contains(['<', '>']), "{call}");
        }
    }
}

#[test]
fn a_page_with_nothing_read_claims_nothing_live() {
    let unread = page(&session(), None, &BTreeMap::new());
    assert!(!unread.contains("just now"), "{unread}");
    let live = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    assert!(live.contains("just now"), "{live}");
}

#[test]
fn a_path_the_shell_would_split_is_quoted() {
    let odd = session_at("/p1/it's a $HOME");
    let page = page(&odd, None, &BTreeMap::new());
    let report = line_of(&page, "/report '");
    let words = shell_words::split(report).expect("words");
    assert_eq!(words[3], "/p1/it's a $HOME/report", "{report}");
}

#[test]
fn the_guide_gives_the_reach_rule_at_the_real_paths() {
    let new = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    assert!(line_of(&new, "Read").contains("at or below /p1:"), "{new}");
    assert!(line_of(&new, "Change").contains("below /p1/s1:"), "{new}");
    let tools = "and start, run, rename or end your project's plain processes.";
    assert!(new.contains(tools), "{new}");
    let old = page(&session_at("/godel"), None, &BTreeMap::new());
    assert!(line_of(&old, "Read").contains("at or below /."), "{old}");
    assert!(!old.contains(tools), "{old}");
}

#[test]
fn the_guide_without_workspaces_still_teaches() {
    let page = page(&session(), None, &BTreeMap::new());
    assert!(page.contains("/p1/s1"), "{page}");
    assert!(page.contains("godel hub publish /p1/s1/report"), "{page}");
    assert!(page.lines().count() <= PAGE);
}

#[test]
fn nothing_is_said_in_both_the_start_and_the_guide() {
    let place = place(Vec::new());
    let start = rules(&session(), Some(&place.named));
    let page = page(&session(), Some(&place), &BTreeMap::new());
    // The start shows no hub call: the guide holds them all.
    assert!(!start.contains("godel hub"), "{start}");
    // And no sentence of the start's comes again in the guide.
    let sentences = start
        .split(['.', '\n', ':'])
        .map(str::trim)
        .filter(|sentence| sentence.split_whitespace().count() >= 3);
    for sentence in sentences {
        assert!(!page.contains(sentence), "{sentence:?} is in both");
    }
}

#[test]
fn the_guide_is_agent_neutral() {
    let page = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    for word in ["Claude", "claude", "hook", "status line", "/resume", "Bash"] {
        assert!(!page.contains(word), "{word}:\n{page}");
    }
}

/// A stand-in for workspaces and the hub, recording every call.
#[derive(Default)]
struct Seen {
    place: Option<Place>,
    status: BTreeMap<String, Value>,
    calls: Vec<String>,
}

impl Names for Seen {
    async fn place(&mut self, session: &Session) -> Result<Option<Place>, Failed> {
        self.calls.push(format!("place {session}"));
        Ok(self.place.clone())
    }
}

impl Topics for Seen {
    async fn declare(&mut self, topic: &Path, _: Value) -> Result<(), Failed> {
        self.calls.push(format!("declare {topic}"));
        Ok(())
    }

    async fn publish(&mut self, topic: &Path, _: Value) -> Result<(), Failed> {
        self.calls.push(format!("publish {topic}"));
        Ok(())
    }

    async fn latest(&mut self, topic: &Path) -> Result<Option<Entry>, Failed> {
        self.calls.push(format!("latest {topic}"));
        let value = self.status.get(&topic.to_string()).cloned();
        Ok(value.map(|value| Entry { seq: 1, value }))
    }

    async fn below(&mut self, path: &Path) -> Result<Vec<(Path, Value)>, Failed> {
        self.calls.push(format!("below {path}"));
        Ok(Vec::new())
    }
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

#[test]
fn the_guide_reads_its_place_and_the_shown_sessions_status_only() {
    let many = (0..20)
        .map(|n| sibling(&format!("/p1/x{n:02}"), &format!("s{n:02}"), n != 3))
        .collect();
    let mut names = Seen {
        place: Some(place(many)),
        ..Seen::default()
    };
    let mut topics = Seen {
        status: [("/p1/x00/status".to_owned(), json!({"state": "idle"}))].into(),
        ..Seen::default()
    };
    let page = block_on(guide(&mut names, &mut topics, &session()));
    assert_eq!(names.calls, ["place /p1/s1"]);
    assert!(!topics.calls.is_empty());
    for call in &topics.calls {
        let topic = call
            .strip_prefix("latest /p1/x")
            .expect("only a sibling's latest");
        assert!(topic.ends_with("/status"), "{call}");
    }
    // Only the sessions shown, and running, are read.
    assert!(topics.calls.len() <= 8, "{:?}", topics.calls);
    assert!(!topics.calls.contains(&"latest /p1/x03/status".to_owned()));
    assert!(line_of(&page, "s00").contains("idle"), "{page}");
}

#[test]
fn a_guide_workspaces_cannot_place_reads_no_hub() {
    let mut names = Seen::default();
    let mut topics = Seen::default();
    let page = block_on(guide(&mut names, &mut topics, &session()));
    assert!(topics.calls.is_empty(), "{:?}", topics.calls);
    assert!(page.contains("godel hub publish /p1/s1/report"), "{page}");
}
