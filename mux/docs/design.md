# mux — design

The mux is the user's view of godel and the user's hands in it. It shows the
workspaces the user opens, one per tab, and lays out the processes in each by
the shape of the workspaces tree: a process is shown with the processes below
it. It draws each process's terminal, sends the user's keys to the process in
focus, and starts and ends processes as the user. It uses workspaces and the
hub ([system design](../../docs/design.md)).

It does not hold a process, keep one alive, or decide whether one exists:
closing a tab or quitting the mux leaves every process running. Nothing calls
the mux.

## 1. Contract

```
Mux {
  step   : Model × Input → Model × [Effect]
  layout : Tab × Tree × Area → [(Path, Area)]
  draw   : Model × Size → Frame
}

Model   { view : View, tree : Tree, screens : Screens }
View    { before : [Tab], shown : Tab, after : [Tab] }
Tab     { workspace : Path, focus : Path?, zoom : Bool,
          hidden : [Path], floats : [Path] }
Area    { row : ℕ, col : ℕ, size : Size }
Input   = Key(Key) | Paste(Text) | Mouse(Mouse) | Resized(Size)
        | Focused(Bool) | Output(Path, Output) | Event(Event)
        | Answer(Call, Result) | Tick(Time)
Action  = Open(Path) | Close | NextTab | Focus(Direction) | Zoom
        | Float(Path) | Hide | Show(Path) | Start(Path, Text)
        | End | Quit
Effect  = Call(Call) | Draw | Wake(Time)
Call    = a workspaces or hub call, made as the user
Result  = what that call returns: a value, its part's Refused, or Failed
```

