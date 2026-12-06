//! Each session's activity, from the hub: marked in the panel, on its tab and
//! on its pane; a nudge when one calls the user unseen; `j` to go to it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use hub::{Entry, Event as Heard, Seq, Time, Version};
use mux::{Activity, View};
use mux_frontend_tui::{
    Effect, Held, Input, Model, Op, PREFIX, Reply, TermSize, draw, start, step,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use serde_json::{Value, json};
use std::num::NonZeroU64;
use wire::{Name, Path, Topic};
use workspaces::{
    Code, Command, Event, Folder, Kind, Label, Output, Process, Project, Size, Status,
};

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

/// `owner`'s status, as [`status`], published at `secs` on the hub's clock.
fn status_at(owner: &str, state: &str, secs: i64) -> Input {
    let Input::Heard(Heard::Published { topic, mut entry }) = status(owner, state) else {
        unreachable!("a status is published");
    };
    entry.time = Time(secs * 1_000_000_000);
    Input::Heard(Heard::Published { topic, entry })
}

/// The panel's glyph for working at the view's time 0: the spinner's first
/// frame.
const SPIN: &str = "\u{280b}";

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
    // Each session's row in the panel, in place of its sigil; working spins.
    let panel: Vec<String> = (1..10).map(|y| row(&buf, y)).collect();
    assert!(
        panel.iter().any(|r| r.contains(&format!("{SPIN} s1"))),
        "{panel:#?}"
    );
    assert!(panel.iter().any(|r| r.contains("! t1")), "{panel:#?}");
    let y = (1..10)
        .find(|y| row(&buf, *y).contains("! t1"))
        .expect("t1's row");
    let x = find(&buf, y, 0, "!").expect("t1's mark");
    assert_eq!(buf[(x, y)].fg, Color::Red);
    let y = (1..10)
        .find(|y| row(&buf, *y).contains(&format!("{SPIN} s1")))
        .expect("s1's row");
    let x = find(&buf, y, 0, SPIN).expect("s1's mark");
    assert_eq!(buf[(x, y)].fg, Color::Yellow);
    // The seated session's pane, in the right three cells of its first row.
    let y = model.area().row;
    let right: String = (TERM.cols - 3..TERM.cols)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect();
    assert_eq!(right, " \u{25cf} ", "{:?}", row(&buf, y));
}

/// `/g/s1`'s screen, every cell an `x` on an RGB background.
fn themed_screen() -> Input {
    let size = Size::new(TERM.rows, TERM.cols).expect("a size in bounds");
    let cells = usize::from(TERM.rows) * usize::from(TERM.cols);
    let text = format!("\x1b[48;2;1;2;3m{}", "x".repeat(cells));
    Input::Output(p("/g/s1"), Output::Screen(size, text.into_bytes()))
}

#[test]
fn every_activity_has_its_mark_and_colour() {
    for (state, glyph, colour) in [
        ("idle", "\u{25cb}", Color::DarkGray),
        ("working", "\u{25cf}", Color::Yellow),
        ("done", "\u{2713}", Color::Green),
        ("failed", "\u{2717}", Color::Red),
        ("waiting", "!", Color::Red),
    ] {
        let (model, _) = feed(
            working(),
            [
                themed_screen(),
                status("/h/t1", state),
                status("/g/s1", state),
            ],
        );
        let buf = buffer(&model);
        // On `home`'s tab, not shown, the last: its mark is its last glyph.
        // Idle is quiet there: the tab's own colour.
        let tabs = row(&buf, 0);
        assert!(
            tabs.contains(&format!(" {glyph} home ")),
            "{state}: {tabs:?}"
        );
        let x = (0..TERM.cols)
            .rev()
            .find(|x| buf[(*x, 0)].symbol() == glyph)
            .expect("a mark");
        let tab = if state == "idle" {
            Color::White
        } else {
            colour
        };
        assert_eq!(buf[(x, 0)].fg, tab, "{state}: the tab");
        // In `t1`'s panel row, where working spins.
        let in_panel = if state == "working" { SPIN } else { glyph };
        let y = (1..TERM.rows)
            .find(|y| row(&buf, *y).contains(&format!("{in_panel} t1")))
            .expect("t1's row");
        let x = find(&buf, y, 0, in_panel).expect("t1's mark");
        assert_eq!(buf[(x, y)].fg, colour, "{state}: the panel");
        // On `s1`'s pane: the right three cells of its first row, in its
        // colour on the terminal's own background, over the process's.
        let pane = model.area();
        let y = pane.row;
        let right = TERM.cols;
        assert_eq!(buf[(right - 2, y)].symbol(), glyph, "{state}: the pane");
        for x in right - 3..right {
            assert_eq!(buf[(x, y)].bg, Color::Reset, "{state}: ({x}, {y})");
        }
        assert_eq!(buf[(right - 2, y)].fg, colour, "{state}: the pane");
        assert_eq!(buf[(right - 4, y)].symbol(), "x", "{state}");
        assert_eq!(buf[(right - 4, y)].bg, Color::Rgb(1, 2, 3), "{state}");
    }
}

