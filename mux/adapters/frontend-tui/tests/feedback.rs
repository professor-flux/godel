//! The panel's feedback: when each session's state last changed, the tool it
//! waits on, and, from them, what the panel says of each session.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use hub::{Entry, Event as Heard, Seq, Time, Version};
use mux::{Activity, View};
use mux_frontend_tui::logic::chrome::{age_text, fold_mark};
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
fn a_calm_project_says_nothing_at_its_right() {
    // `home`'s one session done, unseen: `✓ 1`.
    let (model, _) = feed(working(), [status("/h/t1", "done")]);
    let buf = buffer(&model);
    let h = panel_line(&buf, row_of(&buf, &model, "home"));
    assert!(h.ends_with("\u{2713} 1"), "{h:?}");
    // Seen, it ranks idle: nothing at the right, as for a project all idle.
    let (model, _) = feed(model, [Input::Key(PREFIX), key('t')]);
    assert_eq!(model.focus(), Some(&p("/h/t1")));
    let (model, _) = feed(
        model,
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            Input::Key(PREFIX),
            key('t'),
        ],
    );
    assert_eq!(model.rollup(&p("/h")), Some((Activity::Idle, 1)));
    assert_eq!(model.rollup(&p("/g")), Some((Activity::Idle, 2)));
    let buf = buffer(&model);
    let h = panel_line(&buf, row_of(&buf, &model, "home"));
    assert!(h.ends_with("home"), "{h:?}");
    let g = panel_line(&buf, row_of(&buf, &model, "godel"));
    assert!(g.ends_with("godel"), "{g:?}");
    // The tab marks keep the idle mark.
    let tabs = row_line(&buf, 0);
    assert!(tabs.contains("\u{25cb} godel"), "{tabs:?}");
    assert!(tabs.contains("\u{25cb} home"), "{tabs:?}");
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
    // Only working: the line counts them, but a click on it does nothing.
    let (model, _) = feed(model, [status("/h/t1", "working")]);
    assert_eq!(panel(&model)[0], "3 working");
    let (shown, focus) = (model.shown().cloned(), model.focus().cloned());
    let (after, effects) = feed(model, [click(2, top)]);
    assert_eq!(after.error(), None);
    assert_eq!(after.shown(), shown.as_ref());
    assert_eq!(after.focus(), focus.as_ref());
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Call(_))),
        "{effects:?}"
    );
}

/// Ten sessions each under the last under `godel`, `d1` to `d10`, done
/// just now, and their paths, shallowest first.
fn ten_deep() -> (Model, Vec<String>) {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let mut path = String::from("/g");
    let mut inputs = vec![viewed(&["/g"]), project("/g", "godel")];
    let mut deep = Vec::new();
    for n in 1..=10 {
        path = format!("{path}/d{n}");
        inputs.push(session(&path));
        deep.push(path.clone());
    }
    inputs.push(Input::Watched(Event::Live));
    inputs.extend(deep.iter().map(|d| status(d, "working")));
    inputs.extend([live(), Input::Tick(0)]);
    inputs.extend(deep.iter().map(|d| status(d, "done")));
    (feed(model, inputs).0, deep)
}

#[test]
fn a_deep_row_is_cut_so_its_age_stays_clear() {
    let (model, deep) = ten_deep();
    let buf = buffer(&model);
    for (depth, d) in deep.iter().enumerate() {
        let (left, right) =
            mux_frontend_tui::logic::chrome::row_text(&model, &p(d), depth + 1, PANEL);
        let cols = |t: &str| t.chars().count();
        assert!(
            cols(&left) + 1 + cols(&right) <= usize::from(PANEL),
            "{left:?} {right:?}"
        );
        assert_eq!(right, "now");
    }
    // Drawn, every row ends in its age, a blank before it.
    let aged: Vec<String> = (model.area().row..TERM.rows - 1)
        .map(|y| panel_line(&buf, y))
        .filter(|line| line.contains("now"))
        .collect();
    assert_eq!(aged.len(), 10, "{aged:#?}");
    for line in &aged {
        assert!(line.ends_with(" now"), "{line:?}: {aged:#?}");
    }
}

