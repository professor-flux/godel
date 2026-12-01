//! `godel guide`'s page, and what it reads, at the core's seam.

use std::collections::BTreeMap;

use bridge::{
    Entry, Failed, Mark, Named, Names, Place, Session, Sibling, Status, Topics, board, guide, page,
    rules,
};
use serde_json::{Value, json};
use wire::{Name, Path, Topic};

/// The most lines the guide may print: one page.
const PAGE: usize = 40;

/// The most lines the board page may print: its drawing rules are what make a
/// board look right the first time, and it is read only when one is asked for.
const BOARD: usize = 60;

/// The widest a prose line of the board page may be, as it teaches a board.
const COLUMNS: usize = 80;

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
        "    godel hub publish report '{\"summary\"",
        "    godel hub publish tasks '{\"tasks\"",
        "    godel hub declare memory/NAME '{\"kind\":\"State\"",
        "    godel hub publish memory/NAME '{\"title\"",
        "    godel hub publish memory/NAME '{\"deleted\":true}'",
        "    godel hub declare facts/NAME '{\"kind\":\"State\"",
        "    godel hub publish facts/NAME '{",
        "    godel hub publish memory/NAME '{\"title\":\"...\",\"text\":\"...\"}' --owner /p1\n",
    ] {
        assert!(page.contains(command), "{command}:\n{page}");
    }
    // The project's topics are shared: any session in it writes them.
    let shared = line_of(&page, "your project's memory and facts");
    assert!(
        shared.contains("any session in it may write or remove") && shared.contains("--owner /p1"),
        "{page}"
    );
    // A topic is named, never given as a path.
    for call in page.lines().filter(|line| line.contains("godel hub ")) {
        let from = call.find("godel hub ").expect("a call");
        let words = shell_words::split(&call[from..]).expect("words");
        assert!(!words[2].starts_with('/'), "{call}");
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
    assert_eq!(calls.len(), 8, "{page}");
    let mut owned = 0;
    for call in calls {
        let words = shell_words::split(call).expect("words");
        assert!(words[4].starts_with('{'), "{call}");
        // A shell reads `<` and `>` outside quotes as redirects, so a call
        // pasted with its placeholder unfilled must not write a stray file.
        assert!(!words[3].contains(['<', '>']), "{call}");
        // After the value comes nothing, or the project as the owner.
        match &words[5..] {
            [] => {}
            [flag, owner] if flag == "--owner" && owner == "/p1" => owned += 1,
            rest => panic!("{rest:?} after the value: {call}"),
        }
    }
    assert_eq!(owned, 1, "{page}");
}

#[test]
fn no_call_in_the_guide_holds_a_shell_redirect() {
    let nearby = vec![sibling("/p1/s2", "editor", true)];
    let page = page(&session(), Some(&place(nearby)), &BTreeMap::new());
    assert!(
        page.contains("godel hub latest report --owner SESSION_PATH\n"),
        "{page}"
    );
    let calls: Vec<_> = page
        .lines()
        .filter(|line| line.contains("godel hub "))
        .collect();
    assert!(calls.len() > 8, "{page}");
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
    let odd = session_at("/it's a $HOME/s1");
    let page = page(&odd, None, &BTreeMap::new());
    let shared = line_of(&page, "' --owner ");
    let words = shell_words::split(shared).expect("words");
    assert_eq!(words[5..], ["--owner", "/it's a $HOME"], "{shared}");
}

