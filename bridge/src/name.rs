//! The session's name in the agent, taken from its label in workspaces.

use serde_json::{Map, Value, json};

use crate::{Moment, Session};

/// What workspaces calls the session: its own label, and its project's where
/// it sits in one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// The session's label.
    pub label: String,
    /// Its project's label; none for a session an older build kept directly
    /// under `/`.
    pub project: Option<String>,
}

impl Named {
    /// The title the agent shows: `<project>/<label>`, or the label alone
    /// where there is no project.
    pub fn title(&self) -> String {
        match &self.project {
            Some(project) => format!("{project}/{}", self.label),
            None => self.label.clone(),
        }
    }
}

/// Where workspaces places the session: what it is called, its folder, and
/// the sessions beside it, in the same parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The session's label and its project's.
    pub named: Named,
    /// Where the session starts.
    pub folder: String,
    /// The other sessions in the same parent, in no order.
    pub siblings: Vec<Sibling>,
}

/// A session beside this one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sibling {
    /// Its path.
    pub session: Session,
    /// Its label.
    pub label: String,
    /// Whether its process runs.
    pub running: bool,
}

/// A title for the agent to take, at the hook event that can set it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retitle {
    event: &'static str,
    title: String,
}

impl Retitle {
    /// The title.
    pub fn title(&self) -> &str {
        &self.title
    }
}

/// The hook event `moment` came from, where that event can set a title.
fn titling(moment: &Moment) -> Option<&'static str> {
    match moment {
        Moment::Started => Some("SessionStart"),
        Moment::Prompted => Some("UserPromptSubmit"),
        _ => None,
    }
}

/// Whether `moment` can set the agent's title.
pub fn titles(moment: &Moment) -> bool {
    titling(moment).is_some()
}

/// Whether `moment` reads the session's name: to set the title, or to say
/// who the agent is in what it is told.
pub fn reads_name(moment: &Moment) -> bool {
    titles(moment) || matches!(moment, Moment::Compacted)
}

/// The title the agent shows now, as the hook's input gives it.
pub fn shown(event: &Value) -> Option<&str> {
    event.get("session_title").and_then(Value::as_str)
}

/// The title `moment` sets: the session's name, where the agent shows another
/// or none, and the moment can set one.
pub fn retitle(moment: &Moment, named: Option<&Named>, shown: Option<&str>) -> Option<Retitle> {
    let event = titling(moment)?;
    let title = named?.title();
    (shown != Some(title.as_str())).then_some(Retitle { event, title })
}

/// What the hook prints: what the agent is told, as plain text, where no title
/// is set; otherwise one JSON object that carries both, since the harness reads
/// a hook's output as JSON only when it is one object.
pub fn answer(told: Option<String>, retitle: Option<Retitle>) -> Option<String> {
    let Some(Retitle { event, title }) = retitle else {
        return told;
    };
    let mut output = Map::new();
    output.insert("hookEventName".into(), json!(event));
    if let Some(told) = told {
        output.insert("additionalContext".into(), json!(told));
    }
    output.insert("sessionTitle".into(), json!(title));
    Some(json!({ "hookSpecificOutput": output }).to_string())
}
