//! The panel's feedback: when each session's state last changed, the tool it
//! waits on, and, from them, what the panel says of each session.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use hub::{Entry, Event as Heard, Seq, Time, Version};
use mux::{Activity, View};
use mux_frontend_tui::logic::chrome::age_text;
use mux_frontend_tui::{Effect, Held, Input, Model, Op, PREFIX, Reply, draw, start, step};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use serde_json::{Value, json};
use std::num::NonZeroU64;
use wire::{Name, Path, Topic};
use workspaces::{Command, Event, Folder, Kind, Label, Process, Project, Status};

const TERM: mux_frontend_tui::TermSize = mux_frontend_tui::TermSize {
    rows: 24,
    cols: 100,
};

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn folder() -> Folder {
    Folder::parse("/work").expect("a folder")
}

fn key(c: char) -> Input {
    Input::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn project(path: &str, label: &str) -> Input {
    Input::Watched(Event::Project(Project {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        folder: folder(),
    }))
}

fn session_with(path: &str, status: Status) -> Input {
    let label = p(path).segments().last().expect("a segment").to_string();
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: Label::parse(&label).expect("a label"),
        command: Command::new("godel").arg("bridge").arg("claude"),
        status,
        kind: Kind::Session,
        folder: folder(),
    }))
}

fn session(path: &str) -> Input {
    session_with(path, Status::Running)
}

fn esc() -> Input {
    Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
}

