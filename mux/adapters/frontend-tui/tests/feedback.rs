//! The panel's feedback: when each session's state last changed, the tool it
//! waits on, and, from them, what the panel says of each session.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hub::{Entry, Event as Heard, Seq, Time, Version};
use mux::View;
use mux_frontend_tui::logic::chrome::age_text;
use mux_frontend_tui::{Effect, Input, Model, start, step};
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

#[allow(dead_code)]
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
