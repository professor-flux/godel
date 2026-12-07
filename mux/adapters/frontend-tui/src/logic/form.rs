//! The form of a new session or project: one box with every field filled
//! in, so the common case is the prefix, a letter and Enter. Pure, as the
//! rest of `logic`: the folders on disk reach it as an `Input::Listed` the
//! edges send after an `Effect::List`, and the agents on `PATH` through the
//! model.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use wire::Path;
use workspaces::{Folder, Label};

use super::model::{Agent, LISTED, Model};

/// A form being filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    /// What it makes.
    pub kind: FormKind,
    /// The agent a new session runs; a project's form keeps it unused.
    pub agent: Agent,
    /// The folder field's text: the folder filled in until a key is typed
    /// in it, then what the user typed, which filters the folders listed.
    pub folder: String,
    /// The name, as typed or as it follows the agent or the folder.
    pub name: String,
    /// Whether the user typed in the name field, so it follows nothing.
    pub named: bool,
    /// The field the keys edit.
    pub at: FormField,
    /// The folder picked with the arrows or the mouse, by its path, so a
    /// list that changes under it keeps it; none until one is.
    pub picked: Option<String>,
    /// Why Enter made nothing, until the next key.
    pub error: Option<String>,
    /// Whether the user typed in the folder field; until then it lists
    /// every folder known, and the first key typed takes the place of the
    /// folder filled in.
    pub folder_typed: bool,
    /// The listing asked of the edges for the folder typed, and its answer.
    pub(crate) listing: Listing,
}

/// The listing of the folder part of what is typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Listing {
    /// None asked: nothing typed is a path.
    None,
    /// Asked of this folder, of the names with this start, and not answered
    /// yet.
    Asked(Want),
    /// Answered: the folder as the disk spells it, and the folders in it,
    /// or none when it cannot be read.
    Answered {
        asked: Want,
        real: PathBuf,
        entries: Option<Vec<String>>,
    },
}

/// A listing asked: a folder, and the start of the names in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub(crate) dir: PathBuf,
    pub(crate) start: String,
}

impl Want {
    /// Whether the names this listing asks for hold every one `other`
    /// does: of the same folder, `other`'s start goes on from this one's,
    /// case ignored, as the edges ignore it, and a hidden name `other` asks
    /// for is one this asks for too.
    fn holds(&self, other: &Want) -> bool {
        self.dir == other.dir
            && (other.start.to_lowercase()).starts_with(&self.start.to_lowercase())
            && (!self.start.is_empty() || !other.start.starts_with('.'))
    }
}

impl Listing {
    /// Whether the listing asked, or answered, serves `want`: answered, its
    /// names do unless the edges may have cut them and more is typed.
    fn serves(&self, want: &Want) -> bool {
        match self {
            Listing::None => false,
            Listing::Asked(asked) => asked.holds(want),
            Listing::Answered { asked, entries, .. } => {
                let cut = entries.as_ref().is_some_and(|e| e.len() >= LISTED);
                asked.holds(want) && (asked.start == want.start || !cut)
            }
        }
    }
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

/// A folder the form offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Its absolute path.
    pub path: String,
    /// What it is to the form: `(project)` for the project's own folder,
    /// `(here)` for the folder the view was opened from.
    pub hint: Option<&'static str>,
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
        .chain(claimed(model, project))
        .collect();
    (1u32..)
        .map(|n| format!("{}-{n}", agent.name()))
        .find(|name| !taken.contains(&name.as_str()))
        .unwrap_or_else(|| agent.name().to_string())
}

/// The labels the makes and starts under way under `parent` claim.
fn claimed<'a>(model: &'a Model, parent: &'a Path) -> impl Iterator<Item = &'a str> {
    (model.claimed.iter())
        .filter(move |claim| claim.parent == *parent)
        .map(|claim| claim.label.as_str())
}

/// Whether a child of `parent`, a process or a project, has `label`, or a
/// make or start under way under it claims it: workspaces refuses a sibling
/// the same label.
fn taken(model: &Model, parent: &Path, label: &str) -> bool {
    let child = |path: &Path| path.parent() == *parent && !path.is_root();
    (model.tree().iter())
        .filter(|(path, _)| child(path))
        .map(|(_, process)| process.label.as_str())
        .chain(
            (model.projects().iter())
                .filter(|(path, _)| child(path))
                .map(|(_, project)| project.label.as_str()),
        )
        .chain(claimed(model, parent))
        .any(|other| other == label)
}

