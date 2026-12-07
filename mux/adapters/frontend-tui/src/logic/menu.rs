//! The menu a right click opens: what the panel row, the tab, the pane or
//! the empty panel under the mouse can do, each item doing what its key
//! does.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use wire::Path;

use super::model::{Model, PaneState};

/// What a menu was opened on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A panel row.
    Row(Path),
    /// A tab on the tab line.
    Tab(Path),
    /// A pane, or a float's border.
    Pane(Path),
    /// The panel below its rows.
    Panel,
}

/// What a menu item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    /// Goes to the row, as a click on it does.
    Open,
    /// Renames it.
    Rename,
    /// Opens the form of a new session in the project.
    NewSession,
    /// Folds or unfolds the row.
    Fold,
    /// Ends it, once confirmed.
    End,
    /// Closes the tab.
    CloseTab,
    /// Zooms the pane, or unzooms it.
    Zoom,
    /// Floats the pane, or tiles it again.
    FloatOrTile,
    /// Hides the pane.
    Hide,
    /// Runs the stopped pane's process again.
    RunAgain,
    /// Opens the form of a new project.
    NewProject,
}

/// A menu open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    /// What it was opened on.
    pub target: Target,
    /// The column and row the mouse was at.
    pub at: (u16, u16),
    /// The item the keys are on, by what it does, never by its row, so a
    /// menu that changes under it keeps it.
    pub picked: Do,
    /// Why Enter or a click did nothing, until the next key.
    pub error: Option<String>,
    /// Where the last frame drew the box, and the row it drew each item
    /// on, which a click reads; none before a frame of it.
    pub drawn: Option<(Rect, Vec<(u16, Do)>)>,
}

/// What a key in a menu left.
pub(crate) enum Outcome {
    /// The menu, open still.
    Open(Menu),
    /// Nothing: it is closed.
    Closed,
    /// This item of it to run.
    Run(Target, Do),
}

/// The items of the menu of `target`, each with its words: a session's or
/// a process's row opens, renames, ends; a project's also makes a session
/// in it and folds or unfolds; `/`'s only opens; a tab closes, and renames
/// a project's; a pane zooms or unzooms, floats or tiles, hides, runs again
/// while stopped, renames and ends; the panel below its rows makes a
/// project.
pub fn menu_items(model: &Model, target: &Target) -> Vec<(Do, &'static str)> {
    match target {
        Target::Row(path) if path.is_root() => vec![(Do::Open, "open")],
        Target::Row(path) => {
            let mut items = vec![(Do::Open, "open")];
            if model.is_project(path) {
                items.push((Do::NewSession, "new session here"));
            }
            if !model.children(path).is_empty() {
                let folded = model.panel().folded.contains(path);
                items.push((Do::Fold, if folded { "unfold" } else { "fold" }));
            }
            items.extend([(Do::Rename, "rename"), (Do::End, "end")]);
            items
        }
        Target::Tab(tab) if tab.is_root() => vec![(Do::CloseTab, "close tab")],
        Target::Tab(_) => vec![(Do::CloseTab, "close tab"), (Do::Rename, "rename")],
        Target::Pane(pane) => {
            let tab = model.shown();
            let zoomed = tab.is_some_and(|tab| model.zoom_of(tab) == Some(pane));
            let floats = tab.is_some_and(|tab| {
                (model.current(tab).floating.iter()).any(|float| float.path == *pane)
            });
            let stopped = model
                .pane(pane)
                .is_some_and(|p| matches!(p.state, PaneState::Exited(_) | PaneState::Saved));
            let mut items = vec![
                (Do::Zoom, if zoomed { "unzoom" } else { "zoom" }),
                (Do::FloatOrTile, if floats { "tile" } else { "float" }),
                (Do::Hide, "hide"),
            ];
            if stopped {
                items.push((Do::RunAgain, "run again"));
            }
            items.extend([(Do::Rename, "rename"), (Do::End, "end")]);
            items
        }
        Target::Panel => vec![(Do::NewProject, "new project")],
    }
}

/// A menu of `target`, opened at `at`, its first item picked.
pub(crate) fn open(model: &Model, target: Target, at: (u16, u16)) -> Menu {
    let picked = menu_items(model, &target)
        .first()
        .map_or(Do::Open, |(d, _)| *d);
    Menu {
        target,
        at,
        picked,
        error: None,
        drawn: None,
    }
}

/// Whether what `target` names is still there to act on: a row's node in
/// the tree, a tab in the view, a pane drawn in the tab shown.
fn is_there(model: &Model, target: &Target) -> bool {
    let held = |path: &Path| model.tree().contains_key(path) || model.is_project(path);
    match target {
        Target::Row(path) => path.is_root() || held(path),
        Target::Tab(tab) => model.tabs().contains(&tab),
        Target::Pane(pane) => {
            held(pane)
                && model
                    .layout()
                    .is_some_and(|l| l.drawn.iter().any(|(p, _)| p == pane))
        }
        Target::Panel => true,
    }
}

/// A key in a menu: the arrows walk it, round the ends, Enter runs the
/// item they are on and Esc closes it; any other key is dropped.
pub(crate) fn key(model: &Model, mut menu: Menu, key: &KeyEvent) -> Outcome {
    menu.error = None;
    let items: Vec<Do> = (menu_items(model, &menu.target).into_iter())
        .map(|(d, _)| d)
        .collect();
    let n = items.len();
    let at = items.iter().position(|d| *d == menu.picked);
    let moved = |down: bool| match (at, down) {
        _ if n == 0 => None,
        (Some(at), true) => items.get((at + 1) % n),
        (Some(at), false) => items.get((at + n - 1) % n),
        (None, true) => items.first(),
        (None, false) => items.last(),
    };
    match key.code {
        KeyCode::Esc => return Outcome::Closed,
        KeyCode::Up | KeyCode::Down => {
            if let Some(next) = moved(key.code == KeyCode::Down) {
                menu.picked = *next;
            }
        }
        KeyCode::Enter => return run(model, menu, None),
        _ => {}
    }
    Outcome::Open(menu)
}

/// Runs `clicked`, or else the item the keys are on, while the menu still
/// offers it: nothing while what the menu was opened on is gone, which it
/// then says.
pub(crate) fn run(model: &Model, mut menu: Menu, clicked: Option<Do>) -> Outcome {
    if !is_there(model, &menu.target) {
        let label = match &menu.target {
            Target::Row(path) | Target::Tab(path) | Target::Pane(path) => model.label_of(path),
            Target::Panel => "the panel",
        };
        menu.error = Some(format!("{label} is gone"));
        return Outcome::Open(menu);
    }
    let wanted = clicked.unwrap_or(menu.picked);
    let does = (menu_items(model, &menu.target).into_iter())
        .map(|(d, _)| d)
        .find(|d| *d == wanted);
    match does {
        Some(does) => Outcome::Run(menu.target, does),
        None => Outcome::Open(menu),
    }
}