#[test]
fn a_deep_rows_ellipsis_takes_no_glyph_colour() {
    let (model, _) = ten_deep();
    let buf = buffer(&model);
    let rows: Vec<u16> = (model.area().row..TERM.rows - 1)
        .filter(|y| panel_line(&buf, *y).ends_with(" now"))
        .collect();
    assert_eq!(rows.len(), 10);
    // `d8`'s cut ends at its glyph's column, `d9`'s is past its glyph.
    let at = fold_mark(8).end;
    let (d8, d9) = (&buf[(at, rows[7])], &buf[(at, rows[8])]);
    assert_eq!(d8.symbol(), "\u{2026}", "{:?}", panel_line(&buf, rows[7]));
    assert_eq!(d9.symbol(), "\u{2026}", "{:?}", panel_line(&buf, rows[8]));
    assert_eq!(d8.style(), d9.style());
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
    // First the flash of the change ends, 1.5 s after it.
    let (model, effects) = feed(model, [status("/g/s1", "done"), Input::Tick(250)]);
    assert_eq!(wakes(&effects), vec![1625 - 250], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(1625)]);
    assert_eq!(wakes(&effects), vec![5000 - 1500], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(5_125)]);
    assert_eq!(wakes(&effects), vec![1000], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(60_125)]);
    assert_eq!(wakes(&effects), vec![60_000], "{effects:?}");
    // A tick between, as one before a hub event: the wake due stands.
    let (model, effects) = feed(model, [Input::Tick(90_125)]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(120_125)]);
    assert_eq!(wakes(&effects), vec![60_000], "{effects:?}");
    // An hour or more: at the next hour, as
    // `an_age_over_an_hour_wakes_each_hour_then_each_day` says.
    let (model, effects) = feed(model, [Input::Tick(3_600_125)]);
    assert_eq!(wakes(&effects), vec![3_600_000], "{effects:?}");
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
fn an_age_over_an_hour_wakes_each_hour_then_each_day() {
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            status("/h/t1", "idle"),
            live(),
            Input::Tick(0),
            status("/g/s1", "done"),
        ],
    );
    let hour = 3_600_000;
    let day = 24 * hour;
    // Under a day: at the next hour, when `1h` turns `2h`.
    let (model, effects) = feed(model, [Input::Tick(hour + 125)]);
    assert_eq!(wakes(&effects), vec![hour - 125], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(2 * hour)]);
    assert_eq!(wakes(&effects), vec![hour], "{effects:?}");
    assert!(effects.contains(&Effect::Draw), "{effects:?}");
    let buf = buffer(&model);
    let line = panel_line(&buf, row_of(&buf, &model, "s1"));
    assert!(line.ends_with(" 2h"), "{line:?}");
    // Past the last hour of the first day, at the day.
    let (model, effects) = feed(model, [Input::Tick(day - 400_000)]);
    assert_eq!(wakes(&effects), vec![400_000], "{effects:?}");
    let (model, effects) = feed(model, [Input::Tick(day)]);
    assert_eq!(wakes(&effects), vec![day], "{effects:?}");
    // A day or more: at the next day.
    let (model, effects) = feed(model, [Input::Tick(day + 5 * hour)]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    let (_, effects) = feed(model, [Input::Tick(2 * day)]);
    assert_eq!(wakes(&effects), vec![day], "{effects:?}");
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
        for glyph in [FIRST, "\u{25cf}", "!", "now", "need you", "working", "asks"] {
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
fn a_working_session_scrolled_out_of_the_panel_asks_no_ticks() {
    // `a` with thirty idle sessions fills the panel; `z`'s one session,
    // working, is below its last line.
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let mut inputs = vec![
        viewed(&["/a", "/z"]),
        project("/a", "a"),
        project("/z", "z"),
    ];
    let sessions: Vec<String> = (0..30).map(|n| format!("/a/s{n:02}")).collect();
    inputs.extend(sessions.iter().map(|s| session(s)));
    inputs.extend([session("/z/w"), Input::Watched(Event::Live)]);
    inputs.extend(sessions.iter().map(|s| status(s, "idle")));
    inputs.extend([status("/z/w", "working"), live()]);
    let (model, effects) = feed(model, inputs);
    let lines = panel(&model);
    let rows = &lines[1..];
    assert!(
        !rows.iter().any(|l| l.ends_with(" w") || l.ends_with(" z")),
        "{lines:#?}"
    );
    assert_eq!(lines[0], "1 working");
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
    let (_, effects) = feed(model, [Input::Tick(125), key('x')]);
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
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

/// `owner`'s status `value` at the hub's sequence `seq`.
fn said_at_seq(owner: &str, value: Value, seq: u64) -> Input {
    Input::Heard(Heard::Published {
        topic: topic(owner, "status"),
        entry: Entry {
            seq: Seq(seq),
            time: Time(0),
            version: Version(NonZeroU64::MIN),
            value,
        },
    })
}

/// The hub's answer to `latest` of a report at the hub's sequence `seq`.
fn report_at_seq(summary: &str, seq: u64) -> Reply {
    Reply::Value(json!({
        "seq": seq,
        "time": 0,
        "version": 1,
        "value": {"summary": summary},
    }))
}

#[test]
fn a_done_that_owes_its_report_shows_no_summary() {
    let missing = json!({"state": "done", "report": "missing"});
    let (model, effects) = feed(working(), [said("/h/t1", missing)]);
    assert!(model.is_unseen(&p("/h/t1")));
    assert!(fetched(&effects).is_empty(), "{effects:?}");
    // An answer that comes anyway shows nothing.
    let answer = Input::Answer(Op::LatestReport(p("/h/t1")), report("an older turn's"));
    let (model, _) = feed(model, [answer]);
    assert_eq!(model.summary(&p("/h/t1")), None);
    assert_eq!(line_after(&model, "t1"), "");
}

#[test]
fn a_report_from_before_the_turn_is_ignored() {
    let working = json!({"state": "working", "worked": false});
    let done = json!({"state": "done", "report": "ok"});
    let (model, _) = feed(
        working_idle_t1(),
        [
            said_at_seq("/h/t1", working, 10),
            said_at_seq("/h/t1", done, 12),
        ],
    );
    let latest = |seq| {
        Input::Answer(
            Op::LatestReport(p("/h/t1")),
            report_at_seq(&format!("report {seq}"), seq),
        )
    };
    // At or before the turn's start: an older turn's.
    let (model, _) = feed(model, [latest(5), latest(10)]);
    assert_eq!(model.summary(&p("/h/t1")), None);
    assert_eq!(line_after(&model, "t1"), "");
    // After it: this turn's.
    let (model, _) = feed(model, [latest(11)]);
    assert_eq!(model.summary(&p("/h/t1")), Some("report 11"));
}

#[test]
fn a_turn_after_an_interrupted_one_ignores_the_older_report() {
    let prompted = json!({"state": "working", "worked": false});
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "working"),
            status("/g/s2", "working"),
            said_at_seq("/h/t1", prompted.clone(), 10),
            live(),
        ],
    );
    // The turn is cut short, no done; its report came at 12. The next
    // prompt starts a turn, still working, and it ends sending none.
    let (model, effects) = feed(
        model,
        [
            said_at_seq("/h/t1", prompted, 20),
            said_at_seq("/h/t1", json!({"state": "done", "report": "ok"}), 22),
        ],
    );
    assert_eq!(fetched(&effects), [p("/h/t1")]);
    let latest = Input::Answer(
        Op::LatestReport(p("/h/t1")),
        report_at_seq("the cut turn's", 12),
    );
    let (model, _) = feed(model, [latest]);
    assert_eq!(model.summary(&p("/h/t1")), None);
    assert_eq!(line_after(&model, "t1"), "");
}

