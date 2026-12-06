# mux — design

The mux is the user's views of the tree. A view is a named list of
tabs, each a place in the tree with how the user arranged its panes. The mux core
decides how a view changes and who may change it, and holds the rules that lay
out a tab's panes: by its arrangement, or by the shape of the tree when it has
none. A frontend draws a view and is the user's hands in it: it moves focus,
sends keys to the process in focus, draws each process's screen, and starts and
ends processes. The daemon keeps views in the hub, through the core's `Views`
port; the frontend calls the mux and workspaces
([system design](../../docs/design.md)).

The core holds no screen and no focus, and is never on the path of keys or
output. Neither the core nor the frontend holds a process, keeps one alive, or
decides whether one exists: closing a tab, a frontend or the daemon leaves every
process running.

```
godel daemon    mux-rpc-socket ── calls in ──▶ mux core
                      │ (the daemon's server, per-view lock and watchers)
                      └── views port ──▶ mux-views-hub ──▶ hub

godel [view <name>]  mux-frontend-tui ── watch, open, close, arrange ▶ mux
                           ├── make, start, run, rename, end,
                           │   send, resize, attach, watch ───▶ workspaces
                           └── subscribe to each status ▶ hub
```

## 1. Contract

### Calls

```
Mux {
  view  : Caller × Name        → View
  watch : Caller × Name        → Stream View
  open  : Caller × Name × Path → View | OutOfReach
  close : Caller × Name × Path → View | OutOfReach | NoTab
  arrange : Caller × Name × Path × Arrangement?
                               → View | OutOfReach | NoTab | BadArrangement
}
```

Any call may also answer `Failed`: the mux could not complete it, and changed
nothing.