#[test]
fn the_guide_gives_the_reach_rule_at_the_real_paths() {
    let new = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    assert!(line_of(&new, "Read").contains("at or below /p1:"), "{new}");
    // Own topics are at the session, not below it.
    let change = line_of(&new, "Change");
    assert_eq!(
        change,
        "  Change only your project's topics, your own, and what is below /p1/s1: processes you start,",
        "{new}"
    );
    let tools = "and start, run, rename or end your project's plain processes.";
    assert!(new.contains(tools), "{new}");
    let old = page(&session_at("/godel"), None, &BTreeMap::new());
    assert!(line_of(&old, "Read").contains("at or below /."), "{old}");
    assert_eq!(
        line_of(&old, "Change"),
        "  Change only your own topics and what is below /godel: processes you start.",
        "{old}"
    );
    assert!(!old.contains(tools), "{old}");
    // A session under `/` has no project, and never writes `/`'s topics.
    assert!(!old.contains("project"), "{old}");
    assert!(!old.contains("--owner"), "{old}");
}

#[test]
fn the_guide_without_workspaces_still_teaches() {
    let page = page(&session(), None, &BTreeMap::new());
    assert!(page.contains("/p1/s1"), "{page}");
    assert!(page.contains("godel hub publish report"), "{page}");
    assert!(page.contains("--owner /p1"), "{page}");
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
    async fn declare(&mut self, topic: &Topic, _: Value) -> Result<(), Failed> {
        self.calls.push(format!("declare {topic}"));
        Ok(())
    }

    async fn publish(&mut self, topic: &Topic, _: Value) -> Result<(), Failed> {
        self.calls.push(format!("publish {topic}"));
        Ok(())
    }

    async fn latest(&mut self, topic: &Topic) -> Result<Option<Entry>, Failed> {
        self.calls.push(format!("latest {topic}"));
        let value = self.status.get(&topic.to_string()).cloned();
        Ok(value.map(|value| Entry { seq: 1, value }))
    }

    async fn below(&mut self, owner: &Path, prefix: &Name) -> Result<Vec<(Topic, Value)>, Failed> {
        self.calls.push(format!("below {owner}:{prefix}"));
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
        status: [("/p1/x00:status".to_owned(), json!({"state": "idle"}))].into(),
        ..Seen::default()
    };
    let page = block_on(guide(&mut names, &mut topics, &session()));
    assert_eq!(names.calls, ["place /p1/s1"]);
    assert!(!topics.calls.is_empty());
    for call in &topics.calls {
        let topic = call
            .strip_prefix("latest /p1/x")
            .expect("only a sibling's latest");
        assert!(topic.ends_with(":status"), "{call}");
    }
    // Only the sessions shown, and running, are read.
    assert!(topics.calls.len() <= 8, "{:?}", topics.calls);
    assert!(!topics.calls.contains(&"latest /p1/x03:status".to_owned()));
    assert!(line_of(&page, "s00").contains("idle"), "{page}");
}

#[test]
fn a_guide_workspaces_cannot_place_reads_no_hub() {
    let mut names = Seen::default();
    let mut topics = Seen::default();
    let page = block_on(guide(&mut names, &mut topics, &session()));
    assert!(topics.calls.is_empty(), "{:?}", topics.calls);
    assert!(page.contains("godel hub publish report"), "{page}");
}

#[test]
fn the_guide_points_to_the_board_page() {
    let page = page(&session(), Some(&place(Vec::new())), &BTreeMap::new());
    assert!(
        line_of(&page, "More:").contains("godel guide board"),
        "{page}"
    );
}

#[test]
fn the_board_page_gives_each_call_at_the_projects_path() {
    let board = board(&session());
    for call in [
        "    godel hub subscribe --owner /p1 --json\n",
        r#"    godel workspaces start /p1 board '{"argv":["python3","BOARD_FILE"],"env":[]}' '"Plain"'"#,
        "    godel workspaces end BOARD_PATH\n",
    ] {
        assert!(board.contains(call), "{call}:\n{board}");
    }
    // Every word of a call but its JSON values is pasteable as it stands.
    for call in board.lines().filter(|line| line.starts_with("    godel ")) {
        for word in shell_words::split(call).expect("words") {
            assert!(
                word.starts_with(['{', '"']) || !word.contains(['<', '>']),
                "{call}"
            );
        }
    }
    assert!(board.lines().count() <= BOARD, "{board}");
}

