//! The bridge: ties an agent CLI, Claude Code, pi, opencode, Codex or agy, to godel
//! through the hub.
//!
//! It records a session's state as the harness reports moments, tells the
//! agent what to publish, and names the session in the agent after its label.
//! It also writes the guide any agent in a session reads, `godel guide`.
//! The contract is `bridge/docs/design.md`.

pub mod agy;
pub mod codex;
mod conversation;
mod guide;
pub mod identity;
mod moment;
mod name;
pub mod opencode;
pub mod pi;
mod settings;
mod told;

use std::collections::BTreeMap;
use std::future::Future;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wire::{Name, Path, Topic, schema_of};

pub use conversation::{
    Conversation, forks_claude, is_message, names_claude, names_opencode, resumes,
};
pub use guide::{board, page};
pub use moment::{EVENTS, Moment};
pub use name::{Named, Place, Retitle, Sibling, answer, reads_name, retitle, shown, titles};
pub use settings::{
    AUTO_MEMORY_OFF, BY_ID, HOOK_TIMEOUT, THEN, hook_by_id, is_hook, is_line, line_by_id,
};
pub use told::{LIMIT, rules, told};

/// The name of one of the bridge's own topics.
fn name(text: &str) -> Name {
    match Name::parse(text) {
        Ok(name) => name,
        Err(e) => unreachable!("{text:?} is one of the bridge's names: {e}"),
    }
}

/// The name every memory's name sits under, in a session and its project.
fn memories() -> Name {
    name("memory")
}

/// A session's path, which owns the bridge's topics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session(Path);

impl Session {
    /// The session at `path`; the root is the user, and no session.
    pub fn new(path: Path) -> Option<Session> {
        (!path.is_root()).then_some(Session(path))
    }

    /// The session's path, which every call is made as.
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The session's topic `name`, one of the bridge's own names.
    fn topic(&self, text: &str) -> Topic {
        Topic::new(self.0.clone(), name(text))
    }

    /// The session's project, whose topics it shares with every session in
    /// it; none for a session directly under `/`, which has no project.
    pub fn project(&self) -> Option<Path> {
        let parent = self.0.parent();
        (!parent.is_root()).then_some(parent)
    }

    /// The topic that keeps the conversation the session runs.
    pub fn conversation(&self) -> Topic {
        self.topic("conversation")
    }
}

impl std::fmt::Display for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A session's state, as the last moment left it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Status {
    /// Started, with no message yet.
    Idle,
    /// In a turn.
    Working {
        /// Whether a tool ran in this turn.
        worked: bool,
    },
    /// Stopped on a tool's permission.
    Waiting {
        /// The tool.
        waiting_on: String,
        /// Whether a tool ran in this turn.
        worked: bool,
    },
    /// The turn ended.
    Done {
        /// Whether the report the turn owes came.
        report: Mark,
    },
    /// The turn ended in an API error.
    Failed,
    /// The session ended.
    Ended,
}

/// Whether a turn's report came.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    /// It came, or the turn owed none.
    Ok,
    /// A tool ran, and no report followed the turn's start.
    Missing,
}

/// What the harness's status line gives; absent until it knows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    /// The estimated cost so far, at list price.
    pub cost_usd: Option<f64>,
    /// How full the conversation is, in percent.
    pub context_pct: Option<f64>,
    /// How much of the five-hour plan limit is used, in percent.
    pub limit_5h: Option<f64>,
    /// How much of the weekly plan limit is used, in percent.
    pub limit_week: Option<f64>,
}

impl Usage {
    /// The usage in the status line's input.
    pub fn read(line: &Value) -> Usage {
        let number = |pointer: &str| line.pointer(pointer).and_then(Value::as_f64);
        Usage {
            cost_usd: number("/cost/total_cost_usd"),
            context_pct: number("/context_window/used_percentage"),
            limit_5h: number("/rate_limits/five_hour/used_percentage"),
            limit_week: number("/rate_limits/seven_day/used_percentage"),
        }
    }

    /// The usage opencode's plugin or pi's extension sends, already in this
    /// shape; neither reports plan limits, so those stay absent.
    pub fn read_sent(input: &Value) -> Usage {
        let number = |key: &str| input.get(key).and_then(Value::as_f64);
        Usage {
            cost_usd: number("cost_usd"),
            context_pct: number("context_pct"),
            limit_5h: None,
            limit_week: None,
        }
    }
}

/// What a turn of real work leaves for the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Report {
    /// One line: where the work is.
    pub summary: String,
    /// What exists now, and where.
    pub produced: String,
    /// What was verified.
    pub checks: String,
    /// What is the user's to do, or empty.
    pub needs_you: String,
}