| term | definition |
|---|---|
| `Caller`, `Stream` | as [workspaces](../../workspaces/docs/design.md#1-contract) defines them; `Path` and `Segment` as the [system design](../../docs/design.md#workspaces) does |
| `Name` | a view's name: a segment |
| `View` | `View { tabs : [Tab] }`: the tabs a caller reaches, in the order opened; no path is in it twice |
| `Tab` | `Tab { path : Path, arrangement : Arrangement? }`; none is the default arrangement |
| tab | a path in a view: `/` or a project, in the frontend's use; the frontend gives a tab's layout only what it draws: the plain processes directly under it, and the session it seats (§1 Frontend) with that session's processes, the session leading. A process is a pane of one tab |
| `Arrangement`, `Split`, `Float`, `Weight` | as the Core defines them |
| `view` | the view of that name; a view never opened has no tabs |
| `watch` | the view, then the view again after each change, until the mux or the caller ends it |
| `open` | adds a tab of the path at the end of the view, with the default arrangement, or leaves the view as it is when the tab is in it |
| `close` | removes the path's tab, and its arrangement |
| `arrange` | stores the tab's whole arrangement; none goes back to the default. A caller who sees a tab sees its whole arrangement, and every path in it is at or below that tab (`a_caller_sees_only_paths_within_a_tab`) |
| `OutOfReach` | the access rule does not let the caller change that tab |
| `NoTab` | a close or an arrange of a path with no tab in the view |
| `BadArrangement` | the arrangement repeats a path, holds one outside the tab, or has a `Split` that is not normal |

- **Every call that changes a view saves it before it answers,** and a save that
  fails fails the call, so the view kept is always the view served.
- **Every call answers the view as the caller reaches it,** after the call.

### Core

```
apply  : View × Caller × Change → View | OutOfReach | NoTab | BadArrangement
see    : Caller × View          → View
by_label : [(Path, Text)]            → Ordered
layout : Path × Path? × Arrangement? × Ordered × Area → Layout
adopt  : Path × Path? × Ordered        → Arrangement
seat   : Arrangement × Path × Path   → Arrangement
settle : Arrangement × Path × Ordered → Arrangement
check  : Path × Arrangement           → () | BadArrangement
move_pane : Arrangement × Path × Direction → Arrangement
hide   : Arrangement × Path          → Arrangement
beside : Arrangement × Path? × Path  → Arrangement
float  : Arrangement × Path × Area   → Arrangement
tile   : Arrangement × Path          → Arrangement
nudge  : Arrangement × Path × Direction × Area → Arrangement
edges  : Arrangement × Area                → [Edge]
drag   : Arrangement × Edge × ℕ × Area      → Arrangement
resize : Arrangement × Path × Direction × Area → Arrangement
stretch : Arrangement × Path × Sides × ℕ × ℕ × Area → Arrangement
read   : Value → Activity?
standing : Activity × Bool → Activity
is_news  : Activity? × Activity? → Bool

Change      = Open(Path) | Close(Path) | Arrange(Path, Arrangement?)
Arrangement { tiled : Split?, floating : [Float], hidden : [Path] }
Split       = Pane(Path) | Across([(Weight, Split)]) | Down([(Weight, Split)])
Float       { path : Path, row : ℕ, col : ℕ, rows : ℕ⁺, cols : ℕ⁺ }
Weight      = ℕ⁺
Direction   = Up | Down | Left | Right
Edge   { split : [ℕ], after : ℕ, across : Bool, at : ℕ, from : ℕ, len : ℕ }
Sides  { top : Bool, bottom : Bool, left : Bool, right : Bool }
Area   { row : ℕ, col : ℕ, rows : ℕ⁺, cols : ℕ⁺ }
Layout { drawn : [(Path, Area)], floating : ℕ, left : ℕ }
Views  { load : Name → Kept, save : Name × View → () | Failed }
Kept   = Found(View) | Empty | Failed
Activity = Idle | Working | Done | Failed | Waiting
```

| term | definition |
|---|---|
| `apply` | a view after a change; pure |
| `see` | a view as the caller reaches it; pure |
| `by_label` | the paths given, each once, with the label first given for it, in label order; the only way to make an `Ordered` that holds a path, so no other order reaches the layout rules; pure |
| `Ordered` | a tab's processes in label order |
| `layout` | where each of a tab's processes goes in an area, from the tab's path, its lead if it has one, its arrangement if it has one, and the processes it draws, in label order: the rules in Behaviour; pure, and run by each frontend at its own size |
| lead | the process the default rule gives a tab's main area, as the frontend gives a tab the session it seats; none lays the tab out by its top processes alone |
| `Arrangement` | a tab's panes: `tiled` fill the tab, `floating` lie over them in one-cell borders, the last on top, and `hidden` are not drawn. A path is in it once, and is at or below the tab |
| `Float` | a pane in a one-cell border, since panes have none and an unframed float cannot be told from what is under it. Its `row` and `col` are the inside's first cell, as an offset in the tab, and its `rows` and `cols` the inside's size, which is the process's: the border lies around them |
| `Split` | how the tiled area divides: a pane, or children left to right (`Across`) or top to bottom (`Down`), each with its `Weight`. It is normal when `Across` and `Down` hold at least two children and neither directly holds its own kind |
| `adopt` | the arrangement that draws what the default rule draws for those processes and that lead |
| `seat` | an arrangement with one path put in another's place: the second path takes every place the first had, tiled, floating or hidden, and the first is gone; with the second already in it, or the first not, it is as it was; pure and normal |
| `settle` | an arrangement for the processes as they are: a path gone is dropped, and a live one it does not place is tiled at the end of the root split, in label order |
| `check` | whether an arrangement is well formed for the tab at that path; the one test of it, made by `apply` and on reading a kept view |
| `move_pane`, `hide`, `beside` | an arrangement with the tiled pane moved a step, a pane hidden, or a pane tiled after another, or at the end of the root split when the focus floats or nothing is in focus (`no_tiled_focus_goes_to_the_end_of_the_root`); each pure and normal |
| `float`, `tile`, `nudge` | an arrangement with a pane floating last, a pane at the end of the root split, or the floating pane moved a step inside the area; each pure and normal |
| `edges` | every line the layout draws between neighbouring tiled children of a settled arrangement in an area, outer splits first; pure |
| `Edge` | such a line: the child indices from the root to the split it divides, the child before it, whether it runs down a column (an `Across`) or along a row (a `Down`), the column or row it is drawn on, the last of the child before it, and the cells it runs |
| `drag` | an arrangement with a line moved to a column or row, as near as the children on each side allow: neither gets less than it needs to draw every pane in it (20 columns or 5 rows a pane, by weight along a split of the line's kind, the neediest child across one of the other), or than it has, if less; the split's weights become its children's sizes in cells, and a child left out for room takes their mean, or less where the mean would draw it there, so it stays out on that screen and comes back on one with room; unchanged when the line does not move; pure and normal |
| `resize` | an arrangement with a pane a step bigger or smaller by an arrow: a tiled pane's line at its right or bottom, or else at its left or top, in the nearest split along the arrow holding it, dragged 2 columns or 1 row the way the arrow points; a floating pane's right or bottom border stretched so; pure and normal |
| `stretch` | an arrangement with a float's border sides, one or a corner's two, dragged to a cell, from where the area draws it: the inside never under 3 by 3, or its size if less, and the border inside the tab; only a side that moves is stored; pure |
| `Area` | a rectangle of a frontend's terminal: its top row, its left column and its size |
| `drawn`, `floating`, `left` | the processes given an area; how many of the last of those float, bottom first, each area being the inside of its border; and how many got none for want of room |
| `Views` | the port the core declares for keeping views; `mux-views-hub` fills it |
| `Activity` | what a session is doing, as its own `status` says ([bridge](../../bridge/docs/design.md), its topics): between turns, in a turn, its turn done, its turn failed, or waiting for the user; in that order of urgency, least first, so a list of them ranks by `Ord`. Each has a glyph of its own, one character, read without colour: `○` idle, `●` working, `✓` done, `✗` failed, `!` waiting; waiting, done and failed *call* the user |
| `read` | the activity of a `status` value, by its `state` alone; `ended`, any other state and a value of another shape give none, so a status of a shape this build does not know draws no mark; pure |
| `standing` | how a session ranks: its activity, but a done or failed the user has seen ranks as idle; pure |
| `is_news` | whether a session going from one activity, or none, to another is news to the user: a move into one that calls them; pure |
| `waiting_on` | the tool a `status` value says a waiting session waits on: its `waiting_on` text; none for any other state or when it names none; pure |
| `spinner` | the frame of the working spinner at a time in milliseconds: `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏`, one per `SPIN_MS`, 125 ms, so 8 a second; pure |
| `Kept` | what `load` found: a view; none, as when none was ever saved or one was saved in a shape this build does not know or with an arrangement that is not well formed; or no answer |
| label order | siblings by label, each node before the nodes below it: a path's place is, for each node along it, that node's label, or its segment when none is given, compared lowercased (Rust's `to_lowercase`, not full Unicode case folding), then exactly, then by segment, so no two paths tie and a node's label orders all below it |

`mux-rpc-socket` serves the calls with `wire-rpc-socket` from the core's
`Describe`. It loads a view through the `Views` port on its first call, runs the calls
on one view one at a time in the order they arrive, applies each change, saves the
view, and only then holds it and sends each watcher what `see` gives it.

### Frontend

```
Frontend {
  step : Model × Input → Model × [Effect]
  draw : Model × TermSize → Frame
}

Model  { name : Name, view : View, tree : Tree, shown : Path?,
         arranging : Path ↦ [Arrangement?], focus : Path ↦ Path,
         zoomed : Path ↦ Path,
         seats : Path ↦ Path, agent : Agent,
         pending : Path?, screens : Screens,
         mode : Mode, menu : ℕ, panel : Panel, selection : Selection?,
         opened : Folder, activities : Path ↦ Activity, unseen : [Path],
         owed : Path ↦ hub.Time, nudged : (Path × Activity) ↦ hub.Time,
         now : ℕ, changed : Path ↦ ℤ, waiting : Path ↦ Text,
         summaries : Path ↦ Text, unreported : [Path],
         turns : Path ↦ hub.Seq, flashes : Path ↦ ℕ, toast : Toast?,
         woken : ℕ?, found : [Agent]?, offering : Path?,
         claimed : [Claim], inbox : inbox.Held, note : Text?,
         sorting : [inbox.ItemId] }
Toast  { text : Text, until : ℕ, about : Path? }
Claim  { parent : Path, label : Label, answered : Bool }
Tree   { processes : Path ↦ Process, projects : Path ↦ Project }
Mode   = Work | Prefix | InPanel | Arrange | Resize | Line(Field, Text)
       | Form(Form) | Confirm([Path]) | Palette(Palette)
       | Help(ℕ) | Menu(Menu) | Inbox(ℕ)
Palette { kind : GoTo | Commands, query : Text, picked : Entry?,
          from_go_to : Bool, error : Text?, drawn : (Rect, [(Row, Entry)])? }
Entry  = Place(Path) | Command(Char)
Menu   { target : Target, at : Cell, picked : Do, error : Text? }
Target = Row(Path) | Tab(Path) | Pane(Path) | Panel
Field  = Process(Path) | Rename(Path) | SendTo(ℕ)
Agent  = claude | pi | opencode | codex | agy
Form   { kind : FormKind, agent : Agent, folder : Text, folder_typed : Bool,
         name : Text, named : Bool, at : FormField, picked : Text?,
         error : Text?, listing : Listing }
FormKind  = Project | Session(Path)
FormField = Agent | Folder | Name
Listing   = None | Asked(Want) | Answered(Want, Dir, [Text]?)
Want      { dir : Dir, start : Text }
Choice    { path : Text, hint : Text? }
Panel  { shown : Bool, selected : ℕ, folded : [Path] }
Selection { path : Path, from : Cell, to : Cell }
Cell   { row : ℕ, col : ℕ }
Input  = Key(Key) | Mouse(Mouse) | Paste(Text) | Resized(TermSize)
       | Output(Path, Output) | Watched(Event) | Viewed(View)
       | Heard(hub.Event) | Inbox(hub.Event)
       | Answer(Op, Reply) | Lost(Held) | Mismatched | Tick(Time)
       | Listed(Dir, Text, Dir, [Text]?) | Drew
Held   = Attach(Path) | Tree | View | Status | Inbox
Effect = Call(Op) | Detach(Path) | Draw | Wake(Duration) | Copy(Text)
       | Notify(Text) | Open(Text) | Exit(Text?) | List(Dir, Text)
TermSize { rows : ℕ, cols : ℕ }
```

| term | definition |
|---|---|
| `shown` | the tab this frontend shows; each frontend has its own, so two frontends of one view show tabs independently |
| `focus` | for each tab, the process that receives the user's keys while the tab is shown; this frontend's alone |
| `zoomed` | for each tab, the pane the user zoomed in it, which it zooms while that pane is the tab's focus; dropped when the focus moves off it, when the tab shown no longer draws it, on `Zoom` again and on `Arrange`; this frontend's alone, and not kept past it |
| zoom | a tab zooming a pane its layout draws lays out that pane alone over its whole area, with no line, border or count of what is left out; its other panes keep their places, undrawn |
| `seats` | for each tab, the session last chosen in it, by a panel row, by `NewSession` or by its tab giving way; this frontend's alone |
| `agent` | the agent the next `NewSession` form offers first: that of the last session this frontend asked to start, `claude` until it asks, or, when it is not in `found`, the first that is; an agent picked and then cancelled is not kept; this frontend's alone, and not kept past it |
| `Agent` | an agent a session runs, of a fixed list in the frontend, `claude`, `pi`, `opencode`, `codex`, then `agy`, the only agents the frontend offers, each the word `godel bridge` takes |
| `found` | the agents the edges found on the view's `PATH`, once, at its start: an executable file of the agent's name in an absolute folder of it, a folder not absolute, as an empty one is, skipped; none when never told, which counts every agent found |
| `Form` | the box a new session or project is made from, every field filled in: a session's `agent`, its project's folder and the name `{agent}-{n}`, the least `n` from 1 no process in the project has as its label; a project's folder the view's own and its name the folder's last part. `folder` is the folder field's text: the folder filled in until a key is typed in it (`folder_typed`), then the user's, which filters the folders listed; `named` is whether the user typed in the name field, until which the name follows the agent or the folder; `at` is the field the keys edit; `picked` the folder picked with the arrows or the mouse, by its path, so a list that changes under it keeps it, none until one is or once more is typed; `error` why Enter made nothing, until the next key; `listing` the listing asked of the edges for the folder part of a path typed and the names that start with its last part, and its answer. While the folder field is at hand and nothing is typed in it, it shows `type to filter, or a path`, dim, and lists every choice |
| choices | the folders a form offers, each once, the first kept, with its hint: for a session, its project's folder `(project)`, then the folders of every project and then every session, then `opened` `(here)`; for a project, `opened` first, then the rest; then, while the listing answered serves the one the form now wants, the folder listed, as the disk spells it, and its folders. Letters typed keep the choices that hold them in order, case ignored; a path typed, from `/` or from `~`, the user's home, as `~` or `~/…`, keeps those that start with it, case ignored, itself first when it is one, case kept, its folder part read as the listing answered it; one not absolute once `~` is expanded leaves none. Enter makes in the folder picked, and nowhere when the list no longer shows it, as when its session ended, so another is never made in in its place; else, for a path typed, in that path when it is a choice, and nowhere when it is not, so a folder that only starts with it is never made in unpicked; else in the first. So a folder is used only when it is known to be there: a project's or a session's, `opened`, or one a listing of its parent named |
| `offering` | the project the user made with the form, pending, whose session form opens once the tree shows it, if the mode is still `Work`; whatever replaces `pending` replaces it |
| `claimed` | the labels of the makes and starts the form asked for, each with the parent it goes under and whether workspaces answered the call with a value, until workspaces refuses or fails the call, the tree shows a child of that parent with that label, or, for one answered, a fresh tree comes at `Live` after the tree's watch was lost, which shows all that is; a form neither offers nor takes one |
| seat | the session a tab draws: the one `seats` holds while the tree shows it directly under the tab or it is `pending`, else the first session directly under the tab in label order, else none. A tab seats one session at a time, so the others are reached from the panel |
| home tab | the tab a node is drawn in, when it is drawn: a project's, for the project and everything in it; `/`'s, for `/` and every other node |
| `arranging` | for a tab, what this frontend asked it to be arranged as, oldest first, of the asks whose view has not come; the newest is drawn in place of the view's until a watched view holds it, or its `arrange` calls are all answered and a view of another's has arrived since the last was made, or the last fails. A view holding an older ask is that ask's own, late, so it ends that ask and those before it and leaves the newer. The watch can skip a view, so another's view is judged by the count of calls unanswered |
| `pending` | what the user made or started, at the path workspaces' answer drew, until the tree shows it; a process takes focus when the tree shows it, if the tab shown draws it |
| `Tree` | the projects and processes the frontend knows, each with its label, and each process with its kind, from its watch of workspaces |
| label | what the user sees a node as: the last label the tree watch sent for it, kept after the node goes, or, before the tree has reported it, its path's last segment, and `/` for `/`. Every name the frontend shows is a label: tabs, panel rows, a line's words, the end's confirmation and the foot's errors; a path is never shown. A label typed is checked at the foot by workspaces' own `Label::parse`, so one it refuses, such as one with a control or unseen character, makes nothing and says why |
| `Panel` | the left panel: the tree, always drawn unless the user hides it, 24 columns wide and never every column; the summary line, then `/` and its plain processes, then each project with what is in it, then, under the heading `older`, which is no row, the sessions at workspaces' old level ([workspaces §4](../../workspaces/docs/design.md#4-open-assumptions)) and any node whose parent the tree lacks; each list in label order. A session's row ends in its age, unless idle, a project's in its rollup, unless idle, each right-aligned at the panel's last column with a blank before it, and a row's name is cut with `…` so it fits, and on a row too deep for any name its indent, mark and glyph too; this frontend's alone |
| `menu` | the menu item the arrows are on, by its place in the menu; it starts on the first each time the menu opens, and means nothing outside `Prefix` |
| command | a key of the menu, with its group, its word at the foot and the guide, its name in the commands palette and the sheet, and what it needs: nothing, a tab shown, or a process in focus. One table, `COMMANDS`, holds them, in four groups: make (`a` session, `w` project, `s` process), go to (`Space` find, `j` needs you, `i` inbox, named `the inbox` in the palette and needing nothing, `t` next tab, `n` next pane, `p` panel), pane (`z` zoom, `m` arrange, `r` run again, `l` rename, `e` end) and view (`f` hide panel, which the guide, the foot's menu, the commands palette and the sheet name show panel while the panel is hidden, `c` close tab, `:` commands, `?` keys, `q` quit); the menu's items, the guide, the commands palette and the sheet are all read from it |
| guide | the box drawn above the foot after the prefix: every command, a column per group under its title, each its key and word, the one the arrows are on reversed, `i`'s word `inbox <n>`, `n` the items unsorted; drawn only while the terminal has room for it, the foot then saying `Esc cancel` and, at its left in grey, unless an error or a toast is there, `bot stopped: r to restart` while the intake is stopped or `no bot: godel inbox setup telegram` while it is missing; and otherwise the foot names every menu key, `i`'s words `inbox <n>`, `inbox <n>, bot stopped` or `inbox <n>, no bot` |
| `Palette` | a box in the top third of the screen, 64 columns wide or the screen less 4, its filter typed on its first row and up to 10 rows under it: go to lists every project and session as its labels joined by `/`, the most recently changed first, a project by its newest session, those with no state last, each with its mark and age; commands lists every command but itself by name, with its key, one that cannot run dim. Letters typed keep the rows that hold them in order, case ignored, ranked: a label that starts with them, a word that does (at the start or after `/`, `-`, `_` or a blank), the letters together, the letters apart; within each, the order above. `picked` is the row the keys are on, by what it is, never by its place, so a list that changes under it keeps it, and none is lit while it has left the list; typing picks the first row again. `error` is why Enter did nothing, until the next key: `<label> is gone` for a place the list no longer holds, which clears the pick, and, for a command that would do nothing, why: `nothing in focus`, `it is running`, `no other pane` or `no other tab`. `>` as the first key in go to switches to commands, and Backspace on its empty filter goes back. The wheel moves the pick, stopping at the ends. `drawn` is where the last frame drew the box and each row's entry, noted on `Drew`: a click reads it, so it runs what the user saw on that row though the list changed since |
| sheet | `Help`: the box of every key of every mode, `keys`, with what each does, by section: while working, the menu by its four groups, the panel, arrange, resize, a line, the form, the inbox, a confirmation, a palette, the sheet itself and the mouse's right click, each section every key of its list, read from the same lists the foot and the boxes' borders name; scrolled by the arrows and the wheel, from row `ℕ`, and closed by Esc, `q` or `?` |
| `Menu` | the box a right click opens at the mouse, kept on screen, of what the thing under it can do, each item what a key does: a project's row opens, makes a session in it, folds or unfolds while it has rows under it, renames and ends; a session's or a process's row the same but for the session; `/`'s row only opens; a tab closes, and a project's renames; a pane, or a float's border, zooms or unzooms, floats or tiles, hides, runs again while stopped, renames and ends; the panel below its rows makes a project. `picked` is the item the arrows are on, by what it does, never by its row, so a menu that changes under it keeps it. `error` is why Enter or a click did nothing, until the next key: `<label> is gone` when what the menu was opened on has left the tree, the view or the tab's panes. `drawn` is where the last frame drew the box and each row's item, noted on `Drew`: a click runs the item the user saw on that row while the menu still offers it, though the menu changed since |
| card | the box centred in an empty view, of what to do first, each line its words and its keys, and clicked to do it: in a project's tab, ` no sessions here yet `: `new session`, `new project` and `find`; elsewhere, while there is no project, ` no projects yet `: `new project` and `find`, and while there are some, ` nothing here yet `: `find` and `new project`. On a view smaller than 30 by 7 one line says the card's first line instead: `Ctrl+Space, then <key>: <words>` |
| `Selection` | text the user dragged over in a pane, between two cells of its screen; this frontend's alone |
| `Cell` | a cell of a process's screen, from its top left, from 0 |
| `activities` | each session's `Activity`, as the hub's subscription last sent its `status`, kept whatever the tree shows, and dropped when the tree shows a session it showed running stop running, so a session run again is unmarked until it publishes again; a session is *marked* with it while the subscription is live and the tree shows the session running, and otherwise not at all |
| `unseen` | the sessions whose done or failed came, as news, while the user was not looking at them, until the user looks at them, their activity moves on, or the tree shows them not running |
| `owed` | news heard of a session the tree does not show running yet, unknown to it or stopped, with the hub's time of its `status`, told once the tree shows the session running, if it still calls the user; dropped when the activity moves on or the tree shows the session stop running |
| `nudged` | the hub's time of the `status` each session last nudged the user with, for each activity; dropped when the tree shows the session stop running |
| looking at | a session is looked at while it is the focus of the tab shown |
| `now` | the view's clock, in milliseconds since the epoch: the time the last `Tick` brought, which also times an inbox item's age and a send. The edges send a `Tick` before every other input they hand `step` but `Drew`, a key, a mouse report, a resize, an answer or any watch's or the hub's event, so whatever an input starts, an age, a flash or a toast, is timed when it comes |
| `changed`, age | when, on the view's clock, each session's activity last changed, which a repeat of the same state, a `worked` flip included, does not; a session's age is `now` less it, while it is marked. A snapshot's `Live` gives each session it changes, or first gives, an age of how much older its hub time is than the newest in the snapshot, so the newest is aged 0, none is negative, and the hub's clock is never compared with the view's; one it leaves as it was keeps its age. Dropped with its activity |
| `waiting` | the tool each waiting session's `status` names, by `waiting_on`; dropped when it moves on or stops running |
| `summaries` | the summary of the latest `report` of each session done and unseen, as the hub's `latest` answered it; kept only while the session is done and unseen |
| `unreported` | the sessions whose last status is a done that says its `report` is `missing`: the turn owed one and sent none, so its latest is an older turn's |
| `turns` | the hub's sequence of the status each session's turn began with, while heard: a working status whose `worked` is false, by `Activity::starts_turn`, which the bridge publishes only on a prompt, whatever the state before it; a report at or before it is an older turn's, as the bridge itself judges a report by the turn's start. With no turn start heard, as when the view opened mid-turn, the report is trusted |
| `flashes` | when each panel row's flash ends, 1.5 s after its session's activity changed, heard live, or after what the user made or started arrived in the tree; dropped when the session stops running. A folded row flashes while a row folded away under it does; a flash lights the whole row, its glyphs keeping their colours |
| `Toast` | a message at the foot's left, in the accent colour, that ends 4 s after it came; a newer replaces it; `about` is the session whose news it tells, which takes it along when it stops running |
| `woken` | when the last `Wake` this frontend asked for is due, until a `Tick` at or past it, so wakes never stack |
| summary line | the panel's first line while any marked session needs the user or works: `{n} need you · {m} working`, either half left out at nought, quiet; needing the user is waiting, or done or failed unseen, as `standing` ranks them; pinned over the rows, which scroll under it; a click on it is `Jump` only while it counts any that need the user |
| rollup | what a project's row says at its right: the most urgent `standing` of the marked sessions whose home tab it is, the rule of a tab's mark, and how many share it, as `! 2`; its glyph in its colour, folded or open; none while that standing is idle, every session idle or done or failed and seen, so a calm project says nothing at its right, while its tab keeps its idle mark |
| detail line | a quiet line under a marked session's row, from under its name, cut with `…`, only while it needs the user: waiting, `asks: <tool>`; failed unseen, `failed: API error`; done unseen, its latest report's summary once the hub gave it. A click on it is a click on its row |
| mark | an `Activity`'s glyph, in its colour: waiting red and bold, failed red, done green, working yellow, idle `QUIET`; drawn in a session's panel row in place of the session sigil `◆`, at the start of its pane's mark, and, for a tab, the most urgent `standing` of the marked sessions whose home tab it is, before the tab's label; on the tab shown, and for idle, in the tab's own colour. In the panel, working is the `spinner`'s frame at `now`; the tab and the pane keep `●` |
| `opened` | the folder `godel` was opened from, a workspaces `Folder`, which fills in a new project's |
| `Screens` | the frontend's copy of the screen of every process it draws, at that process's size |
| `Mode` | what the next key means: work, a menu item after the prefix, moving in the panel, arranging the tab shown, sizing its pane in focus, a line typed at the foot for a new process, a new label or the project an inbox item goes to, the form of a new session or project, a list to confirm, a palette's filter or pick, scrolling the sheet, an item of a right-click menu, or sorting the inbox on the row selected |
| action | what the user asks of the frontend, by a menu item chosen by its letter, by arrows and Enter, by a click at the foot, in the guide or on the card, by a command run from the palette, or by a right-click menu's item: `NewProject`, `NewSession`, `Start`, `Rename`, `Panel`, `Fold`, `Close`, `NextTab`, `NextPane`, `Zoom`, `Arrange`, `Run`, `End`, `Jump`, `Inbox`, `GoTo`, `Commands`, `Keys` or `Quit`; `step` reads each from its key |
| `Op` | a mux, workspaces or hub call, made as the frontend's caller; a hub `Publish` of an inbox topic is its `declare`, as the inbox declares it, then its `publish`, and carries what is published after it, in order |
| `inbox` | the inbox's topics as the hub's subscription last held them, `intake/<item>` and `inbox/<item>` of every owner, taken whole at its `Live`; the items to sort are the inbox core's `unsorted` of it, newest first |
| inbox screen | drawn over the panes' area in `Inbox` and while its `SendTo` line is typed: `inbox · <n> unsorted`, `bot stopped: r to restart` while the intake is stopped, `no bot: godel inbox setup telegram` while it is missing, each item as its source, its age, its first link and its text in quotes, each cut to the room with an ellipsis, a cut send as `sending to <label>`, and the projects it may go to, numbered |
| intake | the plain process directly under `/` labelled `inbox`, the inbox core's `INTAKE_LABEL`, which `godel inbox setup telegram` starts it with; *stopped* when the tree shows it and not running; *missing* when the tree, live, holds none, never set up or ended |
| `sorting` | the items whose send or dismiss is publishing: from the key that made it until its last publish answers or one is refused or fails |
| `note` | what the last action of the inbox did, as `sent to <label>` or `dismissed`, said at the foot's left until the next key, unless an error is |
| `Reply` | what an `Op` answered: its value, the refusal its part names, `Failed`, or, for the hub's calls alone (the status watch, the inbox watch, `latest` and a publish), `Mismatched`: a hub of another build; any other daemon of another build is the input `Mismatched` |
| `Watched`, `Viewed`, `Heard`, `Inbox` | an event from the tree watch; a view from the view watch; an event of the hub's subscription for the status watch; one of the hub's subscription for the inbox watch |
| `Lost` | a stream the frontend holds ended: an attach, the tree watch, the view watch, the status watch or the inbox watch |
| `Mismatched` | a daemon answered `build` with another build |
| `Drew` | the edges drew a frame of the model as it is, sent after each frame: `step` notes what a palette's or a menu's box showed on each row, and asks nothing, not even a frame |
| `Effect` | what `step` asks the edges to do: make a call, drop an attach, draw a frame, send a `Tick` after a wait (at once for none, which is how `step` learns the time), put text on the user's clipboard, ring the user's terminal's bell and ask it to show a notification, open a link with the system's opener, `open` on macOS and `xdg-open` elsewhere, give back the terminal and exit, printing why if there is a why, or list a folder's folders whose names start with a text, case ignored, hidden ones only when it starts with `.`, and send them, with the folder as the disk spells it, as `Listed` |
| `List`, `Listed` | a listing of a folder's folders whose names start with a text, the last part typed, case ignored, hidden ones only when it starts with `.`, names only, sorted, at most 200 of those, on a thread that may block, so the keys never wait for it; `Listed` with none when it is not a folder that can be read. `Listed` also carries the folder as the disk spells it: each last part of the folder asked that its real path has but for case takes the real path's case, so a folder typed in another case on a disk that ignores case, as macOS's does, is made in as the disk has it; the parts from the last link on, which the real path resolves, stay as typed, and so does the whole folder when it cannot be read or the result is not the same folder. A listing of 200 may have been cut, so more typed asks again; one of fewer holds every name that starts with more typed |
| `Key`, `Mouse`, `Text`, `Time`, `Duration` | a key or a mouse report from the user's terminal, a string, an instant of the system's clock, a wait; `Time` reaches `step` only as `Tick` |
| `Frame` | what the user's terminal shows: the panel, with its summary line, ages, rollups, detail lines and flashes, the view's name and the tabs, the foot bar with any toast, each drawn process's screen in its area, a line between tiled panes, a floating one's in its border, how many processes were left out, the card in an empty view, the inbox screen over the panes' area while it shows, and over all of it the guide after the prefix, the form's box, a palette, the sheet or a right-click menu while one is open, and, in `Work` or a typed line, the cursor of the process in focus, unless a float covers it or its pane is scrolled back, or in a form the cursor at the end of the text field at hand, at the start of the folder field's placeholder while nothing is typed in it, or in a palette at the end of its filter |
| `TermSize` | the user's terminal's size, of any number of rows and columns; the area its processes are laid out in has at least one of each |
| `Output`, `Event`, `Size` | workspaces' contract types, named from its core's root, as [workspaces](../../workspaces/docs/design.md#1-contract) defines them; the size the frontend asks of a process is its area's, less the line beside any neighbour, clamped to `MAX_ROWS` by `MAX_COLS` |

- **A key reaches the process in focus, and only it,** unless it is the prefix,
  the key after it, Alt with an arrow, or typed in the panel, arrange or resize
  mode, the inbox screen, a line, a confirmation, a form, a palette, the sheet
  or a menu. The foot bar shows the keys the mode accepts but the arrows and
  Enter on the menu, the panel's left and right, and Alt with an arrow, on any
  terminal of 42 columns or more; at work it names the prefix and then, each with its words while they
  fit, `a` session, `Space` find, `:` commands and `?` keys. After the prefix
  the guide shows every command in its group, and the frontend takes one as an
  action; the prefix twice sends the prefix itself.
- **Every key the foot, the guide or the card names can be clicked,** so no key
  needs remembering; the arrows it names only say what they do. A
  click means what it lies on, as `chrome` says; `draw` places things by the same
  answers, so a click cannot miss what is drawn.
- **Only the user moves focus,** or a process, a tab or the layout leaving it:
  the user by `NextPane`, by `Jump`, as a panel row chosen, by `Start`, which gives the new process focus once the
  tree shows it, if the tab shown draws it, by a panel row chosen, which focuses
  the row's process, and by `NextTab`, a panel row of a project or `/`,
  `NewProject` or `NewSession` showing another tab, which keeps its own focus;
  when the process in focus leaves the tab shown or is left out of its layout,
  or the tab shown leaves the view, focus moves to the next drawn process in
  label order.
- **`End` ends the process in focus, or the project or process selected in the
  panel, and everything below it,** so it first says how much goes and ends
  nothing until the user confirms.
- **A rename changes only a label,** so it touches no view, tab, arrangement or
  attach: views are kept by path, and a path never changes.
- **Closing a tab or quitting never ends a process;** only `End` does.
- **`step` and `draw` are pure.**

## 2. Guarantees

Each is the mux's share of a system invariant or rule, or its own. Every guard is
a test named here, in the `tests/` of the crate it checks.

### Core and daemon

Guards of a view's store are `mux-views-hub`'s; of its serving and watching,
`mux-rpc-socket`'s; the rest are the core's. A row may name guards of more than
one.

| guarantee | statement | guard |
|---|---|---|
| **Tabs keep the order opened** | `open` adds a tab at the end and no call moves one, so a view's tabs are in the order opened, whatever their paths; the frontend draws them in that order, never by label. | `tabs_stay_in_the_order_opened`, `tabs_are_drawn_in_the_order_opened` |
| **One tab per path** | No view holds a path twice: `apply` never makes one, and a saved view that does is read as none. | `a_saved_view_with_a_repeated_tab_is_empty`; `apply` by construction |
| **A read writes nothing** | A load makes no hub call but `latest` and `schema`, so it declares, publishes and removes nothing, and asking for a view, as `view` or `watch` does, never saved or saved, leaves the hub as it was; only a save declares or publishes. | every load in `mux-views-hub`'s `tests/views.rs` that the hub answers, through its `load` helper, `a_load_declares_nothing` and `a_declared_topic_with_no_entry_is_empty` among them; `a_view_of_a_name_never_saved_saves_nothing`, `a_view_of_a_saved_name_saves_nothing`, `a_call_that_changes_nothing_saves_and_sends_nothing` |
| **Views come back** | A daemon started again serves each view as it last saved it, arrangements included. A view saved in a shape this build does not know, one with an arrangement that is not well formed, and one never saved, has no tabs. | `views_survive_a_restart`, `an_arranged_view_survives_a_save`, godel test `a_process_and_its_view_outlive_the_daemon`, `an_unknown_shape_is_empty`, `an_old_view_shape_is_empty`, `a_view_under_a_version_of_another_shape_is_empty`, `a_saved_view_with_a_bad_arrangement_does_not_decode` |
| **The kept view is current** | After each call that changes a view, the `Views` port holds the view the mux serves, and the hub's topic holds what the port saved. Serves the system rule *a part's kept state is current after each operation*. | `the_topic_holds_the_view_after_each_call`, `load_after_save_gives_the_view` |
| **A call that changes nothing is silent** | A call that leaves a view as it is saves nothing and sends its watchers nothing. | `a_call_that_changes_nothing_saves_and_sends_nothing` |
| **A failed save changes nothing** | A call whose save fails answers `Failed`, and the view served and watched stays as it was. | `a_failed_save_changes_nothing` |
| **An arrangement is well formed** | `arrange` stores an arrangement only if no path repeats in it, every path is at or below the tab, and every `Split` is normal; else it answers `BadArrangement` and changes nothing. | `a_bad_arrangement_is_refused` |
| **Reach is checked before the arrangement** | An `arrange` out of the caller's reach answers `OutOfReach`, then `NoTab` for a path with no tab, and only then judges the arrangement. | `arrange_checks_reach_first` |
| **An arrangement stays with its tab** | `open` of a tab already open keeps its arrangement; `close` forgets it, so opening the path again gives the default; `arrange` of none goes back to the default. | `open_keeps_a_tabs_arrangement`, `closing_a_tab_forgets_its_arrangement`, `arrange_then_none_goes_back_to_the_default` |
| **The arrange call is described** | An arrangement passes the checks of the mux's own `describe()`. | `an_arrangement_passes_describe` |
| **A name is a segment** | A call whose `name` is not a segment answers `Malformed(BadParams)`. | `a_bad_name_is_bad_params` |
| **Every call answers the view as the caller reaches it** | A call's answer, and each watcher's view, is the view as that caller reaches it. | `answers_are_seen_by_the_caller` |
| **Calls on a view do not race** | Changes to one view made at once all land, each on the view the one before left. | `concurrent_opens_all_land` |
| **Access follows the tree** | A caller sees only tabs within its view reach and changes only tabs within its change reach; a refused call changes nothing. Serves invariant 4 ([system](../../docs/design.md)). | `access`, `arrange_checks_reach_first` |
| **A silent or lost hub fails the call** | A hub call with no answer within 2 s, its wait for the connection included, or on a lost connection, answers `Failed`, and the next call connects again; a failed load is loaded again. | `a_silent_hub_fails_then_reconnects`, `a_lost_hub_fails_then_reconnects`, `a_failed_load_answers_failed_then_loads_again` |
| **Watch misses nothing** | A watcher gets the view, then each view after a change, in order; one that falls behind has its stream ended, never a change skipped silently. | `watch_sees_every_change`, `slow_watcher_is_dropped` |
| **The layout follows the tree** | For a tab with no arrangement, the drawn areas never overlap and together fill the area; a group's top process sits left of every process below it, and a lead left of every other process; a process is left out only when no room is left for one more, and the first top process, or the lead, never is. | `layout_fills_the_area`, `children_sit_right_of_their_process`, `the_lead_sits_left_of_the_rest`, `layout_leaves_out_only_for_room` |
| **A seat takes its place** | `seat` gives the new path every place the old had, keeps everything else where it was, and stays well formed for any tab both are below. | `seat_takes_the_place_it_is_given` |
| **Panes go in label order** | Where the user has not arranged them, a tab's groups, and the processes in a group, go in label order, as do the new processes `settle` tiles; a lead's group takes first those not below the lead, then those below it, each in label order, and so do the panes `adopt` stores; labels compare lowercased, then exactly, then by segment. The layout rules take processes only as `by_label` orders them. | `the_default_layout_is_in_label_order`, `adopt_is_in_label_order`, `settle_tiles_the_new_in_label_order`, `labels_compare_lowercased_then_exactly`, `a_node_comes_before_those_below_it_and_its_siblings_after_them`, `a_path_given_twice_is_kept_once_with_its_first_label`, `equal_labels_order_by_id`, `the_example_seated_tab`; `Ordered` by construction |
| **An arrangement is laid out whole** | For a tab with an arrangement, the tiled areas never overlap and together fill the area; a split divides by weight as the default rule divides; a stored path not among the live processes is skipped, a live one not in it is tiled at the end; what is drawn and left out is every live process not hidden, each once; hidden and floating panes are neither tiled nor counted in `left`. | `an_arrangement_fills_the_area`, `weights_split_as_the_default_does`, `layout_skips_the_gone_and_tiles_the_new`, `hidden_and_floating_panes_are_not_tiled_or_counted`, `new_processes_join_an_across_root_in_label_order`, `a_new_process_wraps_a_down_root`, `a_new_process_wraps_a_pane_root`, `a_dropped_child_counts_every_pane_in_it`, `the_nominal_size_leaves_a_child_out` |
| **A floating pane stays inside its tab** | For any stored `Float` and any area, the inside and, where the area has 3 cells or more that way, the border lie in the area, and the inside is the stored size or all the room there is. What a smaller screen moves or shrinks is drawn so; what is stored does not change. | `a_floating_pane_stays_inside_its_tab`, `a_stored_float_is_unchanged_when_a_smaller_screen_moves_it` |
| **A float starts and moves by the rule** | `float` starts a pane at half the tab, centred, never under 3 by 3, last in `floating`, wherever it was; floating a pane alone leaves nothing tiled. `tile` puts it at the end of the root split. `nudge` moves it up to 1 row or 2 columns from where it is drawn, and at an edge nothing moves. | `floating_starts_at_half_the_tab_centred`, `floating_is_never_under_three_by_three`, `floating_a_pane_alone_leaves_nothing_tiled`, `tiling_a_float_puts_it_at_the_end_of_the_root`, `a_float_moves_one_row_or_two_columns`, `a_float_at_the_edge_stays`, `a_float_a_smaller_screen_moved_nudges_from_where_it_is_drawn` |
| **The default is an arrangement** | For the tabs the levels allow, `adopt` draws what the default rule draws, to the cell. | `adopt_draws_what_the_default_draws`, `adopt_is_normal` |
| **A change keeps every pane once** | `move_pane`, `hide`, `beside`, `float`, `tile`, `nudge` and `settle` leave each pane in the arrangement once, and every `Split` normal; `move_pane` moves only a tiled pane, and `nudge` only a floating one. | `move_keeps_every_pane_once`, `move_keeps_splits_normal`, `hide_and_beside_keep_every_pane_once`, `float_and_tile_keep_every_pane_once`, `settle_is_normal_and_idempotent`, `a_split_left_with_one_child_of_its_parents_kind_is_spliced`, `only_a_tiled_pane_moves`, `only_a_floating_pane_nudges` |
| **A move goes by the table** | A tiled pane moves as Behaviour says: it swaps along its split, leaves it across, or joins a neighbour across the root, and at an edge nothing moves. | `a_move_along_its_split_swaps`, `a_move_at_the_edge_does_nothing`, `a_move_across_leaves_for_the_parent`, `a_move_across_the_root_joins_a_neighbour`, `a_join_goes_on_the_side_of_the_move`, `a_neighbour_along_the_move_takes_it_at_that_end`, `a_first_pane_joins_the_neighbour_after_it`, `a_lone_pane_does_not_move` |
| **Weights follow the pane** | A child left alone takes the weight of the split it replaces; a swapped pane keeps its weight and one that leaves its split, or joins one by `beside`, `tile` or `settle`, takes the mean weight of the split it joins; a new split takes the neighbour's weight. | `a_child_left_alone_takes_the_weight_of_its_split`, `a_swapped_pane_keeps_its_weight`, `a_pane_that_leaves_takes_the_mean_weight_and_what_stays_keeps_its_weights`, `a_pane_that_joins_a_split_takes_its_mean_weight`, `new_processes_join_an_across_root_in_label_order`, `a_new_split_takes_the_neighbours_weight` |
| **Weights divide in proportion** | A split gives each child `⌊weight × total / Σweights⌋` cells, the remainder to the last, on any screen; the default's two thirds is the same division of weights 2 and 1. | `weights_divide_in_proportion_on_any_screen`, `weights_split_as_the_default_does`, `adopt_draws_what_the_default_draws` |
| **A session's activity is what it says** | `read` takes a session's activity from its own `status` by its `state`, and nothing else; an ended session, or a value of another shape, has none. The bridge's every `Status` reads as its activity. | `a_status_reads_by_its_state`, `an_ended_or_unknown_status_reads_as_none`, godel test `every_bridge_status_reads_as_its_activity` |
| **Urgency is one order** | Waiting ranks above failed, failed above done, done above working, working above idle; a done or failed seen ranks as idle; each activity has a glyph of its own. | `the_most_urgent_ranks_first`, `a_seen_done_or_failed_ranks_as_idle`, `every_activity_has_its_own_glyph` |
| **Only a move into a call is news** | A session is news only when it moves into waiting, done or failed, from another activity or from none. | `only_waiting_done_and_failed_call_the_user`, `only_a_move_into_a_call_is_news` |
| **Sizes the user sets** | Every line the layout draws is an `Edge`; `drag` puts it on the column or row asked for, or as near as the minimum allows, and never makes a pane left out that was drawn, nor an arrangement not well formed; a size set is stored as weights in cells, so it draws to the cell on that screen and in proportion on another, and a child the split left out for room stays out on that screen and comes back on one with room; a line that does not move changes nothing. `resize` moves the pane's own line the way the arrow points, along the nearest split of that axis, or a float's right or bottom border. `stretch` follows the mouse with the sides held, keeping the inside 3 by 3 and the border in the tab. | `every_line_drawn_is_an_edge`, `a_drag_follows_the_mouse`, `a_drag_down_follows_the_mouse`, `a_drag_stops_at_the_minimum`, `a_drag_keeps_room_for_every_pane_inside_a_child`, `a_drag_that_moves_nothing_changes_nothing`, `sizes_set_are_weights_in_cells`, `a_child_left_out_takes_the_mean_size_and_comes_back_with_room`, `a_child_left_out_stays_out_on_the_screen_dragged`, `a_split_dragged_with_a_child_left_out_can_still_shrink`, `no_drag_leaves_a_pane_out_or_breaks_the_arrangement`, `a_key_moves_the_line_the_way_the_arrow_points`, `a_key_moves_the_nearest_line_of_its_axis`, `a_float_stretches_by_its_edge_or_corner`, `a_float_stays_three_by_three_and_inside_its_tab`, `a_key_moves_a_floats_right_or_bottom_border` |
| **The core is pure** | The core's crate names no part's crate but `wire`, and only pure libraries beside it, and its source no I/O, clock, thread or process module. Serves invariant 6. | `mux_core_is_pure` |
| **The mux is off the work path** | No mux call takes or answers terminal bytes, and the core names no terminal type. Serves the system rule *the mux is never on the work path*. | `no_mux_call_carries_bytes`, `mux_core_is_pure` |

### Frontend

| guarantee | statement | guard |
|---|---|---|
| **The foot bar is always drawn** | Every frame shows the keys the mode accepts, each with its words while they fit, in order, and the rest keys alone, from the left edge, or against the right beside an error, a toast, a note, a line, a form or a confirmation, with a blank kept after an error or a toast while the keys alone fit; in `Work` the menu's key leads, needed, then `a` session, `Space` find, `:` commands and `?` keys, each kept only with its words, while they fit, each of which can be clicked or pressed after the prefix, and `i` is not among them; after the prefix, while the guide fits, the foot says only `Esc cancel`, beside, at its left in grey, a stopped or missing intake as the guide says, and otherwise names every menu key, `i` with the inbox's count and its intake's state; a palette and the sheet name their keys on their box's lower border instead, and the foot is blank; which fit on any terminal of 42 columns or more, the width of the prefix foot's keys, the widest mode's, which the menu's `i` widens by two over 40; the work foot with every key's words fits 65 columns; an error outranks the words; the keys outrank a typed line and its label: a line too long for its room shows its end, by columns, its label gives up its end to it, marked with an ellipsis, but keeps up to half the room, and the cursor never lies on the keys. A tab that draws nothing shows the card, or on a view smaller than 30 by 7 says what to press: in a project's tab to start a session, and elsewhere to make a project; or, when it hides processes, how to bring one back, by the panel if it shows or by the keys that show it. | `the_foot_bar_is_always_drawn`, `a_narrow_foot_bar_keeps_every_key`, `a_narrow_arrange_foot_keeps_every_key`, `the_widest_foot_fits_42_columns`, `the_whole_work_foot_fits_65_columns`, `resize_mode_names_its_keys_and_each_is_pressed`, `the_spare_keys_of_a_narrow_foot_give_way_and_its_menu_stays`, `every_work_key_shows_with_its_words_and_is_clicked_there`, `the_spare_keys_at_work_are_menu_keys`, `the_work_foot_is_the_short_set`, `the_work_foot_has_no_bare_key`, `the_menu_foot_says_esc_cancel`, `the_go_to_box_as_drawn`, `the_keys_sheet_as_drawn`, `a_foot_keeps_its_words_for_the_keys_that_fit`, `an_error_outranks_the_foots_words`, `a_toast_or_an_error_keeps_a_blank_before_the_keys`, `a_toast`, `an_empty_tab_too_small_for_the_card_says_what_to_press`, `an_empty_project_shows_the_card`, `an_all_hidden_tab_says_how_to_bring_one_back`, `a_wide_typed_line_keeps_off_the_keys`, `a_long_typed_line_keeps_the_start_of_its_label`, `a_cut_label_ends_in_an_ellipsis` |
| **The panel shows the tree** | Unless hidden, every frame shows the tree, as many rows as the panel has room for and always the row marked, with sessions marked and folds kept: `/` and its plain processes, then each project with what is in it, then, under a heading that is no row, the sessions at workspaces' old level ([workspaces §4](../../workspaces/docs/design.md#4-open-assumptions)), each list in label order. | `the_panel_shows_the_tree`, `the_panel_lists_projects_with_their_sessions_by_label`, `a_click_on_a_panel_row_focuses_opens_or_folds`, `the_panel_selection_stays_on_its_row` |
| **Tabs are projects** | Once the tree is live, the tab row draws `/`, when it is open, and the tabs of projects, in the order opened; no tab of a session or process is drawn. A tab the tree shows as a process gives way to its home tab: the frontend opens the home tab, unless the view holds it, then closes the process's, and shows the home tab with the session seated, if it showed the process's; a frontend that did not show it does not move. Two frontends giving way at once leave the home tab once, and the second's `NoTab` shows nothing; a close that fails is made again with the next view, not before. | `the_tab_row_draws_only_projects`, `a_session_tab_gives_way_to_its_projects`, `a_give_way_moves_no_frontend_that_was_not_showing_it`, `a_second_frontends_give_way_is_harmless`, `a_failed_give_way_is_made_again_with_the_next_view` |
| **A tab draws its own** | A project's tab, or `/`'s, draws the plain processes directly under it, and its seat with every process below the seat, the seat leading; no other session, and nothing of one. | `a_tab_draws_its_own`, `a_project_tab_draws_its_board_and_its_seat`, `a_tab_seats_its_first_session_until_one_is_chosen`, `the_seat_falls_to_the_next_session_when_it_ends` |
| **Every row opens its home tab** | A panel row chosen, by Enter or a press, shows its home tab, opening it if the view lacks it, unless the user shows another tab or chooses a row first, a later make, start or give-way shows another, or the open is refused or fails; a session's or a process's row seats the session it is or is in, if any, tiles the row's process again if that tab hides it, and focuses it. A seat in an arranged tab keeps its own place if the arrangement holds it, hidden or not, else takes the place of a session the arrangement holds unhidden, live or ended, the first by label, and is otherwise tiled at the end; a new session takes that place too, or else goes beside the focus, and starts at the size it is drawn at if nothing it is laid out by changes before it arrives (§4). | `every_row_shows_the_tab_that_holds_it`, `a_row_opens_its_home_tab`, `the_last_row_chosen_is_shown`, `a_session_row_seats_it_and_focuses_it`, `a_process_row_seats_its_session_and_focuses_it`, `a_seat_takes_the_arranged_place_of_the_last`, `a_seat_takes_the_place_of_an_ended_one`, `a_new_session_takes_the_arranged_place_of_the_last`, `a_new_session_in_a_hidden_seats_place_is_drawn`, `a_seat_takes_no_hidden_place`, `an_ended_plain_lends_no_place`, `a_new_session_starts_where_it_is_drawn`, `a_new_session_starts_where_it_is_drawn_past_a_gone_path`, `a_new_session_in_a_tab_with_no_seat_starts_where_it_is_drawn`, `a_tab_shown_after_a_row_stays_shown`, `the_tab_shown_again_keeps_an_open_waiting`, `a_give_way_cancels_a_waiting_show` |
| **Names are labels** | Every name drawn, in the tabs, the panel, a line's words and the end's confirmation, is the node's label, never its path. | `names_shown_are_labels`, `the_panel_shows_the_tree`, `a_gone_node_keeps_its_label` |
| **A rename keeps the view** | A label's change from the tree makes no mux call, attaches and detaches nothing, and leaves the view, the tabs, the arrangement and the focus as they were; in a tab with no arrangement a pane may move to its label's place. `Rename` starts from the label it has, and the same label asks nothing. | `a_rename_keeps_the_view`, `a_rename_starts_from_its_label` |
| **A session goes in a project** | `NewSession` starts a session in the project of the tab shown, its folder filled in with the project's; away from a project it says so and starts nothing. `NewProject` makes a project of a folder picked, `opened` first, and a name that follows the folder's last part until typed. Once workspaces answers, a project opens its tab and shows it, and a session is seated in its project's tab, which is shown. `Start` goes below the seat when the focus is in it. | `a_session_starts_in_its_project_with_its_folder_and_is_seated`, `a_start_goes_below_the_seat_in_focus`, `a_session_away_from_a_project_starts_nothing`, `a_project_is_made_with_a_folder_and_opens_its_tab`, `a_project_is_made_from_a_folder_picked`, `a_typed_project_name_stays`, `a_bad_session_name_starts_nothing`, `a_label_with_an_unseen_character_is_refused_at_the_prompt` |
| **A session starts with two keys after the prefix** | `NewSession` opens its form with every field filled in, `agent`, the project's folder and a free name `{agent}-{n}`, so Enter starts it; the name follows the agent until the user types in it. | `a_session_starts_with_two_keys_after_the_prefix`, `the_name_follows_the_agent_until_typed`, `the_default_name_skips_labels_the_project_has`, `a_session_reaches_workspaces` |
| **A session runs the agent picked** | On the agent field, the arrows move through the agents found, `claude`, `pi`, `opencode`, `codex`, then `agy`, round, and an agent's first letter, in either case, picks it, of two that share it the one after; a key that names none, a Backspace or a paste changes nothing; an agent not found is dim, the one the form holds too when none is found, says `not found` where the row has room for every such word, and cannot be picked, by key or click. Esc cancels, keeping `agent`; Enter starts the session as `godel bridge <agent>` and keeps that agent as `agent`, so the next form offers it first. With no agent found, Enter starts nothing and the form says `no agent found on PATH: claude, pi, opencode, codex, agy`. No agent is drawn past the box: on a narrow terminal the row is cut at its edge, and an agent left out is still picked by the arrows or its letter. | `a_session_runs_the_agent_chosen`, `every_agent_is_drawn_inside_the_form`, `the_agent_last_started_is_offered_first`, `the_agent_is_picked_not_typed`, `an_agent_not_found_is_skipped_and_said`, `with_no_agent_found_the_form_says_so_and_starts_nothing`, `with_no_agent_found_every_agent_is_dim`, `an_agents_letter_ignores_case`, `agents_are_found_on_the_path` |
| **A form makes only in a folder known to be there** | The folder field lists the choices; letters typed filter them, a path typed keeps those that start with it, case ignored, and lists its folder's folders that start with its last part, case ignored too, so none is lost past the listing's cut, `~` is the user's home, Tab on a path typed completes the part the folders that start with it share, or one alone whole and into it, in the folders' case, so `~/repos` on a disk that holds `~/Repos` becomes `~/Repos/`, and on an empty field or letters moves to the next field, and the arrows pick, by path, so a folder the list gains before it moves no pick. Enter makes in the folder picked, or in the path typed when it is a choice, its folder part as the disk spells it and its last part matched with case, so `~/repos/godel/` makes in `~/Repos/godel` and `~/repos` alone is listed as `~/Repos` but neither lit nor red; a folder that only starts with the path typed is not made in unless picked. A folder picked that the list no longer shows lights no row and stays picked until Enter, which makes nothing, clears the pick and says `<path> is gone: pick another`. A path not absolute, or one no folder known or listed matches once its folder's listing answers, is red with `not found`, and Enter makes nothing and calls nothing; one that folders only start with, none picked, is not red, as more typed may reach one, and Enter makes nothing and the form says `<path> is not a folder: Tab completes it, ↓ picks one`; while that listing is asked, Enter makes nothing and the form says `looking…` until it answers. A listing answered for a folder the user has since typed past is dropped, and the list follows what is typed now; the listing is asked again only when the folder part changes, more is typed past one that may have been cut, or a `.` starts the last part. | `the_folder_list_offers_known_folders_first`, `typing_filters_by_letters_in_order`, `typing_a_path_lists_its_subfolders`, `tab_completes_the_common_part_and_arrows_pick`, `a_tilde_is_the_home`, `a_path_from_the_home_filters_to_it`, `a_folder_that_is_not_there_blocks_enter`, `a_path_typed_is_the_folder_or_one_picked`, `enter_before_the_listing_says_it_is_looking`, `tab_on_an_empty_folder_field_moves_on`, `the_folder_picked_stays_as_the_list_changes`, `a_folder_picked_that_goes_starts_nothing`, `a_listing_cut_is_asked_again_by_the_part_typed`, `a_late_listing_is_ignored`, `a_missing_folder_and_a_reason_are_said_in_red`, `a_listing_names_subfolders_only`, `a_path_typed_in_another_case_takes_the_disks`, `a_listing_takes_the_disks_case`, `a_listing_reaches_step` |
| **A bad name keeps the form open** | A name that is not a label, empty or with an unseen character, by workspaces' own `Label::parse`, makes nothing on Enter, keeps the form open, and the form says why, in red above its foot, until the next key; a control character typed or pasted is dropped, so none reaches the name. A name a sibling has, a session's in its project, a project's beside the others, or that a make or start under way claims, makes nothing either, and the form says `"<name>" is taken: pick another name`; a session's name filled in skips the names claimed too. | `a_bad_name_keeps_the_form_open`, `a_name_taken_keeps_the_form_open`, `a_start_under_way_takes_its_name`, `a_fresh_tree_ends_the_claims_of_starts_answered`, `a_bad_session_name_starts_nothing`, `a_label_with_an_unseen_character_is_refused_at_the_prompt`, `a_missing_folder_and_a_reason_are_said_in_red` |
| **A project made offers a session in it** | Once the tree shows a project the user made with the form, its session form opens, in its folder, if the user is still in `Work`; Esc skips it and Enter starts the session. A make or start answered before the tree shows the project takes its place as `pending`, and the offer goes. | `after_a_project_is_made_a_session_is_offered`, `an_offer_goes_when_another_is_pending` |
| **The form fits the terminal** | The form's box is centred, 60 columns wide or the screen less 4, as high as its fields, up to 8 folders listed and its reason need, between the tab line and the foot; on a smaller terminal the list shows fewer rows first, and nothing is drawn outside the box but the foot, whose keys name the form's, each pressed as its key; a press on an agent, a field's row or a folder listed picks it, and one outside the box but on the foot cancels the form. | `the_form_fits_a_small_terminal`, `the_list_shows_at_most_eight_rows`, `the_box_lies_between_the_tab_line_and_the_foot`, `the_session_form`, `the_project_form`, `a_click_picks_an_agent_or_a_folder_and_outside_cancels`, `the_form_is_pressed_at_the_foot`, `every_foot_item_is_pressed_where_it_is_drawn` |
| **A tab goes with its path** | The tree sending a path's end closes its tab; a second frontend's `NoTab` is dropped. A path merely missing from the tree hides its tab and leaves it in the view, since it may be saved and not read yet: it comes back with the path. With no tab left to show, `/` opens, at most once per view. | `a_gone_paths_tab_is_closed`, `a_view_left_with_nothing_to_show_opens_the_root`, `a_failed_root_open_is_made_again_with_the_next_view`, `a_missing_paths_tab_stays_in_the_view`, `a_view_ahead_of_the_tree_closes_nothing`, `unknown_closes_no_tab`, `a_failed_close_is_not_made_again_at_once`, `tabs_stay_until_the_tree_is_live`, `a_pending_project_keeps_its_tab`, `a_claimed_process_stays` |
| **Colour stays godel's** | The panel, tabs, borders, the lines between panes, the bar and the marks use only the terminal's ANSI colours, and no process cell is changed but by a selection, which reverses the cells of the screen it holds, or by the mark of a live pane scrolled back or of a marked session, which lies over the right end of its first row; a marked session's glyph there, and in its panel row, is in its colour on the terminal's own background with no other attribute, so it reads on the process's colours; on the panel row the keys select, the glyph takes the row's reversed colours, so the band is whole and the glyph's shape says the state. | `chrome_uses_ansi_colours`, `the_marks_use_only_ansi_colours`, `every_activity_has_its_mark_and_colour`, `a_selected_rows_mark_is_part_of_its_band`, `the_lines_join_and_light_along_the_pane_in_focus`, `process_cells_are_never_themed`, `a_drag_selects_and_a_release_copies`, `a_selection_stays_on_a_screen_smaller_than_its_pane`, `the_wheel_reads_a_panes_history_and_a_key_comes_back` |
| **A mark covers no cell of a pane not live** | A pane that is exited, saved or out of date draws its mark on a row above its screen, so a screen the size of its pane loses its last row while marked. | `an_exited_and_a_saved_pane`, `a_stale_pane_and_what_is_left_out` snapshots |
| **Keys reach the focus only** | Every key but Alt with an arrow, outside a prefix sequence, the panel, arrange or resize mode, the inbox screen, a line or a confirmation reaches the process in focus and no other; the prefix twice reaches it as the prefix. | `keys_reach_only_the_focus`, `arrange_keys_reach_no_process`, `resize_mode_sizes_the_focus_by_its_arrows`, `alt_and_an_arrow_move_focus_and_reach_no_process` |
| **What is drawn is what is clicked** | A click on a foot item, tab, panel row or its fold mark, a guide item, a card line, a palette row or a menu item acts on the thing drawn there, at any width and however the panel has scrolled, and a press on a float's border focuses it and selects nothing. Only the left button presses anything but a pane, but for the right, which opens a menu (below); another does what the left does on a pane, but selects nothing, and while the mouse is held it goes only to the process holding it. The guide answers over the card it is drawn over; a box over the view answers over the foot row on a terminal too short to keep off it; while the form, a palette, the sheet or a menu is open the card takes no press. While a line or a confirmation waits only the foot answers. | `every_foot_item_is_pressed_where_it_is_drawn`, `every_panel_fold_mark_is_pressed_where_it_is_drawn`, `a_foot_button_does_what_its_key_does`, `a_click_on_a_tab_shows_it`, `a_click_on_a_panel_row_focuses_opens_or_folds`, `a_click_lands_on_the_row_drawn_when_the_panel_has_scrolled`, `a_press_on_a_floats_border_focuses_it_and_selects_nothing`, `another_button_acts_only_on_a_pane`, `a_line_or_a_confirmation_takes_only_the_foot`, `a_waiting_confirmation_keeps_the_mouse_from_processes`, `a_click_with_an_error_showing_lands_on_what_is_drawn`, `the_foot_answers_on_a_terminal_of_two_rows`, `the_not_shown_note_is_no_tab`, `a_long_tab_line_does_not_overflow`, `the_guide_and_every_box_lie_over_the_card`, `a_card_line_keeps_to_what_waits`, `a_press_on_a_box_over_the_foot_row_stays_in_it` |
| **The mouse goes where a process asked** | A press of any button on a pane gives it focus, but a right press that opens the pane's menu (below); in `Arrange` or `Resize` that is all, and no process gets a report. Otherwise a process that asked for mouse reports gets those of each button in its own form and cells, and a drag and release follow their press wherever they land. One that did not gets no report. | `the_mouse_reaches_a_process_that_asked_at_its_own_cell`, `a_mouse_report_keeps_to_what_the_process_asked_for`, `a_click_on_a_pane_gives_it_focus_and_reaches_no_process_that_did_not_ask`, `a_press_of_any_button_on_a_pane_gives_it_focus`, `a_press_of_any_button_in_arrange_or_resize_reaches_no_process`, `a_process_keeps_its_drag_through_another_buttons_release`, `the_wheel_reaches_a_process_that_asked`, `another_button_keeps_its_release`, `the_oldest_reports_carry_no_modifier_and_no_wheel` |
| **A drag copies what it selects** | A drag over a pane whose process did not ask selects its text, and the release copies it to the user's terminal by `OSC 52`; a click or a drag over blanks copies nothing, a key clears the selection, another button pressed during the drag leaves it to finish, and a selection stays on the process's screen. | `a_drag_selects_and_a_release_copies`, `a_click_copies_nothing`, `a_drag_over_blanks_copies_nothing`, `a_selection_stays_on_a_screen_smaller_than_its_pane`, `a_copy_reaches_the_clipboard_by_osc_52`, `another_button_during_a_drag_keeps_the_selection` |
| **The wheel reads, and a key comes back** | Over a pane whose process did not ask for the wheel, or asked in the oldest mode, which cannot carry it ([ctlseqs](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): X10 reports buttons 1 to 3), the wheel sends arrows to a full-screen program and otherwise moves through the pane's own history, marked with how far back it is: over the first row of a live pane, and beside the mark of one that is not. A key or paste sent to the pane returns it to the live screen. | `the_wheel_reads_a_panes_history_and_a_key_comes_back`, `the_wheel_on_a_full_screen_program_sends_arrows`, `the_wheel_over_a_process_whose_reports_carry_none_is_as_if_it_did_not_ask`, `a_pane_not_live_scrolled_back_is_marked` |
| **Sizes are the user's** | A press of the left button on a line between tiled panes, or on a float's border, grips it: it reaches no process and selects nothing, and each drag after it moves the line to the mouse's column or row, or the border's sides held, one or a corner's two, to the mouse's cell, as `drag` and `stretch` allow, and asks the mux to `arrange` the tab so at once, until the release. The grip lets go once the tab shown is laid out other than by its own drag: another's arrangement lands, a pane ends or comes, the terminal is resized, or a key changes the mode, the zoom or the arrangement; a drag after that moves nothing, so a line gripped is never another's. The views and answers of the drag's own steps, in any order, do not let go. In resize mode, entered by `r` in arrange mode, the arrows `resize` the pane in focus and are asked of the mux the same way, a change of nothing making no call; Enter and Esc leave to work, and the foot names `arrows`, `Enter` and `Esc`. Each process drawn is resized to its new area, and the sizes come back with the view, as any arrangement does. | `a_drag_of_a_line_follows_the_mouse_and_is_stored`, `a_dragged_line_keeps_each_pane_its_minimum`, `a_drag_of_a_floats_corner_stretches_it`, `a_grip_lets_go_when_a_pane_ends_mid_drag`, `a_grip_lets_go_when_another_arrangement_lands`, `a_grip_lets_go_when_another_arrangement_lands_mid_drag`, `a_grip_holds_through_its_own_views_in_any_order`, `a_grip_lets_go_when_the_zoom_the_mode_or_the_terminal_changes`, `resize_mode_sizes_the_focus_by_its_arrows`, `resize_mode_names_its_keys_and_each_is_pressed`, `resize_mode_moves_a_floats_right_and_bottom_border`, `sizes_set_come_back_with_the_view` |
| **A line divides tiled panes** | One line of cells lies between neighbouring tiled panes, joined where lines meet and to the panel's edge, and bright along the pane in focus. A process's size excludes it. | `a_line_runs_between_panes_and_takes_no_cell_of_theirs`, `the_lines_join_and_light_along_the_pane_in_focus`, `a_line_meets_the_panels_edge_in_a_tee` |
| **The menu needs no letter** | Arrows walk the menu, in the guide's order, Enter does the item they are on, which is drawn bright in the guide or at the foot whether or not its words show, and in the panel left folds, right unfolds or leaves. | `the_arrows_walk_the_menu_and_enter_does_its_item`, `arrows_walk_the_guide_in_its_order`, `the_menu_item_the_arrows_are_on_shows_when_its_words_gave_way`, `the_arrows_fold_a_panel_row_and_right_leaves` |
| **Every command is one table** | Each key of the menu is a command of `COMMANDS`, and each command a key `step` binds; the menu's items, the guide, the commands palette and the sheet all come from it, in its order, so none names a key that does nothing or leaves one out. | `every_command_is_bound_and_every_binding_a_command`, `menu_items_agree_with_commands`, `commands_list_every_command_with_its_key_but_commands`, `the_help_holds_every_key_of_every_mode`, `f_says_show_panel_while_the_panel_is_hidden`, `the_foots_menu_says_show_panel_while_the_panel_is_hidden` |
| **The prefix shows every command** | After the prefix, while the terminal has room, the guide shows every command above the foot, a column per group under its title, make, go to, pane and view, each its key and word; a letter, Enter on the item the arrows are on, or a click on an item runs it, and any other key cancels. The guide's `i` says `inbox <n>`, the items unsorted, and the foot beside it says a stopped or missing intake, as **A stopped or missing intake is shown** says. Without room, the foot names every menu key instead, `i` saying the count and the intake's state itself. | `the_menu_shows_the_guide_in_four_groups`, `a_guide_that_does_not_fit_leaves_the_keys_at_the_foot`, `a_letter_or_enter_or_a_click_runs_its_item`, `another_key_cancels`, `the_prefix_menu` |
| **Go to reaches any session in two keys and a few letters** | `Space` after the prefix opens go to: every project and session by its labels, the most recently changed first, each with its mark and age; letters filter them in order, case ignored, and rank those whose label starts with them first, then those with a word that does, then those that hold them together, then the rest, the most recently changed first within each, as commands rank by name in the table's order; and Enter on a session shows its tab and focuses it, as its row chosen does, and on a project shows its tab. | `space_after_the_prefix_opens_go_to`, `go_to_lists_projects_and_sessions_newest_change_first`, `letters_filter_in_order_ignoring_case`, `a_filter_ranks_the_closest_first`, `enter_on_a_session_shows_its_tab_and_focuses_it`, `enter_on_a_project_shows_its_tab`, `the_go_to_box_as_drawn`, `a_project_ranks_by_its_newest_session`, `typing_picks_the_first_row_again`, `the_palette_is_64_wide_or_the_screen_less_4_in_the_top_third` |
| **Commands run by name** | `:` after the prefix, or `>` first in go to, opens commands: every command but itself by name with its key; Enter runs it as its key does; one that would do nothing is dim, and Enter on it does nothing and says why: `nothing in focus` for one that needs a focus or a tab there is not, or `rename` with neither a focus nor a project's tab; `it is running` for `run again` on a running process; `no other pane` and `no other tab` for `next pane` and `next tab` with only one. Every other command does something. Its key after the prefix, or a click on it in the guide, the foot or the card, does the same nothing and says the same why at the foot. Backspace on the empty filter of commands reached by `>` goes back to go to. | `colon_opens_commands`, `a_gt_switches_to_commands_and_backspace_returns`, `enter_on_a_command_runs_it`, `a_command_with_nothing_in_focus_says_so`, `every_command_does_something_or_says_why`, `rename_and_run_again_say_why_they_cannot`, `a_key_that_would_do_nothing_says_why` |
| **A pick is what it is** | A palette's pick is held by what it is, never its row: a list that changes under it keeps it, and one that leaves the list lights no row and makes Enter do nothing but say `<label> is gone`. Esc, or a click outside the box, cancels; a click on a row runs what the last frame drew there, though the list changed before the click. | `a_palette_pick_that_goes_jumps_nowhere`, `esc_and_a_click_outside_cancel`, `a_click_on_a_row_runs_it`, `a_click_runs_the_row_the_frame_drew`, `the_wheel_moves_a_palettes_pick`, `the_error_clears_on_the_next_key` |
| **The sheet holds every key** | `?` after the prefix opens the sheet of every key of every mode, each with what it does under each section that takes it, read from the lists the foot and the guide draw; the arrows and the wheel scroll it, stopping at its ends, a resize keeping it within them, and Esc, `q` or `?` close it. | `the_help_holds_every_key_of_every_mode`, `each_section_holds_every_key_of_its_list`, `question_mark_opens_the_keys_sheet`, `arrows_and_wheel_scroll_and_stop_at_the_ends`, `a_taller_terminal_keeps_the_sheet_scrolled_to_its_end`, `esc_q_or_question_mark_close_it`, `the_keys_sheet_as_drawn` |
| **A right click offers what the thing can do** | A right click on a panel row, a tab, a pane or a float's border, or on the panel below its rows, in `Work`, after the prefix or in the panel, opens a menu at the mouse, kept on screen, of what that thing can do; each item does what its key does to it, a pane focused and a row selected first, and Esc leaves the focus as it was. While what it was opened on is gone, an item runs nothing and the menu says `<label> is gone`; the item the arrows are on stays itself as items come and go, and a click runs the item the last frame drew on its row while the menu still offers it. A process that asked for mouse reports gets the right click instead. The arrows walk the menu round its ends, Enter or a click runs an item, and Esc or a click outside closes it; a right click elsewhere opens the menu there. | `right_click_on_a_session_row_offers_open_rename_end`, `right_click_on_a_project_row_offers_its_items`, `right_click_on_a_tab_offers_close_tab_and_rename`, `right_click_on_empty_panel_space_offers_new_project`, `right_click_on_a_floats_border_opens_its_pane_menu`, `right_click_in_a_pane_that_does_not_ask_opens_its_menu`, `a_right_click_on_a_process_that_asks_goes_to_it`, `each_item_does_what_its_key_does`, `the_menu_opens_at_the_click_and_stays_on_screen`, `keys_walk_and_run_it_and_esc_or_a_click_outside_closes_it`, `a_right_click_elsewhere_reopens_it_there`, `another_button_acts_only_on_a_pane`, `a_menu_on_a_target_that_goes_does_nothing`, `the_menu_pick_is_what_it_does`, `a_menu_click_runs_the_item_the_frame_drew`, `a_pane_menu_focuses_its_pane_only_when_an_item_runs`, `a_press_of_any_button_on_a_pane_gives_it_focus`, `a_right_press_outside_a_palette_or_the_sheet_opens_a_menu_there`, `a_right_click_after_the_prefix_or_in_the_panel_opens_a_menu`, `the_roots_row_only_opens_and_its_tab_only_closes`, `a_process_row_and_a_session_row_with_rows_under_it`, `a_zoomed_panes_menu_unzooms_it` |
| **An empty view says what to do first** | A tab that draws nothing, with no hidden process, shows the card centred in its view: in a project's tab `new session`, `new project` and `find`, elsewhere the last two, `find` first while there are projects to find and the title saying nothing is here rather than that there are no projects, each with its keys; a click on a line does what its keys do. | `an_empty_project_shows_the_card`, `the_root_card_offers_a_project`, `the_root_card_with_projects_offers_find_first`, `a_click_on_a_card_line_runs_it` |
| **Every box fits the terminal** | The guide, a palette, the sheet, a menu, a tab's, a pane's or a row's, and the card lie on the screen on any terminal, down to one row and one column, draw nothing past their box but the foot, and give way when they have no room. | `every_overlay_fits_a_small_terminal`, `a_guide_that_does_not_fit_leaves_the_keys_at_the_foot`, `an_empty_tab_too_small_for_the_card_says_what_to_press` |
| **The cursor shows only where keys go** | The process's cursor is drawn in `Work`, a typed line's at the foot, a form's at the end of its folder or name field while that is at hand, at the start of the folder field's placeholder while nothing is typed in it, and a palette's at the end of its filter; in the panel, the menu, arrange and resize mode, a form's agent field, a confirmation, the sheet, a right-click menu and the inbox screen none is. | `the_cursor_shows_only_where_keys_go`, `the_cursor_sits_in_the_field_at_hand`, `the_inbox_screen` snapshot |
| **Only the user moves focus** | Focus moves only by the user's `NextPane`, `Start`, `NewProject`, `NewSession`, `NextTab`, a panel row chosen, a click or Alt with an arrow, or when its process, its tab or the layout leaves it. Serves the system rule of that name. | `only_the_user_moves_focus`, `focus_follows_the_layout`, `panes_and_focus_go_in_label_order` |
| **The view is the watched one** | The frontend's view is the last its view watch sent; an `open`'s answer, which may be older, never replaces it. What the frontend last asked of a tab's arrangement is drawn in place of the view's only until a watched view holds it, or its calls are all answered and a view of another's arrangement has arrived since the last was made, or the last call fails; a view of one of its older asks, before or after the answers, leaves the newest drawn. | `an_open_answer_keeps_a_newer_view`, `quick_moves_build_on_each_other`, `a_view_that_holds_the_arrange_before_its_answer_ends_it`, `a_view_that_skips_an_arrange_stands`, `an_answer_with_no_view_since_keeps_the_ask`, `a_view_of_an_older_arrange_keeps_the_newer_while_calls_remain`, `a_view_of_an_older_arrange_after_the_answers_keeps_the_newer`, `a_view_before_a_newer_arrange_does_not_end_it`, `a_failed_arrange_goes_back_to_the_view`, `a_failed_arrange_keeps_a_newer_one`, `an_older_answer_of_the_same_value_is_not_the_newest` |
| **A tab is drawn by its arrangement** | The frontend lays out the tab shown by the arrangement it holds for it. | `a_tab_is_laid_out_by_its_arrangement` |
| **Arranging stores only a change** | The first change on a default tab starts from `adopt`, so it stores what the screen already shows; a change that changes nothing, such as a move at an edge, and a process started in a default tab, store nothing and make no call; `d` stores the default. Arrange mode opens with or without a process in focus, and Esc leaves it. | `the_first_arrow_on_a_default_tab_stores_what_the_screen_shows`, `a_change_of_nothing_is_not_sent`, `arrange_opens_with_nothing_in_focus`, `an_arrow_at_the_edge_of_a_default_tab_stores_nothing`, `an_arrow_at_the_edge_of_a_float_stores_nothing`, `a_process_started_in_a_default_tab_stores_nothing`, `d_puts_the_tab_back_to_its_default`, `esc_leaves_arrange`, `an_arrange_reaches_the_mux` |
| **A new process is placed** | A process the user starts in an arranged tab is tiled beside the focus and stored, but for a new session that takes a seat's place, which stores nothing, if that tab is still shown when it arrives; one that arrives otherwise is drawn at the end and stored at the next `arrange`; a path gone from the tree is not stored again. | `a_process_started_in_an_arranged_tab_goes_beside_the_focus`, `no_tiled_focus_goes_to_the_end_of_the_root`, `a_process_that_arrives_after_a_tab_switch_is_not_stored_in_the_new_tab`, `another_screens_process_is_stored_at_the_next_arrange`, `a_path_gone_from_the_tree_is_not_stored_again` |
| **A hidden pane is not drawn and comes back from the panel** | A hidden process has no pane and no attach, and its row in the panel is quiet. Its row chosen tiles it again in its home tab, beside the focus, or at the end when nothing tiled is in focus. | `a_hidden_pane_is_not_attached`, `a_hidden_row_is_quiet`, `a_hidden_pane_comes_back_from_the_panel`, `a_hidden_pane_comes_back_at_the_end_with_nothing_in_focus`, `a_hidden_pane_comes_back_at_the_end_when_no_tile_is_in_focus`, `a_hidden_session_comes_back_from_its_row`, `a_pane_hidden_elsewhere_moves_focus` |
| **A float lies over the tiles** | `f` floats the tiled pane in focus and tiles the floating one, and an arrow nudges a floating pane and moves a tiled one. Tiled panes draw first, then floats in order with the focus last, so a tiled pane never covers a float, not even by half a wide character, and a float's border goes under the floats above it. A float and its border replace the cells under them, taking none of their colours or attributes. A border is `QUIET`, or `ACCENT` on the focus. A tiled focus's cursor is not drawn on a cell of any float or its border. A float is focused, keyed and attached as any pane is, and its process is the size of its inside. | `f_floats_then_tiles_the_focus`, `arrows_nudge_a_float_and_move_a_tile`, `the_focused_float_draws_on_top`, `a_tiled_focus_stays_under_the_floats`, `a_tiled_focus_loses_its_cursor_under_a_float`, `a_focused_float_keeps_its_cursor`, `a_float_takes_no_attribute_from_the_tile_under_it`, `a_float_takes_no_attribute_from_the_float_under_it`, `chrome_uses_ansi_colours`, `a_float_cuts_the_wide_characters_under_its_edges`, `a_float_on_any_small_terminal_draws`, `a_float_gets_its_inside_as_its_size`, `a_float_takes_keys_and_focus_like_any_pane` |
| **A zoom fills the tab, and gives the layout back** | `Zoom` makes the tab shown zoom its focus: that pane alone is drawn, over the tab's whole area, and its process resized to it; the other panes are not drawn, so not attached, and nothing is stored. `Zoom` again, the focus moving to another pane by any of the user's ways, the layout no longer drawing the pane, or `Arrange`, gives the layout back, the others attached again and every process resized to its area; the focus coming back does not zoom again. A tab zooming a pane has ` [z]` after its label, shown or not, and keeps its zoom while another tab is shown. While zoomed, no line is gripped. With no process in focus, `Zoom` does nothing. `Zoom` is a menu key, in the guide, clicked or reached by the menu's arrows. | `z_zooms_the_focus_over_the_whole_tab`, `z_again_restores_the_layout`, `focusing_another_pane_restores_the_layout`, `a_layout_change_that_removes_the_pane_restores_the_layout`, `a_zoomed_tab_is_marked_and_keeps_its_zoom`, `zoom_is_a_menu_key_and_its_guide_item_is_clicked`, `zoom_with_no_process_in_focus_does_nothing` |
| **Focus stays on screen** | The process in focus is always one drawn in the tab shown, or none when the tab draws nothing; when it leaves, the next drawn after its label takes focus. | `focus_moves_when_its_process_leaves`, `a_gone_node_keeps_its_label` |
| **End asks first** | `End` makes no call until the user confirms the list of projects and processes it ends. | `end_waits_for_confirmation` |
| **Only End ends** | No action but `End`, from the focus or the panel, makes a call that ends a process. Serves invariant 5. | `only_end_ends_a_process`, `the_panel_opens_ends_and_leaves`, `the_panel_opens_and_ends_a_project` |
| **Keys arrive as the process asked** | A key or paste reaches a process in the form its own terminal modes ask for: cursor keys and bracketed paste as it set them. A paste never ends its bracket early. | `keys_follow_the_processs_modes`, `paste_cannot_close_its_bracket` |
| **The frontend never answers for a process** | Nothing the frontend sends a process answers a question the process asked its terminal; workspaces alone does. | `frontend_never_answers_a_query` |
| **A pane shows its process** | A pane's copy of its process's screen has the process's size and matches its screen, whichever frontend or caller last resized it; a pane of another size cuts or pads it, and a wide character the cut splits draws blank, inside its pane. | `pane_follows_every_resize`, `a_wide_character_at_the_edge_stays_in_its_pane` |
| **The frontend in use sets the sizes** | When the user types in a frontend, or its layout changes, every process drawn in its tab shown is resized to its area; a process the user starts starts at the size of its area. A size asked is clamped to workspaces' bound, and is never of no rows or columns. | `the_frontend_in_use_sets_the_sizes`, `start_gets_its_area`, `an_area_past_the_bounds_asks_the_bound`, `a_terminal_of_no_cells_asks_one_cell` |
| **The frontend keeps workspaces' contract** | Every call the frontend makes of workspaces passes the checks of workspaces' own `describe()`. | `a_typed_key_reaches_send`, `a_run_and_a_start_reach_workspaces`, `a_session_reaches_workspaces`, `a_project_reaches_workspaces`, `a_rename_reaches_workspaces` |
| **A dropped stream recovers** | An attach that ends while its process runs, and a watch that ends, is made again, so panes show the current screen and the tree and view are current; what a stream dropped or made again had already sent never reaches the frontend; a daemon of another build makes the frontend give back the terminal and exit, saying why. | `ended_attach_is_made_again`, `ended_watch_is_made_again`, `an_old_streams_items_are_dropped`, `mismatch_exits_saying_why` |
| **An exit shows, an end leaves** | An exited process keeps its pane, its last screen and its exit code, and a saved one a pane that says so, until a process starts or runs again at its path and the pane shows that one; an ended one leaves the tab. | `exit_keeps_the_pane`, `saved_shows_and_runs`, `restarted_path_is_attached_again`, `end_removes_the_pane` |
| **A view is never named as a part** | `godel [view <name>]` refuses a view named `hub`, `workspaces`, `mux`, `bridge`, `daemon`, `board`, `install`, `guide`, `view` or `screen`, so a view's name never reads as one of godel's words. Serves the system's [Daemon](../../docs/design.md#daemon) rule. | `a_view_named_as_a_part_is_refused`, godel test `a_part_is_never_a_view` |
| **Each session shows what it is doing** | A marked session's mark is drawn in its panel row, in the right three cells of its pane's first row and, as the most urgent of its home tab's marked sessions by `standing`, on that tab: waiting before failed unseen, done unseen, working and idle; a session not marked draws none, and its row keeps `◆`. A session the tree shows stop running drops its activity, so run again it is unmarked until it publishes. | `a_session_shows_its_activity_in_the_panel_on_its_tab_and_on_its_pane`, `every_activity_has_its_mark_and_colour`, `a_tab_shows_its_most_urgent_session`, `a_session_with_no_status_or_not_running_is_unmarked`, `a_session_not_running_drops_its_activity_and_starts_unmarked`, `a_removed_status_is_unmarked`, `other_topics_are_not_statuses` |
| **Done is unseen until looked at** | A done or failed that comes as news while the user is not looking at its session is unseen, ranking its tab as done or failed, until the user looks at it, however they come to: its tab shown, clicked, its panel row chosen or `Jump`; one that comes while they look is seen; one whose activity moves on is no longer unseen. | `done_is_unseen_until_its_pane_is_focused`, `a_done_heard_while_in_focus_is_seen`, `a_done_is_seen_when_its_tab_is_clicked_its_row_chosen_or_jumped_to`, `an_unseen_done_that_moves_on_is_no_longer_unseen` |
| **A session that calls the user unseen nudges** | News of a marked session moving into waiting, done or failed, while the user is not looking at it, rings the user's terminal's bell and asks it to show one notification, by `OSC 777` on a `TERM` of `rxvt` or `foot` and by `OSC 9` on any other: `<project>/<session>: needs you`, `done` or `failed`, by labels, or, for several sessions heard in one step, `<n> sessions: ` and each `<project>/<session>` with its words, as `3 sessions: web/redesign needs you, api/tests done, …`; one step nudges at most once, and the same session nudges for the same activity at most once in the 30 s of the hub's time after its last such nudge, a session run again afresh. Its text has no control character, each `;` sent as `,`, and at most 100 characters. The first snapshot heard nudges nothing; a later one nudges for each session it shows moved into a call, a session first heard included, so a move made while the subscription was lost nudges once it is live again. News of a session the tree does not show running, whether it does not show it at all or shows it stopped, and whichever is heard first, is held, and told once the tree shows it running. | `a_session_that_calls_the_user_unseen_nudges`, `a_done_heard_while_in_focus_is_seen`, `the_first_statuses_heard_nudge_nothing`, `a_move_missed_while_the_hub_was_lost_nudges_once_back`, `a_session_first_heard_calling_in_a_later_snapshot_nudges`, `the_news_of_one_step_is_one_nudge`, `a_nudge_is_at_most_100_characters`, `a_session_nudges_for_one_activity_once_in_30_seconds`, `news_of_a_session_the_tree_does_not_show_yet_waits_for_it`, `a_status_heard_before_the_tree_runs_its_session_is_told_once_it_does`, `a_status_heard_after_the_tree_runs_its_session_is_told_at_once`, `a_session_run_again_nudges_afresh`, `a_nudge_rings_and_notifies_through_the_terminal` |
| **The panel says who needs the user** | While the hub's subscription is live, the panel's first line counts the marked sessions that need the user and those working, and is hidden when both are none; a click on it is `Jump` while any needs the user, and does nothing while they only work. A project's row shows its most urgent standing and how many share it, folded or open, and nothing while that is idle; a session's row its age since its state last changed, a repeat or a `worked` flip not counted, unless idle; working spins in the panel. A row's age and rollup stay at its right, a blank before them, whatever its name's length or its depth: the name is cut with `…`, and on a row too deep for any name, its indent, mark and glyph too. A session that needs the user has a quiet detail line under it, which goes when the user looks at it. | `age_text_reads_like_a_chat_list`, `a_state_change_starts_the_age_and_a_repeat_does_not`, `a_waiting_session_keeps_the_tool_it_waits_on`, `the_first_snapshot_ages_each_session_from_the_newest`, `a_project_row_shows_its_most_urgent_state_and_how_many`, `a_calm_project_says_nothing_at_its_right`, `a_session_row_shows_its_age_at_the_right`, `working_spins_with_the_clock`, `working_spins_through_ten_frames_eight_a_second`, `a_waiting_status_names_the_tool_it_waits_on`, `the_summary_line_counts_who_needs_you_and_who_works`, `clicking_the_summary_line_goes_to_the_next_that_needs_you`, `a_long_name_is_cut_and_its_age_stays`, `a_deep_row_is_cut_so_its_age_stays_clear`, `a_deep_rows_ellipsis_takes_no_glyph_colour`, `a_waiting_session_shows_what_it_asks`, `a_failed_session_says_so`, `a_done_unseen_session_shows_its_report_summary`, `looking_at_it_clears_the_detail`, `the_panel_with_feedback` |
| **Every change is acknowledged** | A session's state change heard live, and what the user made or started arriving in the tree, flashes its row for 1.5 s, its state and rollup glyphs lit with it in their own colours, or, for a row folded away, the folded row over it. What the user makes, starts, ends or renames, and the news of a session not drawn as a pane in the tab shown, toasts at the foot for 4 s, a newer replacing it, beside the nudge, which stays as it is; an error wins the foot over a toast, and the keys keep the room left. A flash or a toast lasts its time from when what started it came, however long the view went without a tick before. | `a_state_change_flashes_its_row`, `a_flash_lights_the_glyphs_too`, `a_flash_folded_away_lights_its_project_row`, `a_new_session_or_project_is_toasted_and_flashed`, `ending_and_renaming_are_toasted`, `a_session_not_drawn_in_the_tab_shown_toasts_its_news`, `an_error_wins_the_foot_over_a_toast`, `a_toast_ends_after_four_seconds`, `a_toast_after_a_long_calm_is_timed_from_when_it_comes`, `every_input_reaches_the_step_just_after_a_tick`, `a_toast` |
| **Ticks only while something shown changes** | A `Wake` is asked only while a shown row works, flashes or shows an age, or a toast is up, and never while one due no later is asked: for an age, when its text next changes: at 5 s, then each second under a minute, each minute under an hour, each hour under a day and each day after; with the panel hidden, the hub lost, or every shown session idle, none for them. | `ticks_are_asked_only_while_something_shown_changes`, `an_age_over_an_hour_wakes_each_hour_then_each_day`, `a_flash_alone_asks_a_tick_for_its_end`, `a_working_session_folded_away_spins_its_project_row_only`, `a_working_session_scrolled_out_of_the_panel_asks_no_ticks`, `a_hidden_panel_asks_no_ticks`, `without_the_hub_the_panel_shows_no_feedback_and_asks_no_ticks` |
| **A session's feedback goes with it** | A session the tree shows stop running drops its age, tool, detail, summary, flash and any toast of its news; a report answered after the session moved on, or not a report, shows nothing and says nothing. A done that owes its report asks for none and shows no summary, and a report from before the turn's start is not shown as the turn's, a turn starting at each prompt heard, even one after a turn cut short; with no start heard, the report is trusted. | `a_session_that_stops_running_drops_its_age_and_tool`, `a_session_that_stops_drops_its_detail`, `a_session_that_stops_drops_its_flash_and_toast`, `a_late_or_odd_report_answer_is_ignored`, `a_done_that_owes_its_report_shows_no_summary`, `a_report_from_before_the_turn_is_ignored`, `a_turn_after_an_interrupted_one_ignores_the_older_report`, `a_view_opened_mid_turn_trusts_the_report`, `a_done_status_says_whether_it_owes_its_report`, `a_working_status_says_whether_it_starts_a_turn`, `a_done_unseen_asks_the_hub_for_its_report` |
| **`Jump` goes to who needs the user** | `Jump` chooses, as a panel row chosen, the next marked session after the focus in label order, the first after the last, among those waiting, or with none waiting, among those done or failed unseen, across tabs; with none, it says so at the foot. | `j_goes_to_the_next_session_that_needs_you_waiting_first`, `j_cycles_through_those_waiting` |
| **The view works without the hub** | The status watch is the hub's `subscribe` as `/` with no owner and the name `status`, so the hub sends it only sessions' statuses; with no hub, or the watch lost, failed or refused, it is made again after the waits any watch takes, from the first again once it is live, but says nothing at the foot, and no session is marked, aged, summed up or given a detail line until it is live; a hub of another build is taken as a watch failed, so the marks come back once a hub of this build answers, and a `latest` that is refused, fails or meets another build says nothing. Every other guarantee holds. | `without_the_hub_the_panel_shows_no_feedback_and_asks_no_ticks`, `a_late_or_odd_report_answer_is_ignored`, `the_status_watch_is_held_from_the_start`, `the_status_watch_reaches_the_hub`, `the_view_works_without_the_hub`, `a_hub_of_another_build_does_not_end_the_view`, `a_latest_answered_by_a_hub_of_another_build_says_nothing`, `without_the_hub_nothing_is_marked_and_all_else_works`, `a_move_missed_while_the_hub_was_lost_nudges_once_back`, `the_status_watch_waits_from_the_start_once_live_again`, `a_refused_status_watch_is_made_again_saying_nothing`, `a_hub_of_another_build_is_watched_again_saying_nothing` |
| **The terminal is given back** | On every exit, an error or a panic included, the frontend ends a synchronized update, turns mouse reports off, leaves the alternate screen and bracketed paste, turns alternate scroll on, and shows the cursor; once it has exited, a panic is the panic hook's before it alone. | `terminal_is_restored_on_every_exit` |
| **The frontend calls as the user** | The frontend refuses to start in a process that carries `GODEL_PATH`, a plain process of a session, so it calls as `/`. | `inside_godel_is_refused` |
| **The inbox is sorted by hand** | The inbox screen opens only by the command `Inbox`, `i` after the prefix or `the inbox` in the commands palette, and only the user's key sends an item, to a project the tree holds: `1` to `9` the project of that number in the panel's order, by label, of those the tree holds, so a project gone from it is never numbered, or the first whose label holds the filter typed after `/`, where an empty filter, which every label holds, sends nothing and says `type part of a project's name; nothing was sent`; `d` dismisses. The row selected stays on its item while items come and go, so a key acts on the item it was pressed on. A row `Sending` to a project the tree holds finishes, by Enter, only to its own project; a number for another, or `d`, says `finish sending to <label> first`. A row `Sending` to a project gone from the tree is stuck otherwise: a number, the filter or `d` publishes the core's `release` first, then the send or dismiss of the item as `Unsorted`, in the one chain; the item is in no project the tree holds, so it is still in one at most. Until the tree watch is live the tree holds no project, so a row `Sending` cannot be told stuck from live: it is not released, and the foot says `the projects are not loaded yet`. While an item is in `sorting`, what the model holds of it is not yet what its keys made it, so a send or dismiss of it is refused at the foot, `the hub has not answered this item's last change yet`, and an item is never sent to two projects or sent and dismissed. | `i_opens_the_inbox`, `a_project_gone_from_the_tree_is_not_offered`, `a_slash_filters_the_projects_and_enter_sends_to_the_first_match`, `the_selection_stays_on_its_item_as_items_arrive`, `a_sending_row_only_finishes_to_its_project`, `a_send_stuck_to_an_ended_project_can_go_elsewhere`, `no_release_before_the_tree_is_known`, `a_second_key_during_a_send_is_refused`, `d_dismisses` |
| **A send goes in order and stops at a failure** | A send is the inbox core's `send`, published one topic at a time, as `/`, each only once the one before it answered: `Sending`, the project's `New`, then `Sent`; a publish refused or failed stops it and says why at the foot, leaving the item `Sending`, so nothing is marked sent that was not delivered. Once the last answers the foot says `sent to <label>`, or `dismissed`. | `a_number_sends_in_order`, `a_failed_publish_stops_the_send_and_says_why`, `a_publish_reaches_the_hub_as_the_user` |
| **A stopped or missing intake is shown** | While the tree shows the intake not running, the inbox screen says `bot stopped: r to restart`; `r` there runs it; a running one is not run again. While the live tree holds no intake, the screen says `no bot: godel inbox setup telegram`; `r` runs nothing, since there is nothing to run. After the prefix, while the guide shows, the foot's left says the same in grey, unless an error or a toast is there; without room for the guide, the foot's `i` says `inbox <n>, bot stopped` or `inbox <n>, no bot`. | `a_stopped_intake_is_shown`, `r_runs_the_intake`, `the_inbox_with_a_stopped_bot` and `no_bot_says_how_to_set_it_up` snapshots |
| **The inbox screen shows each item in its room** | Every item shows its source, age, first link and text, each cut with an ellipsis where the room ends. | `the_inbox_screen`, `a_long_note_is_cut_with_an_ellipsis` snapshots |
| **A restarted daemon gets the calls** | Once a stream the frontend holds to a daemon ends, its next call to that daemon goes on a new connection, so a daemon started again gets it, and it does not fail. | `a_call_after_a_restart_reaches_the_new_daemon` |
| **Typing never waits for an end** | Workspaces' `end`, with `make`, `start`, `run` and `rename`, goes on a connection apart from `send`, so a key reaches `send` while one is still answering. | `a_slow_end_does_not_hold_up_typing` |
| **The frontend's logic is pure** | `step` and `draw` make no calls, read no clock, no folder and no environment, and print nothing: a form's folders come as `Listed` after a `List`, and the agents found and the user's home from the edges at the start. | `frontend_logic_has_no_effects` |

## 3. Behaviour

### Core

**Imports.** From the hub: `declare`, `latest`, `schema`, `publish`, made as
the user, `/`, by `mux-views-hub`.

**Access.** A caller `c` sees a tab whose path is at or below `parent(c)`,
as a workspaces view call reaches, and changes a tab whose path is at or
below `c`, so a process or agent opens, closes and arranges tabs only of itself
and what it started.
The user sees and changes every tab. A change is checked `OutOfReach`, then
`NoTab`, then `BadArrangement`. A caller who sees a tab sees its whole
arrangement, since every path in it is at or below the tab (guard:
`a_caller_sees_only_paths_within_a_tab`).

**Keeping.** A view is the state topic `mux-<name>` of owner `/`, written as the user, which
the [system design](../../docs/design.md#dependency-order) reserves to its part.

| when | the store |
|---|---|
| it loads a view | reads it with `latest` and, for an entry, the `schema` of the version it was written under, and declares nothing; an entry whose version's schema is the shape this build declares for a view is `Found`, unless it repeats a tab or has an arrangement that is not well formed; any other entry, none, or a hub answering `Undeclared` is `Empty`; any other refusal fails the load |
| it saves a view | declares this build's view shape, then publishes it |
| the hub does not answer, or its connection is lost | answers `Failed`, and connects again on the next call |

| when | `mux-rpc-socket` |
|---|---|
| a view is first called for | loads it; `Empty` gives a view with no tabs; `Failed` answers the call `Failed`, and the next call loads again |
| a call changes a view | applies it, saves it, then holds it and sends it to every watcher of the view, each as that watcher reaches it |
| a call leaves a view as it is | saves nothing and sends nothing |
| a watcher falls behind | ends its stream |

**Layout by default.** A tab with no arrangement. No area is smaller than 5 rows by 20 columns unless the tab's area
is: in fewer than 5 rows each area takes every row, and in fewer than 20 columns
only the first top process is drawn, across every column. So a group fits in 20
columns, and has room for a right third only when its third would be 20 columns
wide; a right third holds as many processes as give each at least 5 rows.

1. A tab whose lead is among its processes is one group, the lead its top
   process; the rest go in its right third, first those not below the lead, then
   those below it, each in label order. Otherwise the tab's top processes are the
   process at its path, if there is one, or else the processes given below it
   with no process at a path between them and it. A tab with no processes draws
   nothing, and stays open.
2. Otherwise, each top process and the processes below it form a group. The groups split
   the area into columns of equal width, in label order, as many as fit; the
   groups past them are left out.
3. In a group, the top process takes the left two thirds, and the rest of its
   group share the right third in rows of equal height, in label order, depth
   first, or for a lead in rule 1's order, as many as fit; the ones past them are left out. A group with no room for a
   right third, or no process in it, gives its top process all of it.
4. A width or height that does not divide evenly gives the remainder to the last
   column or row.

**Layout by arrangement.** A tab with an arrangement is laid out from it settled
to the live processes: a stored path not among them is skipped, a live process it
does not place is tiled at the end of the root split in label order (the root
wrapped in `Across` when it is a `Down` or a pane), and nothing stored changes
until the next `arrange`. Then `tiled` is divided: a `Pane` takes the area it is
given; `Across` divides the columns, and `Down` the rows, among its children by
weight, each child its nominal `⌊weight × total / sum(weights)⌋` and the
remainder to the last, so a split keeps its proportions on any screen. While a
child's nominal share is under the
minimum (20 columns, 5 rows) and more than one child remains, the last child is
dropped and the division runs again; every pane in it counts in `left`, and a
hidden pane never does.

The floating panes come last in `drawn`, bottom first, and `floating` counts them;
they are not tiled and never count in `left`. A float's area is its inside, in a
one-cell border. It is placed along each side by itself: with 3 cells or more the
inside and border must fit, so the inside takes the stored size or all but the
border's two cells, and the stored offset moves as far as it must to fit; with
fewer there is no room kept for a border. What is stored does not change, so a
float a smaller screen moved goes back on a larger one. A `nudge` starts from where
the float is drawn, so an arrow never seems to do nothing away from an edge, and
stores only the offset it moved.

`adopt` equals the default for the tabs the levels allow: `/` or a project with
plain processes, with or without a lead and the processes below it. A tab of another shape cannot arise from workspaces, and
`adopt` flattens it to stay normal, so its rounding may differ. `adopt`'s
weights match the default exactly, whose top process takes `⌊2w/3⌋` of a
group `w` wide, as weights 2 and 1 divide it. A change moves weights only as
follows: a child left alone takes the weight of the split it replaces and
spliced children keep theirs; a moved pane keeps its weight when swapped and,
when it leaves its split, takes the mean weight of the split it joins; a new
split takes the neighbour's weight and its two children 1; a pane tiled by
`beside`, `tile` or `settle` takes the mean weight of the split it joins,
rounded down, at least 1. A split the user sized holds weights in cells, and
the mean gives a pane joining it a share like its siblings' rather than none.

`move_pane` of a tiled pane in its parent split `S`, by direction `d`:

| case | result |
|---|---|
| `d` runs along `S`, a neighbour exists | swap with that neighbour |
| `d` runs along `S`, at the edge | nothing |
| `d` crosses `S`, `S` has a parent | leave `S` for the parent, beside `S` on the side of `d` |
| `d` crosses `S`, `S` is the root | join the neighbour in `S` (the one before, else after) in a new split along `d`, on the side of `d` |
| the pane is the root | nothing |

### Frontend

**Imports.** From the mux: `watch`, `open`, `close`, `arrange`, and the core's `Activity`, `standing` and `is_news`. From the hub: `subscribe`, `declare` and `publish`, and its `Event` and `Time`, from its core's root. From the inbox core: `Held`, `Intake` and its `item`, `Item`, `ItemId`, `Source`, `Refused`, `INTAKE_LABEL`, `unsorted`, `send`, `dismiss`, `release`, `declares_intake` and `declares_inbox`. From workspaces: the calls
`make`, `start`, `run`, `rename`, `end`, `send`, `resize`, `attach`, `watch`; the types they
carry, its size bounds and its refusals, from its core's root; and
`calls::fault`, for its refusals' names. Every call is made as the user, `/`.

**What it holds open.** One watch of the view. One watch of workspaces at `/`,
for the tree. One subscription of the hub at `/`, to the topics named `status`:
the hub drops every other topic before it is sent, so no other topic costs
the view a step or a frame, or ends its stream as `Behind`. No subscription to
`report`: a session that turns done unseen has its latest `report` asked once,
by the hub's `latest` with the name `report` and the session as owner, for its
detail line alone. One subscription of the hub at `/` with no name, of which
`step` keeps the inbox's topics; it is lost, made again and taken whole at
`Live` as the status watch is, saying nothing at the foot.
One attach for each process drawn in the tab shown that is not saved; a process no
longer drawn is detached.

| when | the frontend |
|---|---|
| it starts as `godel [view <name>]` | refuses to start, saying why, when `GODEL_PATH` is set, `name` is a part's, `daemon`, `board`, `install`, `guide`, `view` or `screen`, or `name` is not a segment; else turns on raw mode, the alternate screen, bracketed paste and mouse reports, turns off alternate scroll, watches the view `name` and the tree; with no tabs, opens a tab of `/`; shows the first tab |
| the view watch sends a view | adopts it, the only view it adopts; a shown tab no longer in it leaves the frontend showing the next tab, the first after the last; a view with no tabs opens a tab of `/` |
| no tab of the view is left to show | opens a tab of `/`, at most once per view, so a failed open is made again only after a view comes |
| the tree watch is `Live`, first or again | takes the tree it sent as the whole tree |
| the status watch sends a `status`'s entry or removal | reads its activity with `read`, a removal as none, with the hub's time of the entry; before `Live` gathers it, and after it holds it, a change judged by `is_news` |
| the status watch is `Live`, first or again | takes what it gathered as the whole, judging each session's change from what it held by `is_news`, but for the first `Live`, which is no news; the next loss waits from the first wait |
| news of a session the tree shows running, the user not looking at it | a done or failed goes in `unseen`; unless the session nudged for that activity in the 30 s of the hub's time before, it is nudged at the end of the step, with the rest of the step's news, as **A session that calls the user unseen nudges** says |
| news of a session the tree does not show running | is `owed`, and told once the tree shows the session running |
| the tree shows a session it showed running stop running, or no longer shows it | drops its activity, and it leaves `unseen`, `owed`, `nudged`, `changed`, `waiting`, `summaries`, `unreported`, `turns` and `flashes`, with any toast of its news |
| the user looks at a session | it leaves `unseen`; so does one whose activity changes |
| a session's activity changes, heard live, or the tree shows what the user made or started | its row flashes, 1.5 s |
| news of a session not drawn as a pane in the tab shown | toasts, beside the nudge, by the same rules: `<name> asks: <tool>`, `<name> finished`, `<name> failed`; of a step's several, the last |
| a session turns done unseen | asks the hub's `latest` of its `report`, unless its done owes the report; an answer whose `value` has a text `summary`, while the session is still done and unseen, and whose sequence is after its turn's start when that was heard, is its detail line; a later answer, an older turn's, one of another shape, a refusal, a failure or a hub of another build says nothing |
| `Listed` while a form is open | kept, with the folder as the disk spells it, when it answers the listing the form asked last, its folder and the start of its names, else dropped; ignored with no form open |
| `make`, `start`, `end` or `rename` answers a value | toasts `made <project> · <folder>`, `started <name> · <agent> · <folder>` for a session and `started <name>` for a plain process, `ended <name>`, or `renamed to <label>`; a folder under the user's home folder, the edges' `HOME` read at the start, from `~` |
| a press on the summary line | `Jump`, while a session needs the user; else nothing |
| a step ends | asks a `Wake` when something shown changes with time, unless one due no later is asked: 125 ms while a shown row, a session's or a project's rollup, is working; else until the soonest flash or toast ends or the youngest shown age's text changes, at the next second, minute, hour or day by its age; none while nothing does. A row is shown while the panel is and the row is among its lines that fit |
| `Jump` | as **`Jump` goes to who needs the user** says; with none, the foot says `no session needs you` |
| the prefix is pressed, or the foot's `Ctrl+Space` clicked | the guide shows the menu above the foot, or, without room for it, the foot bar does, on its first item: a letter does its item, arrows walk it and Enter does the item they are on, a click does the one clicked, and any other key cancels |
| `Space`, `:` or `?` after the prefix | opens go to, commands or the sheet; in a palette, keys edit its filter and move its pick, as the wheel does, Enter goes to or runs the pick, as a panel row chosen or the command's key does, and closes it, and Esc or a press outside it closes it; in the sheet, the arrows and the wheel scroll and Esc, `q` or `?` close it |
| a right press on a panel row, a tab, the panel below its rows, or a pane or float's border whose process did not ask for the mouse, in `Work`, `Prefix` or `InPanel` | opens a menu there; its arrows walk it, Enter or a press runs an item, which first selects the row or focuses the pane it was opened on, or, while that is gone, runs nothing and says so, and Esc or a press outside closes it, a left press outside doing nothing more |
| a press on a card line, while no line, confirmation or box waits | does what its keys do |
| Alt with an arrow | focuses the nearest pane that way sharing part of an edge, as the tab draws its panes zooming none; left of the leftmost pane moves into the panel, when it is shown |
| a press on a tab | shows it |
| a press on a panel row | as Enter on it; on its fold mark it folds or unfolds |
| a press on a float's border | gives it focus, and selects nothing; a drag after it moves the sides pressed, one or a corner's two, by `stretch`, asking `arrange` with each change, until the release, or until the tab is laid out other than by the drag |
| a press on a line between tiled panes | grips it; a drag after it moves the line to the mouse's column or row by `drag`, asking `arrange` with each change, until the release, or until the tab is laid out other than by the drag |
| a press on a pane | gives it focus. In `Arrange` or `Resize` that is all. Otherwise a process that asked gets the report, and every drag and release that follow until that button's release; or else a drag of the left button selects |
| a press of the right or middle button | on a pane, as a press of the left there, but it selects nothing; while the mouse is held, goes only to the process holding it, if any; elsewhere, does nothing |
| a release of a selection | copies its text by `OSC 52`, unless it never left its first cell |
| the wheel over a pane | as **The wheel reads, and a key comes back** says |
| `Panel` | shows the panel and moves into it, on the row of the tab shown: up and down move over the rows, never the heading, left folds, right unfolds or else leaves, Enter on a row shows its home tab, calling `open` when the view lacks it and showing the tab once a view the watch sends holds it, unless the user shows another tab or chooses a row first, a later make, start or give-way shows another, or the open is refused or fails; on a session, or a process in one, seats that session in the tab; on a process, or a session, tiles it again if the tab hides it, and focuses it; then leaves; Space folds, `l` is `Rename` of the selected project or process, `e` is `End` of it, Esc leaves |
| `Fold` | shows or hides the panel, and lays out again |
| `NewProject` | opens the project form at its folder, `opened` picked, its name the folder's last part; Enter on a folder known to be there and a name that is a label no project has or a make under way claims calls `make`, and once it answers and the tree shows the project, offers its session form. Calls `make`, so a refused or failed make leaves no tab; once it answers, holds the path it drew as `pending`, opens its tab and shows it once a view holds it, unless the user shows another tab or chooses a row first, a later make, start or give-way shows another, or the open is refused or fails |
| `NewSession` | in the project of the tab shown, or, with none, says a session goes in a project and starts nothing; opens the session form at its agent, every field filled in. Esc cancels and keeps `agent` as it was; Enter, with an agent found, a folder known to be there and a name that is a label no sibling has or a start under way claims, starts the session below the project as `godel bridge <agent>` and makes it `agent`, at the size of the area it will have as the seat, in the place it takes as the seat by **Every row opens its home tab**; once `start` answers, holds the path it drew as `pending`, seats it in the project's tab and shows that tab as `Panel`'s Enter shows a home tab, so a refused start seats nothing |
| `Rename` | reads a new label at the foot, starting from the label of the process in focus, or of the tab shown when nothing is in focus and it is not `/`, and in `/` with nothing in focus does nothing; a label that is not one is shown as such, and the same label asks nothing; else calls `rename` |
| the tree sends a node with a new label | draws the new label wherever its name shows, and makes no call; a tab with no arrangement lays out again in label order, so a pane may move |
| the tree does not hold a tab's path as a project's | hides the tab, but for `/`, a project `pending`, and every tab while the tree is not live |
| the tree, once live, shows a tab's path as a process's | opens its home tab, unless the view holds it, then calls `close` on the process's tab, dropping a `NoTab` answer; when this frontend showed the process's tab, seats the session the process is or is in, if any, in the home tab, focuses the process, and shows that tab; once per tab while the view holds it, and again with the next view after a close that fails. No `open`'s answer moves a frontend: one shows the tab it waits for once a watched view holds it, so a frontend not showing the process's tab stays where it was |
| the tree watch sends a path's end, and the view holds its tab | calls `close`; a `NoTab` answer is dropped |
| `Close` | calls `close` on the shown tab |
| `Arrange` | with a tab shown, ends its zoom and enters mode `Arrange`, with or without a process in focus. Arrows move the process in focus, by `nudge` when it floats and by `move_pane` when it is tiled, `h` hides it and stays in the mode, `f` floats it, or tiles it if it floats, `r` enters `Resize`, `d` puts the tab back to its default, Esc leaves; any other key is dropped. A change starts from the tab's arrangement settled to the processes now, or from `adopt` on a default tab, and is asked of the mux by `arrange` at once, so the next key builds on it before the view comes back; a change that changes nothing makes no call |
| `Resize` | arrows `resize` the process in focus, from what a change in `Arrange` starts from, and ask the mux at once; a change of nothing makes no call; Enter and Esc leave to `Work`; any other key is dropped |
| `NextTab`, `NextPane` | shows the next tab, in the view's order, or focuses the next process the tab draws zooming none, in label order, the first after the last |
| `Zoom` | with a process in focus, makes the tab shown zoom it, or, when it zooms it, zoom nothing; lays out again as any layout change does |
| `Start` | reads one line at the foot, for a process in the shown tab, split into words as a shell would, without running one: the first word is the new process's label, the rest its command, with no variables added. A label that is not one, a line that cannot be split, or one with no command, is shown as such and starts nothing. Starts the process below the seat when the focus is the seat or a process below it, and otherwise below the tab shown's path, at the size of its area, laid out by its label, if the tab shown would draw it, and otherwise at workspaces' default size; once `start` answers, holds the path it drew as `pending`, and gives it focus once the tree shows it, if the tab shown draws it |
| `Run` | calls `run` on the process in focus when it is saved or has exited, at the size of its area |
| `End` | says the label of the process in focus, or of the project or process selected in the panel, and how many are below it, and calls `end` only once the user confirms |
| `Inbox` | shows the inbox screen on its first row, and asks the time. Up and down move over the items; `1` to `9`, `/` with a filter then Enter, `d`, Enter on a row `Sending` and `r` act as **The inbox is sorted by hand**, **A send goes in order and stops at a failure** and **A stopped or missing intake is shown** say; Enter on any other row opens its first link when it is `http://` or `https://`, since it came from outside, and otherwise opens nothing (`enter_opens_the_link`); Esc leaves to `Work`, and Esc on the filter goes back to the screen; a refusal of the inbox core is said at the foot, a project by its label |
| `Quit` | gives back the terminal and exits |
| a key or paste is for the process in focus | encodes it in the form an xterm-compatible terminal sends by default, by the modes the process's screen has set: cursor keys and bracketed paste; removes any end-of-paste mark from a paste's text; sends it |
| an attach sends `Screen(s, b)` or `Resized(s)` | sets its copy of the process's screen to size `s`, then reads on |
| the user types in it, or its layout changes: a start, an end, a tab shown, a tree change, its terminal resized | lays out again, and resizes every process drawn in the tab shown whose size differs from its area |
| a tab shown has floating panes | draws its tiled panes, then its floats in order with the focus last, each in its border, on each side the tab has room for: all four unless the tab is under 3 cells that way |
| a process is hidden in some tab | draws its row in the panel in the quiet colour; a tab that draws nothing and hides some says how many and how to bring one back |
| it draws | draws after any input but a `Tick` or a `Mismatched`, which exits, and after a `Tick` at or past the `Wake` due, or any `Tick` while the inbox screen shows, whose ages it moves, only the latest state, at most every 16 ms; wraps each frame in a synchronized update |
| a process exits | keeps its pane with its last screen and a mark of its exit code; sends it no keys or resizes. A mark takes the pane's first row and the screen starts below it, so it covers none of the process's cells |
| a process drawn is saved | draws its pane with its command (the tree keeps each process's command) and a mark that it is saved, attaches nothing, and sends it no keys or resizes |
| the tree shows a process drawn as exited or saved running again | clears the mark and attaches again |
| a process the user starts in an arranged tab | if that tab is still shown when it arrives, tiles it beside the focus, in the focus's split, or at the end of the root split when the focus floats or nothing is in focus, and calls `arrange`; a process the tree shows otherwise is drawn at the end until the next `arrange` |
| a process is ended, or the layout leaves out the process in focus | removes it from the tab, or leaves it undrawn; focus moves to the next drawn process |
| an attach ends with no `Exited`, or a watch ends | makes it again, waiting twice as long after each failure, from 100 ms up to 5 s; meanwhile the pane keeps its last screen, marked as out of date, and the foot says the watch's part cannot be reached, and why when known, until the watch sends again; a fault that ends a stream answers its call, as below; a stream item not of its shape ends it as failed; what a stream dropped or made again had already sent is dropped; the next call to the stream's daemon connects again |
| a daemon answers the build `Mismatch` | gives back the terminal and exits, saying a daemon of another build answered, so `godel` is run again once the daemon is restarted |
| a call is refused or fails | `Unknown` of a run or end: takes the process as ended. `Unknown` of an attach, send or resize, which may be a path a start, run or cleanup has claimed: keeps the process, which the tree ends or changes, drops the input, asks the size again later, and makes an attach again while the process runs. `Unknown` of a rename: as any other refusal. `NotRunning` or `NotReading` of a send or resize: drops the input and shows the refusal at the foot of the screen; an attach refused `NotRunning` draws the pane as saved. A failed attach or watch is a stream ended, as above. Any other refusal or failure, such as `Taken` for a label a sibling has: shows it at the foot of the screen, naming the call by labels |

## 4. Open assumptions

- **A tree taller than the panel shows a window of rows that keeps the one marked in view,** and
  a long name is cut. The panel takes 24 columns of a terminal that may already
  be narrow; `Fold` gives them back.
- **The panel's selection is a row number that follows its row** when the tree
  changes, a rename's moving it included; when its row goes it stays at that
  number, so it selects the row after; `End` still says what goes first.
- **Labels of gone nodes are kept for the frontend's life,** a short text each,
  so a failure after an end still names the node by its label.
- **A process started under a list being confirmed ends with it;** the count is
  from when the list was made.
- **A tab line wider than the terminal is cut,** and the tab shown may be past it.
- **A path missing for good stays in the view, hidden;** nothing says the tree is
  whole, so only a path's end closes its tab. A tab whose end came while the tree
  watch was down stays the same way.
- **`make`, `start`, `run` and `rename` are kept apart from `send` the same way
  as `end`,** but only `end` has a test of it.
- **Named themes are deferred;** godel's own parts take the terminal's colours.
- **A session's age from the first snapshot is from its last `status`,** the
  hub's time of the value it holds, which a repeat of the same state or a
  `worked` flip also moves; heard live, only a change of state does.
- **A failed session's detail says `failed: API error`** whatever the failure;
  its `status` carries no reason the view reads.
- **A waiting session that names no tool has no detail line,** and its toast
  says `<name> needs you`.
- **A seat's neighbours need width:** on a terminal under 84 columns with the
  panel shown, a tab with a seat has no room for its right third, so the board,
  the other plain processes and the seat's own are left out and counted; `Fold`
  gives the columns back.
- **The foot bar has one row:** the keys alone fit on a terminal of 42 columns or
  more, and the words beside them take the room left, for as many leading keys as
  fit; at work a spare key shows only with its words, so on a terminal under 65
  columns the work foot's last keys give way, each still in the guide.
- **A terminal under 42 columns cuts the foot:** the last keys of the widest
  mode's foot are lost; narrower modes lose theirs at their own widths.
- **The guide needs room:** it takes 8 rows above the foot and the width of its
  four groups; on a smaller terminal the foot names the menu's keys instead.
- **A folder `godel` cannot read stops it at the start,** since a new project's
  folder is filled in from it.
- **A rename may move a pane** in a tab with no arrangement, since panes there go
  in label order; accepted. An arranged tab keeps its panes where they are.
- **Labels compare lowercased first,** so `alpha` comes before `Beta` and `Beta`
  before `gamma`; equal labels go by id, so the order stays total wherever
  siblings share a label ([workspaces §4](../../workspaces/docs/design.md#4-open-assumptions)).
- **A node the tree has not reported yet is named by its path's last segment,**
  an id, as a tab of it is before the tree watch is live; once reported, by its
  label.
- **agy is taken not to bind the prefix,** `Ctrl-Space` or `Ctrl-@`: agy 1.5.25's
  shipped docs and release notes name no such key, and its binary names
  `ctrl+space` only among the keys its desktop tool presses for the model, but
  agy publishes no list of its own key bindings to check.
- **The agents are the frontend's own list:** it offers only `claude`, `pi`,
  `opencode`, `codex` and `agy`, each when found in an absolute folder of the view's
  `PATH`, read once at its start, so an agent installed later shows `not found`
  until the view is opened again, and one found may still fail to start when
  the daemon's `PATH`, which its sessions run under, lacks it; a session of an agent `godel bridge` does not take ends at once,
  its pane showing `godel`'s usage; the panel and the tabs do not show a session's agent, which
  its command in the tree holds.
- **`NewSession` takes the project of the tab shown;** from `/` it asks for a
  project's tab instead of choosing one.
- **The form reads the view's own machine:** the folder listing and the `PATH`
  lookup run in the view's process, since the view and the daemon share a
  machine; a remote view would ask workspaces instead. A project's or a
  session's folder, and `opened`, are taken as there without a check.
- **A seat is not kept:** each frontend seats on its own, and one started again
  seats each tab's first session in label order until the user chooses another.
- **Only the session takes another's place:** the processes of the session that
  left are dropped from an arranged tab at its next `arrange`, and the seat's own
  go at the end of the root split until the user moves them.
- **An arrangement that holds two sessions of a tab,** which only a caller other
  than the frontend can store, gives the seat its own place if it holds one,
  else the place of the first other unhidden session in label order; the rest
  are not drawn.
- **Sessions are told from plain processes by what the tree watch sent,** kept
  for the frontend's life, so a session that came and went unseen, before this
  frontend started or while its tree watch was down, lends no place.
- **A new session starts at the size it would have in the tab shown as that
  tab is when it starts,** so if, before it arrives, the focus moves (as when
  the focus was on the seat it displaces or a process below it), another tab is
  shown, the area changes, or the tab's arrangement or what it draws changes,
  it may land
  elsewhere or at another size, and is resized to its area once drawn.
- **An older open's failure cancels a newer open of the same tab** that is
  still out, so its tab is not shown when it comes; the user shows it again.
- **`open` of a session's or a process's path is not refused,** since the core
  knows no tree; the frontend never offers it, and once its tree shows the path
  it opens the path's home tab and closes this one, seating nothing in a
  frontend that was not showing it; with no frontend running, the tab stays in
  the view until one starts.
- **An agent cannot arrange the tab that draws it:** a project's tab is outside
  a session's change reach, and a tab within it gives way; its `open` reaches
  its project's tab only through the user's frontend.
- **The sessions at workspaces' old level are seated in `/`'s tab,** their
  home tab; a node whose parent the tree lacks is drawn by no tab, so its row shows
  `/` and focuses nothing.
- **Sessions at workspaces' old level are listed apart, under `older`,** for as
  long as workspaces keeps them ([workspaces §4](../../workspaces/docs/design.md#4-open-assumptions)); what it refuses in them shows at the
  foot.
- **A process is laid out before its path exists,** for its start's size, at a
  stand-in path with its label: a segment starting with a control character,
  which no line typed can hold, under the path it is started below: the seat,
  or the tab shown's path.
- **A `make` or `start` answer that is not a project or a process** is shown at
  the foot as such, and opens and holds nothing.

- **A view is kept per view shape:** a build whose view shape is not the one
  the stored entry's version was declared with reads the view as `Empty`, and
  declares its own at its first save, so two such builds, installed in turn
  over one hub's store, each see the other's view as `Empty` once the other
  has saved; a build that only reads leaves the other's view as it was.
- **A watcher whose client has gone stays registered** until the next change of
  its view drops it; a view's slot in the daemon is never evicted.
- **A call made after a daemon goes and before the frontend's stream to it ends
  fails once:** it shows at the foot, and the next call connects again. A call
  is never made again, since a `send` made twice would type its keys twice; a
  stream is made again.
- **Keys typed while workspaces is down are lost,** by the same rule: each `send`
  fails once, at the foot, and none is kept to send later.
- **A `send`'s failure stays at the foot after its daemon is back,** until the
  next key, or press of the left button or of another on a pane: a watch coming back clears only what the watch said at the foot.
- **`Esc` in `Work` goes to the process,** like every key but the prefix and Alt
  with an arrow, so a
  readline shell takes it and the next key as one Meta key, which inserts nothing:
  the first key after a stray `Esc` looks lost, however long after, and a `send`
  that failed in between does not count as that key. Bash in a bare terminal does
  the same, so the frontend leaves it so.
- **A stream ended by a refusal the frontend does not handle is not made
  again:** the refusal shows at the foot; no part sends one.
- **A failed or refused resize is asked again** only after the process reports a
  size or the area changes, not on the next key.
- **A process that ends and runs again while the tree watch is made again** may
  stay drawn as exited until its next change.
- **A terminal of 2 rows or fewer** draws its one pane row over the tab or foot
  line.
- **The frontend's edges are not run against a real workspaces in a test;** they
  are tested, as `mux-views-hub`'s own tests are, against stand-ins on `wire-rpc-socket`
  serving each part's own `describe()`, so every call they make is checked
  against that part's contract, with scripted answers and no holder, terminal
  or store.
- **No test checks that raw mode is turned off,** since it writes no bytes; the
  guard and the panic hook each turn it off.
- **The serials' `admit`, which drops an old stream's items, is checked, not its
  wiring in `run`:** that each stream's items carry its serial, tagged in the
  one task that holds it, and that every input from the mux and workspaces passes `admit`.
- **A tab this frontend opens and that is closed before the view watch shows
  it** is shown whenever a later view holds it, until the user opens another.
- **While a call to the hub fails, no view changes,** and a view not yet loaded cannot
  be served; frontends keep the view they last had.
- **A frontend started where `GODEL_PATH` is not set**, as by a process that
  clears it, is not refused and calls as `/`, the user
  ([system design](../../docs/design.md), *Reach*).
- **`describe()` declares `name` as text** until wire gives `Segment` a schema;
  the server still answers a name that is not a segment `Malformed(BadParams)`.
- **The frontend gives alternate scroll back on, whatever it was before.**
- **A frontend's shown tab and focus are not kept;** a frontend started again
  shows the first tab, with focus on the first process in label order.
- **Layout rules processes ask for are deferred.**
- **A zoom is not kept:** a frontend started again zooms nothing, and another
  frontend of the view draws the tab as it is arranged.
- **The panes a zoom does not draw are detached,** as any pane not drawn is,
  so their history starts again when the zoom ends.
- **A tab with many processes leaves some out;** `h` sets a pane aside.
- **A size the user sets is in cells of the screen it was set on:** another
  screen draws it in proportion, so a pane that had just its minimum there may
  be left out on a smaller one.
- **Where two lines cross, a press grips the outer split's.**
- **Each step of a drag is an `arrange` call,** stored and sent to every
  frontend of the view as it comes; quick steps build on each other as arrange
  mode's keys do.
- **A process is a pane of one tab only,** its home tab; the mux does not check
  it, since the core knows no tree.
- **Two callers arranging one tab,** two screens or a process racing a screen:
  the last save wins.
- **A view of another's arrangement draws one old frame when it is older than
  the newest `arrange`:** it ends the ask once the calls are all answered,
  whether it came since the last call was made or after the answers, since it
  may be the last there is. The view that holds the newest follows, and a move
  in that gap builds on the older one.
- **Another's arrangement equal to one of this frontend's older asks is taken
  for that ask's own view,** late, so the newest stays drawn until a view holds
  it or another's comes.
- **Copying needs a terminal that takes `OSC 52`.** On one that does not, a drag
  selects and nothing reaches the clipboard. Shift with a drag is the terminal's
  own selection, which every terminal keeps.
- **A selection is of cells, not text.** Output that arrives during a drag moves
  the text under it.
- **A pane's history starts at its attach,** since workspaces sends a screen, not
  its history, and a new `Screen` or tab shown starts it again, so what a process
  wrote before the frontend attached cannot be scrolled back to.
- **A pane keeps a bounded history;** the oldest rows past it are dropped.
- **A process that asks for every motion gets only drags,** since the frontend
  asks its own terminal for no bare motion.
- **A float is moved by arrange mode's arrows, not by a drag;** a drag of its
  border sizes it. The process's cursor shape, and searching the history, are
  deferred.
- **Keypad keys arrive as their main keys,** and modified keys in their older
  form: Shift-Enter reaches a process as Enter, since
  [workspaces](../../workspaces/docs/design.md) does not answer the newer
  keyboard protocol's question.
- **Processes get no focus reports,** and the frontend does not follow its own
  terminal's focus. Deferred.
- **Nothing passes through but keys, mouse reports and screens.** A process's own
  clipboard writes, links, titles, bells, notifications and synchronized updates
  are dropped, and a tab not shown shows no sign of a plain process's output;
  only a session's own `status` marks it and nudges the user. Deferred.
- **Looking at a session is its focus in the tab shown,** whether or not the
  user's own terminal has focus, which the frontend does not follow; a session
  in focus in a terminal the user has left is not nudged.
- **A frontend started anew holds nothing unseen,** since it cannot know what
  the user saw before; the marks still show each session's activity.
- **How a nudge shows is the user's terminal's,** and which sequence it takes
  is read from `TERM` alone: a terminal that takes only `OSC 777` but whose
  `TERM` starts with neither `rxvt` nor `foot`, or one that takes neither, only
  rings, and drops the sequence. A terminal multiplexer between godel and the
  user's terminal may drop it too.
- **A nudge's time is the hub's,** the time of the `status` it tells; a
  `status` at an earlier time than the session's last nudge for that activity,
  the hub's clock stepped back, is nudged, not held.
- **A status a stopped session left in the hub reads as its activity** to a
  frontend that hears it anew, or that heard it after the tree showed the
  session stopped, and marks it once the tree shows the session running, until
  the session publishes again. A frontend started after the stop only marks
  it, since its first snapshot is never news; one whose subscription was lost
  meanwhile, or that heard it after the stop, also nudges if it calls the
  user. The bridge publishes as its session starts, so it is short-lived.
- **A session the tree never shows holds its status for the frontend's life,**
  with any news owed to it; nothing is drawn or told for it.
- **The panel's `◆`, and the marks `●` and `○`, are of East Asian ambiguous
  width,** counted as one column; a terminal that draws ambiguous characters
  two columns wide, as in a CJK locale or by its own option, shifts a panel row
  by one column and pushes a pane's mark one column past its pane, and its
  drawing of that row may drift until the next full redraw.
- **A session marked on its pane loses three cells** at the right of its first
  row to the mark, as a pane scrolled back does.