fn click(column: u16, row: u16) -> Input {
    Input::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn viewed(tabs: &[&str]) -> Input {
    let tabs: Vec<Value> = tabs.iter().map(|t| json!({"path": t})).collect();
    Input::Viewed(serde_json::from_value::<View>(json!({ "tabs": tabs })).expect("a view"))
}

fn topic(owner: &str, name: &str) -> Topic {
    Topic::new(p(owner), Name::parse(name).expect("a name"))
}

/// The hub's event of `owner`'s topic `name` holding `value`, at `secs` on
/// the hub's clock.
fn published_at(owner: &str, name: &str, value: Value, secs: i64) -> Input {
    Input::Heard(Heard::Published {
        topic: topic(owner, name),
        entry: Entry {
            seq: Seq(1),
            time: Time(secs * 1_000_000_000),
            version: Version(NonZeroU64::MIN),
            value,
        },
    })
}

/// `owner`'s status of `value`, as the bridge publishes it.
fn said(owner: &str, value: Value) -> Input {
    published_at(owner, "status", value, 0)
}

/// `owner`'s status, as the bridge publishes it.
fn status(owner: &str, state: &str) -> Input {
    status_at(owner, state, 0)
}

/// `owner`'s status, as [`status`], published at `secs` on the hub's clock.
fn status_at(owner: &str, state: &str, secs: i64) -> Input {
    let value = match state {
        "waiting" => json!({"state": "waiting", "waiting_on": "Bash", "worked": true}),
        "working" => json!({"state": "working", "worked": false}),
        "done" => json!({"state": "done", "report": "ok"}),
        other => json!({ "state": other }),
    };
    published_at(owner, "status", value, secs)
}

fn live() -> Input {
    Input::Heard(Heard::Live(Seq(1)))
}

fn feed(mut model: Model, inputs: impl IntoIterator<Item = Input>) -> (Model, Vec<Effect>) {
    let mut effects = Vec::new();
    for input in inputs {
        let (next, fx) = step(model, input);
        model = next;
        effects.extend(fx);
    }
    (model, effects)
}

/// Two projects, `godel` with sessions `s1` and `s2` and `home` with `t1`,
/// each a tab, `godel`'s shown with `s1` seated and in focus.
fn two_projects() -> Model {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    feed(
        model,
        [
            viewed(&["/g", "/h"]),
            project("/g", "godel"),
            project("/h", "home"),
            session("/g/s1"),
            session("/g/s2"),
            session("/h/t1"),
            Input::Watched(Event::Live),
        ],
    )
    .0
}

/// As [`two_projects`], with every session's status heard as `working`.
fn working() -> Model {
    feed(
        two_projects(),
        [
            status("/g/s1", "working"),
            status("/g/s2", "working"),
            status("/h/t1", "working"),
            live(),
        ],
    )
    .0
}

#[test]
fn age_text_reads_like_a_chat_list() {
    assert_eq!(age_text(0), "now");
    assert_eq!(age_text(4_999), "now");
    assert_eq!(age_text(5_000), "5s");
    assert_eq!(age_text(59_999), "59s");
    assert_eq!(age_text(60_000), "1m");
    assert_eq!(age_text(3_599_999), "59m");
    assert_eq!(age_text(3_600_000), "1h");
    assert_eq!(age_text(86_399_999), "23h");
    assert_eq!(age_text(86_400_000), "1d");
}

#[test]
fn a_state_change_starts_the_age_and_a_repeat_does_not() {
    // Heard working in the first snapshot, at the view's time 0.
    let model = working();
    assert_eq!(model.now(), 0);
    assert_eq!(model.age(&p("/g/s1")), Some(0));
    // The same state again, its `worked` flipped: no change.
    let repeat = said("/g/s1", json!({"state": "working", "worked": true}));
    let (model, _) = feed(model, [Input::Tick(10_000), repeat, Input::Tick(70_000)]);
    assert_eq!(model.now(), 70_000);
    assert_eq!(model.age(&p("/g/s1")), Some(70_000));
    // A new state starts it again.
    let (model, _) = feed(model, [Input::Tick(80_000), status("/g/s1", "done")]);
    assert_eq!(model.age(&p("/g/s1")), Some(0));
    let (model, _) = feed(model, [Input::Tick(95_000)]);
    assert_eq!(model.age(&p("/g/s1")), Some(15_000));
    // One with no activity has no age.
    assert_eq!(model.age(&p("/g/none")), None);
}

#[test]
fn a_waiting_session_keeps_the_tool_it_waits_on() {
    let (model, _) = feed(working(), [status("/h/t1", "waiting")]);
    assert_eq!(model.waiting_on(&p("/h/t1")), Some("Bash"));
    // Another tool, while still waiting, replaces it.
    let other = said(
        "/h/t1",
        json!({"state": "waiting", "waiting_on": "Edit", "worked": true}),
    );
    let (model, _) = feed(model, [other]);
    assert_eq!(model.waiting_on(&p("/h/t1")), Some("Edit"));
    let (model, _) = feed(model, [status("/h/t1", "working")]);
    assert_eq!(model.waiting_on(&p("/h/t1")), None);
    // A waiting with no tool named keeps none.
    let (model, _) = feed(model, [said("/h/t1", json!({"state": "waiting"}))]);
    assert_eq!(model.waiting_on(&p("/h/t1")), None);
}

#[test]
fn the_first_snapshot_ages_each_session_from_the_newest() {
    let (model, _) = feed(
        two_projects(),
        [
            status_at("/g/s1", "done", 100),
            status_at("/g/s2", "working", 160),
            Input::Tick(1_000),
            live(),
        ],
    );
    assert_eq!(model.age(&p("/g/s2")), Some(0));
    assert_eq!(model.age(&p("/g/s1")), Some(60_000));
    let (model, _) = feed(model, [Input::Tick(31_000)]);
    assert_eq!(model.age(&p("/g/s2")), Some(30_000));
    assert_eq!(model.age(&p("/g/s1")), Some(90_000));
}

#[test]
fn a_session_that_stops_running_drops_its_age_and_tool() {
    let (model, _) = feed(working(), [status("/h/t1", "waiting")]);
    let (model, _) = feed(model, [session_with("/h/t1", Status::Saved)]);
    assert_eq!(model.age(&p("/h/t1")), None);
    assert_eq!(model.waiting_on(&p("/h/t1")), None);
    // Run again, it has none until it publishes.
    let (model, _) = feed(model, [session("/h/t1")]);
    assert_eq!(model.age(&p("/h/t1")), None);
    assert_eq!(model.waiting_on(&p("/h/t1")), None);
}

/// The panel's usable columns: all but its edge.
const PANEL: u16 = 23;

fn buffer(model: &Model) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(TERM.cols, TERM.rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().buffer().clone()
}

/// The panel's line at terminal row `y`, less the blanks at its end.
fn panel_line(buf: &Buffer, y: u16) -> String {
    let line: String = (0..PANEL)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect();
    line.trim_end().to_string()
}

/// The panel's lines, top to bottom.
fn panel(model: &Model) -> Vec<String> {
    let buf = buffer(model);
    (model.area().row..TERM.rows - 1)
        .map(|y| panel_line(&buf, y))
        .collect()
}

/// The terminal row of the panel line whose name is `name`: its text after
/// its glyph starts with it.
fn row_of(buf: &Buffer, model: &Model, name: &str) -> u16 {
    (model.area().row..TERM.rows - 1)
        .find(|y| {
            let line = panel_line(buf, *y);
            let words: Vec<&str> = line.split_whitespace().collect();
            words
                .iter()
                .any(|w| *w == name || w.trim_end_matches('\u{2026}') == name)
        })
        .unwrap_or_else(|| panic!("no row {name}: {:#?}", panel(model)))
}

fn wakes(effects: &[Effect]) -> Vec<u64> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Wake(ms) => Some(*ms),
            _ => None,
        })
        .collect()
}

