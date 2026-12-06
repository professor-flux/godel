//! A session's activity as the view marks it: read from the status the
//! session publishes, ranked by how much it wants the user.

use serde_json::Value;

/// The working spinner's frames, in order.
pub const SPINNER: [&str; 10] = [
    "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}", "\u{2827}",
    "\u{2807}", "\u{280f}",
];

/// How long each spinner frame shows, in milliseconds: 8 a second.
pub const SPIN_MS: u64 = 125;

/// What a session is doing, as its own status says; declared from the least
/// urgent to the most, so the order is the urgency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Activity {
    /// Started, or between turns.
    Idle,
    /// In a turn.
    Working,
    /// Its turn ended.
    Done,
    /// Its turn ended in an error.
    Failed,
    /// Stopped until the user answers it.
    Waiting,
}

impl Activity {
    /// The activity a session's published status gives, by its `state`; an
    /// ended session, and a value of any other shape, has none.
    pub fn read(status: &Value) -> Option<Activity> {
        match status.get("state")?.as_str()? {
            "idle" => Some(Activity::Idle),
            "working" => Some(Activity::Working),
            "waiting" => Some(Activity::Waiting),
            "done" => Some(Activity::Done),
            "failed" => Some(Activity::Failed),
            _ => None,
        }
    }

    /// The tool a waiting status says the session waits on: its
    /// `waiting_on`; none for any other state, or when it names none.
    pub fn waiting_on(status: &Value) -> Option<String> {
        if Activity::read(status)? != Activity::Waiting {
            return None;
        }
        Some(status.get("waiting_on")?.as_str()?.to_string())
    }

    /// Whether a done status says the turn owes the report it did not send:
    /// its `report` is `missing`; false for any other state.
    pub fn owes_report(status: &Value) -> bool {
        Activity::read(status) == Some(Activity::Done)
            && status.get("report").and_then(Value::as_str) == Some("missing")
    }

    /// Whether a working status starts a turn: its `worked` is false, which
    /// the bridge publishes only on a prompt; false for any other state.
    pub fn starts_turn(status: &Value) -> bool {
        Activity::read(status) == Some(Activity::Working)
            && status.get("worked").and_then(Value::as_bool) == Some(false)
    }

    /// Its mark: one character, its own, read without colour.
    pub fn glyph(self) -> &'static str {
        match self {
            Activity::Idle => "\u{25cb}",
            Activity::Working => "\u{25cf}",
            Activity::Done => "\u{2713}",
            Activity::Failed => "\u{2717}",
            Activity::Waiting => "!",
        }
    }

    /// The frame of the working spinner at `now_ms`: a braille dot pattern
    /// of [`SPINNER`], one each [`SPIN_MS`] milliseconds.
    pub fn spinner(now_ms: u64) -> &'static str {
        let at = (now_ms / SPIN_MS) % SPINNER.len() as u64;
        SPINNER[usize::try_from(at).unwrap_or(0)]
    }

    /// What it says of the session to the user.
    pub fn words(self) -> &'static str {
        match self {
            Activity::Idle => "idle",
            Activity::Working => "working",
            Activity::Done => "done",
            Activity::Failed => "failed",
            Activity::Waiting => "needs you",
        }
    }

    /// Whether it calls the user: waiting for them, done or failed.
    pub fn calls(self) -> bool {
        matches!(self, Activity::Waiting | Activity::Done | Activity::Failed)
    }
}

/// How a session ranks: its activity, but a done or failed the user has seen
/// is idle.
pub fn standing(activity: Activity, seen: bool) -> Activity {
    match activity {
        Activity::Done | Activity::Failed if seen => Activity::Idle,
        other => other,
    }
}

/// Whether a session going from `old` to `new` is news to the user: a move
/// into an activity that calls them, from any other or from none.
pub fn is_news(old: Option<Activity>, new: Option<Activity>) -> bool {
    new.is_some_and(Activity::calls) && old != new
}
