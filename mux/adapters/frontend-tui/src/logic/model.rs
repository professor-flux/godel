//! The frontend's state, and what crosses between `step` and the edges.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU16;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mux::{Area, Layout, Name, View};
use wire::Path;
use workspaces::{Code, Command, Event, Output, Process, Size, Status};

/// The prefix: `Ctrl-Space`, which arrives as NUL.
pub const PREFIX: KeyEvent = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL);

/// The user's terminal's size, which may have no rows or columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermSize {
    /// Rows.
    pub rows: u16,
    /// Columns.
    pub cols: u16,
}

/// A mux or workspaces call, made as the user, `/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// The mux's `watch` of this frontend's view.
    WatchView,
    /// Workspaces' `watch` at `/`.
    WatchTree,
    /// The mux's `open` of a tab.
    Open(Path),
    /// The mux's `close` of a tab.
    Close(Path),
    /// Workspaces' `start`; no size is workspaces' default.
    Start {
        /// Where.
        path: Path,
        /// What it runs.
        command: Command,
        /// The size of its area, when the tab shown draws it.
        size: Option<Size>,
    },
    /// Workspaces' `run` of a saved or exited process; no size is
    /// workspaces' default.
    Run {
        /// Which.
        path: Path,
        /// The size of its area.
        size: Option<Size>,
    },
    /// Workspaces' `end` of a process and every one below it.
    End(Path),
    /// Workspaces' `send` of input.
    Send {
        /// To which.
        path: Path,
        /// The bytes.
        bytes: Vec<u8>,
    },
    /// Workspaces' `resize`.
    Resize {
        /// Which.
        path: Path,
        /// To what.
        size: Size,
    },
    /// Workspaces' `attach`.
    Attach(Path),
}

/// What an [`Op`] answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Its value.
    Value(serde_json::Value),
    /// The name of the refusal its part gave.
    Refused(String),
    /// The part could not complete it.
    Failed(String),
}

/// A stream the frontend holds.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Held {
    /// The attach of a process.
    Attach(Path),
    /// The tree watch.
    Tree,
    /// The view watch.
    View,
}

/// What reaches `step`.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// A key the user's terminal reported.
    Key(KeyEvent),
    /// Text the user pasted.
    Paste(String),
    /// The user's terminal is now this size.
    Resized(TermSize),
    /// What an attach sent.
    Output(Path, Output),
    /// What the tree watch sent.
    Watched(Event),
    /// What the view watch sent.
    Viewed(View),
    /// What a call answered.
    Answer(Op, Reply),
    /// A held stream ended.
    Lost(Held),
    /// A daemon answered with another build.
    Mismatched,
    /// The time, in milliseconds, sent after a [`Effect::Wake`].
    Tick(u64),
}

/// What `step` asks the edges to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Make a call.
    Call(Op),
    /// Drop a process's attach.
    Detach(Path),
    /// Draw a frame.
    Draw,
    /// Send a [`Input::Tick`] this many milliseconds from now.
    Wake(u64),
    /// Give back the terminal and exit, printing why if there is a why.
    Exit(Option<String>),
}

/// What a pick is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picking {
    /// A tab to open.
    Open,
    /// A workspace to start a process in.
    Start,
}

/// What the next key means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// It goes to the process in focus.
    Work,
    /// It is an action.
    Prefix,
    /// It moves through the paths or picks the one at the index.
    Pick(Picking, Vec<Path>, usize),
    /// It edits the line typed at the foot for a start in the workspace.
    Line(Path, String),
    /// `y` ends these processes; any other key cancels.
    Confirm(Vec<Path>),
}

/// What a pane shows of its process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneState {
    /// Its screen, kept current by an attach.
    Live,
    /// Its last screen, out of date while the attach is made again.
    Stale,
    /// Its last screen, and its exit code.
    Exited(Code),
    /// That it is saved.
    Saved,
}

/// The frontend's copy of a drawn process's screen, at the process's size.
pub struct Pane {
    /// The screen.
    pub parser: vt100::Parser,
    /// What it shows.
    pub state: PaneState,
}

impl Pane {
    pub(crate) fn new(size: Size, state: PaneState) -> Pane {
        Pane {
            parser: vt100::Parser::new(size.rows(), size.cols(), 0),
            state,
        }
    }

    /// The size of the copy; none when it is past workspaces' bounds.
    pub fn size(&self) -> Option<Size> {
        let (rows, cols) = self.parser.screen().size();
        Size::new(rows.get(), cols.get())
    }
}