#[test]
fn the_marks_use_only_ansi_colours() {
    for state in ["idle", "working", "done", "failed", "waiting"] {
        for inputs in [vec![], vec![Input::Key(PREFIX), key('p')]] {
            let marked = [
                themed_screen(),
                status("/h/t1", state),
                status("/g/s1", state),
            ];
            let (model, _) = feed(working(), marked.into_iter().chain(inputs));
            let buf = buffer(&model);
            let pane = model.area();
            let mut marks = 0;
            for y in 0..TERM.rows {
                for x in 0..TERM.cols {
                    let cell = &buf[(x, y)];
                    let mark = y == pane.row && x >= TERM.cols - 3;
                    let process = x >= pane.col && y >= pane.row && !mark;
                    if process {
                        continue;
                    }
                    let marked = |a: Activity| {
                        a.glyph() == cell.symbol()
                            || a == Activity::Working && cell.symbol() == SPIN
                    };
                    if Activity::read(&json!({ "state": state })).is_some_and(marked) {
                        marks += 1;
                    }
                    for colour in [cell.fg, cell.bg] {
                        assert!(
                            !matches!(colour, Color::Rgb(..) | Color::Indexed(16..)),
                            "{state}: ({x}, {y}): {colour:?}"
                        );
                    }
                }
            }
            // Two panel rows, a tab and a pane; only the tab not shown
            // marks a tab.
            assert!(marks >= 4, "{state}: {marks} marks");
        }
    }
}

