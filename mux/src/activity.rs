//! A session's activity as the view marks it: read from the status the
//! session publishes, ranked by how much it wants the user.

use serde_json::Value;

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
