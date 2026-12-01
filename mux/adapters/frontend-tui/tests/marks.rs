//! Each session's activity, from the hub: marked in the panel, on its tab and
//! on its pane; a nudge when one calls the user unseen; `j` to go to it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hub::{Entry, Event as Heard, Seq, Time, Version};
use mux::{Activity, View};
use mux_frontend_tui::{
    Effect, Held, Input, Model, Op, PREFIX, Reply, TermSize, draw, start, step,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use serde_json::{Value, json};
use std::num::NonZeroU64;
use wire::{Name, Path, Topic};
use workspaces::{Command, Event, Folder, Kind, Label, Process, Project, Status};

const TERM: TermSize = TermSize {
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

fn viewed(tabs: &[&str]) -> Input {
    let tabs: Vec<Value> = tabs.iter().map(|t| json!({"path": t})).collect();
    Input::Viewed(serde_json::from_value::<View>(json!({ "tabs": tabs })).expect("a view"))
}

fn topic(owner: &str, name: &str) -> Topic {
    Topic::new(p(owner), Name::parse(name).expect("a name"))
}

/// The hub's event of `owner`'s topic `name` holding `value`.
fn published(owner: &str, name: &str, value: Value) -> Input {
    Input::Heard(Heard::Published {
        topic: topic(owner, name),
        entry: Entry {
            seq: Seq(1),
            time: Time(0),
            version: Version(NonZeroU64::MIN),
            value,
        },
    })
}

/// `owner`'s status, as the bridge publishes it.
fn status(owner: &str, state: &str) -> Input {
    let value = match state {
        "waiting" => json!({"state": "waiting", "waiting_on": "Bash", "worked": true}),
        "working" => json!({"state": "working", "worked": false}),
        "done" => json!({"state": "done", "report": "ok"}),
        other => json!({ "state": other }),
    };
    published(owner, "status", value)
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

fn nudges(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Notify(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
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

fn buffer(model: &Model) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(TERM.cols, TERM.rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().buffer().clone()
}

fn row(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect()
}

/// The first cell on row `y` showing `glyph`, at or past column `from`.
fn find(buf: &Buffer, y: u16, from: u16, glyph: &str) -> Option<u16> {
    (from..buf.area.width).find(|x| buf[(*x, y)].symbol() == glyph)
}

#[test]
fn the_status_watch_is_held_from_the_start() {
    let (_, effects) = start("main", false, TERM, folder()).expect("starts");
    assert!(
        effects.contains(&Effect::Call(Op::WatchStatus)),
        "{effects:?}"
    );
}

#[test]
fn a_session_shows_its_activity_in_the_panel_on_its_tab_and_on_its_pane() {
    let (model, _) = feed(working(), [status("/h/t1", "waiting")]);
    assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Waiting));
    let buf = buffer(&model);
    // The tab of `home`, not shown, leads with the mark of what waits.
    let tabs = row(&buf, 0);
    assert!(tabs.contains(" ! home "), "{tabs:?}");
    assert!(tabs.contains(" \u{25cf} godel "), "{tabs:?}");
    let at = find(&buf, 0, 0, "!").expect("the tab's mark");
    assert_eq!(buf[(at, 0)].fg, Color::Red);
    // Each session's row in the panel, in place of its sigil.
    let panel: Vec<String> = (1..10).map(|y| row(&buf, y)).collect();
    assert!(
        panel.iter().any(|r| r.contains("\u{25cf} s1")),
        "{panel:#?}"
    );
    assert!(panel.iter().any(|r| r.contains("! t1")), "{panel:#?}");
    let y = (1..10)
        .find(|y| row(&buf, *y).contains("! t1"))
        .expect("t1's row");
    let x = find(&buf, y, 0, "!").expect("t1's mark");
    assert_eq!(buf[(x, y)].fg, Color::Red);
    let y = (1..10)
        .find(|y| row(&buf, *y).contains("\u{25cf} s1"))
        .expect("s1's row");
    let x = find(&buf, y, 0, "\u{25cf}").expect("s1's mark");
    assert_eq!(buf[(x, y)].fg, Color::Yellow);
    // The seated session's pane, at the right of its first row.
    let first = row(&buf, 1);
    let pane = model.area().col;
    let x = find(&buf, 1, pane, "\u{25cf}").expect("the pane's mark");
    assert!(x > pane, "{first:?}");
}

#[test]
fn every_activity_has_its_mark_and_colour() {
    for (state, glyph, colour) in [
        // Idle is quiet: on a tab not shown, the tab's own colour.
        ("idle", "\u{25cb}", Color::White),
        ("working", "\u{25cf}", Color::Yellow),
        ("done", "\u{2713}", Color::Green),
        ("failed", "\u{2717}", Color::Red),
        ("waiting", "!", Color::Red),
    ] {
        let (model, _) = feed(working(), [status("/h/t1", state)]);
        let buf = buffer(&model);
        let tabs = row(&buf, 0);
        assert!(
            tabs.contains(&format!(" {glyph} home ")),
            "{state}: {tabs:?}"
        );
        // `home`'s tab, not shown, is the last: its mark is its last glyph.
        let x = (0..TERM.cols)
            .rev()
            .find(|x| buf[(*x, 0)].symbol() == glyph)
            .expect("a mark");
        assert_eq!(buf[(x, 0)].fg, colour, "{state}");
    }
}

#[test]
fn a_tab_shows_its_most_urgent_session() {
    let model = working();
    assert_eq!(model.tab_activity(&p("/g")), Some(Activity::Working));
    // Waiting outranks failed, failed done, done working, working idle.
    let order = ["idle", "working", "done", "failed", "waiting"];
    for (i, low) in order.iter().enumerate() {
        for high in &order[i..] {
            let (model, _) = feed(
                two_projects(),
                [
                    status("/h/t1", "idle"),
                    live(),
                    // Heard live, so a done or failed is unseen.
                    status("/g/s1", low),
                    status("/g/s2", high),
                ],
            );
            let expected = Activity::read(&json!({ "state": high }));
            // `/g/s1` is in focus, so its own done or failed is seen.
            let tab = model.tab_activity(&p("/g"));
            assert_eq!(tab, expected, "{low} and {high}");
            assert_eq!(model.tab_activity(&p("/h")), Some(Activity::Idle));
        }
    }
    let (model, _) = feed(
        working(),
        [status("/g/s2", "failed"), status("/h/t1", "waiting")],
    );
    assert_eq!(model.tab_activity(&p("/g")), Some(Activity::Failed));
    assert_eq!(model.tab_activity(&p("/h")), Some(Activity::Waiting));
}

#[test]
fn done_is_unseen_until_its_pane_is_focused() {
    let (model, _) = feed(working(), [status("/h/t1", "done")]);
    assert!(model.is_unseen(&p("/h/t1")));
    assert_eq!(model.tab_activity(&p("/h")), Some(Activity::Done));
    // Showing its tab focuses its seat, which is it: seen.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('t')]);
    assert_eq!(model.shown(), Some(&p("/h")));
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    assert!(!model.is_unseen(&p("/h/t1")));
    assert_eq!(model.tab_activity(&p("/h")), Some(Activity::Idle));
    // Still done, so still marked so in the panel and on its pane.
    assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Done));
}

#[test]
fn a_done_heard_while_in_focus_is_seen() {
    let (model, effects) = feed(working(), [status("/g/s1", "done")]);
    assert_eq!(model.focus(), Some(&p("/g/s1")));
    assert!(!model.is_unseen(&p("/g/s1")));
    assert!(nudges(&effects).is_empty(), "{effects:?}");
}

#[test]
fn a_session_that_calls_the_user_unseen_nudges() {
    for (state, words) in [
        ("waiting", "needs you"),
        ("done", "done"),
        ("failed", "failed"),
    ] {
        let (_, effects) = feed(working(), [status("/h/t1", state)]);
        assert_eq!(
            nudges(&effects),
            vec![format!("home/t1: {words}")],
            "{state}"
        );
    }
    // Working and idle call no one; the same activity again is no news.
    let (_, effects) = feed(
        working(),
        [
            status("/h/t1", "idle"),
            status("/h/t1", "working"),
            status("/h/t1", "waiting"),
            status("/h/t1", "waiting"),
        ],
    );
    assert_eq!(nudges(&effects), vec!["home/t1: needs you".to_string()]);
}

#[test]
fn the_first_statuses_heard_nudge_nothing() {
    let (model, effects) = feed(
        two_projects(),
        [status("/h/t1", "waiting"), status("/g/s2", "done"), live()],
    );
    assert!(nudges(&effects).is_empty(), "{effects:?}");
    assert!(!model.is_unseen(&p("/g/s2")));
    assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Waiting));
}