/// The whole current list of tasks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Tasks {
    /// Each task.
    pub tasks: Vec<Task>,
}

/// One task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Task {
    /// What it is.
    pub title: String,
    /// How far it is.
    pub state: TaskState,
}

/// How far a task is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    /// Not begun.
    Todo,
    /// Under way.
    Doing,
    /// Stopped on something.
    Blocked,
    /// Finished.
    Done,
}

/// A memory: what was learned, or that it is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Memory {
    /// Told to the agent.
    Kept {
        /// One line.
        title: String,
        /// The memory.
        text: String,
    },
    /// Its text is erased, and it is never told.
    Deleted,
}

impl Memory {
    /// The memory a value holds, or none where its shape is unknown.
    pub fn read(value: &Value) -> Option<Memory> {
        if value.get("deleted").and_then(Value::as_bool) == Some(true) {
            return Some(Memory::Deleted);
        }
        let text = |key: &str| Some(value.get(key)?.as_str()?.to_owned());
        Some(Memory::Kept {
            title: text("title")?,
            text: text("text")?,
        })
    }
}

/// An entry the hub holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Its event number, which only rises.
    pub seq: u64,
    /// The value.
    pub value: Value,
}

/// What the hub holds that a moment reads; what it could not read is absent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    /// The session's `status`.
    pub status: Option<Entry>,
    /// The session's `turn`.
    pub turn: Option<Entry>,
    /// The session's last `report`.
    pub report: Option<Entry>,
    /// The session's `tasks`.
    pub tasks: Option<Entry>,
    /// Each memory's topic and latest value: the session's own, then its
    /// project's.
    pub memories: Vec<(Topic, Value)>,
}

impl Held {
    fn status(&self) -> Option<Status> {
        let entry = self.status.as_ref()?;
        serde_json::from_value(entry.value.clone()).ok()
    }

    /// Whether a tool ran in this turn.
    fn worked(&self) -> bool {
        match self.status() {
            Some(Status::Working { worked } | Status::Waiting { worked, .. }) => worked,
            _ => false,
        }
    }

    /// Whether the last report followed the turn's start.
    fn reported(&self) -> bool {
        let turn = self.turn.as_ref().map_or(0, |entry| entry.seq);
        self.report.as_ref().is_some_and(|entry| entry.seq > turn)
    }
}

/// What a moment does to the hub and tells the agent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// What to publish, in order.
    pub publish: Vec<(Topic, Value)>,
    /// Whether the agent is told its rules and what the hub holds: the text
    /// also needs the session's name, read beside the hub, so `told` makes it.
    pub tell: bool,
}

/// The bridge's own topics and the schema each is declared with.
pub fn declares(session: &Session) -> Vec<(Topic, Value)> {
    let state = |shape: Value| json!({"kind": "State", "shape": shape});
    vec![
        (session.topic("status"), state(schema_of::<Status>())),
        (session.topic("turn"), state(json!({"type": "object"}))),
        (session.topic("usage"), state(schema_of::<Usage>())),
        (session.topic("tasks"), state(schema_of::<Tasks>())),
        (
            session.topic("report"),
            json!({"kind": "Series", "shape": schema_of::<Report>()}),
        ),
        (session.conversation(), state(schema_of::<Conversation>())),
    ]
}

/// What keeps the session's `conversation`: a start, which a resume, clear or
/// fork also is, and a prompt, so a session whose start was not kept is kept
/// at its next message. Keeping it ends a resume that was begun.
pub fn kept(
    session: &Session,
    moment: &Moment,
    conversation: Option<&Conversation>,
) -> Option<(Topic, Value)> {
    if !matches!(moment, Moment::Started | Moment::Prompted) {
        return None;
    }
    let value = serde_json::to_value(conversation?).ok()?;
    Some((session.conversation(), value))
}

/// What `moment` does, given what the hub holds.
pub fn step(session: &Session, moment: &Moment, held: &Held) -> Step {
    let status = |status: Status| {
        let value = serde_json::to_value(status).unwrap_or(Value::Null);
        (session.topic("status"), value)
    };
    let (publish, tell) = match moment {
        Moment::Started => (vec![status(Status::Idle)], true),
        Moment::Compacted => (Vec::new(), true),
        Moment::Prompted => (
            vec![
                (session.topic("turn"), json!({})),
                status(Status::Working { worked: false }),
            ],
            false,
        ),
        Moment::Asked { tool } => (
            vec![status(Status::Waiting {
                waiting_on: tool.clone(),
                worked: held.worked(),
            })],
            false,
        ),
        Moment::Ran => (vec![status(Status::Working { worked: true })], false),
        Moment::Stopped => {
            let owed = held.worked() && !held.reported();
            let report = if owed { Mark::Missing } else { Mark::Ok };
            (vec![status(Status::Done { report })], false)
        }
        Moment::Stumbled => (vec![status(Status::Failed)], false),
        Moment::Ended => (vec![status(Status::Ended)], false),
    };
    Step { publish, tell }
}