#[test]
fn a_board_of_a_session_with_no_project_lives_below_it() {
    let board = board(&session_at("/s1"));
    assert!(
        board.contains("    godel hub subscribe --owner /s1 --json\n"),
        "{board}"
    );
    assert!(
        board.contains("    godel workspaces start /s1 board '"),
        "{board}"
    );
}

#[test]
fn the_board_is_a_plain_process_that_only_reads() {
    let board = board(&session());
    for said in [
        "plain process",
        "Declared",
        "Published",
        "Removed",
        "stop it at Live",
        "subscribes again",
        "redraw",
        "never publishes",
    ] {
        assert!(board.contains(said), "{said}:\n{board}");
    }
    for word in ["Claude", "claude", "hook", "status line", "/resume", "Bash"] {
        assert!(!board.contains(word), "{word}:\n{board}");
    }
}

/// Each phrase is in the board page.
fn board_says(said: &[&str]) {
    let board = board(&session());
    for said in said {
        assert!(board.contains(said), "{said}:\n{board}");
    }
}

#[test]
fn the_board_page_teaches_a_board_that_fits_its_pane() {
    board_says(&[
        "before every frame",
        "SIGWINCH",
        "COLUMNS and LINES",
        "wider than the columns",
        "more lines than the rows",
        "never wrap",
        "ellipsis",
        "least important",
    ]);
}

#[test]
fn the_board_page_teaches_padding_and_alignment() {
    board_says(&[
        "margin of 1-2 columns",
        "blank row under the title",
        "computed from the data",
        "numbers right-aligned",
        "display width, not characters",
        "count each as 2",
    ]);
}

#[test]
fn the_board_page_teaches_drawing_a_whole_frame() {
    board_says(&[
        "alternate screen",
        "hide the cursor",
        "ESC[?1049h",
        "ESC[?25l",
        "ESC[H",
        "ESC[2J",
        "one write",
        "flush",
        "never scroll",
        "SIGTERM",
        "leave the alternate screen",
    ]);
}

#[test]
fn the_board_page_teaches_hierarchy_and_meaningful_colour() {
    board_says(&[
        "title line",
        "last change",
        "header for each section",
        "dim",
        "red",
        "yellow",
        "green",
        "readable without colour",
        "say what is missing",
    ]);
}

#[test]
fn the_board_page_has_the_board_checked_before_it_starts() {
    let board = board(&session());
    let check = board
        .find("    COLUMNS=60 LINES=15 python3 BOARD_FILE SAMPLE\n")
        .unwrap_or_else(|| panic!("no small check:\n{board}"));
    assert!(
        board.contains("    COLUMNS=140 LINES=40 python3 BOARD_FILE SAMPLE\n"),
        "{board}"
    );
    let start = board.find("godel workspaces start").expect("a start");
    assert!(check < start, "the check comes before the start:\n{board}");
    for said in ["draws one frame and exits", "fix", "SAMPLE"] {
        assert!(board.contains(said), "{said}:\n{board}");
    }
    // Pasted unfilled, the check writes no stray file.
    for line in board.lines().filter(|l| l.starts_with("    COLUMNS=")) {
        assert!(!line.contains(['<', '>', '|']), "{line}");
    }
}

#[test]
fn the_board_page_keeps_its_own_width_rule() {
    // A call is four spaces then the call, and may be longer; every other
    // line fits the columns the page teaches a board to keep.
    let real = session_at("/notes/a-longer-session-label");
    for board in [board(&session()), board(&session_at("/s1")), board(&real)] {
        assert!(board.lines().count() <= BOARD, "{board}");
        for line in board.lines() {
            let call = line.starts_with("    ") && !line.starts_with("     ");
            assert!(
                call || line.chars().count() <= COLUMNS,
                "{} columns: {line}",
                line.chars().count()
            );
        }
    }
}