pub(crate) fn cells(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// A wait before a lost stream is made again.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Retry {
    /// The last wait, in milliseconds.
    pub(crate) wait: u64,
    /// Where the wait is.
    pub(crate) at: Wait,
}

/// Where a retry's wait is. `step` learns the time only from a `Tick`, so a
/// loss first asks for one, and the wait runs from the time it brings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wait {
    /// Lost; the next `Tick` starts the wait.
    Asked,
    /// Made again at this time.
    Due(u64),
    /// Made again; waiting for it to answer.
    Made,
}

/// The frontend's state.
pub struct Model {
    pub(crate) name: Name,
    pub(crate) size: TermSize,
    pub(crate) view: View,
    pub(crate) viewed: bool,
    pub(crate) tree: BTreeMap<Path, Process>,
    /// The tree a watch is sending, until it is `Live`.
    pub(crate) incoming: Option<BTreeMap<Path, Process>>,
    pub(crate) shown: Option<Path>,
    /// A tab this frontend opened, to show once a watched view holds it.
    pub(crate) showing: Option<Path>,
    pub(crate) focus: BTreeMap<Path, Path>,
    pub(crate) pending: Option<Path>,
    pub(crate) screens: BTreeMap<Path, Pane>,
    pub(crate) mode: Mode,
    pub(crate) error: Option<String>,
    pub(crate) retries: BTreeMap<Held, Retry>,
    /// The layout of the tab shown when last laid out.
    pub(crate) laid: Vec<(Path, Area)>,
    /// The size last asked of each drawn process, until it answers with one.
    pub(crate) asked: BTreeMap<Path, Size>,
    /// Processes the tree shows running again after an exit or a save.
    pub(crate) restarted: BTreeSet<Path>,
}

impl Model {
    pub(crate) fn new(name: Name, size: TermSize) -> Model {
        Model {
            name,
            size,
            view: View::empty(),
            viewed: false,
            tree: BTreeMap::new(),
            incoming: Some(BTreeMap::new()),
            shown: None,
            showing: None,
            focus: BTreeMap::new(),
            pending: None,
            screens: BTreeMap::new(),
            mode: Mode::Work,
            error: None,
            retries: BTreeMap::new(),
            laid: Vec::new(),
            asked: BTreeMap::new(),
            restarted: BTreeSet::new(),
        }
    }

    /// The view's name.
    pub fn name(&self) -> &Name {
        &self.name
    }

    /// The view as last adopted.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// The processes the frontend knows, in tree order.
    pub fn tree(&self) -> &BTreeMap<Path, Process> {
        &self.tree
    }

    /// The status of the process at `path`, if the tree shows one.
    pub(crate) fn status(&self, path: &Path) -> Option<Status> {
        self.tree.get(path).map(|p| p.status)
    }

    /// The tab shown.
    pub fn shown(&self) -> Option<&Path> {
        self.shown.as_ref()
    }

    /// The process in focus in the tab shown.
    pub fn focus(&self) -> Option<&Path> {
        self.focus.get(self.shown.as_ref()?)
    }

    /// A process the user started that the tree does not show yet.
    pub fn pending(&self) -> Option<&Path> {
        self.pending.as_ref()
    }

    /// The pane of a drawn process.
    pub fn pane(&self, path: &Path) -> Option<&Pane> {
        self.screens.get(path)
    }

    /// What the next key means.
    pub fn mode(&self) -> &Mode {
        &self.mode
    }

    /// The last refusal or failure, shown at the foot.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The area processes are laid out in: the terminal less the tab line on
    /// top and the foot line below, never under one row.
    pub fn area(&self) -> Area {
        Area {
            row: u16::from(self.size.rows >= 2),
            col: 0,
            rows: cells(self.size.rows.saturating_sub(2)),
            cols: cells(self.size.cols),
        }
    }

    /// The layout of the tab shown, with the tree as it is plus `extra`.
    pub(crate) fn layout_with(&self, extra: Option<&Path>) -> Option<Layout> {
        let tab = self.shown.as_ref()?;
        let mut procs: Vec<Path> = self.tree.keys().cloned().collect();
        procs.extend(extra.cloned());
        Some(mux::layout(tab, &procs, self.area()))
    }

    /// The layout of the tab shown.
    pub fn layout(&self) -> Option<Layout> {
        self.layout_with(None)
    }
}