/// `typed` as an absolute path: `~` and `~/…` from `home`, else the text
/// when it is absolute; none for any other.
pub fn expand(home: Option<&str>, typed: &str) -> Option<PathBuf> {
    let home = home.filter(|h| h.starts_with('/'));
    match typed.strip_prefix('~') {
        Some("") => home.map(PathBuf::from),
        Some(rest) if rest.starts_with('/') => {
            home.map(|h| PathBuf::from(format!("{}{rest}", h.trim_end_matches('/'))))
        }
        Some(_) => None,
        None if typed.starts_with('/') => Some(PathBuf::from(typed)),
        None => None,
    }
}

/// `path` without the `/` it may end in, but `/` itself.
fn normal(path: &str) -> String {
    match path.trim_end_matches('/') {
        "" => "/".to_string(),
        kept => kept.to_string(),
    }
}

/// What the folder field's text asks of the list.
enum Typed {
    /// Every folder known: nothing typed yet, or the field cleared.
    All,
    /// Folders whose path holds these letters in order.
    Letters(String),
    /// A path from `/` or `~`, made absolute.
    Path(PathBuf),
    /// A path that is not absolute once `~` is expanded: no folder.
    Not,
}

fn typed(model: &Model, form: &Form) -> Typed {
    let text = form.folder.trim();
    if !form.folder_typed || text.is_empty() {
        return Typed::All;
    }
    if text.starts_with(['/', '~']) {
        return match expand(model.user_home(), text) {
            Some(at) => Typed::Path(at),
            None => Typed::Not,
        };
    }
    if text.contains('/') {
        Typed::Not
    } else {
        Typed::Letters(text.to_string())
    }
}

/// The listing the form wants of the edges: the folder part of a path
/// typed, the whole of it when it ends in `/`, of the names that start with
/// its last part.
pub(crate) fn wanted(model: &Model, form: &Form) -> Option<Want> {
    let Typed::Path(at) = typed(model, form) else {
        return None;
    };
    // By the text, not `Path::parent`, which drops a last `.`.
    let at = at.display().to_string();
    let cut = at.rfind('/')?;
    Some(Want {
        dir: PathBuf::from(normal(&at[..=cut])),
        start: at[cut + 1..].to_string(),
    })
}

/// Whether `letters` are in `text` in order, case ignored.
pub(crate) fn letters_in(letters: &str, text: &str) -> bool {
    let mut text = text.chars().flat_map(char::to_lowercase);
    letters
        .chars()
        .flat_map(char::to_lowercase)
        .all(|l| text.any(|t| t == l))
}

/// The listing answered that serves what the form now wants: the folder
/// as the disk spells it, and its folders, none when it cannot be read.
fn answered<'a>(model: &Model, form: &'a Form) -> Option<(&'a PathBuf, &'a Option<Vec<String>>)> {
    let want = wanted(model, form)?;
    match &form.listing {
        Listing::Answered { real, entries, .. } if form.listing.serves(&want) => {
            Some((real, entries))
        }
        _ => None,
    }
}

/// The path typed, `at`, as the disk spells it: its folder part as the
/// listing that serves it answered it, the rest as typed.
fn on_disk(model: &Model, form: &Form, at: &std::path::Path) -> String {
    let typed = at.display().to_string();
    let (Some((real, _)), Listing::Answered { asked, .. }) = (answered(model, form), &form.listing)
    else {
        return typed;
    };
    let dir = asked.dir.display().to_string();
    let rest = match typed.strip_prefix(dir.trim_end_matches('/')) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest,
        _ => return typed,
    };
    format!("{}{rest}", real.display().to_string().trim_end_matches('/'))
}

