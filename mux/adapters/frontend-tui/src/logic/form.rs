//! The form of a new session or project: one box with every field filled
//! in, so the common case is the prefix, a letter and Enter. Pure, as the
//! rest of `logic`: what the form needs from the machine reaches it through
//! the model.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use wire::Path;
use workspaces::{Folder, Label};

use super::model::{Agent, Model};

/// A form being filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    /// What it makes.
    pub kind: FormKind,
    /// The agent a new session runs; a project's form keeps it unused.
    pub agent: Agent,
    /// The folder, as typed.
    pub folder: String,
    /// The name, as typed or as it follows the agent or the folder.
    pub name: String,
    /// Whether the user typed in the name field, so it follows nothing.
    pub named: bool,
    /// The field the keys edit.
    pub at: FormField,
    /// The folder choice picked, of those listed.
    pub picked: usize,
    /// Why Enter made nothing, until the next key.
    pub error: Option<String>,
}

/// What a form makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormKind {
    /// A project.
    Project,
    /// A session in this project.
    Session(Path),
}

/// A field of a form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormField {
    /// The agent, picked, never typed.
    Agent,
    /// The folder.
    Folder,
    /// The name.
    Name,
}

/// What a key in a form leaves.
pub(crate) enum Outcome {
    /// The form, open still.
    Open(Form),
    /// Nothing: the form is cancelled.
    Cancelled,
    /// A session to start.
    Start {
        project: Path,
        label: Label,
        folder: Folder,
        agent: Agent,
    },
    /// A project to make.
    Make { label: Label, folder: Folder },
}

/// The name a new session of `agent` in `project` takes unless the user
/// types one: `{agent}-{n}`, the least `n` from 1 no process in the project
/// has as its label.
pub fn session_name(model: &Model, project: &Path, agent: Agent) -> String {
    let taken: Vec<&str> = (model.tree().iter())
        .filter(|(path, _)| path.is_below(project))
        .map(|(_, process)| process.label.as_str())
        .collect();
    (1u32..)
        .map(|n| format!("{}-{n}", agent.name()))
        .find(|name| !taken.contains(&name.as_str()))
        .unwrap_or_else(|| agent.name().to_string())
}

/// The agents found on `PATH`, in the order the form shows them.
fn found(model: &Model) -> Vec<Agent> {
    (Agent::all().into_iter())
        .filter(|a| model.agent_found(*a))
        .collect()
}

/// The form of a new session in `project`: the agent last started, or the
/// first found when it is not; the project's folder; and the name that
/// follows the agent.
pub(crate) fn session_form(model: &Model, project: Path) -> Form {
    let agent = if model.agent_found(model.agent) {
        model.agent
    } else {
        found(model).first().copied().unwrap_or(model.agent)
    };
    let folder = model
        .projects()
        .get(&project)
        .map_or(&model.opened, |p| &p.folder);
    let folder = folder.as_path().display().to_string();
    Form {
        name: session_name(model, &project, agent),
        kind: FormKind::Session(project),
        agent,
        folder,
        named: false,
        at: FormField::Agent,
        picked: 0,
        error: None,
    }
}

/// The fields of a form of `kind`, in the order Tab moves through them.
fn fields(kind: &FormKind) -> &'static [FormField] {
    match kind {
        FormKind::Project => &[FormField::Folder, FormField::Name],
        FormKind::Session(_) => &[FormField::Agent, FormField::Folder, FormField::Name],
    }
}

/// The field `by` fields on from `at`, round.
fn moved(kind: &FormKind, at: FormField, by: isize) -> FormField {
    let all = fields(kind);
    let here = all.iter().position(|f| *f == at).unwrap_or(0);
    let n = all.len().cast_signed();
    let to = (here.cast_signed() + by).rem_euclid(n);
    all[to.cast_unsigned()]
}