#[test]
fn a_selected_rows_mark_is_part_of_its_band() {
    let (model, _) = feed(working(), [status("/g/s1", "waiting")]);
    // Into the panel, and down to `s1`'s row: selected, so reversed.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('p')]);
    let at = model
        .rows()
        .iter()
        .position(|r| *r == p("/g/s1"))
        .expect("s1's row");
    let n = model.rows().len();
    let down = Input::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    let steps = (at + n - model.panel().selected) % n;
    let (model, _) = feed(model, std::iter::repeat_n(down, steps));
    let buf = buffer(&model);
    let y = (1..TERM.rows)
        .find(|y| row(&buf, *y).contains("! s1"))
        .expect("s1's row");
    let x = find(&buf, y, 0, "!").expect("s1's mark");
    assert!(
        buf[(x + 2, y)].modifier.contains(Modifier::REVERSED),
        "the row is selected"
    );
    // The mark is part of the selected band, as the rest of the row.
    let mark = &buf[(x, y)];
    assert_eq!(mark.fg, buf[(x + 2, y)].fg);
    assert!(mark.modifier.contains(Modifier::REVERSED));
    // Off the selection, once its flash is over, the mark has its colour
    // again.
    let esc = Input::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let (model, _) = feed(model, [esc, Input::Tick(10_000)]);
    let buf = buffer(&model);
    let mark = &buf[(x, y)];
    assert_eq!((mark.fg, mark.bg), (Color::Red, Color::Reset));
    assert!(!mark.modifier.contains(Modifier::REVERSED));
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

#[test]
fn the_status_watch_waits_from_the_start_once_live_again() {
    let lose = |model: Model, now: u64| feed(model, [Input::Lost(Held::Status), Input::Tick(now)]);
    let (model, effects) = lose(working(), 0);
    assert!(effects.contains(&Effect::Wake(100)), "{effects:?}");
    let (model, _) = feed(
        model,
        [Input::Tick(100), status("/g/s1", "working"), live()],
    );
    assert_eq!(model.activity(&p("/g/s1")), Some(Activity::Working));
    // A second loss, once live again, waits the first wait again.
    let (model, effects) = lose(model, 1000);
    assert!(effects.contains(&Effect::Wake(100)), "{effects:?}");
    // Lost again before it is live, it waits twice as long.
    let (model, _) = feed(model, [Input::Tick(1100)]);
    let (_, effects) = lose(model, 1200);
    assert!(effects.contains(&Effect::Wake(200)), "{effects:?}");
}

#[test]
fn a_refused_status_watch_is_made_again_saying_nothing() {
    let (model, effects) = feed(
        two_projects(),
        [
            Input::Answer(Op::WatchStatus, Reply::Refused("OutOfReach".into())),
            Input::Tick(0),
        ],
    );
    assert_eq!(model.error(), None);
    assert!(effects.contains(&Effect::Wake(100)), "{effects:?}");
    let (_, effects) = feed(model, [Input::Tick(100)]);
    assert!(
        effects.contains(&Effect::Call(Op::WatchStatus)),
        "{effects:?}"
    );
}

#[test]
fn a_hub_of_another_build_is_watched_again_saying_nothing() {
    let mismatched = || Input::Answer(Op::WatchStatus, Reply::Mismatched);
    let (model, effects) = feed(two_projects(), [mismatched(), Input::Tick(0)]);
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Exit(_))),
        "{effects:?}"
    );
    assert!(effects.contains(&Effect::Wake(100)), "{effects:?}");
    assert_eq!(model.error(), None);
    let (model, effects) = feed(model, [Input::Tick(100)]);
    assert!(
        effects.contains(&Effect::Call(Op::WatchStatus)),
        "{effects:?}"
    );
    // Still another build: the same back-off, twice as long.
    let (model, effects) = feed(model, [mismatched(), Input::Tick(200)]);
    assert!(effects.contains(&Effect::Wake(200)), "{effects:?}");
    assert_eq!(model.error(), None);
    // The hub back with this build: the marks come back.
    let (model, effects) = feed(model, [Input::Tick(400)]);
    assert!(
        effects.contains(&Effect::Call(Op::WatchStatus)),
        "{effects:?}"
    );
    let (model, _) = feed(model, [status("/g/s1", "working"), live()]);
    assert_eq!(model.activity(&p("/g/s1")), Some(Activity::Working));
    assert_eq!(model.error(), None);
    // Another daemon of another build still ends the frontend.
    let (_, effects) = feed(model, [Input::Answer(Op::WatchTree, Reply::Mismatched)]);
    assert!(
        effects.iter().any(|e| matches!(e, Effect::Exit(Some(_)))),
        "{effects:?}"
    );
}

#[test]
fn the_news_of_one_step_is_one_nudge() {
    let (model, _) = feed(working(), [Input::Lost(Held::Status), Input::Tick(0)]);
    let (model, _) = feed(model, [Input::Tick(100)]);
    let (_, effects) = feed(
        model,
        [
            status("/g/s1", "working"),
            status("/g/s2", "done"),
            status("/h/t1", "waiting"),
            live(),
        ],
    );
    assert_eq!(
        nudges(&effects),
        vec!["2 sessions: godel/s2 done, home/t1 needs you".to_string()]
    );
}