/// The folders the form offers, in its groups: for a session, its
/// project's folder, then the folders of every project and session, then
/// the view's own; for a project, the view's own first, then the rest; then
/// the folders a listing of the path typed found. Each folder once, the
/// first kept; filtered by the letters typed, in order, case ignored; a
/// path typed that names one of them comes first.
pub fn folder_choices(model: &Model, form: &Form) -> Vec<Choice> {
    let text = |folder: &Folder| folder.as_path().display().to_string();
    let here = Choice {
        path: text(&model.opened),
        hint: Some("(here)"),
    };
    let known = (model.projects().values().map(|p| text(&p.folder)))
        .chain(
            (model.tree().values())
                .filter(|p| p.kind == workspaces::Kind::Session)
                .map(|p| text(&p.folder)),
        )
        .map(|path| Choice { path, hint: None });
    let mut all: Vec<Choice> = match &form.kind {
        FormKind::Session(project) => {
            let own = model.projects().get(project).map(|p| Choice {
                path: text(&p.folder),
                hint: Some("(project)"),
            });
            own.into_iter().chain(known).chain([here]).collect()
        }
        FormKind::Project => [here].into_iter().chain(known).collect(),
    };
    let typed = typed(model, form);
    if let Some((real, Some(entries))) = answered(model, form) {
        let dir = real.display().to_string();
        let under = |name: &String| normal(&format!("{}/{name}", dir.trim_end_matches('/')));
        let found = std::iter::once(normal(&dir)).chain(entries.iter().map(under));
        all.extend(found.map(|path| Choice { path, hint: None }));
    }
    let mut seen = std::collections::BTreeSet::new();
    all.retain(|c| seen.insert(c.path.clone()));
    match &typed {
        Typed::All => {}
        Typed::Not => all.clear(),
        Typed::Letters(letters) => all.retain(|c| letters_in(letters, &c.path)),
        Typed::Path(at) => {
            let start = on_disk(model, form, at);
            let exact = normal(&start);
            let start = start.to_lowercase();
            all.retain(|c| c.path == exact || c.path.to_lowercase().starts_with(&start));
            // Stable: the rest keep their order.
            all.sort_by_key(|c| c.path != exact);
        }
    }
    all
}

/// The row of `choices` Enter makes in, and the list lights: the folder
/// picked, none when it is no longer listed, so another is never made in in
/// its place; else, for a path typed, that path when it is listed, and none
/// when it is not, so a folder that only starts with it is never made in
/// unpicked; else the first.
fn row_in(model: &Model, form: &Form, choices: &[Choice]) -> Option<usize> {
    let at = |path: &str| choices.iter().position(|c| c.path == path);
    if let Some(picked) = &form.picked {
        return at(picked);
    }
    match typed(model, form) {
        Typed::Path(path) => at(&normal(&on_disk(model, form, &path))),
        Typed::Not => None,
        Typed::All | Typed::Letters(_) => (!choices.is_empty()).then_some(0),
    }
}

/// The row of [`folder_choices`] Enter makes in, if any.
pub fn picked_row(model: &Model, form: &Form) -> Option<usize> {
    row_in(model, form, &folder_choices(model, form))
}

/// The folder Enter makes in, if any.
fn target(model: &Model, form: &Form) -> Option<String> {
    let choices = folder_choices(model, form);
    let row = row_in(model, form, &choices)?;
    choices.into_iter().nth(row).map(|c| c.path)
}

/// Whether the folder typed is known not to be there: a path not absolute,
/// or letters or a path no folder listed matches once its folder's listing
/// answered. A path some folder only starts with is not, as more typed may
/// reach it.
pub fn folder_missing(model: &Model, form: &Form) -> bool {
    let none = || folder_choices(model, form).is_empty();
    match typed(model, form) {
        Typed::All => false,
        Typed::Not => true,
        Typed::Letters(_) => none(),
        Typed::Path(..) => matches!(form.listing, Listing::Answered { .. }) && none(),
    }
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
    let form = Form {
        name: String::new(),
        kind: FormKind::Session(project),
        agent,
        folder,
        named: false,
        at: FormField::Agent,
        picked: None,
        error: None,
        folder_typed: false,
        listing: Listing::None,
    };
    settle(model, form)
}

