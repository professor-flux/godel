//! The frontend's state, and what crosses between `step` and the edges.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU16;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent};
use mux::{
    Activity, Area, Arrangement, Edge, Layout, Name, Ordered, Sides, Tab, View, beside, settle,
    standing,
};
use wire::{Path, Topic};
use workspaces::{
    Code, Command, Event, Folder, Kind, Label, Output, Process, Project, Size, Status,
};

use super::form::Form;
use super::menu::Menu;
use super::palette::Palette;

/// The prefix: `Ctrl-Space`, which arrives as NUL.
pub const PREFIX: KeyEvent = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL);

/// The left panel's width, its border included.
pub const PANEL_WIDTH: u16 = 24;

/// The rows of a pane's history kept since it was attached.
pub const SCROLLBACK: usize = 2000;

/// The user's terminal's size, which may have no rows or columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermSize {
    /// Rows.
    pub rows: u16,
    /// Columns.
    pub cols: u16,
}

/// A mux, workspaces or hub call, made as the user, `/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// The mux's `watch` of this frontend's view.
    WatchView,
    /// Workspaces' `watch` at `/`.
    WatchTree,
    /// The hub's `subscribe` at `/`, for each session's `status`.
    WatchStatus,
    /// The hub's `subscribe` at `/`, of every topic, for the inbox's.
    WatchInbox,
    /// The hub's `declare` of `topic` as the inbox declares it, then its
    /// `publish` of `value`; once it answers, `then` is published in order.
    Publish {
        /// An inbox topic.
        topic: Topic,
        /// What it holds next.
        value: serde_json::Value,
        /// What is published after it, in order, unless it fails.
        then: Vec<(Topic, serde_json::Value)>,
    },
    /// The mux's `open` of a tab.
    Open(Path),
    /// The mux's `close` of a tab.
    Close(Path),
    /// The mux's `arrange` of a tab; none is the default.
    Arrange(Path, Option<Arrangement>),
    /// Workspaces' `make` of a project.
    Make {
        /// What the user sees.
        label: Label,
        /// Where what starts in it starts.
        folder: Folder,
    },
    /// Workspaces' `start`, which answers the path it drew; no size is
    /// workspaces' default.
    Start {
        /// Where it goes: `/`, a project or a session.
        parent: Path,
        /// What the user sees.
        label: Label,
        /// What it runs.
        command: Command,
        /// What it is in the tree.
        kind: Kind,
        /// A session's folder.
        folder: Option<Folder>,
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
    /// Workspaces' `rename` of a project or process.
    Rename {
        /// Which.
        path: Path,
        /// Its new label.
        label: Label,
    },
    /// Workspaces' `end` of a project or process and every one below it.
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
    /// The hub's `latest` of the `report` this session owns.
    LatestReport(Path),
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
    /// A daemon of another build answered.
    Mismatched,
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
    /// The hub's subscription, for each session's `status`.
    Status,
    /// The hub's subscription, for the inbox's topics.
    Inbox,
}

/// What reaches `step`.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// A key the user's terminal reported.
    Key(KeyEvent),
    /// What the user's mouse did.
    Mouse(MouseEvent),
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
    /// What the hub's subscription of statuses sent.
    Heard(hub::Event),
    /// What the hub's subscription of the inbox sent.
    Inbox(hub::Event),
    /// What a call answered.
    Answer(Op, Reply),
    /// A held stream ended.
    Lost(Held),
    /// A daemon answered with another build.
    Mismatched,
    /// The time, in milliseconds since the epoch, sent after a
    /// [`Effect::Wake`].
    Tick(u64),
    /// The edges drew a frame of the model as it is: what a box open shows
    /// where, which a click reads, is noted.
    Drew,
    /// What an [`Effect::List`] found.
    Listed {
        /// The folder listed.
        dir: PathBuf,
        /// The start of the names asked for.
        start: String,
        /// `dir` as the disk spells it: its last parts in the disk's case,
        /// where a disk that ignores case took the user's; `dir` when it
        /// cannot be read.
        real: PathBuf,
        /// The names of its folders that start with `start`, case ignored,
        /// sorted, at most [`LISTED`]; none when it is not a folder that can
        /// be read.
        entries: Option<Vec<String>>,
    },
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
    /// Put this text on the user's clipboard.
    Copy(String),
    /// Ring the user's terminal's bell, and ask it to show this text as a
    /// notification.
    Notify(String),
    /// Open this link with the system's opener.
    Open(String),
    /// Give back the terminal and exit, printing why if there is a why.
    Exit(Option<String>),
    /// List the folders in this folder whose names start with `start`, case
    /// ignored, at most [`LISTED`], hidden ones only when `start` starts
    /// with `.`, and send what was found, with the folder as the disk spells
    /// it, as an [`Input::Listed`].
    List {
        /// The folder.
        dir: PathBuf,
        /// The start of the names to list.
        start: String,
    },
}

/// The most folders a listing names; one that names this many may have
/// been cut.
pub const LISTED: usize = 200;

/// A label a make or start the form asked for claims.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Claim {
    /// The parent it goes under.
    pub(crate) parent: Path,
    pub(crate) label: Label,
    /// Whether workspaces answered the call with a value, so only the tree
    /// still owes it.
    pub(crate) answered: bool,
}

/// The agents a new session may run, each the word `godel bridge` takes,
/// in the order the form shows them; the first is offered until one is
/// started.
const AGENTS: [&str; 5] = ["claude", "pi", "opencode", "codex", "agy"];