#[test]
fn a_move_missed_while_the_hub_was_lost_nudges_once_back() {
    let (model, effects) = feed(working(), [Input::Lost(Held::Status), Input::Tick(0)]);
    // Retried quietly: the foot says nothing of it, and nothing is marked.
    assert_eq!(model.error(), None);
    assert_eq!(model.activity(&p("/g/s1")), None);
    assert!(effects.contains(&Effect::Wake(100)), "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(100)]);
    assert!(
        effects.contains(&Effect::Call(Op::WatchStatus)),
        "{effects:?}"
    );
    let (model, effects) = feed(
        model,
        [
            status("/g/s1", "working"),
            status("/g/s2", "working"),
            status("/h/t1", "failed"),
        ],
    );
    assert!(nudges(&effects).is_empty(), "not before Live: {effects:?}");
    let (model, effects) = feed(model, [live()]);
    assert_eq!(nudges(&effects), vec!["home/t1: failed".to_string()]);
    assert!(model.is_unseen(&p("/h/t1")));
}

#[test]
fn without_the_hub_nothing_is_marked_and_all_else_works() {
    let (model, _) = feed(
        two_projects(),
        [Input::Answer(
            Op::WatchStatus,
            Reply::Failed("no hub".into()),
        )],
    );
    assert_eq!(model.error(), None);
    assert_eq!(model.activity(&p("/g/s1")), None);
    assert_eq!(model.tab_activity(&p("/g")), None);
    let buf = buffer(&model);
    assert!(row(&buf, 0).contains(" godel "), "{:?}", row(&buf, 0));
    assert!((1..10).any(|y| row(&buf, y).contains("\u{25c6} s1")));
}

#[test]
fn a_session_with_no_status_or_not_running_is_unmarked() {
    let (model, _) = feed(
        two_projects(),
        [
            live(),
            status("/g/s2", "ended"),
            status("/h/t1", "waiting"),
            session_with("/h/t1", Status::Saved),
        ],
    );
    assert_eq!(model.activity(&p("/g/s1")), None);
    assert_eq!(model.activity(&p("/g/s2")), None);
    assert_eq!(model.activity(&p("/h/t1")), None);
    assert_eq!(model.tab_activity(&p("/h")), None);
}

#[test]
fn a_removed_status_is_unmarked() {
    let (model, _) = feed(
        working(),
        [Input::Heard(Heard::Removed {
            seq: Seq(2),
            topic: topic("/h/t1", "status"),
        })],
    );
    assert_eq!(model.activity(&p("/h/t1")), None);
}

#[test]
fn other_topics_are_not_statuses() {
    let (model, effects) = feed(
        working(),
        [published("/h/t1", "usage", json!({"state": "waiting"}))],
    );
    assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Working));
    assert!(nudges(&effects).is_empty());
}

