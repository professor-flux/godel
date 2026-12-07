//! The two palettes, each a box with a filter typed in it: go to, every
//! project and session, the one changed last first; and commands, every
//! key of the menu by its name. What the keys pick is held by what it is,
//! never by its row, so a list that changes under the pick keeps it, and a
//! pick that leaves the list is said to be gone.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use wire::Path;
use workspaces::Kind;

use super::chrome::{COMMANDS, command_name, command_of, why_not};
use super::form::letters_in;
use super::model::Model;

/// Which palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteKind {
    /// Every project and session.
    GoTo,
    /// Every command, by name.
    Commands,
}

/// A row of a palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A project or session.
    Place(Path),
    /// The command of this key.
    Command(char),
}

/// A palette open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Which.
    pub kind: PaletteKind,
    /// The filter typed.
    pub query: String,
    /// The row the keys are on, by what it is; none lit while none is.
    pub picked: Option<Entry>,
    /// Whether it is commands reached from go to by `>`, which Backspace on
    /// an empty filter goes back to.
    pub from_go_to: bool,
    /// Why Enter did nothing, until the next key.
    pub error: Option<String>,
    /// Where the last frame drew the box, and the row it drew each entry
    /// on, which a click reads; none before a frame of it.
    pub drawn: Option<(Rect, Vec<(u16, Entry)>)>,
}

/// What `step` does after a key in a palette.
pub(crate) enum Outcome {
    /// The palette, open still.
    Open(Palette),
    /// Nothing: it is cancelled.
    Closed,
    /// What is picked, to go to or run; the palette is done.
    Run(Entry),
}

/// Why Enter on a command with no tab or focus to act on did nothing.
pub const NOTHING_IN_FOCUS: &str = "nothing in focus";

/// A palette of `kind`, its filter empty, its first row picked.
pub(crate) fn open(model: &Model, kind: PaletteKind) -> Palette {
    let mut palette = Palette {
        kind,
        query: String::new(),
        picked: None,
        from_go_to: false,
        error: None,
        drawn: None,
    };
    palette.picked = entries(model, &palette).into_iter().next();
    palette
}

/// A place as go to names it: the labels from the root down, `/` between,
/// with no `/` before the first.
pub fn place_text(model: &Model, path: &Path) -> String {
    let mut at = Path::root();
    let mut labels = Vec::new();
    for segment in path.segments() {
        at = at.child(segment.clone());
        labels.push(model.label_of(&at).to_string());
    }
    labels.join("/")
}

/// Every project and session, the panel's order first, then the sooner
/// their state changed the higher, those with no state last: a project's
/// is its sessions' newest.
fn places(model: &Model) -> Vec<Path> {
    let sessions: Vec<Path> = (model.tree().iter())
        .filter(|(_, process)| process.kind == Kind::Session)
        .map(|(path, _)| path.clone())
        .collect();
    let projects = model.ordered(model.projects().keys().cloned());
    let mut listed = Vec::new();
    for project in projects.paths() {
        listed.push(project.clone());
        let inside = sessions.iter().filter(|s| s.is_below(project)).cloned();
        listed.extend(model.ordered(inside).paths().iter().cloned());
    }
    let rest = sessions.iter().filter(|s| !listed.contains(s)).cloned();
    listed.extend(model.ordered(rest).paths().iter().cloned());
    let age = |path: &Path| {
        if model.is_project(path) {
            (sessions.iter())
                .filter(|s| s.is_below(path))
                .filter_map(|s| model.age(s))
                .min()
        } else {
            model.age(path)
        }
    };
    listed.sort_by_key(|path| age(path).map_or((true, 0), |ms| (false, ms)));
    listed
}

/// How closely `text`, whose own label is `label`, holds `query`, case
/// ignored, the closest least: its label starts with it, a word starts
/// with it, at the start or after `/`, `-`, `_` or a blank, it holds the
/// letters together, or only in order; none when it does not hold them.
fn closeness(query: &str, text: &str, label: &str) -> Option<u8> {
    let query = query.to_lowercase();
    let text = text.to_lowercase();
    if query.is_empty() || label.to_lowercase().starts_with(&query) {
        return Some(0);
    }
    let word_start = (text.char_indices())
        .filter(|(at, _)| *at == 0 || text[..*at].ends_with(['/', '-', '_', ' ']))
        .any(|(at, _)| text[at..].starts_with(&query));
    if word_start {
        Some(1)
    } else if text.contains(&query) {
        Some(2)
    } else {
        letters_in(&query, &text).then_some(3)
    }
}

/// The rows of `palette`, as its filter leaves them: its letters in order,
/// case ignored, in a place's text or a command's name, the closest first
/// and, within as close, as listed unfiltered; see [`closeness`]. Commands
/// lists every command but itself.
pub fn entries(model: &Model, palette: &Palette) -> Vec<Entry> {
    let query = &palette.query;
    let mut kept: Vec<(u8, Entry)> = match palette.kind {
        PaletteKind::GoTo => (places(model).into_iter())
            .filter_map(|path| {
                let text = place_text(model, &path);
                let near = closeness(query, &text, model.label_of(&path))?;
                Some((near, Entry::Place(path)))
            })
            .collect(),
        PaletteKind::Commands => (COMMANDS.iter())
            .filter(|c| c.key != ':')
            .filter_map(|c| {
                let name = command_name(model, c);
                Some((closeness(query, name, name)?, Entry::Command(c.key)))
            })
            .collect(),
    };
    kept.sort_by_key(|(near, _)| *near);
    kept.into_iter().map(|(_, entry)| entry).collect()
}