/// The form of a new project: at its folder, which lists the view's own
/// folder first, picked; and the name that follows the folder.
pub(crate) fn project_form(model: &Model) -> Form {
    let form = Form {
        name: String::new(),
        kind: FormKind::Project,
        agent: model.agent,
        folder: String::new(),
        named: false,
        at: FormField::Folder,
        picked: None,
        error: None,
        folder_typed: false,
        listing: Listing::None,
    };
    settle(model, form)
}

/// The fields of a form of `kind`, in the order Tab moves through them.
pub(crate) fn fields(kind: &FormKind) -> &'static [FormField] {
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

/// The agent found that `letter` starts, in either case, after `agent` when it starts it
/// too, so the letter of two goes round them; `agent` when none.
fn lettered(model: &Model, agent: Agent, letter: char) -> Agent {
    let letter = letter.to_ascii_lowercase();
    let starts = |a: &Agent| a.name().starts_with(letter);
    let found: Vec<Agent> = found(model).into_iter().filter(starts).collect();
    match found.iter().position(|a| *a == agent) {
        Some(here) => found[(here + 1) % found.len()],
        None => found.first().copied().unwrap_or(agent),
    }
}

/// The form with its name following what it follows unless typed: a
/// session's its agent, a project's the last part of its folder.
pub(crate) fn settle(model: &Model, mut form: Form) -> Form {
    if form.named {
        return form;
    }
    form.name = match &form.kind {
        FormKind::Session(project) => session_name(model, project, form.agent),
        FormKind::Project => {
            let folder = target(model, &form).or_else(|| {
                expand(model.user_home(), form.folder.trim()).map(|p| p.display().to_string())
            });
            let folder = folder.map(|f| normal(&f)).unwrap_or_default();
            folder.rsplit('/').next().unwrap_or_default().to_string()
        }
    };
    form
}

/// The folder field's text with `text` typed at its end, or in place of the
/// folder filled in when nothing was typed in it yet.
fn type_folder(form: &mut Form, text: impl Iterator<Item = char>) {
    if !form.folder_typed {
        form.folder.clear();
        form.folder_typed = true;
    }
    form.folder.extend(text);
    form.picked = None;
}

/// What Tab completes the folder typed to, as a shell does: the part every
/// folder listed that starts with it, case ignored, shares, or one alone
/// whole and into it, in the folders' case; none when that changes nothing.
fn completed(model: &Model, form: &Form) -> Option<String> {
    if !matches!(typed(model, form), Typed::Path(..)) {
        return None;
    }
    let text = form.folder.as_str();
    let said = |path: String| {
        if text.starts_with('~') {
            model.tilde_text(&path)
        } else {
            path
        }
    };
    let lower = text.to_lowercase();
    let starting: Vec<String> = (folder_choices(model, form).into_iter())
        .map(|c| said(c.path))
        .filter(|path| path.to_lowercase().starts_with(&lower))
        .collect();
    match starting.as_slice() {
        [] => None,
        [one] if one == text || normal(one) == normal(text) => None,
        [one] => Some(format!("{}/", normal(one))),
        [first, rest @ ..] => {
            let shared = rest.iter().fold(first.len(), |len, other| {
                (first.char_indices().zip(other.chars()))
                    .find(|((_, a), b)| a != b)
                    .map_or(len.min(other.len()), |((at, _), _)| len.min(at))
            });
            let more = &first[..shared];
            (more.len() >= text.len() && more != text).then(|| more.to_string())
        }
    }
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
        (KeyCode::Tab, FormField::Folder) if let Some(more) = completed(model, &form) => {
            form.folder = more;
            form.picked = None;
        }
        (KeyCode::Tab, at) => form.at = moved(&form.kind, at, 1),
        (KeyCode::BackTab, at) => form.at = moved(&form.kind, at, -1),
        (KeyCode::Left, FormField::Agent) => form.agent = step_agent(model, form.agent, -1),
        (KeyCode::Right, FormField::Agent) => form.agent = step_agent(model, form.agent, 1),
        (KeyCode::Char(c), FormField::Agent) if typing => {
            form.agent = lettered(model, form.agent, c);
        }
        (KeyCode::Down, FormField::Folder) => form.picked = pick(model, &form, 1),
        (KeyCode::Up, FormField::Folder) => form.picked = pick(model, &form, -1),
        (KeyCode::Backspace, FormField::Folder) => {
            if form.folder_typed {
                form.folder.pop();
                form.picked = None;
            } else {
                type_folder(&mut form, std::iter::empty());
            }
        }
        (KeyCode::Char(c), FormField::Folder) if typing => type_folder(&mut form, [c].into_iter()),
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
    Outcome::Open(settle(model, form))
}