/// The agent found `by` places on from `agent`, round; `agent` when none is.
fn step_agent(model: &Model, agent: Agent, by: isize) -> Agent {
    let found = found(model);
    let Some(here) = found.iter().position(|a| *a == agent) else {
        return found.first().copied().unwrap_or(agent);
    };
    let n = found.len().cast_signed();
    found[(here.cast_signed() + by).rem_euclid(n).cast_unsigned()]
}

/// The agent found that `letter` starts, after `agent` when it starts it
/// too, so the letter of two goes round them; `agent` when none.
fn lettered(model: &Model, agent: Agent, letter: char) -> Agent {
    let starts = |a: &Agent| a.name().starts_with(letter);
    let found: Vec<Agent> = found(model).into_iter().filter(starts).collect();
    match found.iter().position(|a| *a == agent) {
        Some(here) => found[(here + 1) % found.len()],
        None => found.first().copied().unwrap_or(agent),
    }
}

/// The form with its name following what it follows, unless typed.
fn follow(model: &Model, mut form: Form) -> Form {
    if !form.named
        && let FormKind::Session(project) = &form.kind
    {
        form.name = session_name(model, project, form.agent);
    }
    form
}

/// Why a name typed is not a label.
fn not_a_name(text: &str) -> String {
    format!("{text:?} is not a name: 1 to 64 characters, none of them control or unseen")
}

/// A key in `form`.
pub(crate) fn key(model: &Model, mut form: Form, key: &KeyEvent) -> Outcome {
    form.error = None;
    let typing = !key.modifiers.intersects(!KeyModifiers::SHIFT);
    match (key.code, form.at) {
        (KeyCode::Esc, _) => return Outcome::Cancelled,
        (KeyCode::Enter, _) => return enter(model, form),
        (KeyCode::Tab, at) => form.at = moved(&form.kind, at, 1),
        (KeyCode::BackTab, at) => form.at = moved(&form.kind, at, -1),
        (KeyCode::Left, FormField::Agent) => form.agent = step_agent(model, form.agent, -1),
        (KeyCode::Right, FormField::Agent) => form.agent = step_agent(model, form.agent, 1),
        (KeyCode::Char(c), FormField::Agent) if typing => {
            form.agent = lettered(model, form.agent, c);
        }
        (KeyCode::Backspace, FormField::Folder) => {
            form.folder.pop();
        }
        (KeyCode::Char(c), FormField::Folder) if typing => form.folder.push(c),
        (KeyCode::Backspace, FormField::Name) => {
            form.name.pop();
            form.named = true;
        }
        (KeyCode::Char(c), FormField::Name) if typing => {
            form.name.push(c);
            form.named = true;
        }
        _ => {}
    }
    Outcome::Open(follow(model, form))
}

/// Text pasted into `form`: to the field at hand, but the agent, which is
/// picked.
pub(crate) fn paste(model: &Model, mut form: Form, text: &str) -> Form {
    let text = text.chars().filter(|c| !c.is_control());
    match form.at {
        FormField::Agent => {}
        FormField::Folder => form.folder.extend(text),
        FormField::Name => {
            form.name.extend(text);
            form.named = true;
        }
    }
    follow(model, form)
}

/// Enter: what the form makes, or the form, saying why it makes nothing.
fn enter(model: &Model, mut form: Form) -> Outcome {
    let session = matches!(form.kind, FormKind::Session(_));
    if session && found(model).is_empty() {
        let all: Vec<&str> = Agent::all().into_iter().map(Agent::name).collect();
        form.error = Some(format!("no agent found on PATH: {}", all.join(", ")));
        return Outcome::Open(form);
    }
    let Ok(folder) = Folder::parse(form.folder.trim()) else {
        form.error = Some(format!("{:?} is not an absolute folder", form.folder));
        return Outcome::Open(form);
    };
    let Ok(label) = Label::parse(form.name.as_str()) else {
        form.error = Some(not_a_name(&form.name));
        return Outcome::Open(form);
    };
    match form.kind {
        FormKind::Project => Outcome::Make { label, folder },
        FormKind::Session(project) => Outcome::Start {
            project,
            label,
            folder,
            agent: form.agent,
        },
    }
}