#[test]
fn j_goes_to_the_next_session_that_needs_you_waiting_first() {
    let (model, _) = feed(
        working(),
        [status("/g/s2", "done"), status("/h/t1", "waiting")],
    );
    // Waiting first, across tabs.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('j')]);
    assert_eq!(model.shown(), Some(&p("/h")));
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    // Still the one waiting: it stays.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('j')]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    // Answered: then the unseen done, seated in its tab.
    let (model, _) = feed(
        model,
        [status("/h/t1", "working"), Input::Key(PREFIX), key('j')],
    );
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(model.focus(), Some(&p("/g/s2")));
    assert!(!model.is_unseen(&p("/g/s2")));
    // Nothing left.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('j')]);
    assert_eq!(model.error(), Some("no session needs you"));
    assert_eq!(model.focus(), Some(&p("/g/s2")));
}

#[test]
fn j_cycles_through_those_waiting() {
    let (model, _) = feed(
        working(),
        [status("/g/s2", "waiting"), status("/h/t1", "waiting")],
    );
    let (model, _) = feed(model, [Input::Key(PREFIX), key('j')]);
    assert_eq!(model.focus(), Some(&p("/g/s2")));
    let (model, _) = feed(model, [Input::Key(PREFIX), key('j')]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    let (model, _) = feed(model, [Input::Key(PREFIX), key('j')]);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(model.focus(), Some(&p("/g/s2")));
}