#[test]
fn a_nudge_is_at_most_100_characters() {
    let long = "x".repeat(60);
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let mut inputs = vec![viewed(&["/g"]), project("/g", &long)];
    for i in 0..4 {
        inputs.push(session(&format!("/g/s{i}")));
    }
    inputs.push(Input::Watched(Event::Live));
    inputs.push(live());
    let (model, effects) = feed(model, inputs.into_iter().chain([status("/g/s1", "failed")]));
    let [one] = &nudges(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_eq!(*one, format!("{long}/s1: failed"));
    let (model, _) = feed(model, [Input::Lost(Held::Status), Input::Tick(0)]);
    let (model, _) = feed(model, [Input::Tick(100)]);
    let statuses = (1..4).map(|i| {
        status(
            &format!("/g/s{i}"),
            if i == 1 { "failed" } else { "waiting" },
        )
    });
    let (_, effects) = feed(model, statuses.chain([live()]));
    let [many] = &nudges(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_eq!(many.chars().count(), 100, "{many}");
    assert!(many.starts_with("2 sessions: "), "{many}");
    assert!(many.contains("/s2 needs you, "), "{many}");
    assert!(many.ends_with('\u{2026}'), "{many}");
}

#[test]
fn a_session_nudges_for_one_activity_once_in_30_seconds() {
    let (_, effects) = feed(
        working(),
        [
            status_at("/h/t1", "waiting", 0),
            status_at("/h/t1", "working", 5),
            status_at("/h/t1", "waiting", 10),
            // Another activity is news of its own.
            status_at("/h/t1", "done", 12),
            status_at("/h/t1", "working", 20),
            status_at("/h/t1", "waiting", 30),
        ],
    );
    assert_eq!(
        nudges(&effects),
        vec![
            "home/t1: needs you".to_string(),
            "home/t1: done".to_string(),
            "home/t1: needs you".to_string(),
        ]
    );
    // Another session is its own.
    let (_, effects) = feed(
        working(),
        [
            status_at("/h/t1", "waiting", 0),
            status_at("/g/s2", "waiting", 1),
        ],
    );
    assert_eq!(nudges(&effects).len(), 2, "{effects:?}");
}

#[test]
fn a_session_not_running_drops_its_activity_and_starts_unmarked() {
    let (model, _) = feed(working(), [status("/h/t1", "done")]);
    assert!(model.is_unseen(&p("/h/t1")));
    let (model, _) = feed(model, [session_with("/h/t1", Status::Saved)]);
    assert!(!model.is_unseen(&p("/h/t1")));
    // Run again, it is unmarked until it publishes.
    let (model, _) = feed(model, [session("/h/t1")]);
    assert_eq!(model.activity(&p("/h/t1")), None);
    assert!(!model.is_unseen(&p("/h/t1")));
    assert_eq!(model.tab_activity(&p("/h")), None);
    let (model, _) = feed(model, [status("/h/t1", "idle")]);
    assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Idle));
    // A status a stopped session left behind, heard again, marks nothing.
    let (model, _) = feed(
        model,
        [session_with("/h/t1", Status::Exited(Code::Exit(1)))],
    );
    let (model, _) = feed(model, [Input::Lost(Held::Status), Input::Tick(0)]);
    let (model, _) = feed(model, [Input::Tick(100)]);
    let (model, effects) = feed(model, [status("/h/t1", "waiting"), live()]);
    assert!(nudges(&effects).is_empty(), "{effects:?}");
    assert_eq!(model.activity(&p("/h/t1")), None);
}

#[test]
fn a_status_heard_before_the_tree_runs_its_session_is_told_once_it_does() {
    for stopped in [Status::Saved, Status::Exited(Code::Exit(0))] {
        let (model, _) = feed(working(), [session_with("/h/t1", stopped)]);
        // Heard while the tree shows it stopped: kept, through other changes.
        let (model, effects) = feed(model, [status("/h/t1", "waiting"), session("/g/s1")]);
        assert!(nudges(&effects).is_empty(), "{effects:?}");
        assert_eq!(model.activity(&p("/h/t1")), None);
        assert_eq!(model.tab_activity(&p("/h")), None);
        let (model, effects) = feed(model, [session("/h/t1")]);
        assert_eq!(nudges(&effects), vec!["home/t1: needs you".to_string()]);
        assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Waiting));
    }
}