#[test]
fn a_view_opened_mid_turn_trusts_the_report() {
    let ran = json!({"state": "working", "worked": true});
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "working"),
            status("/g/s2", "working"),
            said_at_seq("/h/t1", ran, 42),
            live(),
            said_at_seq("/h/t1", json!({"state": "done", "report": "ok"}), 44),
        ],
    );
    // The report came at 40, before the tool that ran at 42.
    let latest = Input::Answer(
        Op::LatestReport(p("/h/t1")),
        report_at_seq("this turn's", 40),
    );
    let (model, _) = feed(model, [latest]);
    assert_eq!(model.summary(&p("/h/t1")), Some("this turn's"));
}

/// As [`working`], but `t1` idle.
fn working_idle_t1() -> Model {
    feed(
        two_projects(),
        [
            status("/g/s1", "working"),
            status("/g/s2", "working"),
            status("/h/t1", "idle"),
            live(),
        ],
    )
    .0
}

/// The flash's background.
const FLASHED: ratatui::style::Color = ratatui::style::Color::DarkGray;

/// Whether the name of the panel row `name` has the flash's background.
fn flashed(model: &Model, name: &str) -> bool {
    let buf = buffer(model);
    let y = row_of(&buf, model, name);
    let at = (0..PANEL)
        .find(|x| buf[(*x, y)].symbol() == &name[..1])
        .expect("the name");
    buf[(at, y)].bg == FLASHED
}