/// The spinner's first two frames.
const FIRST: &str = "\u{280b}";
const SECOND: &str = "\u{2819}";

#[test]
fn a_project_row_shows_its_most_urgent_state_and_how_many() {
    let (model, _) = feed(
        working(),
        [status("/g/s1", "waiting"), status("/g/s2", "waiting")],
    );
    assert_eq!(model.rollup(&p("/g")), Some((Activity::Waiting, 2)));
    assert_eq!(model.rollup(&p("/h")), Some((Activity::Working, 1)));
    let buf = buffer(&model);
    let g = panel_line(&buf, row_of(&buf, &model, "godel"));
    assert!(g.ends_with("! 2"), "{g:?}");
    assert_eq!(
        buf[(PANEL - 3, row_of(&buf, &model, "godel"))].symbol(),
        "!"
    );
    let h = panel_line(&buf, row_of(&buf, &model, "home"));
    assert!(h.ends_with(&format!("{FIRST} 1")), "{h:?}");
    // The same, folded: `godel`'s row is the panel's row of the tab shown.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('p'), key(' '), esc()]);
    assert!(model.panel().folded.contains(&p("/g")));
    let buf = buffer(&model);
    let g = panel_line(&buf, row_of(&buf, &model, "godel"));
    assert!(g.ends_with("! 2"), "{g:?}");
    assert!(!panel(&model).iter().any(|l| l.contains("s1")));
    // With no session marked, a project says nothing.
    let model = two_projects();
    let buf = buffer(&model);
    let g = panel_line(&buf, row_of(&buf, &model, "godel"));
    assert!(g.ends_with("godel"), "{g:?}");
}

#[test]
fn a_session_row_shows_its_age_at_the_right() {
    let (model, _) = feed(
        working(),
        [
            Input::Tick(0),
            status("/g/s1", "done"),
            Input::Tick(120_000),
        ],
    );
    let buf = buffer(&model);
    let y = row_of(&buf, &model, "s1");
    let line = panel_line(&buf, y);
    assert!(line.ends_with(" 2m"), "{line:?}");
    assert_eq!(buf[(PANEL - 2, y)].symbol(), "2");
    assert_eq!(buf[(PANEL - 1, y)].symbol(), "m");
    // Young, it is `now`.
    let (model, _) = feed(model, [status("/g/s1", "working")]);
    let buf = buffer(&model);
    let line = panel_line(&buf, row_of(&buf, &model, "s1"));
    assert!(line.ends_with(" now"), "{line:?}");
    // Idle shows none.
    let (model, _) = feed(model, [status("/g/s1", "idle"), Input::Tick(300_000)]);
    let buf = buffer(&model);
    let line = panel_line(&buf, row_of(&buf, &model, "s1"));
    assert!(line.ends_with("s1"), "{line:?}");
}

#[test]
fn working_spins_with_the_clock() {
    let (model, _) = feed(working(), [Input::Tick(0)]);
    let buf = buffer(&model);
    let line = panel_line(&buf, row_of(&buf, &model, "s1"));
    assert!(line.contains(&format!("{FIRST} s1")), "{line:?}");
    let (model, _) = feed(model, [Input::Tick(125)]);
    let buf = buffer(&model);
    let line = panel_line(&buf, row_of(&buf, &model, "s1"));
    assert!(line.contains(&format!("{SECOND} s1")), "{line:?}");
    // The tab line and the pane keep the still mark.
    assert!(row_line(&buf, 0).contains(" \u{25cf} godel "));
    for (i, frame) in [
        "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}",
        "\u{2827}", "\u{2807}", "\u{280f}",
    ]
    .iter()
    .enumerate()
    {
        let at = u64::try_from(i).expect("small") * 125;
        assert_eq!(Activity::spinner(at), *frame);
        assert_eq!(Activity::spinner(at + 1250), *frame);
    }
}