/// An agent a new session runs: one of `AGENTS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agent(&'static str);

impl Agent {
    /// The agent offered until one is started.
    pub const FIRST: Agent = Agent(AGENTS[0]);

    /// The word `godel bridge` takes for it.
    pub fn name(self) -> &'static str {
        self.0
    }

    /// The agent after it, and after the last the first.
    pub fn next(self) -> Agent {
        let mut after = AGENTS.iter().skip_while(|a| **a != self.0).skip(1);
        Agent(after.next().copied().unwrap_or(AGENTS[0]))
    }

    /// Every agent, in the order the form shows them.
    pub fn all() -> [Agent; 5] {
        AGENTS.map(Agent)
    }
}

/// What a line typed at the foot is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    /// A new process under this path: its label, then its command.
    Process(Path),
    /// The new label of this project or process.
    Rename(Path),
    /// Text a project's label holds, to send the inbox's item shown at
    /// `selected` to the first project it matches.
    SendTo {
        /// The row of the inbox selected when the line was opened.
        selected: usize,
    },
}

/// What the next key means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// It goes to the process in focus.
    Work,
    /// It is an action.
    Prefix,
    /// It moves in the panel.
    InPanel,
    /// It arranges the tab shown, on the process in focus.
    Arrange,
    /// Its arrows size the process in focus in the tab shown.
    Resize,
    /// It edits the line typed at the foot.
    Line(Field, String),
    /// It fills in the form of a new session or project.
    Form(Form),
    /// `y` ends these projects and processes, the first and what is below
    /// it; any other key cancels.
    Confirm(Vec<Path>),
    /// It filters or picks in a palette.
    Palette(Palette),
    /// It walks a menu a right click opened.
    Menu(Menu),
    /// It scrolls the keys sheet, this many rows down.
    Help {
        /// The sheet's first row shown.
        scroll: u16,
    },
    /// It sorts the inbox's items, on the row `selected`.
    Inbox {
        /// The row of [`Model::unsorted`] selected.
        selected: usize,
    },
}

/// The left panel, this frontend's alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Panel {
    /// Whether it is drawn.
    pub shown: bool,
    /// The row selected, of [`Model::rows`].
    pub selected: usize,
    /// The rows whose processes are hidden.
    pub folded: BTreeSet<Path>,
}

/// Text the user is selecting or selected in a pane, from one cell of its
/// screen to another, in the order the mouse went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Which pane.
    pub path: Path,
    /// The row and column the drag began on.
    pub from: (u16, u16),
    /// The row and column it reached.
    pub to: (u16, u16),
}

impl Selection {
    /// Its ends, first in reading order.
    pub fn ordered(&self) -> ((u16, u16), (u16, u16)) {
        (self.from.min(self.to), self.from.max(self.to))
    }

    /// Whether it holds this cell.
    pub fn holds(&self, cell: (u16, u16)) -> bool {
        let (first, last) = self.ordered();
        first <= cell && cell <= last
    }
}

/// Where a drag that began with a press goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Grip {
    /// To this process, which asked for it, until this button's release.
    Process(Path, MouseButton),
    /// To the selection.
    Selecting,
    /// To this line between tiled panes, which follows the mouse while the
    /// tab is laid out as when it was gripped.
    Line(Edge, Laid),
    /// To these sides of this float's border, which follow the mouse while
    /// the tab is laid out as when it was gripped.
    Float(Path, Sides, Laid),
}

/// How the tab shown is laid out, as a grip of a line or a border holds it:
/// when any of it changes, from this frontend or another, a pane ending or
/// the terminal resized, the line or border it names may be another's, so
/// the grip lets go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Laid {
    tab: Path,
    arrangement: Arrangement,
    area: Area,
    zoom: Option<Path>,
    mode: Mode,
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
            parser: vt100::Parser::new(size.rows(), size.cols(), SCROLLBACK),
            state,
        }
    }

    /// The size of the copy; none when it is past workspaces' bounds.
    pub fn size(&self) -> Option<Size> {
        let (rows, cols) = self.parser.screen().size();
        Size::new(rows.get(), cols.get())
    }
}

/// How `view` arranges `tab`; none is the default, or no such tab.
pub(crate) fn viewed_arrangement<'a>(view: &'a View, tab: &Path) -> Option<&'a Arrangement> {
    view.tabs()
        .iter()
        .find(|t| t.path() == tab)
        .and_then(Tab::arrangement)
}

pub(crate) fn cells(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// `layout` with a column or row taken from each tiled pane that has a
/// neighbour past it, for the line between them. A pane's area only shrinks, so
/// the rule stays the core's; a pane of one cell keeps it.
fn gutters(mut layout: Layout, tab: Area) -> Layout {
    let tiled = layout.drawn.len().saturating_sub(layout.floating);
    for (_, area) in &mut layout.drawn[..tiled] {
        if area.col + area.cols.get() < tab.col + tab.cols.get() {
            area.cols = cells(area.cols.get().saturating_sub(1));
        }
        if area.row + area.rows.get() < tab.row + tab.rows.get() {
            area.rows = cells(area.rows.get().saturating_sub(1));
        }
    }
    layout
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

/// The tree as the watch shows it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Tree {
    pub(crate) processes: BTreeMap<Path, Process>,
    pub(crate) projects: BTreeMap<Path, Project>,
}

impl Tree {
    /// Whether a project or process is at `path`.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        self.processes.contains_key(path) || self.projects.contains_key(path)
    }

    /// Keeps only the nodes whose paths `keep` holds to.
    pub(crate) fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.processes.retain(|p, _| keep(p));
        self.projects.retain(|p, _| keep(p));
    }

    /// Every node's path, projects' and processes'.
    fn paths(&self) -> impl Iterator<Item = &Path> {
        self.processes.keys().chain(self.projects.keys())
    }
}