fn home_at(model: Model, home: &str) -> Model {
    model.with_user_home(Some(home.to_string()))
}

/// What workspaces answers a start of `path` labelled by its last segment,
/// a session of `agent` in `folder`.
fn started(path: &str, agent: &str, folder: &str) -> Input {
    let label = p(path).segments().last().expect("a segment").to_string();
    let command = Command::new("godel").arg("bridge").arg(agent);
    let process = Process {
        path: p(path),
        label: Label::parse(&label).expect("a label"),
        command: command.clone(),
        status: Status::Running,
        kind: Kind::Session,
        folder: Folder::parse(folder).expect("a folder"),
    };
    let op = Op::Start {
        parent: p(path).parent(),
        label: Label::parse(&label).expect("a label"),
        command,
        kind: Kind::Session,
        folder: Some(Folder::parse(folder).expect("a folder")),
        size: None,
    };
    let value = serde_json::to_value(process).expect("json");
    Input::Answer(op, Reply::Value(value))
}

#[test]
fn a_state_change_flashes_its_row() {
    // The first snapshot flashes nothing.
    let model = working();
    assert!(!flashed(&model, "s1"));
    let (model, _) = feed(model, [Input::Tick(1000), status("/g/s1", "done")]);
    assert!(flashed(&model, "s1"));
    assert!(!flashed(&model, "s2"));
    let (model, _) = feed(model, [Input::Tick(2499)]);
    assert!(flashed(&model, "s1"));
    let (model, effects) = feed(model, [Input::Tick(2500)]);
    assert!(!flashed(&model, "s1"));
    assert!(effects.contains(&Effect::Draw), "{effects:?}");
    // A repeat is no change.
    let (model, _) = feed(model, [status("/g/s1", "done")]);
    assert!(!flashed(&model, "s1"));
    // A session not in the tab shown flashes too.
    let (model, _) = feed(model, [status("/h/t1", "waiting")]);
    assert!(flashed(&model, "t1"));
}

/// The cell of `glyph` in the panel row `name`.
fn glyph_cell(model: &Model, name: &str, glyph: &str) -> ratatui::buffer::Cell {
    let buf = buffer(model);
    let y = row_of(&buf, model, name);
    let x = (0..PANEL)
        .find(|x| buf[(*x, y)].symbol() == glyph)
        .unwrap_or_else(|| panic!("no {glyph} in {:?}", panel_line(&buf, y)));
    buf[(x, y)].clone()
}

#[test]
fn a_flash_lights_the_glyphs_too() {
    let (model, _) = feed(working(), [status("/g/s1", "waiting")]);
    let lit = glyph_cell(&model, "s1", "!");
    assert_eq!(lit.bg, FLASHED);
    // Its colour stays the state's.
    let (calm, _) = feed(model, [Input::Tick(2000)]);
    let still = glyph_cell(&calm, "s1", "!");
    assert_ne!(still.bg, FLASHED);
    assert_eq!(lit.fg, still.fg);
    // A project's rollup glyph too, as `home`'s row flashes for `t1`
    // folded away.
    let (model, _) = feed(
        calm,
        [
            Input::Key(PREFIX),
            key('t'),
            Input::Key(PREFIX),
            key('p'),
            key(' '),
            esc(),
            Input::Key(PREFIX),
            key('t'),
        ],
    );
    assert!(model.panel().folded.contains(&p("/h")));
    let (model, _) = feed(model, [status("/h/t1", "failed")]);
    let lit = glyph_cell(&model, "home", "\u{2717}");
    assert_eq!(lit.bg, FLASHED);
    let (calm, _) = feed(model, [Input::Tick(4000)]);
    assert_eq!(glyph_cell(&calm, "home", "\u{2717}").fg, lit.fg);
}