/// The folder `by` rows on from the row Enter makes in, round; from none,
/// the first going down and the last going up; none when none is listed.
fn pick(model: &Model, form: &Form, by: isize) -> Option<String> {
    let choices = folder_choices(model, form);
    let n = choices.len().cast_signed();
    if n == 0 {
        return form.picked.clone();
    }
    let to = match row_in(model, form, &choices) {
        Some(row) => (row.cast_signed() + by).rem_euclid(n),
        None if by > 0 => 0,
        None => n - 1,
    };
    choices.into_iter().nth(to.cast_unsigned()).map(|c| c.path)
}

/// Text pasted into `form`: to the field at hand, but the agent, which is
/// picked.
pub(crate) fn paste(model: &Model, mut form: Form, text: &str) -> Form {
    let text = text.chars().filter(|c| !c.is_control());
    match form.at {
        FormField::Agent => {}
        FormField::Folder => type_folder(&mut form, text),
        FormField::Name => {
            form.name.extend(text);
            form.named = true;
        }
    }
    settle(model, form)
}

/// The listing the edges answered: kept when it is the one the form last
/// asked, else dropped as late.
pub(crate) fn listed(
    model: &Model,
    mut form: Form,
    want: Want,
    real: PathBuf,
    entries: Option<Vec<String>>,
) -> Form {
    if form.listing == Listing::Asked(want.clone()) {
        form.listing = Listing::Answered {
            asked: want,
            real,
            entries,
        };
        if form.error.as_deref() == Some(LOOKING) {
            form.error = None;
        }
    }
    settle(model, form)
}

/// The listing to ask of the edges for what the form now holds, a folder
/// and the start of the names in it, unless the one asked last serves it;
/// the form then holds it as asked.
pub(crate) fn ask(model: &Model, form: &mut Form) -> Option<(PathBuf, String)> {
    match wanted(model, form) {
        None => {
            form.listing = Listing::None;
            None
        }
        Some(want) if form.listing.serves(&want) => None,
        Some(want) => {
            form.listing = Listing::Asked(want.clone());
            Some((want.dir, want.start))
        }
    }
}

/// What the form says on Enter while the listing that would show the path
/// typed is there has not answered.
const LOOKING: &str = "looking\u{2026}";

/// Enter: what the form makes, or the form, saying why it makes nothing. A
/// folder not known to be there makes nothing; the field says so, or, while
/// its listing is asked, the form says it is looking.
fn enter(model: &Model, mut form: Form) -> Outcome {
    let session = matches!(form.kind, FormKind::Session(_));
    if session && found(model).is_empty() {
        let all: Vec<&str> = Agent::all().into_iter().map(Agent::name).collect();
        form.error = Some(format!("no agent found on PATH: {}", all.join(", ")));
        return Outcome::Open(form);
    }
    let Some(folder) = target(model, &form).and_then(|t| Folder::parse(t).ok()) else {
        let path = matches!(typed(model, &form), Typed::Path(..));
        if let Some(gone) = form.picked.take() {
            form.error = Some(format!("{gone} is gone: pick another"));
        } else if path && matches!(form.listing, Listing::Asked(..)) {
            form.error = Some(LOOKING.to_string());
        } else if path && !folder_missing(model, &form) {
            let typed = form.folder.trim();
            form.error = Some(format!(
                "{typed} is not a folder: Tab completes it, \u{2193} picks one"
            ));
        }
        return Outcome::Open(form);
    };
    let Ok(label) = Label::parse(form.name.as_str()) else {
        form.error = Some(not_a_name(&form.name));
        return Outcome::Open(form);
    };
    let parent = match &form.kind {
        FormKind::Project => Path::root(),
        FormKind::Session(project) => project.clone(),
    };
    if taken(model, &parent, label.as_str()) {
        form.error = Some(format!("{:?} is taken: pick another name", label.as_str()));
        return Outcome::Open(form);
    }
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