fn row_line(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect()
}

#[test]
fn the_summary_line_counts_who_needs_you_and_who_works() {
    let (model, _) = feed(working(), [status("/g/s1", "waiting")]);
    assert_eq!(model.needing(), (1, 2));
    assert_eq!(panel(&model)[0], "1 need you \u{b7} 2 working");
    // A done the user has seen needs no one; one unseen does.
    let (model, _) = feed(model, [status("/g/s1", "done"), status("/g/s2", "done")]);
    assert_eq!(model.needing(), (1, 1));
    // Either half goes at nought.
    let (model, _) = feed(model, [status("/h/t1", "idle")]);
    assert_eq!(panel(&model)[0], "1 need you");
    let (model, _) = feed(working(), []);
    assert_eq!(panel(&model)[0], "3 working");
    // All idle: no summary line, the tree starts at the top.
    let (model, _) = feed(
        working(),
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            status("/h/t1", "idle"),
        ],
    );
    assert_eq!(model.needing(), (0, 0));
    assert_eq!(panel(&model)[0], panel(&two_projects())[0]);
}

#[test]
fn clicking_the_summary_line_goes_to_the_next_that_needs_you() {
    let (model, _) = feed(working(), [status("/h/t1", "waiting")]);
    let top = model.area().row;
    let (model, _) = feed(model, [click(2, top)]);
    assert_eq!(model.shown(), Some(&p("/h")));
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    // With none, it says so as `j` does.
    let (model, _) = feed(model, [status("/h/t1", "working"), click(2, top)]);
    assert_eq!(model.error(), Some("no session needs you"));
}

#[test]
fn a_long_name_is_cut_and_its_age_stays() {
    let long = "a-very-long-session-name-indeed";
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let (model, _) = feed(
        model,
        [
            viewed(&["/g"]),
            project("/g", "a-project-with-a-long-name"),
            session("/g/s1"),
            session(&format!("/g/{long}")),
            Input::Watched(Event::Live),
            status("/g/s1", "waiting"),
            status(&format!("/g/{long}"), "working"),
            live(),
            Input::Tick(0),
            status(&format!("/g/{long}"), "done"),
        ],
    );
    let buf = buffer(&model);
    let y = row_of(&buf, &model, "a-very-long-");
    let line = panel_line(&buf, y);
    assert!(line.ends_with("\u{2026} now"), "{line:?}");
    assert_eq!(buf[(PANEL - 1, y)].symbol(), "w");
    // The project's rollup stays too.
    let y = row_of(&buf, &model, "a-project-with-a");
    let line = panel_line(&buf, y);
    assert!(line.ends_with("\u{2026} ! 1"), "{line:?}");
}

#[test]
fn ticks_are_asked_only_while_something_shown_changes() {
    // Working shown: one wake, not again before it is due.
    let (model, effects) = feed(
        two_projects(),
        [
            status("/g/s1", "working"),
            status("/g/s2", "idle"),
            status("/h/t1", "idle"),
            live(),
        ],
    );
    assert_eq!(wakes(&effects), vec![125], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(60), key('x')]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    // Due: it draws, and asks again.
    let (model, effects) = feed(model, [Input::Tick(125)]);
    assert_eq!(wakes(&effects), vec![125], "{effects:?}");
    assert!(effects.contains(&Effect::Draw), "{effects:?}");
    // Only ages: under 5 s, until `now` turns `5s`; under a minute, each
    // second; under an hour, each minute.
    let (model, effects) = feed(model, [status("/g/s1", "done"), Input::Tick(250)]);
    assert_eq!(wakes(&effects), vec![5000 - 125], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(5_125)]);
    assert_eq!(wakes(&effects), vec![1000], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(60_125)]);
    assert_eq!(wakes(&effects), vec![60_000], "{effects:?}");
    // A tick between, as one before a hub event: the wake due stands.
    let (model, effects) = feed(model, [Input::Tick(90_125)]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(120_125)]);
    assert_eq!(wakes(&effects), vec![60_000], "{effects:?}");
    // An hour or more: none.
    let (model, effects) = feed(model, [Input::Tick(3_600_125)]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    let (_, effects) = feed(model, [key('x')]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    // Only idle: none.
    let (_, effects) = feed(
        two_projects(),
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            status("/h/t1", "idle"),
            live(),
            Input::Tick(1000),
        ],
    );
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
}