/// A call to the hub that did not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed(pub String);

/// The bridge's reach into the hub, as the session.
pub trait Topics: Send {
    /// Declares `topic` with `schema`; the same shape changes nothing.
    fn declare(
        &mut self,
        topic: &Topic,
        schema: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send;

    /// Publishes `value` to `topic`.
    fn publish(
        &mut self,
        topic: &Topic,
        value: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send;

    /// The latest entry of `topic`, if any.
    fn latest(
        &mut self,
        topic: &Topic,
    ) -> impl Future<Output = Result<Option<Entry>, Failed>> + Send;

    /// Each topic of exactly `owner` whose name is `prefix` or below it, and
    /// its latest value.
    fn below(
        &mut self,
        owner: &Path,
        prefix: &Name,
    ) -> impl Future<Output = Result<Vec<(Topic, Value)>, Failed>> + Send;
}

async fn held<T: Topics>(topics: &mut T, session: &Session, moment: &Moment) -> Held {
    let mut held = Held::default();
    match moment {
        Moment::Started | Moment::Compacted => {
            held.tasks = topics.latest(&session.topic("tasks")).await.unwrap_or(None);
            held.report = topics
                .latest(&session.topic("report"))
                .await
                .unwrap_or(None);
            // The session's own, then its project's, which every session in
            // the project shares; a session under `/` has no project.
            held.memories = topics
                .below(session.path(), &memories())
                .await
                .unwrap_or_default();
            if let Some(project) = session.project() {
                let shared = topics.below(&project, &memories()).await;
                held.memories.extend(shared.unwrap_or_default());
            }
        }
        Moment::Asked { .. } => {
            held.status = topics
                .latest(&session.topic("status"))
                .await
                .unwrap_or(None);
        }
        Moment::Stopped => {
            held.status = topics
                .latest(&session.topic("status"))
                .await
                .unwrap_or(None);
            held.turn = topics.latest(&session.topic("turn")).await.unwrap_or(None);
            held.report = topics
                .latest(&session.topic("report"))
                .await
                .unwrap_or(None);
        }
        Moment::Prompted | Moment::Ran | Moment::Stumbled | Moment::Ended => {}
    }
    held
}

/// Runs `moment`, in `conversation`, and gives what the hub holds where the
/// moment tells the agent. A call that fails is left behind, so the agent is
/// told what it can be whatever the hub does.
pub async fn run<T: Topics>(
    topics: &mut T,
    session: &Session,
    moment: &Moment,
    conversation: Option<&Conversation>,
) -> Option<Held> {
    if matches!(moment, Moment::Started | Moment::Prompted) {
        // A refused declare leaves the others; the deadline bounds a hub
        // that does not answer.
        for (topic, schema) in declares(session) {
            let _ = topics.declare(&topic, schema).await;
        }
    }
    let held = held(topics, session, moment).await;
    let step = step(session, moment, &held);
    let kept = kept(session, moment, conversation);
    // The status goes first, so a conversation the hub refuses never holds it up.
    for (topic, value) in step.publish.into_iter().chain(kept) {
        if topics.publish(&topic, value).await.is_err() {
            break;
        }
    }
    step.tell.then_some(held)
}

/// The bridge's reach into workspaces, as the session: where it is placed.
pub trait Names: Send {
    /// The session's label, its project's, its folder and the sessions beside
    /// it; none where workspaces does not list the session.
    fn place(
        &mut self,
        session: &Session,
    ) -> impl Future<Output = Result<Option<Place>, Failed>> + Send;
}

/// Where workspaces places the session, read from `names` only at a moment
/// that reads the name; a call that fails gives none, so the agent goes on as
/// it is named.
pub async fn place<N: Names>(names: &mut N, session: &Session, moment: &Moment) -> Option<Place> {
    if !reads_name(moment) {
        return None;
    }
    names.place(session).await.ok().flatten()
}

/// What a hook produces for its agent harness: the text written to stdout, if
/// any, and any title to apply out-of-band when the harness does not take
/// titles on stdout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookAnswer {
    /// Text written to stdout for the agent harness, if any.
    pub stdout: Option<String>,
    /// Title to apply out-of-band (`codex` via its shared server, `agy` via
    /// ConversationService).
    pub retitle: Option<String>,
}

/// What the hook prints for `moment`: what the agent is told, where `held`
/// is what the hub holds for a moment that tells, and the title it takes.
pub fn said(
    session: &Session,
    moment: &Moment,
    held: Option<&Held>,
    place: Option<&Place>,
    shown: Option<&str>,
) -> HookAnswer {
    let named = place.map(|place| &place.named);
    let told = held.map(|held| told(session, named, held));
    HookAnswer {
        stdout: answer(told, retitle(moment, named, shown)),
        retitle: None,
    }
}

/// What the hook answers for `moment` when Codex sent it: what the agent is
/// told, as plain text on stdout, and the session title to apply out-of-band
/// on `Started` and `Prompted`.
pub fn said_codex(
    session: &Session,
    moment: &Moment,
    held: Option<&Held>,
    place: Option<&Place>,
) -> HookAnswer {
    let named = place.map(|place| &place.named);
    HookAnswer {
        stdout: held.map(|held| told(session, named, held)),
        retitle: retitle(moment, named, None).map(|retitle| retitle.title().to_owned()),
    }
}

/// What the hook answers for a moment agy sent: what the agent is told, as a
/// system message in the one object agy reads, and the session title to apply
/// out-of-band on `Started` and `Prompted`.
pub fn said_agy(
    session: &Session,
    moment: &Moment,
    held: Option<&Held>,
    place: Option<&Place>,
) -> HookAnswer {
    let named = place.map(|place| &place.named);
    HookAnswer {
        stdout: Some(agy::answer(held.map(|held| told(session, named, held)))),
        retitle: retitle(moment, named, None).map(|retitle| retitle.title().to_owned()),
    }
}

/// What the hook prints for `moment` when pi sent it: as [`said`], in the
/// shape the pi extension reads.
pub fn said_pi(
    session: &Session,
    moment: &Moment,
    held: Option<&Held>,
    place: Option<&Place>,
    shown: Option<&str>,
) -> HookAnswer {
    let named = place.map(|place| &place.named);
    let told = held.map(|held| told(session, named, held));
    let title = retitle(moment, named, shown).map(|retitle| retitle.title().to_owned());
    HookAnswer {
        stdout: pi::answer(told, title),
        retitle: None,
    }
}

/// The guide's page for `session`, read as the session: its place from
/// workspaces, then the status of each sibling the page lists that runs,
/// from the hub. A read that fails leaves its part out.
pub async fn guide<N: Names, T: Topics>(
    names: &mut N,
    topics: &mut T,
    session: &Session,
) -> String {
    let place = names.place(session).await.ok().flatten();
    let mut statuses = BTreeMap::new();
    if let Some(place) = &place {
        for sibling in guide::shown(place) {
            if !sibling.running {
                continue;
            }
            let held = topics.latest(&sibling.session.topic("status")).await;
            let status = held
                .ok()
                .flatten()
                .and_then(|entry| serde_json::from_value::<Status>(entry.value).ok());
            if let Some(status) = status {
                statuses.insert(sibling.session.path().clone(), status);
            }
        }
    }
    page(session, place.as_ref(), &statuses)
}

/// What a tool's confirmation no longer pending leaves, given the session's
/// `status`: the turn working again, with what it had worked, where the
/// session was waiting; nothing otherwise.
pub fn answered(session: &Session, status: Option<&Entry>) -> Option<(Topic, Value)> {
    let held: Status = serde_json::from_value(status?.value.clone()).ok()?;
    let Status::Waiting { worked, .. } = held else {
        return None;
    };
    let value = serde_json::to_value(Status::Working { worked }).ok()?;
    Some((session.topic("status"), value))
}

/// Publishes [`answered`] of the session's status, where it waits.
pub async fn confirmed<T: Topics>(topics: &mut T, session: &Session) {
    let status = topics
        .latest(&session.topic("status"))
        .await
        .unwrap_or(None);
    if let Some((topic, value)) = answered(session, status.as_ref()) {
        // The next moment corrects a status the hub did not take.
        let _ = topics.publish(&topic, value).await;
    }
}

/// Publishes the status line's `usage` to the hub.
pub async fn line<T: Topics>(topics: &mut T, session: &Session, usage: &Usage) {
    let value = serde_json::to_value(usage).unwrap_or(Value::Null);
    // The status line continues whatever the hub does.
    let _ = topics.publish(&session.topic("usage"), value).await;
}

/// What the hook prints for a moment opencode's plugin sent: as [`said`], in
/// the shape the plugin reads.
pub fn said_opencode(
    session: &Session,
    moment: &Moment,
    held: Option<&Held>,
    place: Option<&Place>,
    shown: Option<&str>,
) -> HookAnswer {
    let named = place.map(|place| &place.named);
    let told = held.map(|held| told(session, named, held));
    let title = retitle(moment, named, shown).map(|retitle| retitle.title().to_owned());
    HookAnswer {
        stdout: opencode::answer(told, title),
        retitle: None,
    }
}