#[test]
fn a_flash_folded_away_lights_its_project_row() {
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            status("/h/t1", "idle"),
            live(),
            Input::Key(PREFIX),
            key('t'),
            Input::Key(PREFIX),
            key('p'),
            key(' '),
            esc(),
            Input::Key(PREFIX),
            key('t'),
            Input::Tick(0),
        ],
    );
    assert!(model.panel().folded.contains(&p("/h")));
    assert!(!flashed(&model, "home"));
    let (model, effects) = feed(model, [status("/h/t1", "done")]);
    assert!(flashed(&model, "home"));
    assert!(model.flashing(&p("/h")));
    // `godel`, open, does not.
    assert!(!flashed(&model, "godel"));
    // Its end asks a tick: `t1`, folded away, shows no age.
    assert_eq!(wakes(&effects), vec![1500], "{effects:?}");
    let (model, _) = feed(model, [Input::Tick(1500)]);
    assert!(!flashed(&model, "home"));
}

#[test]
fn a_flash_alone_asks_a_tick_for_its_end() {
    // `s2` done two hours before the rest, so its age asks a tick only at
    // the next hour.
    let (model, _) = feed(
        two_projects(),
        [
            status_at("/g/s1", "idle", 7200),
            status_at("/g/s2", "done", 0),
            status_at("/h/t1", "idle", 7200),
            live(),
            Input::Tick(1000),
        ],
    );
    let (model, effects) = feed(model, [status("/g/s2", "idle")]);
    assert!(flashed(&model, "s2"));
    assert_eq!(
        *wakes(&effects).last().expect("a wake"),
        1500,
        "{effects:?}"
    );
    let (_, effects) = feed(model, [Input::Tick(2500)]);
    assert!(effects.contains(&Effect::Draw), "{effects:?}");
    assert_eq!(wakes(&effects), Vec::<u64>::new(), "{effects:?}");
}

#[test]
fn a_new_session_or_project_is_toasted_and_flashed() {
    let model = home_at(working(), "/home/me");
    let (model, _) = feed(
        model,
        [started("/g/claude-2", "claude", "/home/me/shop-api")],
    );
    assert_eq!(
        model.toast(),
        Some("started claude-2 \u{b7} claude \u{b7} ~/shop-api")
    );
    // Its row flashes once the tree shows it.
    let (model, _) = feed(model, [session("/g/claude-2")]);
    assert!(flashed(&model, "claude-2"));
    // Outside the HOME, the folder whole; the HOME itself is `~`.
    let (model, _) = feed(working(), [started("/g/pi-1", "pi", "/work")]);
    assert_eq!(model.toast(), Some("started pi-1 \u{b7} pi \u{b7} /work"));
    let model = home_at(working(), "/home/me");
    let (model, _) = feed(model, [started("/g/pi-1", "pi", "/home/me")]);
    assert_eq!(model.toast(), Some("started pi-1 \u{b7} pi \u{b7} ~"));
    let (model, _) = feed(model, [started("/g/pi-2", "pi", "/home/meow")]);
    assert_eq!(
        model.toast(),
        Some("started pi-2 \u{b7} pi \u{b7} /home/meow")
    );
    // A project made.
    let label = Label::parse("shop").expect("a label");
    let shop = Folder::parse("/home/me/shop").expect("a folder");
    let made = Project {
        path: p("/s"),
        label: label.clone(),
        folder: shop.clone(),
    };
    let op = Op::Make {
        label,
        folder: shop,
    };
    let value = serde_json::to_value(made).expect("json");
    let (model, _) = feed(model, [Input::Answer(op, Reply::Value(value))]);
    assert_eq!(model.toast(), Some("made shop \u{b7} ~/shop"));
    let (model, _) = feed(model, [project("/s", "shop")]);
    assert!(flashed(&model, "shop"));
}