| term | definition |
|---|---|
| `View` | the tabs, in order, with the one shown |
| `Tab` | a workspace the user opened, the process in focus in it, whether that process fills the tab, the processes hidden from it, and the processes floated over it |
| tab's processes | the processes at or below the tab's workspace |
| `layout` | where each of a tab's processes goes in the tab's area, leaving out the hidden and floated ones: the rule in Behaviour |
| `Tree` | the processes the mux knows, from its watch of `/` |
| `Area` | a rectangle of the user's terminal: its top row, its left column and its size |
| `focus` | the process that receives the user's keys while the tab is shown |
| `zoom` | the process in focus fills the tab |
| `floats` | processes drawn over the tab, wherever they are in the tree; `Float` moves a process into the tab's floats or out of them |
| `hidden` | processes left out of the tab's layout until shown again; `Hide` hides the process in focus, `Show` brings one back |
| `Close` | closes the tab shown; closing the last one leaves a tab of `/` |
| `Start` | starts a process at the path, from the line the user typed |
| `Focused` | whether the user's terminal has the user's focus |
| `Model` | everything `step` reads and changes: the view, the tree, and the screens |
| `Answer` | the result of a call the mux made |
| `Tick` | the time now, which reaches `step` only as an input |
| `Effect` | what `step` asks the edges to do: make a call, draw a frame, or send a `Tick` at a time |
| `Input` | what reaches the mux: from the user's terminal, from the attaches and watches it holds, and the results of its calls |
| `Action` | what the user can ask of the mux; each is a key pressed after the prefix |
| `Screens` | the mux's copy of the screen of every process it draws, at that process's size |
| `Frame` | what the user's terminal shows: the tabs, each process's screen in its area, and the cursor of the process in focus |
| `Path` | as the [system design](../../docs/design.md#workspaces) defines it |
| `Output`, `Event`, `Size` | as [workspaces](../../workspaces/docs/design.md) defines them |
| `Refused`, `Failed` | as the part called defines them: [workspaces](../../workspaces/docs/design.md) or the [hub](../../hub/docs/design.md) |

- **The layout follows the tree.** A process started below another appears
  beside it; the user arranges nothing by hand.
- **A key reaches the process in focus, and only it,** unless it is the
  prefix, the key after it, or typed into a line the mux asked for. After the
  prefix, the mux shows the keys it accepts and takes one as an `Action`; the
  prefix twice sends the prefix itself.
- **An action that needs a path picks it from the tree,** listed on screen,
  starting at the process in focus. `Start` picks the workspace, then takes
  the new process's name and command from a line typed at the foot of the
  screen.
- **A process the mux starts takes focus.** When the process in focus is
  hidden, floated away, ended or dropped on coming back, focus moves to the
  next process of the tab shown, in tree order.
- **`End` ends the process in focus and every process below it,** so it
  first lists them and ends nothing until the user confirms.
- **The mux acts as the user,** so every call it makes reaches every path.
- **Hiding, floating, closing a tab or quitting never ends a process;**
  only `End` does.
- **`step` and `layout` are pure:** every effect is an `Effect` that `step`
  returns, and time reaches it only as `Tick`, so the same model and input
  always give the same result.

## 2. Guarantees

Each is the mux's share of a system invariant, or its own. Every guard is a
test in `mux/tests/` named here; none is written yet.

| guarantee | statement | guard |
|---|---|---|
| **Only End ends** | No action but `End` makes a call that ends a process; hiding, floating, closing a tab and quitting only change the view. Serves invariant 5 ([system](../../docs/design.md)). | `only_end_ends_a_process` |
| **The view comes back** | A mux started again shows the view it last saved: its tabs, and each tab's focus, zoom, hidden and floated processes. A process ended meanwhile is left out, coming back starts nothing, and a hub it cannot reach never costs it the saved view. Serves invariant 1. | `view_survives_a_restart`, `coming_back_starts_nothing`, `unreachable_hub_keeps_the_saved_view` |
| **The layout follows the tree** | Each of the tab's processes, not hidden or floated, gets one area; no two areas overlap, together they fill the tab, and a process's area sits beside the areas of the processes below it. | `layout_fills_the_tab`, `children_sit_beside_their_process` |
| **Keys reach the focus only** | Every key outside a prefix sequence or a line the mux asked for reaches the process in focus and no other; the prefix twice reaches it as the prefix. | `keys_reach_only_the_focus` |
| **Focus stays on screen** | The process in focus is always one drawn in the tab shown, or none when the tab draws nothing. | `focus_moves_when_its_process_leaves` |
| **End asks first** | `End` makes no call until the user confirms the list of processes it ends. | `end_waits_for_confirmation` |
| **Keys arrive as the process asked** | A key, paste or mouse event reaches a process in the form its own terminal modes ask for: cursor keys, keypad, bracketed paste and mouse reports as it set them, and none it did not ask for. A paste never ends its bracket early. | `keys_follow_the_process_modes`, `paste_cannot_close_its_bracket` |
| **A pane shows its process** | A pane's copy of its process's screen has the process's size and matches its screen, whichever mux or caller last resized it; a pane of another size cuts or pads it. | `pane_follows_every_resize` |
| **The latest pane sets the size** | The pane the user last focused or typed in sets its process's size; a process the mux starts starts at the size of its area. | `focus_sets_the_size`, `start_gets_its_area` |
| **A dropped stream recovers** | An attach that ends while its process runs, or a watch that ends, is made again, so panes show the current screen and the tree is current, also across a restart of workspaces. | `ended_attach_is_made_again`, `ended_watch_is_made_again` |
| **An exit shows, an end leaves** | An exited process keeps its pane, its last screen and its exit code, until a process starts again at its path and the pane shows that one; an ended one leaves every tab. | `exit_keeps_the_pane`, `restarted_path_is_attached_again`, `end_removes_the_pane` |
| **The clipboard is written, never read** | A process's clipboard write reaches the user's terminal; a clipboard read does not. | `clipboard_writes_pass_reads_do_not` |
| **The core is pure** | `step` and `layout` make no calls and read no clock; their crate uses no terminal, socket or runtime. | `pure_core_has_no_effects` |

## 3. Behaviour

**Imports.** From workspaces: `start`, `end`, `send`, `resize`, `attach`,
`watch`. From the hub: `declare`, `publish`, `latest`. Every call is made as
the user, `/`.

**Naming.** A mux has a name, `main` unless given one. Its view is a state
topic at `/mux-<name>`. A topic of one segment is below no process, so only
the user can write it; a process at that path writes only below it.

**What the mux holds open.** One watch of `/`, for the tree. One attach for
each process drawn: those laid out in the tab shown, and those floated over
it. A process no longer drawn is detached.

**Layout.** The tab's top processes are its workspace, if a process is there,
or else the processes below it with no process at a path between them and
it. A tab with no processes draws nothing, and stays open. Each top process and the
processes below it form a group, and the groups split the tab's area into
columns of equal width, in tree order. In a group, the top process takes the
left two thirds, and the processes below it share the right third in rows of
equal height, in tree order, depth first. A group with only its top process
gives it all of the group; a group whose top process is hidden or floated
gives the right third's processes all of it. With `zoom`, the process in
focus takes the whole area. Tree order is by segment name.

| when | the mux |
|---|---|
| it starts | declares its view topic; reads the view with `latest`; watches `/` |
| the view is read | adopts it, leaving out every process the tree no longer has once the watch is `Live`; with no saved view, opens one tab of `/` |
| the view cannot be read | opens one tab of `/`, publishes nothing, and reads again until it can; then adopts what was saved if the user has not changed the view meanwhile, and otherwise keeps the view on screen |
| the view changes | publishes it, at most once a second, and once more on `Quit`; declares the topic again first if the declare has not yet succeeded |
| the watch is `Live`, first or again | takes the tree it sent as the whole tree, and removes from every tab what is no longer in it |
| the prefix is pressed | shows the actions and their keys at the foot of the screen; the next key is the action, and any key it does not bind cancels |
| an action needs a path | lists the tree, starting at the process in focus, to pick from |
| `Start` | splits the typed line into words as a shell would, without running a shell; if the tab shown would draw the process, lays it out as if the process were in it and starts it at the size of its area, and otherwise starts it at workspaces' default size |
| a key or paste is for the process in focus | encodes it in the form an xterm-compatible terminal sends by default, by the modes the process's screen has set: cursor keys, keypad and bracketed paste; removes any end-of-paste mark from a paste's text; sends it |
| a mouse event is on a pane | a button press focuses the pane; the event reaches the process, at a position relative to its pane, only if it asked for mouse reports, in the mode and encoding it set |
| an attach sends `Screen(s, b)` or `Resized(s)` | sets its copy of the process's screen to size `s`, then reads on |
| a pane gains focus or a key, or the user's terminal regains focus, and the area of the pane in focus differs from its process's size | resizes the process to the area |
| it starts | takes the user's terminal as having focus until the terminal reports otherwise |
| the layout gives a process a new area while the user's terminal has focus | resizes the process to the area |
| the user's terminal is resized | lays out again |
| a process writes to the clipboard | passes the write to the user's terminal; drops a request to read it |
| it draws | draws only when something shown changed, and only the latest state, at most once per refresh of the user's terminal; wraps each frame in a synchronized update when the terminal supports one; holds a pane while its process is inside a synchronized update, for at most a second |
| a process exits | keeps its pane with its last screen and a mark of its exit code; sends it no keys or resizes |
| the watch shows a process drawn as exited running again | clears the mark and attaches again |
| `End` | lists the process in focus and every process below it, and calls `end` only once the user confirms |
| a process is ended | removes it from every tab: its layout, focus, floats and hidden list |
| an attach ends with no `Exited`, or the watch ends | makes it again, waiting longer after each failure, up to a few seconds; meanwhile the pane keeps its last screen, marked as out of date |
| a call is refused or fails | `Unknown`: takes the process as ended. `NotRunning` or `NotReading`: drops the input and marks the pane. A hub call that fails: keeps working, marks the foot of the screen, and makes the call again later. Any other refusal or failure: shows it at the foot of the screen |

## 4. Open assumptions

- **Modified keys arrive in their older form.** A process that would use the
  newer keyboard protocol gets the older form, since its terminal does not
  answer that protocol's question. Shift-Enter reaches it as Enter.
- **Processes get no focus reports.** A process that asks to be told when it
  gains or loses focus is never told.
- **One layout rule.** Processes cannot ask for a layout of their own, and
  the user cannot arrange panes by hand. Deferred: processes publishing
  layout hints below themselves, and other rules, as add-ons.
- **A workspace with many processes gives each a small area;** nothing
  collapses or scrolls them.
- **Two muxes showing one process share its size;** the one used last sets
  it, and the other cuts or pads it.
- **Two muxes with one name share one view,** and each overwrites the
  other's.
- **A view change in the last second before the mux crashes is lost.**
- **A saved view the mux cannot read is dropped,** and the mux opens one tab
  of `/`, as when a newer view shape cannot read an older one.
- **The mux keeps no scrollback.** Output that leaves a process's screen
  cannot be scrolled back to in the mux; a process that scrolls itself
  still can. Deferred: a copy mode.
- **Only clipboard writes pass through.** Links, window titles, bells and
  notifications a process sends are dropped, and a tab not shown shows no
  sign of activity. Deferred.
- **A process that starts a synchronized update and never ends it** is
  drawn a second late, on every frame.
- **Selecting text with the mouse in a process that takes mouse reports**
  needs the user's terminal's own override, usually Shift.