#[test]
fn a_status_heard_after_the_tree_runs_its_session_is_told_at_once() {
    let (model, _) = feed(
        working(),
        [session_with("/h/t1", Status::Saved), session("/h/t1")],
    );
    let (model, effects) = feed(model, [status("/h/t1", "done")]);
    assert_eq!(nudges(&effects), vec!["home/t1: done".to_string()]);
    assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Done));
    assert!(model.is_unseen(&p("/h/t1")));
}

#[test]
fn a_session_run_again_nudges_afresh() {
    let (_, effects) = feed(
        working(),
        [
            status_at("/h/t1", "waiting", 0),
            session_with("/h/t1", Status::Exited(Code::Exit(0))),
            session("/h/t1"),
            status_at("/h/t1", "waiting", 10),
        ],
    );
    assert_eq!(nudges(&effects).len(), 2, "{effects:?}");
}

#[test]
fn news_of_a_session_the_tree_does_not_show_yet_waits_for_it() {
    let (model, effects) = feed(working(), [status("/g/s3", "done")]);
    assert!(nudges(&effects).is_empty(), "{effects:?}");
    assert_eq!(model.activity(&p("/g/s3")), None);
    let (model, effects) = feed(model, [session("/g/s3")]);
    assert_eq!(nudges(&effects), vec!["godel/s3: done".to_string()]);
    assert!(model.is_unseen(&p("/g/s3")));
    assert_eq!(model.activity(&p("/g/s3")), Some(Activity::Done));
    // Moved on before the tree showed it: nothing is owed.
    let (model, _) = feed(
        model,
        [status("/g/s4", "waiting"), status("/g/s4", "working")],
    );
    let (_, effects) = feed(model, [session("/g/s4")]);
    assert!(nudges(&effects).is_empty(), "{effects:?}");
}

#[test]
fn a_session_first_heard_calling_in_a_later_snapshot_nudges() {
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "working"),
            status("/g/s2", "working"),
            live(),
        ],
    );
    let (model, _) = feed(model, [Input::Lost(Held::Status), Input::Tick(0)]);
    let (model, _) = feed(model, [Input::Tick(100)]);
    let (model, effects) = feed(
        model,
        [
            status("/g/s1", "working"),
            status("/g/s2", "working"),
            status("/h/t1", "waiting"),
            live(),
        ],
    );
    assert_eq!(nudges(&effects), vec!["home/t1: needs you".to_string()]);
    assert_eq!(model.activity(&p("/h/t1")), Some(Activity::Waiting));
}

#[test]
fn an_unseen_done_that_moves_on_is_no_longer_unseen() {
    for next in ["working", "idle", "waiting", "failed"] {
        let (model, _) = feed(working(), [status("/h/t1", "done")]);
        assert!(model.is_unseen(&p("/h/t1")));
        let (model, _) = feed(model, [status("/h/t1", next)]);
        assert_eq!(model.is_unseen(&p("/h/t1")), next == "failed", "{next}");
    }
}

fn click(column: u16, row: u16) -> Input {
    Input::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

#[test]
fn a_done_is_seen_when_its_tab_is_clicked_its_row_chosen_or_jumped_to() {
    let unseen = || feed(working(), [status("/h/t1", "done")]).0;
    // A click on its tab.
    let model = unseen();
    let buf = buffer(&model);
    let x = find(&buf, 0, 0, "\u{2713}").expect("home's tab");
    let (model, _) = feed(model, [click(x, 0)]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    assert!(!model.is_unseen(&p("/h/t1")));
    // Its panel row chosen, by a click on it.
    let model = unseen();
    let buf = buffer(&model);
    let y = (1..TERM.rows)
        .find(|y| row(&buf, *y).contains("\u{2713} t1"))
        .expect("t1's row");
    let x = find(&buf, y, 0, "\u{2713}").expect("t1's mark");
    let (model, _) = feed(model, [click(x + 2, y)]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    assert!(!model.is_unseen(&p("/h/t1")));
    // Jumped to.
    let (model, _) = feed(unseen(), [Input::Key(PREFIX), key('j')]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    assert!(!model.is_unseen(&p("/h/t1")));
}