/// The frontend's state.
pub struct Model {
    pub(crate) name: Name,
    pub(crate) size: TermSize,
    pub(crate) view: View,
    /// What this frontend asked each tab to be, oldest first, of the asks
    /// whose view has not come; the newest is drawn in place of the view's
    /// until a watched view holds it, a view of another's comes once the
    /// calls are all answered, the calls are all answered with another's
    /// view come since the last was made, or the last call fails. A view of
    /// an older ask is that ask's own, late, and ends only it and those
    /// before it.
    pub(crate) arranging: BTreeMap<Path, Vec<Option<Arrangement>>>,
    /// How many `arrange` calls of each tab are not answered yet.
    pub(crate) unanswered: BTreeMap<Path, usize>,
    /// The tabs whose ask another's view came after, with calls out.
    pub(crate) overtaken: BTreeSet<Path>,
    pub(crate) tree: Tree,
    /// The tree a watch is sending, until it is `Live`.
    pub(crate) incoming: Option<Tree>,
    pub(crate) shown: Option<Path>,
    /// A tab this frontend opened, to show once a watched view holds it.
    pub(crate) showing: Option<Path>,
    /// Whether `/` was opened, for want of a tab to show, since the last view.
    pub(crate) root_asked: bool,
    pub(crate) focus: BTreeMap<Path, Path>,
    /// The pane each tab zooms: drawn over the whole tab while it is the
    /// tab's focus and its layout draws it.
    pub(crate) zoomed: BTreeMap<Path, Path>,
    /// The session last chosen in each tab, to seat while it is there.
    pub(crate) seats: BTreeMap<Path, Path>,
    /// The agent the next new session offers first: the last one started.
    pub(crate) agent: Agent,
    /// Every path the tree watch has sent as a session, kept after it goes,
    /// so an ended session's place can be told from an ended plain's.
    pub(crate) sessions_seen: BTreeSet<Path>,
    /// The tabs of processes this frontend has asked to close, each with
    /// whether that close failed, until a view comes.
    pub(crate) giving_way: BTreeMap<Path, bool>,
    /// What the user made or started, by the path its answer gave, until the
    /// tree shows it.
    pub(crate) pending: Option<Path>,
    /// What was pending and the tree now shows, to give focus to if drawn.
    pub(crate) arrived: Option<Path>,
    /// The project the user made with the form, pending, whose session form
    /// opens once the tree shows it.
    pub(crate) offering: Option<Path>,
    /// The labels a make or start the form asked for claims, until
    /// workspaces refuses it, the tree shows it, or, once answered, a fresh
    /// tree comes, so a second form does not offer them.
    pub(crate) claimed: Vec<Claim>,
    pub(crate) screens: BTreeMap<Path, Pane>,
    pub(crate) mode: Mode,
    pub(crate) panel: Panel,
    /// The menu's item the arrows are on.
    pub(crate) menu: usize,
    /// Where a drag goes.
    pub(crate) grip: Option<Grip>,
    pub(crate) selection: Option<Selection>,
    /// The folder `godel` was opened from.
    pub(crate) opened: Folder,
    pub(crate) error: Option<String>,
    pub(crate) retries: BTreeMap<Held, Retry>,
    /// The layout of the tab shown when last laid out.
    pub(crate) laid: Vec<(Path, Area)>,
    /// The size last asked of each drawn process, until it answers with one.
    pub(crate) asked: BTreeMap<Path, Size>,
    /// Processes the tree shows running again after an exit or a save.
    pub(crate) restarted: BTreeSet<Path>,
    /// The last label the tree watch sent for each node, kept after the
    /// node goes, so a name is shown as its label, never its path.
    pub(crate) labels: BTreeMap<Path, String>,
    /// The activity the hub last held for each owner of a `status`, kept
    /// whatever the tree shows, but dropped when the tree shows its session
    /// stop running.
    pub(crate) activities: BTreeMap<Path, Activity>,
    /// The sessions the tree showed running when the statuses were last
    /// settled; one that leaves it has stopped.
    pub(crate) running: BTreeSet<Path>,
    /// The statuses a subscription is sending, until it is `Live`; none
    /// while it is live.
    pub(crate) hearing: Option<BTreeMap<Path, Stated>>,
    /// Whether a subscription has been live: its first snapshot is no news.
    pub(crate) listened: bool,
    /// The sessions whose done or failed came while the user was not looking
    /// at them, until they are.
    pub(crate) unseen: BTreeSet<Path>,
    /// News of a session the tree does not show running yet, with the hub's
    /// time of it, told once the tree shows the session running.
    pub(crate) owed: BTreeMap<Path, hub::Time>,
    /// The hub's time of each session's last nudge for each activity.
    pub(crate) nudged: BTreeMap<(Path, Activity), hub::Time>,
    /// The news this step heard, nudged once at its end.
    pub(crate) news: Vec<(Path, Activity)>,
    /// The inbox's topics as the hub last held them: `intake/*` and
    /// `inbox/*` of every owner.
    pub(crate) inbox: inbox::Held,
    /// The inbox's topics a subscription is sending, until it is `Live`;
    /// none while it is live.
    pub(crate) inbox_incoming: Option<inbox::Held>,
    /// What the last action did, said at the foot until the next key.
    pub(crate) note: Option<String>,
    /// The inbox's items a send or dismiss is publishing, until its last
    /// publish answers or one fails: no other is made of them meanwhile.
    pub(crate) sorting: BTreeSet<inbox::ItemId>,
    /// The view's clock, the last `Input::Tick`'s: milliseconds since the
    /// epoch, which an item's age and a send's time are read from.
    pub(crate) now: u64,
    /// When, on the view's clock, each session's activity last changed; it
    /// may be before the clock began, for one aged from the first snapshot.
    pub(crate) changed: BTreeMap<Path, i64>,
    /// The tool each waiting session waits on, when its status names one.
    pub(crate) waiting: BTreeMap<Path, String>,
    /// The time, on the view's clock, a wake asked for is due, until a tick
    /// at or past it comes, so wakes never stack.
    pub(crate) woken: Option<u64>,
    /// The summary of the latest report of each session done and unseen,
    /// once the hub answered it.
    pub(crate) summaries: BTreeMap<Path, String>,
    /// The sessions this step heard turn done unseen, whose latest report is
    /// asked for at its end.
    pub(crate) fetching: Vec<Path>,
    /// The sessions whose done status says the turn owes its report.
    pub(crate) unreported: BTreeSet<Path>,
    /// The hub's sequence of the status each session's turn began with, when
    /// heard: a report at or before it is an older turn's.
    pub(crate) turns: BTreeMap<Path, hub::Seq>,
    /// The time, on the view's clock, each row's flash ends.
    pub(crate) flashes: BTreeMap<Path, u64>,
    /// The toast at the foot, until it ends or a newer replaces it.
    pub(crate) toast: Option<Toast>,
    /// The user's home folder, shown as `~` in a toast.
    pub(crate) user_home: Option<String>,
    /// The agents the edges found on `PATH`; none when never told, which
    /// counts every agent found.
    pub(crate) found: Option<BTreeSet<&'static str>>,
}