#[test]
fn ending_and_renaming_are_toasted() {
    let (model, _) = feed(
        working(),
        [Input::Answer(
            Op::End(p("/g/s2")),
            Reply::Value(Value::Null),
        )],
    );
    assert_eq!(model.toast(), Some("ended s2"));
    let rename = Op::Rename {
        path: p("/g/s2"),
        label: Label::parse("api").expect("a label"),
    };
    let (model, _) = feed(
        model,
        [Input::Answer(rename.clone(), Reply::Value(Value::Null))],
    );
    assert_eq!(model.toast(), Some("renamed to api"));
    // A refusal toasts nothing: the error says it.
    let (model, _) = feed(
        working(),
        [Input::Answer(rename, Reply::Refused("Unknown".into()))],
    );
    assert_eq!(model.toast(), None);
    assert!(model.error().is_some());
}

#[test]
fn a_session_not_drawn_in_the_tab_shown_toasts_its_news() {
    let (model, effects) = feed(working(), [status_at("/h/t1", "waiting", 0)]);
    assert_eq!(model.toast(), Some("t1 asks: Bash"));
    // The nudge stays as it was.
    assert!(
        effects.contains(&Effect::Notify("home/t1: needs you".into())),
        "{effects:?}"
    );
    let (model, _) = feed(model, [status_at("/h/t1", "done", 1)]);
    assert_eq!(model.toast(), Some("t1 finished"));
    let (model, _) = feed(model, [status_at("/h/t1", "failed", 2)]);
    assert_eq!(model.toast(), Some("t1 failed"));
    // A session in the tab shown not drawn as a pane toasts too.
    let (model, _) = feed(model, [status_at("/g/s2", "done", 3)]);
    assert_eq!(model.toast(), Some("s2 finished"));
    // One drawn there does not.
    let (model, _) = feed(working(), [status("/g/s1", "done")]);
    assert_eq!(model.toast(), None);
    // As the nudge, once a session and state in 30 s.
    let (model, _) = feed(
        working(),
        [
            status_at("/h/t1", "done", 0),
            status_at("/h/t1", "working", 5),
            Input::Tick(5_000),
            status_at("/h/t1", "done", 10),
        ],
    );
    assert_eq!(model.toast(), None);
    // Several in one step: the last wins.
    let (model, _) = feed(working(), [Input::Lost(Held::Status), Input::Tick(0)]);
    let (model, _) = feed(model, [Input::Tick(100)]);
    let (model, _) = feed(
        model,
        [
            status("/g/s1", "working"),
            status("/g/s2", "done"),
            status("/h/t1", "waiting"),
            live(),
        ],
    );
    assert_eq!(model.toast(), Some("t1 asks: Bash"));
}

#[test]
fn an_error_wins_the_foot_over_a_toast() {
    let rename = Op::Rename {
        path: p("/g/s2"),
        label: Label::parse("api").expect("a label"),
    };
    let (model, _) = feed(
        working(),
        [Input::Answer(rename, Reply::Value(Value::Null))],
    );
    let foot = TERM.rows - 1;
    let buf = buffer(&model);
    assert!(
        row_line(&buf, foot).starts_with("renamed to api "),
        "{:?}",
        row_line(&buf, foot)
    );
    assert_eq!(buf[(0, foot)].fg, ratatui::style::Color::Cyan);
    // The keys keep the room left, the menu's first.
    assert!(
        row_line(&buf, foot).contains(" Ctrl+Space "),
        "{:?}",
        row_line(&buf, foot)
    );
    let close = Op::Close(p("/x"));
    let (model, _) = feed(model, [Input::Answer(close, Reply::Failed("boom".into()))]);
    assert!(model.toast().is_some());
    let buf = buffer(&model);
    let line = row_line(&buf, foot);
    assert!(line.starts_with("close x failed: boom"), "{line:?}");
    assert!(!line.contains("renamed"), "{line:?}");
    // In the menu, the foot is the menu's.
    let (model, _) = feed(
        working(),
        [
            Input::Answer(Op::End(p("/g/s2")), Reply::Value(Value::Null)),
            Input::Key(PREFIX),
        ],
    );
    let line = row_line(&buffer(&model), foot);
    assert!(!line.contains("ended"), "{line:?}");
}