#[test]
fn a_working_session_folded_away_spins_its_project_row_only() {
    // `home` folded, its one session working: its row spins.
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            status("/h/t1", "working"),
            live(),
        ],
    );
    let (model, _) = feed(
        model,
        [
            Input::Key(PREFIX),
            key('t'),
            Input::Key(PREFIX),
            key('p'),
            key(' '),
            esc(),
        ],
    );
    assert!(model.panel().folded.contains(&p("/h")));
    let (_, effects) = feed(model, [Input::Tick(125)]);
    assert_eq!(wakes(&effects), vec![125], "{effects:?}");
}

#[test]
fn without_the_hub_the_panel_shows_no_feedback_and_asks_no_ticks() {
    let (model, _) = feed(working(), [status("/h/t1", "waiting"), Input::Tick(1000)]);
    let (model, effects) = feed(model, [Input::Lost(Held::Status), Input::Tick(1000)]);
    // Only the retry's waits.
    assert_eq!(wakes(&effects), vec![0, 100], "{effects:?}");
    assert_eq!(model.age(&p("/g/s1")), None);
    assert_eq!(model.needing(), (0, 0));
    assert_eq!(model.rollup(&p("/g")), None);
    let lines = panel(&model);
    assert_eq!(lines[0], panel(&two_projects())[0], "{lines:#?}");
    for line in &lines {
        for glyph in [FIRST, "\u{25cf}", "!", "now", "need you", "working"] {
            assert!(!line.contains(glyph), "{line:?}: {lines:#?}");
        }
    }
    // Never live: the same.
    let (model, effects) = feed(
        two_projects(),
        [
            Input::Answer(Op::WatchStatus, Reply::Failed("no hub".into())),
            Input::Tick(0),
            Input::Tick(100),
        ],
    );
    assert_eq!(wakes(&effects), vec![0, 100], "{effects:?}");
    assert_eq!(panel(&model), panel(&two_projects()));
}