/// A short message at the foot that acknowledges what happened.
#[derive(Clone, Debug)]
pub(crate) struct Toast {
    pub(crate) text: String,
    /// The time, on the view's clock, it ends.
    pub(crate) until: u64,
    /// The session whose news it tells, which takes it along if it stops.
    pub(crate) about: Option<Path>,
}

/// A session's status as the hub's subscription sent it.
#[derive(Clone, Debug)]
pub(crate) struct Stated {
    pub(crate) activity: Activity,
    /// The hub's time of it.
    pub(crate) time: hub::Time,
    /// The hub's sequence of it, when it starts a turn.
    pub(crate) starts: Option<hub::Seq>,
    /// Whether it is a done that owes its report.
    pub(crate) owes_report: bool,
    /// The tool it waits on, when it is waiting and names one.
    pub(crate) waiting_on: Option<String>,
}

/// `ms` on the view's clock as a signed time, to compare with `changed`.
pub(crate) fn signed(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

impl Model {
    pub(crate) fn new(name: Name, size: TermSize, opened: Folder) -> Model {
        Model {
            name,
            size,
            view: View::empty(),
            arranging: BTreeMap::new(),
            unanswered: BTreeMap::new(),
            overtaken: BTreeSet::new(),
            tree: Tree::default(),
            incoming: Some(Tree::default()),
            shown: None,
            showing: None,
            root_asked: false,
            focus: BTreeMap::new(),
            zoomed: BTreeMap::new(),
            seats: BTreeMap::new(),
            agent: Agent::FIRST,
            sessions_seen: BTreeSet::new(),
            giving_way: BTreeMap::new(),
            pending: None,
            arrived: None,
            offering: None,
            claimed: Vec::new(),
            screens: BTreeMap::new(),
            mode: Mode::Work,
            panel: Panel {
                shown: true,
                ..Panel::default()
            },
            menu: 0,
            grip: None,
            selection: None,
            opened,
            error: None,
            retries: BTreeMap::new(),
            laid: Vec::new(),
            asked: BTreeMap::new(),
            restarted: BTreeSet::new(),
            labels: BTreeMap::new(),
            activities: BTreeMap::new(),
            running: BTreeSet::new(),
            hearing: Some(BTreeMap::new()),
            listened: false,
            unseen: BTreeSet::new(),
            owed: BTreeMap::new(),
            nudged: BTreeMap::new(),
            news: Vec::new(),
            inbox: inbox::Held::default(),
            inbox_incoming: Some(inbox::Held::default()),
            note: None,
            sorting: BTreeSet::new(),
            now: 0,
            changed: BTreeMap::new(),
            waiting: BTreeMap::new(),
            woken: None,
            summaries: BTreeMap::new(),
            fetching: Vec::new(),
            unreported: BTreeSet::new(),
            turns: BTreeMap::new(),
            flashes: BTreeMap::new(),
            toast: None,
            user_home: None,
            found: None,
        }
    }

    /// The model with `found` as the agents on `PATH`, by the word `godel
    /// bridge` takes; the edges look, since the logic reads no environment.
    pub fn with_agents_found(mut self, found: BTreeSet<&'static str>) -> Model {
        self.found = Some(found);
        self
    }

    /// Whether `agent` was found on `PATH`: every agent is while the edges
    /// never said.
    pub fn agent_found(&self, agent: Agent) -> bool {
        self.found
            .as_ref()
            .is_none_or(|found| found.contains(agent.name()))
    }

    /// The form being filled in, if one is open.
    pub fn form(&self) -> Option<&Form> {
        match &self.mode {
            Mode::Form(form) => Some(form),
            _ => None,
        }
    }

    /// The menu a right click opened, if one is open.
    pub fn menu_open(&self) -> Option<&Menu> {
        match &self.mode {
            Mode::Menu(menu) => Some(menu),
            _ => None,
        }
    }

    /// The palette open, if one is.
    pub fn palette(&self) -> Option<&Palette> {
        match &self.mode {
            Mode::Palette(palette) => Some(palette),
            _ => None,
        }
    }

    /// The model with `home` as the user's home folder, which a toast shows
    /// as `~`; the edges read it, since the logic reads no environment.
    pub fn with_user_home(mut self, home: Option<String>) -> Model {
        self.user_home = home.filter(|h| !h.is_empty() && h != "/");
        self
    }

    /// `folder` as a toast says it: under the user's home folder, from `~`.
    pub(crate) fn tilde(&self, folder: &Folder) -> String {
        self.tilde_text(&folder.as_path().display().to_string())
    }

    /// The folder `text` names, said from `~` when it is under the user's
    /// home folder.
    pub fn tilde_text(&self, text: &str) -> String {
        let Some(home) = &self.user_home else {
            return text.to_string();
        };
        match text.strip_prefix(home.trim_end_matches('/')) {
            Some("") => "~".to_string(),
            Some(rest) if rest.starts_with('/') => format!("~{rest}"),
            _ => text.to_string(),
        }
    }

    /// The user's home folder, when the edges said one.
    pub(crate) fn user_home(&self) -> Option<&str> {
        self.user_home.as_deref()
    }

    /// The toast's text, until it ends.
    pub fn toast(&self) -> Option<&str> {
        let toast = self.toast.as_ref().filter(|t| t.until > self.now)?;
        Some(&toast.text)
    }

    /// Whether the panel row of `path` flashes now.
    pub fn flashing(&self, path: &Path) -> bool {
        self.flash_end(path).is_some_and(|until| until > self.now)
    }

    /// When the flash of the panel row of `path` ends: its own, or, while
    /// the row is folded, that of a row folded away under it, the latest.
    pub(crate) fn flash_end(&self, path: &Path) -> Option<u64> {
        let folded = self.panel.folded.contains(path);
        (self.flashes.iter())
            .filter(|(flashed, _)| *flashed == path || folded && flashed.is_below(path))
            .map(|(_, until)| *until)
            .max()
    }

    /// The view's name.
    pub fn name(&self) -> &Name {
        &self.name
    }

    /// The view as last adopted.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// How `tab` is arranged: as this frontend last asked, or else as the view
    /// says; none is the default.
    pub fn arrangement(&self, tab: &Path) -> Option<&Arrangement> {
        match self.arranging.get(tab).and_then(|asked| asked.last()) {
            Some(asked) => asked.as_ref(),
            None => viewed_arrangement(&self.view, tab),
        }
    }

    /// The processes the frontend knows, by path.
    pub fn tree(&self) -> &BTreeMap<Path, Process> {
        &self.tree.processes
    }

    /// The projects the frontend knows, by path.
    pub fn projects(&self) -> &BTreeMap<Path, Project> {
        &self.tree.projects
    }

    /// Whether `path` is a project's.
    pub fn is_project(&self, path: &Path) -> bool {
        self.tree.projects.contains_key(path)
    }

    /// The project `path` is in or is, if any.
    pub fn project_of(&self, path: &Path) -> Option<Path> {
        let first = path.segments().first()?;
        let project = Path::root().child(first.clone());
        self.is_project(&project).then_some(project)
    }

    /// The home tab of `path`, the tab it is drawn in when drawn: its
    /// project's, or else `/`'s.
    pub fn home(&self, path: &Path) -> Path {
        self.project_of(path).unwrap_or_else(Path::root)
    }

    /// The sessions directly under `tab`, in label order.
    fn sessions_in(&self, tab: &Path) -> Ordered {
        self.ordered(
            self.tree
                .processes
                .iter()
                .filter(|(path, process)| process.kind == Kind::Session && path.parent() == *tab)
                .map(|(path, _)| path.clone()),
        )
    }

    /// The session directly under `tab` that `path` is or is in, if any.
    pub(crate) fn session_holding(&self, tab: &Path, path: &Path) -> Option<Path> {
        self.sessions_in(tab)
            .paths()
            .iter()
            .find(|session| path.is_at_or_below(session))
            .cloned()
    }

    /// The session `tab` draws: the one last chosen in it while it is there
    /// or pending, else its first by label, else none.
    pub fn seat_of(&self, tab: &Path) -> Option<Path> {
        let sessions = self.sessions_in(tab);
        let chosen = self.seats.get(tab).filter(|chosen| {
            sessions.paths().contains(chosen) || self.pending.as_ref() == Some(*chosen)
        });
        chosen.or(sessions.paths().first()).cloned()
    }

    /// How `tab` is arranged as this frontend draws it: its arrangement with
    /// the seat in the place of a session it holds unhidden, live or ended,
    /// the first by label; with none, the seat is tiled at the end.
    pub(crate) fn seated(&self, tab: &Path) -> Option<Arrangement> {
        self.seated_as(tab, self.seat_of(tab).as_ref())
    }

    /// How `tab` is arranged with `seat` seated in it, by `seated`'s rule.
    fn seated_as(&self, tab: &Path, seat: Option<&Path>) -> Option<Arrangement> {
        let arrangement = self.arrangement(tab)?;
        let Some(seat) = seat else {
            return Some(arrangement.clone());
        };
        let held = self.ordered(
            self.sessions_seen
                .iter()
                .filter(|p| p.parent() == *tab && *p != seat)
                .filter(|p| arrangement.holds(p) && !arrangement.hidden.contains(p))
                .cloned(),
        );
        let old = held.paths().first();
        Some(match old {
            Some(old) => mux::seat(arrangement, old, seat),
            None => arrangement.clone(),
        })
    }

    /// The tabs to show: `/` and the projects of the view's. Until the tree
    /// is live every tab shows, and a project the user made keeps its tab
    /// until the tree shows it.
    pub fn tabs(&self) -> Vec<&Path> {
        self.view
            .paths()
            .into_iter()
            .filter(|tab| {
                tab.is_root()
                    || self.incoming.is_some()
                    || self.is_project(tab)
                    || self.pending.as_ref() == Some(*tab)
            })
            .collect()
    }

    /// The left panel.
    pub fn panel(&self) -> &Panel {
        &self.panel
    }

    /// The nodes directly under `path` in the tree: those below it with none
    /// between.
    fn under(&self, path: &Path) -> Vec<&Path> {
        let below = |p: &&Path| p.is_below(path);
        self.tree
            .paths()
            .filter(below)
            .filter(|p| !self.tree.paths().filter(below).any(|q| p.is_below(q)))
            .collect()
    }

    /// Whether `path` is a plain process directly under `/`.
    fn is_global(&self, path: &Path) -> bool {
        path.parent().is_root()
            && self
                .tree
                .processes
                .get(path)
                .is_some_and(|p| p.kind == Kind::Plain)
    }

    /// The panel's rows directly under `path`'s, in label order: for `/`, the
    /// plain processes directly under it, and for any other, what is directly
    /// under it in the tree.
    pub fn children(&self, path: &Path) -> Vec<Path> {
        let under = self.under(path).into_iter();
        let shown = under.filter(|p| !path.is_root() || self.is_global(p));
        self.ordered(shown.cloned()).paths().to_vec()
    }

    /// Whether `path` is listed apart: a node at the top of the tree, with
    /// none above it but `/`, that is no project or plain process, as a
    /// session an older build kept directly under `/`.
    pub fn is_older(&self, path: &Path) -> bool {
        !self.is_project(path) && !self.is_global(path) && self.under(&Path::root()).contains(&path)
    }

    /// The panel's rows, top to bottom, less what a fold hides.
    pub fn rows(&self) -> Vec<Path> {
        self.deep_rows().into_iter().map(|(row, _)| row).collect()
    }

    /// The panel's rows, each with how many rows it lies under: `/` and its
    /// plain processes, then each project with what is in it, then what an
    /// older build kept directly under `/`, each in label order.
    pub fn deep_rows(&self) -> Vec<(Path, usize)> {
        fn walk(model: &Model, path: &Path, depth: usize, rows: &mut Vec<(Path, usize)>) {
            rows.push((path.clone(), depth));
            if !model.panel.folded.contains(path) {
                for child in model.children(path) {
                    walk(model, &child, depth + 1, rows);
                }
            }
        }
        let mut rows = Vec::new();
        walk(self, &Path::root(), 0, &mut rows);
        let root = Path::root();
        let tops = self.ordered(self.under(&root).into_iter().cloned());
        let (projects, older): (Vec<&Path>, Vec<&Path>) = tops
            .paths()
            .iter()
            .filter(|p| !self.is_global(p))
            .partition(|p| self.is_project(p));
        for top in projects.into_iter().chain(older) {
            walk(self, top, 0, &mut rows);
        }
        rows
    }

    /// The status of the process at `path`, if the tree shows one.
    pub(crate) fn status(&self, path: &Path) -> Option<Status> {
        self.tree.processes.get(path).map(|p| p.status)
    }

    /// Whether the tree shows a running session at `path`.
    pub(crate) fn is_running_session(&self, path: &Path) -> bool {
        self.tree
            .processes
            .get(path)
            .is_some_and(|p| p.kind == Kind::Session && p.status == Status::Running)
    }

    /// The activity of the session at `path`, as its own `status` says: none
    /// while the hub's subscription is not live, for a session the tree does
    /// not show running, and for one with no status.
    pub fn activity(&self, path: &Path) -> Option<Activity> {
        if self.hearing.is_some() || !self.is_running_session(path) {
            return None;
        }
        self.activities.get(path).copied()
    }

    /// The view's clock, in milliseconds since the epoch: the time the
    /// last `Input::Tick` brought.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// How long ago, in milliseconds on the view's clock, the activity of
    /// the session at `path` last changed; none while it has no activity.
    pub fn age(&self, path: &Path) -> Option<u64> {
        self.activity(path)?;
        let changed = *self.changed.get(path)?;
        Some(u64::try_from(signed(self.now).saturating_sub(changed)).unwrap_or(0))
    }

    /// The tool the session at `path` waits on, while it is waiting and its
    /// status names one.
    pub fn waiting_on(&self, path: &Path) -> Option<&str> {
        (self.activity(path)? == Activity::Waiting)
            .then(|| self.waiting.get(path).map(String::as_str))
            .flatten()
    }

    /// The summary of the latest report of the session at `path`, while it
    /// is done and unseen and the hub has answered with one.
    pub fn summary(&self, path: &Path) -> Option<&str> {
        let done = self.activity(path) == Some(Activity::Done) && self.is_unseen(path);
        done.then(|| self.summaries.get(path).map(String::as_str))
            .flatten()
    }

    /// Whether the session at `path` is done or failed, and the user has not
    /// looked at it since.
    pub fn is_unseen(&self, path: &Path) -> bool {
        self.unseen.contains(path)
    }

    /// The mark of `tab`: the most urgent standing of the sessions whose home
    /// tab it is; none when none has an activity.
    pub fn tab_activity(&self, tab: &Path) -> Option<Activity> {
        self.rollup(tab).map(|(activity, _)| activity)
    }

    /// The standing of each marked session.
    fn standings(&self) -> impl Iterator<Item = (&Path, Activity)> {
        (self.tree.processes.keys())
            .filter_map(|path| Some((path, standing(self.activity(path)?, !self.is_unseen(path)))))
    }

    /// What a project's row says of its sessions: the most urgent standing
    /// of the marked sessions whose home tab it is, and how many share it;
    /// none when none has an activity.
    pub fn rollup(&self, project: &Path) -> Option<(Activity, usize)> {
        let standings: Vec<Activity> = (self.standings())
            .filter(|(path, _)| self.home(path) == *project)
            .map(|(_, standing)| standing)
            .collect();
        let top = standings.iter().max().copied()?;
        Some((top, standings.iter().filter(|s| **s == top).count()))
    }

    /// How many marked sessions need the user, waiting or done or failed
    /// unseen, and how many are working.
    pub fn needing(&self) -> (usize, usize) {
        self.standings()
            .fold((0, 0), |(need, work), (_, standing)| match standing {
                s if s.calls() => (need + 1, work),
                Activity::Working => (need, work + 1),
                _ => (need, work),
            })
    }

    /// The tab shown.
    pub fn shown(&self) -> Option<&Path> {
        self.shown.as_ref()
    }

    /// The process in focus in the tab shown.
    pub fn focus(&self) -> Option<&Path> {
        self.focus.get(self.shown.as_ref()?)
    }

    /// What the user made or started that the tree does not show yet.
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

    /// The menu's item the arrows are on.
    pub fn menu(&self) -> usize {
        self.menu
    }

    /// The text selected.
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// The last refusal or failure, shown at the foot.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// What the last action did, said at the foot.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// The inbox's topics as the hub last held them.
    pub fn inbox(&self) -> &inbox::Held {
        &self.inbox
    }

    /// The inbox's items still to sort, newest first.
    pub fn unsorted(&self) -> Vec<(Path, inbox::ItemId, inbox::Intake)> {
        inbox::unsorted(&self.inbox)
    }

    /// The projects an item may be sent to, numbered from 1 in this order:
    /// the panel's, by label, of those the tree holds.
    pub fn send_targets(&self) -> Vec<Path> {
        self.ordered(self.tree.projects.keys().cloned())
            .paths()
            .to_vec()
    }

    /// The intake: the plain process directly under `/` labelled
    /// `inbox::INTAKE_LABEL`.
    pub fn intake(&self) -> Option<&Process> {
        self.tree
            .processes
            .values()
            .find(|p| self.is_global(&p.path) && p.label.as_str() == inbox::INTAKE_LABEL)
    }

    /// Whether the intake is there and not running.
    pub fn intake_stopped(&self) -> bool {
        self.intake().is_some_and(|p| p.status != Status::Running)
    }

    /// Whether the tree, live, holds no intake: none was set up, or it was
    /// ended.
    pub fn no_intake(&self) -> bool {
        self.incoming.is_none() && self.intake().is_none()
    }

    /// Whether the inbox screen is drawn: in the inbox, or typing its filter.
    pub fn inbox_shown(&self) -> bool {
        matches!(
            self.mode,
            Mode::Inbox { .. } | Mode::Line(Field::SendTo { .. }, _)
        )
    }

    /// The panel's width on this terminal: none hidden, and never every column.
    pub fn panel_width(&self) -> u16 {
        if self.panel.shown {
            PANEL_WIDTH.min(self.size.cols.saturating_sub(1))
        } else {
            0
        }
    }

    /// The area processes are laid out in: the terminal less the tab line on
    /// top, the foot bar below and the panel at the left, never under one row.
    pub fn area(&self) -> Area {
        let panel = self.panel_width();
        Area {
            row: u16::from(self.size.rows >= 2),
            col: panel,
            rows: cells(self.size.rows.saturating_sub(2)),
            cols: cells(self.size.cols.saturating_sub(panel)),
        }
    }

    /// What the user sees a node as: the last label the tree watch sent
    /// for it, even once it is gone, or else its last segment, or `/`.
    pub fn label_of<'a>(&'a self, path: &'a Path) -> &'a str {
        let segment = || path.segments().last().map_or("/", |s| s.as_str());
        self.labels.get(path).map_or_else(segment, String::as_str)
    }

    /// `paths` in label order.
    pub(crate) fn ordered(&self, paths: impl IntoIterator<Item = Path>) -> Ordered {
        Ordered::by_label(paths.into_iter().map(|path| {
            let label = self.label_of(&path).to_string();
            (path, label)
        }))
    }

    /// The processes the tab `tab` draws, in label order: for `/` or a
    /// project, the plain processes directly under it and its seat with every
    /// process below the seat; for any other, everything at or below it.
    pub(crate) fn draws(&self, tab: &Path) -> Ordered {
        let plain_only = tab.is_root() || self.is_project(tab);
        let seat = self.seat_of(tab);
        self.ordered(
            self.tree
                .processes
                .iter()
                .filter(|(path, process)| {
                    if plain_only {
                        process.kind == Kind::Plain && path.parent() == *tab
                            || seat.as_ref().is_some_and(|seat| path.is_at_or_below(seat))
                    } else {
                        path.is_at_or_below(tab)
                    }
                })
                .map(|(path, _)| path.clone()),
        )
    }

    /// The processes the tab shown hides, of those the tree holds.
    pub fn hidden(&self) -> Vec<&Path> {
        let Some(tab) = self.shown.as_ref() else {
            return Vec::new();
        };
        let live = self.draws(tab);
        let Some(seated) = self.seated(tab) else {
            return Vec::new();
        };
        self.tree
            .processes
            .keys()
            .filter(|p| live.paths().contains(p) && seated.hidden.contains(p))
            .collect()
    }

    /// Whether any tab hides the process at `path`.
    pub fn is_hidden(&self, path: &Path) -> bool {
        self.view
            .paths()
            .into_iter()
            .filter_map(|tab| self.seated(tab))
            .any(|a| a.hidden.contains(path))
    }

    /// What a change to `tab` starts from: its arrangement for the processes
    /// now, or on a default tab what the default draws.
    pub(crate) fn current(&self, tab: &Path) -> Arrangement {
        let processes = self.draws(tab);
        match self.seated(tab) {
            Some(arrangement) => settle(&arrangement, tab, &processes),
            None => mux::adopt(tab, self.seat_of(tab).as_ref(), &processes),
        }
    }

    /// How the tab shown is laid out now, for a grip to hold.
    pub(crate) fn laid(&self) -> Option<Laid> {
        let tab = self.shown.clone()?;
        Some(Laid {
            arrangement: self.current(&tab),
            area: self.area(),
            zoom: self.zoom_of(&tab).cloned(),
            mode: self.mode.clone(),
            tab,
        })
    }

    /// The lines the tab shown draws between its tiled panes, where a drag
    /// grips them: none while it is zoomed.
    pub fn edges(&self) -> Vec<Edge> {
        match self.shown.as_ref() {
            Some(tab) if self.zoom_of(tab).is_none() => mux::edges(&self.current(tab), self.area()),
            _ => Vec::new(),
        }
    }

    /// The pane `tab` zooms: the one it was asked to, while it is the tab's
    /// focus.
    pub fn zoom_of(&self, tab: &Path) -> Option<&Path> {
        self.zoomed
            .get(tab)
            .filter(|pane| self.focus.get(tab) == Some(*pane))
    }

    /// The arrangement of the tab shown with `new` beside the focus; none for
    /// a default tab, which stores nothing.
    pub(crate) fn placed(&self, new: &Path) -> Option<Arrangement> {
        let tab = self.shown.as_ref()?;
        let settled = settle(&self.seated(tab)?, tab, &self.draws(tab));
        Some(beside(&settled, self.focus(), new))
    }

    /// The layout of the tab shown, with what it draws plus `extra`, a path
    /// with its label: each tiled pane gives its last column and row to the
    /// line beside its neighbour.
    pub(crate) fn layout_with(&self, extra: Option<(&Path, &str)>) -> Option<Layout> {
        let tab = self.shown.as_ref()?;
        let drawn = self.draws(tab);
        let labelled = drawn.paths().iter().map(|p| (p.clone(), self.label_of(p)));
        let extra_labelled = extra.map(|(p, label)| (p.clone(), label));
        let procs = Ordered::by_label(labelled.chain(extra_labelled));
        let placed = extra.and_then(|(new, _)| self.placed(new));
        let arrangement = placed.or_else(|| self.seated(tab));
        let lead = self.seat_of(tab);
        let area = self.area();
        let laid = mux::layout(tab, lead.as_ref(), arrangement.as_ref(), &procs, area);
        Some(gutters(laid, area))
    }

    /// The layout of the tab shown with `new`, labelled `label`, seated in
    /// it in place of its seat.
    pub(crate) fn layout_seating(&self, new: &Path, label: &str) -> Option<Layout> {
        let tab = self.shown.as_ref()?;
        let old = self.seat_of(tab);
        let drawn = self.draws(tab);
        let kept = drawn
            .paths()
            .iter()
            .filter(|p| !old.as_ref().is_some_and(|old| p.is_at_or_below(old)));
        let labelled = kept.map(|p| (p.clone(), self.label_of(p).to_string()));
        let procs = Ordered::by_label(labelled.chain([(new.clone(), label.to_string())]));
        // Seated as it will be once it arrives, while the focus and the tab
        // stay as they are: in a session's place, or, with none to take,
        // beside the focus.
        let arrangement = self.seated_as(tab, Some(new)).map(|a| {
            if a.holds(new) {
                a
            } else {
                beside(&settle(&a, tab, &procs), self.focus(), new)
            }
        });
        let area = self.area();
        let laid = mux::layout(tab, Some(new), arrangement.as_ref(), &procs, area);
        Some(gutters(laid, area))
    }

    /// The layout of the tab shown: while it zooms a pane its layout draws,
    /// that pane alone over the whole tab.
    pub fn layout(&self) -> Option<Layout> {
        let laid = self.layout_with(None)?;
        let zoomed = self
            .shown
            .as_ref()
            .and_then(|tab| self.zoom_of(tab))
            .filter(|pane| laid.drawn.iter().any(|(drawn, _)| drawn == *pane));
        Some(match zoomed {
            Some(pane) => Layout {
                drawn: vec![(pane.clone(), self.area())],
                floating: 0,
                left: 0,
            },
            None => laid,
        })
    }
}