/// The row of the pick among `palette`'s rows: none while none is picked,
/// or the pick has left them.
pub fn picked_row(model: &Model, palette: &Palette) -> Option<usize> {
    let picked = palette.picked.as_ref()?;
    entries(model, palette).iter().position(|e| e == picked)
}

/// `palette` with a new filter: its first row picked.
fn filtered(model: &Model, mut palette: Palette, query: String) -> Palette {
    palette.query = query;
    palette.picked = entries(model, &palette).into_iter().next();
    palette
}

/// `palette` switched to `kind`, its filter empty.
fn switched(model: &Model, kind: PaletteKind, from_go_to: bool) -> Palette {
    Palette {
        from_go_to,
        ..open(model, kind)
    }
}

/// The pick moved a row down, or up, round the ends; from no pick, down is
/// the first row and up the last.
fn moved(model: &Model, mut palette: Palette, down: bool) -> Palette {
    let rows = entries(model, &palette);
    let n = rows.len();
    if n == 0 {
        return palette;
    }
    let at = match (picked_row(model, &palette), down) {
        (Some(at), true) => (at + 1) % n,
        (Some(at), false) => (at + n - 1) % n,
        (None, true) => 0,
        (None, false) => n - 1,
    };
    palette.picked = rows.into_iter().nth(at);
    palette
}

/// What Enter does with `palette`'s pick: runs it, or keeps the palette
/// open and says why not, a pick that has gone cleared.
pub(crate) fn enter(model: &Model, mut palette: Palette) -> Outcome {
    let Some(picked) = palette.picked.clone() else {
        return Outcome::Open(palette);
    };
    if picked_row(model, &palette).is_none() {
        palette.picked = None;
        palette.error = Some(match &picked {
            Entry::Place(path) => format!("{} is gone", model.label_of(path)),
            Entry::Command(_) => "that command is gone".to_string(),
        });
        return Outcome::Open(palette);
    }
    if let Entry::Command(key) = picked
        && let Some(why) = command_of(key).and_then(|command| why_not(model, command))
    {
        palette.error = Some(why.to_string());
        return Outcome::Open(palette);
    }
    Outcome::Run(picked)
}

/// `palette` with `entry` picked, as a click on its row picks it.
pub(crate) fn pick(mut palette: Palette, entry: Entry) -> Palette {
    palette.error = None;
    palette.picked = Some(entry);
    palette
}

/// The pick moved `by` rows down, or up, stopping at the ends, as the
/// wheel moves it; from no pick, from the first row.
pub(crate) fn scrolled(model: &Model, mut palette: Palette, down: bool, by: usize) -> Palette {
    let rows = entries(model, &palette);
    let Some(last) = rows.len().checked_sub(1) else {
        return palette;
    };
    let at = picked_row(model, &palette).unwrap_or(0);
    let to = if down {
        at.saturating_add(by).min(last)
    } else {
        at.saturating_sub(by)
    };
    palette.picked = rows.into_iter().nth(to);
    palette
}

/// A key in a palette: the arrows move the pick, Enter runs it, Esc
/// cancels, Backspace and a character edit the filter; `>` first in go to
/// switches to commands, and Backspace on an empty filter goes back.
pub(crate) fn key(model: &Model, mut palette: Palette, key: &KeyEvent) -> Outcome {
    palette.error = None;
    let plain = !key.modifiers.intersects(!KeyModifiers::SHIFT);
    Outcome::Open(match key.code {
        KeyCode::Esc => return Outcome::Closed,
        KeyCode::Enter => return enter(model, palette),
        KeyCode::Up => moved(model, palette, false),
        KeyCode::Down => moved(model, palette, true),
        KeyCode::Backspace if palette.query.is_empty() && palette.from_go_to => {
            switched(model, PaletteKind::GoTo, false)
        }
        KeyCode::Backspace => {
            let mut query = palette.query.clone();
            query.pop();
            filtered(model, palette, query)
        }
        KeyCode::Char('>')
            if plain && palette.kind == PaletteKind::GoTo && palette.query.is_empty() =>
        {
            switched(model, PaletteKind::Commands, true)
        }
        KeyCode::Char(c) if plain => {
            let query = format!("{}{c}", palette.query);
            filtered(model, palette, query)
        }
        _ => palette,
    })
}

/// Text pasted into a palette: its filter, less control characters.
pub(crate) fn paste(model: &Model, palette: Palette, text: &str) -> Palette {
    let typed: String = text.chars().filter(|c| !c.is_control()).collect();
    let query = format!("{}{typed}", palette.query);
    filtered(model, palette, query)
}