#[test]
fn a_toast_or_an_error_keeps_a_blank_before_the_keys() {
    let ended = Input::Answer(Op::End(p("/g/s2")), Reply::Value(Value::Null));
    let (toasted, _) = feed(working(), [ended]);
    let close = Input::Answer(Op::Close(p("/x")), Reply::Failed("boom".into()));
    let (failed, _) = feed(working(), [close]);
    for (model, note) in [(&toasted, "ended s2"), (&failed, "close x failed: boom")] {
        let note = u16::try_from(note.chars().count()).expect("short");
        for cols in 40..=200 {
            let placed = mux_frontend_tui::logic::chrome::foot(model, cols);
            let first = placed.first().expect("a key");
            assert!(
                first.x > note,
                "at {cols} columns the keys start at {}, the note ends at {note}",
                first.x
            );
        }
    }
}

#[test]
fn a_toast_ends_after_four_seconds() {
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            status("/h/t1", "idle"),
            live(),
            Input::Tick(1000),
        ],
    );
    let (model, effects) = feed(
        model,
        [Input::Answer(
            Op::End(p("/g/s2")),
            Reply::Value(Value::Null),
        )],
    );
    assert_eq!(wakes(&effects), vec![4000], "{effects:?}");
    let (model, _) = feed(model, [Input::Tick(4999)]);
    assert_eq!(model.toast(), Some("ended s2"));
    let (model, effects) = feed(model, [Input::Tick(5000)]);
    assert_eq!(model.toast(), None);
    assert!(effects.contains(&Effect::Draw), "{effects:?}");
    // A newer replaces it, and lasts its own four seconds.
    let (model, _) = feed(
        model,
        [
            Input::Answer(Op::End(p("/g/s2")), Reply::Value(Value::Null)),
            Input::Tick(7000),
            Input::Answer(Op::End(p("/g/s1")), Reply::Value(Value::Null)),
            Input::Tick(10_999),
        ],
    );
    assert_eq!(model.toast(), Some("ended s1"));
    let (model, _) = feed(model, [Input::Tick(11_000)]);
    assert_eq!(model.toast(), None);
}

/// The edges' `Tick` before an answer, after a long calm with no tick, times
/// its toast and flash from when it comes, so the next tick, as one before a
/// hub event, does not end them.
#[test]
fn a_toast_after_a_long_calm_is_timed_from_when_it_comes() {
    let (model, _) = feed(
        two_projects(),
        [
            status("/g/s1", "idle"),
            status("/g/s2", "idle"),
            status("/h/t1", "idle"),
            live(),
            Input::Tick(1000),
        ],
    );
    // Ten minutes on, the edges tick, then the answer comes.
    let (model, _) = feed(
        model,
        [
            Input::Tick(601_000),
            started("/g/claude-2", "claude", "/work"),
            Input::Tick(601_050),
            session("/g/claude-2"),
            Input::Tick(601_100),
        ],
    );
    assert_eq!(
        model.toast(),
        Some("started claude-2 \u{b7} claude \u{b7} /work")
    );
    assert!(flashed(&model, "claude-2"));
    let (model, _) = feed(model, [Input::Tick(605_000)]);
    assert_eq!(model.toast(), None);
}

#[test]
fn a_session_that_stops_drops_its_flash_and_toast() {
    let (model, _) = feed(working(), [status("/h/t1", "done")]);
    assert_eq!(model.toast(), Some("t1 finished"));
    assert!(flashed(&model, "t1"));
    let (model, _) = feed(model, [session_with("/h/t1", Status::Saved)]);
    assert_eq!(model.toast(), None);
    assert!(!flashed(&model, "t1"));
    // Its end's own toast stays.
    let (model, _) = feed(
        working(),
        [
            Input::Answer(Op::End(p("/h/t1")), Reply::Value(Value::Null)),
            session_with("/h/t1", Status::Saved),
        ],
    );
    assert_eq!(model.toast(), Some("ended t1"));
}
