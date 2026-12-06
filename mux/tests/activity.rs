//! A session's activity: read from the status the session publishes, ranked
//! by how much it wants the user, and news only when it moves into wanting
//! them.

use mux::{Activity, is_news, standing};
use serde_json::json;

const ALL: [Activity; 5] = [
    Activity::Idle,
    Activity::Working,
    Activity::Done,
    Activity::Failed,
    Activity::Waiting,
];

#[test]
fn a_status_reads_by_its_state() {
    for (value, activity) in [
        (json!({"state": "idle"}), Activity::Idle),
        (
            json!({"state": "working", "worked": true}),
            Activity::Working,
        ),
        (
            json!({"state": "waiting", "waiting_on": "Bash", "worked": false}),
            Activity::Waiting,
        ),
        (json!({"state": "done", "report": "ok"}), Activity::Done),
        (
            json!({"state": "done", "report": "missing"}),
            Activity::Done,
        ),
        (json!({"state": "failed"}), Activity::Failed),
    ] {
        assert_eq!(Activity::read(&value), Some(activity), "{value}");
    }
}

#[test]
fn an_ended_or_unknown_status_reads_as_none() {
    for value in [
        json!({"state": "ended"}),
        json!({"state": "dreaming"}),
        json!({"state": 3}),
        json!("working"),
        json!(null),
        json!({}),
    ] {
        assert_eq!(Activity::read(&value), None, "{value}");
    }
}

#[test]
fn the_most_urgent_ranks_first() {
    // waiting > failed > done > working > idle
    let mut ranked = ALL.to_vec();
    ranked.sort();
    ranked.reverse();
    assert_eq!(
        ranked,
        vec![
            Activity::Waiting,
            Activity::Failed,
            Activity::Done,
            Activity::Working,
            Activity::Idle
        ]
    );
}

#[test]
fn a_seen_done_or_failed_ranks_as_idle() {
    for activity in ALL {
        let expected = match activity {
            Activity::Done | Activity::Failed => Activity::Idle,
            other => other,
        };
        assert_eq!(standing(activity, true), expected, "{activity:?}");
        assert_eq!(standing(activity, false), activity, "{activity:?}");
    }
}

#[test]
fn every_activity_has_its_own_glyph() {
    let glyphs: Vec<&str> = ALL.iter().map(|a| a.glyph()).collect();
    for (i, glyph) in glyphs.iter().enumerate() {
        assert_eq!(glyph.chars().count(), 1, "{glyph}");
        assert!(!glyphs[i + 1..].contains(glyph), "{glyph} twice");
    }
}

#[test]
fn only_waiting_done_and_failed_call_the_user() {
    for activity in ALL {
        let calls = matches!(
            activity,
            Activity::Waiting | Activity::Done | Activity::Failed
        );
        assert_eq!(activity.calls(), calls, "{activity:?}");
    }
}

#[test]
fn only_a_move_into_a_call_is_news() {
    use Activity::*;
    let all = || ALL.into_iter().map(Some).chain([None]);
    for old in all() {
        for new in all() {
            assert_eq!(
                is_news(old, new),
                new.is_some_and(Activity::calls) && old != new,
                "{old:?} -> {new:?}"
            );
        }
    }
    assert!(is_news(Some(Working), Some(Waiting)));
    // A session first heard calling the user is news too.
    assert!(is_news(None, Some(Done)));
    assert!(!is_news(Some(Waiting), Some(Waiting)));
    assert!(!is_news(Some(Done), None));
}

#[test]
fn a_waiting_status_names_the_tool_it_waits_on() {
    let waiting = json!({"state": "waiting", "waiting_on": "Bash", "worked": true});
    assert_eq!(Activity::waiting_on(&waiting), Some("Bash".to_string()));
    // Only a waiting one, and only a name that is text.
    let working = json!({"state": "working", "waiting_on": "Bash"});
    assert_eq!(Activity::waiting_on(&working), None);
    assert_eq!(Activity::waiting_on(&json!({"state": "waiting"})), None);
    let odd = json!({"state": "waiting", "waiting_on": 3});
    assert_eq!(Activity::waiting_on(&odd), None);
}

#[test]
fn a_done_status_says_whether_it_owes_its_report() {
    let missing = json!({"state": "done", "report": "missing"});
    assert!(Activity::owes_report(&missing));
    assert!(!Activity::owes_report(
        &json!({"state": "done", "report": "ok"})
    ));
    // Only a done one, and a done that says nothing owes nothing.
    assert!(!Activity::owes_report(&json!({"state": "done"})));
    let working = json!({"state": "working", "report": "missing"});
    assert!(!Activity::owes_report(&working));
}

#[test]
fn a_working_status_says_whether_it_starts_a_turn() {
    let prompted = json!({"state": "working", "worked": false});
    assert!(Activity::starts_turn(&prompted));
    // A tool ran: the same turn goes on.
    let ran = json!({"state": "working", "worked": true});
    assert!(!Activity::starts_turn(&ran));
    // Only a working one, and one that says nothing of `worked` starts none.
    assert!(!Activity::starts_turn(&json!({"state": "working"})));
    let waiting = json!({"state": "waiting", "waiting_on": "Bash", "worked": false});
    assert!(!Activity::starts_turn(&waiting));
}

#[test]
fn working_spins_through_ten_frames_eight_a_second() {
    let frames: Vec<&str> = (0..10).map(|i| Activity::spinner(i * 125)).collect();
    assert_eq!(frames, mux::SPINNER);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(frame.chars().count(), 1, "{frame}");
        assert!(!frames[i + 1..].contains(frame), "{frame} twice");
        assert!(!ALL.iter().any(|a| a.glyph() == *frame), "{frame}");
    }
    // Within a frame it holds, and after the last the first comes again.
    assert_eq!(Activity::spinner(124), frames[0]);
    assert_eq!(Activity::spinner(1250), frames[0]);
}