#[test]
fn a_hidden_panel_asks_no_ticks() {
    let (model, _) = feed(working(), [Input::Key(PREFIX), key('f')]);
    assert_eq!(model.panel_width(), 0);
    let (model, effects) = feed(model, [Input::Tick(125), Input::Tick(250), key('x')]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    // Shown again, it spins again.
    let (_, effects) = feed(model, [Input::Key(PREFIX), key('f')]);
    assert_eq!(wakes(&effects), vec![125], "{effects:?}");
}

/// The panel's line after `name`'s row.
fn line_after(model: &Model, name: &str) -> String {
    let buf = buffer(model);
    panel_line(&buf, row_of(&buf, model, name) + 1)
}

/// The hub's answer to `latest` of a report whose summary is `summary`.
fn report(summary: &str) -> Reply {
    Reply::Value(json!({
        "seq": 9,
        "time": 0,
        "version": 1,
        "value": {
            "summary": summary,
            "produced": "a branch",
            "checks": "tests pass",
            "needs_you": "",
        },
    }))
}

fn fetched(effects: &[Effect]) -> Vec<Path> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Call(Op::LatestReport(path)) => Some(path.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_waiting_session_shows_what_it_asks() {
    let (model, _) = feed(working(), [status("/g/s1", "waiting")]);
    assert_eq!(line_after(&model, "s1"), "      asks: Bash");
    // The next row follows the detail.
    let buf = buffer(&model);
    assert_eq!(row_of(&buf, &model, "s2"), row_of(&buf, &model, "s1") + 2);
    // Named no tool: no detail.
    let (model, _) = feed(model, [said("/g/s1", json!({"state": "waiting"}))]);
    assert!(line_after(&model, "s1").contains("s2"));
}

#[test]
fn a_failed_session_says_so() {
    let (model, _) = feed(working(), [status("/h/t1", "failed")]);
    assert_eq!(line_after(&model, "t1"), "      failed: API error");
    // Looked at, it no longer needs the user.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('t')]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    assert_eq!(line_after(&model, "t1"), "");
}

#[test]
fn a_done_unseen_session_shows_its_report_summary() {
    let (model, effects) = feed(working(), [status("/h/t1", "done")]);
    assert_eq!(fetched(&effects), vec![p("/h/t1")]);
    // Before the answer, no detail.
    assert_eq!(line_after(&model, "t1"), "");
    let answer = Input::Answer(
        Op::LatestReport(p("/h/t1")),
        report("added retry to login and its tests"),
    );
    let (model, effects) = feed(model, [answer]);
    assert!(fetched(&effects).is_empty());
    assert_eq!(line_after(&model, "t1"), "      added retry to l\u{2026}");
    assert_eq!(
        model.summary(&p("/h/t1")),
        Some("added retry to login and its tests")
    );
    // A done the user looks at as it comes asks for nothing.
    let (_, effects) = feed(working(), [status("/g/s1", "done")]);
    assert!(fetched(&effects).is_empty(), "{effects:?}");
}

#[test]
fn looking_at_it_clears_the_detail() {
    let (model, _) = feed(
        working(),
        [
            status("/h/t1", "done"),
            Input::Answer(Op::LatestReport(p("/h/t1")), report("added retry")),
        ],
    );
    assert_eq!(line_after(&model, "t1"), "      added retry");
    let (model, _) = feed(model, [Input::Key(PREFIX), key('t')]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    assert_eq!(line_after(&model, "t1"), "");
    assert_eq!(model.summary(&p("/h/t1")), None);
    // Away again, still done: it stays seen, with nothing under it.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('t')]);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(line_after(&model, "t1"), "");
}

#[test]
fn a_session_that_stops_drops_its_detail() {
    let (model, _) = feed(
        working(),
        [
            status("/h/t1", "done"),
            Input::Answer(Op::LatestReport(p("/h/t1")), report("added retry")),
            status("/g/s2", "waiting"),
        ],
    );
    assert_eq!(line_after(&model, "t1"), "      added retry");
    assert_eq!(line_after(&model, "s2"), "      asks: Bash");
    let (model, _) = feed(
        model,
        [
            session_with("/h/t1", Status::Saved),
            session_with("/g/s2", Status::Exited(workspaces::Code::Exit(0))),
        ],
    );
    assert_eq!(model.summary(&p("/h/t1")), None);
    assert_eq!(line_after(&model, "t1"), "");
    let lines = panel(&model);
    assert!(!lines.iter().any(|l| l.contains("asks")), "{lines:#?}");
    assert_eq!(model.needing(), (0, 1));
}

#[test]
fn a_late_or_odd_report_answer_is_ignored() {
    // The session moved on before the answer came.
    let (model, _) = feed(
        working(),
        [
            status("/h/t1", "done"),
            status("/h/t1", "working"),
            Input::Answer(Op::LatestReport(p("/h/t1")), report("added retry")),
        ],
    );
    assert_eq!(model.summary(&p("/h/t1")), None);
    assert_eq!(line_after(&model, "t1"), "");
    assert_eq!(model.error(), None);
    // Not a report, no report, a refusal, a failure, another build: nothing.
    for reply in [
        Reply::Value(json!({"value": 3})),
        Reply::Value(json!({"value": {"summary": 3}})),
        Reply::Value(Value::Null),
        Reply::Refused("OutOfReach".into()),
        Reply::Failed("no hub".into()),
        Reply::Mismatched,
    ] {
        let (model, effects) = feed(
            working(),
            [
                status("/h/t1", "done"),
                Input::Answer(Op::LatestReport(p("/h/t1")), reply.clone()),
            ],
        );
        assert_eq!(model.summary(&p("/h/t1")), None, "{reply:?}");
        assert_eq!(line_after(&model, "t1"), "", "{reply:?}");
        assert_eq!(model.error(), None, "{reply:?}");
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::Exit(_))),
            "{reply:?}: {effects:?}"
        );
    }
}
