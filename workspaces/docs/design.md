# workspaces — design

Workspaces is godel's process topology: a tree of workspaces and the processes
in them, kept running by a server that outlives every viewer. It starts and
ends processes, holds each one's terminal, and lets any number of viewers watch
it. It uses no other part ([system design](../../docs/design.md)).

It does not draw a screen, turn keys into bytes, carry messages between
processes, or know what a process is. None of these is part of its contract.

## 1. Contract

```
Workspaces {
  start  : Caller × Path × Command × Size? → Process       | Refused | Failed
  end    : Caller × Path                   → ()            | Refused | Failed
  send   : Caller × Path × Bytes           → ()            | Refused | Failed
  resize : Caller × Path × Size            → ()            | Refused | Failed
  attach : Caller × Path                   → Stream Output | Refused | Failed
  watch  : Caller × Path                   → Stream Event  | Refused | Failed
}

Path    = [Segment]
Caller  = Path
Command { argv : [Text]⁺, env : [(Text, Text)] }
Process { path : Path, command : Command, status : Status }
Status  = Running | Exited(Code)
Code    = Exit(ℕ) | Signal(ℕ)
Size    { rows : 1‥500, cols : 1‥1000 }
Output  = Screen(Size, Bytes) | Bytes(Bytes) | Resized(Size) | Exited(Code)
Event   = Changed(Process) | Ended(Path) | Live
Refused = BadPath | OutOfReach | Exists | Ending | Unknown
        | NotRunning | NotReading
```

| term | definition |
|---|---|
| `Segment`, `Path`, `parent(p)` | as the [system design](../../docs/design.md) defines them. A path is made only from segments, so `BadPath` is raised where a segment or a path is made, and no call receives a bad path or returns `BadPath` |
| `Caller` | the path the call is made as; the user is `/` |
| workspace | the workspace of a process at `p` is `parent(p)`; so a process's own path is the workspace of the processes it starts |
| folder | the folder of a workspace `w` is the configured root, `~/godel` for the user, followed by `w`'s segments |
| `[T]⁺` | a list of at least one `T` |
| `Command` | the process's arguments, and the variables added to its environment |
| `Size?` | a size, or none for 24 rows by 80 columns |
| `Bytes` | terminal bytes, as a process writes or reads them |
| `Screen` | `Screen(s, b)`: `b` redraws the process's current screen, the alternate screen if it is shown, cursor and input modes on a blank terminal of size `s`, the process's size when the screen was taken |
| `Resized` | the process's size is now this, from this point in its `Bytes` on, where the screen copy was resized |
| `Stream T` | `T`s in order, until workspaces or the caller ends it |
| `Changed` | a process's record as it now is |
| `Ended` | the process at the path is gone |
| `Live` | the stream has sent everything that exists; what follows happens as it happens |
| `BadPath` | a path with something that is not a segment in it |
| `OutOfReach` | the access rule does not let the caller touch the path |
| `Exists` | a start at a path that is claimed, whose process is running, or whose holder cannot be read |
| `Ending` | a start at or below a path an end is removing |
| `Unknown` | no process at the path, or for `end`, none at or below it |
| `NotRunning` | a send or resize to a process that has exited |
| `NotReading` | a send that would take the process's unread input past its limit |
| `Failed` | not a refusal: workspaces could not complete the call. What it did first stays done: a failed start may leave its workspace folder, and an end that fails part-way leaves removed what it removed and its path ending, so starts there are refused `Ending`; an end waiting on it fails with it, and a repeat end finishes it |

- **A process runs in its workspace's folder**, made if missing, with its own
  path in `GODEL_PATH`.
- **A path holds at most one process, and `/` holds none:** a start or an
  end at `/` is refused `OutOfReach`. A start claims its path; a start at
  the path of an exited process runs the new command there, on a fresh
  screen.
- **A command that cannot run gives a process that has exited** with
  `Exit(127)`, the reason on its screen.
- **An exited process stays, with its last screen, until it is ended.**
- **An end removes every process at or below the path,** including one whose
  start has claimed its path but not yet run it, and sends `Ended` for each.
  A second end while one is removing the path returns when the first is done.
- **An attach sends the `Screen`, then each `Bytes` the process writes and
  a `Resized` at each resize, in the order they happened, then `Exited`, and
  ends;** nothing falls between the screen and the first bytes, and nothing
  is sent twice.
- **A process's questions to its terminal pass to viewers in its `Bytes`,
  but only workspaces answers them;** a viewer must not send a reply, since
  workspaces cannot tell one from input.
- **A watch covers every process at or below its path:** a `Changed` for each
  as it is now, then `Live`, then each change as it happens. A watcher that
  falls behind is dropped and its stream ends, as a viewer's does.
- **A process has one size; the latest start or resize sets it.**

## 2. Guarantees

Each is workspaces' share of a system invariant, or its own. Every guard is a
test named here: a seam test in `workspaces/tests/`, or a unit test named by
its module.

| guarantee | statement | guard |
|---|---|---|
| **Processes outlive the server** | Stopping the server the way it is run, its whole process group and service with it, and starting it again leaves every process running and attachable to the screen it has now. A holder the new server cannot read, as one of another version, keeps its process running. Serves invariant 1 ([system](../../docs/design.md)). | `process_outlives_the_server`, `an_unreadable_holder_keeps_its_process` |
| **A server finds its holders** | A server that starts stops the holders that never ran a command and those an end told it is ending, and keeps the rest. | `server_start_stops_holders_that_never_ran`, `server_start_finishes_told_ends` |
| **One process per path** | Starts racing on one path give one process; the others are refused `Exists`. Only one server runs at a time. Serves invariant 5. | `concurrent_starts_give_one`, `one_server_at_a_time` |
| **Access follows the tree** | Every call is checked against the access rule before it touches anything, and a refused call changes nothing. Serves invariant 4. | `access` |
| **No folder outside the root** | A segment that is empty, `.`, `..`, or holds `/` or NUL cannot be made, nor a path holding one: making it is refused `BadPath`. So no process runs outside the root. | `bad_segment_is_refused` |
| **End takes the subtree** | After an end, no process is left at or below its path, nor any OS process one of them started, even with starts racing the end. A second end of the path returns only once the first is done. A holder that does not answer is ended all the same. | `end_removes_the_subtree`, `end_kills_descendants`, `end_takes_a_frozen_holder` |
| **A lost holder ends its process** | A holder that dies, readable or not, takes its process with it, and the process's path gets `Ended`. | `holder_death_ends_its_process`, `an_unreadable_holder_that_dies_is_ended` |
| **An exit keeps the screen** | An exited process's last screen stays attachable until it is ended. What it wrote is in that screen if it arrives within a second of its exit. | `exited_process_keeps_its_screen`, `last_output_survives_exit` |
| **A command that cannot run exits** | A command that cannot run gives a process exited with `Exit(127)`, the reason on its screen. | `command_that_cannot_run_exits_127` |
| **Children outlive an exit** | A process's exit leaves the processes below it running. | `processes_below_outlive_an_exit` |
| **Late attach sees now** | An attach at any moment gets the screen, cursor and input modes as they are, whether or not anyone was attached before, unless its holder cannot be read. | `late_attach_sees_current_screen` |
| **Attach has no gap** | An attach gets every byte written after its screen, once, in order. | `attach_has_no_gap` |
| **Watch has no gap** | A watch misses no change between what exists and `Live`. | `watch_has_no_gap` |
| **A terminal answers with no viewer** | A process's questions to its terminal are answered, once, whether or not anyone is attached. | `queries_answered_once_with_no_viewer` |
| **Answers are bounded** | The answers to a process's terminal questions never take its unread input past the limit a send has. | `holder::tests::unread_input_is_bounded` |
| **No viewer stalls a process** | A viewer that does not read never delays a process; its stream ends instead. A viewer that drops its stream is let go at once, even by a quiet process. | `slow_viewer_never_stalls_a_process`, `dropped_attach_lets_go` |
| **No watcher stalls the tree** | A watcher that does not read never delays a change, and never silently misses one; its stream ends instead. | `slow_watcher_is_dropped` |
| **One size** | A process's terminal and screen copy have the size the latest start or resize set. | `latest_resize_sets_the_size` |
| **A screen always fits** | The screen of the largest size, every cell styled, fits one message. | `holder::tests::largest_screen_fits_a_line` |
| **A viewer knows the size** | A viewer gets the size its screen was taken at, and a `Resized` before the first byte written at a new size, so a copy kept from its stream matches the process's screen. | `viewer_sees_every_resize` |
| **A process knows its place** | A process runs in its workspace's folder; its environment holds its `GODEL_PATH` and none of the variables that mark another terminal multiplexer or agent session as its parent. | `process_runs_in_its_folder`, `no_nesting_variables_reach_a_process` |

## 3. Behaviour

**Imports.** No other part.

**Access.** A caller `c` has the workspace `w = parent(c)`. Paths compare by
whole segments, so `/a/bc` is not below `/a/b`. The user reaches every path
with every call, but start and end reach only paths below `/`; no process is
ever at `/`.

```
control : start, end      reach a path below c
view    : attach, watch   reach a path at or below w
input   : send, resize    reach c itself
```

A process controls only what it started below itself, and nothing types
into a process but the process itself and the user.

A call is checked in this order, and the first failure is its refusal:

| call | checks |
|---|---|
| `start` | `OutOfReach`, `Ending`, `Exists` |
| `end`, `attach` | `OutOfReach`, `Unknown` |
| `send` | `OutOfReach`, `Unknown`, `NotRunning`, `NotReading` |
| `resize` | `OutOfReach`, `Unknown`, `NotRunning` |
| `watch` | `OutOfReach` |

**Holding.** Each process is held by a holder, an OS process of its own. The holder
owns the process's terminal and a copy of its screen, and lives until the
process is ended, running each command started at its path. Each holder
runs in a cgroup of its own, outside the server's, so stopping the server
signals no holder, and stopping a holder's cgroup ends every OS process its
processes started. The server holds no process: it keeps the tree, finds
every holder again when it starts, and runs as the only server. Workspaces
is a library, so the runtime supplies the process a holder runs as, and
that process hands control to workspaces' holder entry point.

| when | workspaces |
|---|---|
| `start` | claims the path before starting anything; makes the workspace folder; starts a holder in a new cgroup, first stopping any cgroup a cut-short start left for the path, or for an exited process uses its holder, which runs the process on a new terminal of the given size; sends `Changed`. An end that began meanwhile then removes the process |
| a process's environment is made | takes that of the server that started its holder, removes the nesting variables, adds the command's, then `GODEL_PATH` and `TERM=xterm-256color`; the variable that marks a holder never reaches a process, even when the command sets it |
| the process writes | updates the screen copy, answers the process's terminal questions from it, and passes the bytes to each viewer without waiting; an answer is input like any other, dropped if it would take the unread input past its limit |
| a viewer or watcher falls behind | ends its stream |
| a holder does not answer a call within 3 s | the call fails; an end stops the holder's cgroup all the same |
| `send` | queues the bytes for the process without waiting |
| `resize` | sets the terminal and the screen copy together, and puts `Resized` in each viewer's stream at that point |
| the process exits | waits up to a second for its last output; marks it exited; sends `Exited` to viewers and `Changed` to watchers; processes below it keep running |
| `end` | claims every path at or below, so starts there are refused `Ending`; tells each holder it is ending; stops each holder's cgroup, hanging up its OS processes and killing those left after a grace period; sends `Ended` for each |
| a holder dies | stops its cgroup, so its process ends with all it started; sends `Ended` for its path |
| a holder cannot be read | leaves its process running, out of reach, at the path its lock file records: a start at its path is refused `Exists`, an attach, send or resize fails, a watch opened after does not show it, and an end removes it |
| a holder gets no command within a minute | exits, and its cgroup ends with it; this is a start a stopping server cut short |
| the server starts | waits until no other server runs; rebuilds the tree from the holders it finds; stops the cgroups of holders that died while it was down, that never ran a command, and that an end told they are ending, which finishes those ends |

## 4. Open assumptions

- **A caller's path is taken as given.** A process can name any path, so
  access stops mistakes, not a process that lies about where it is. Deferred:
  `Caller` becomes a pass workspaces can verify.
- **A process runs through workspaces as it runs in a terminal directly.** No
  guard checks it, and it is not yet shown. It is to be shown by hand for one
  agent CLI, side by side with it run directly: the trust prompt, a
  streaming reply, the permission dialog, Shift-Tab, a multi-line paste, a
  resize, detaching mid-reply and attaching again, and quitting then a
  resumed start. Modified keys such as Shift-Enter are out of it.
- **The terminal answers only the questions it knows:** the device
  attributes, the cursor position and its version. Colour and keyboard
  protocol questions go unanswered, so a process uses its fallback, and a
  modified key such as Shift-Enter reaches it in the older form. A process
  that waits on an unanswered question waits.
- **A late viewer gets the screen, not the terminal's scrollback.** A process
  that leaves output above its screen, rather than redrawing it, loses that
  output for a viewer who attaches later.
- **A late viewer of a process on its alternate screen gets that screen,
  not the main screen behind it,** so when the process leaves the alternate
  screen that viewer shows a blank main screen until the process redraws.
- **The nesting variables are those observed:** a terminal multiplexer's, and
  those an agent CLI sets for its own child OS processes. One a later version
  adds passes through.
- **A holder of another version may be out of reach.** A change to the
  protocol between the server and its holders that an older holder cannot
  answer leaves that holder's process running, but out of reach until an end
  removes it.
- **What a failed call leaves has no guard:** a part-way end and a failed
  start are not made to happen in a test, since that needs `systemctl` to
  fail.
- **An OS process that moves itself to another cgroup escapes an end,** as a
  process does when it starts a service of its own.
- **An end the server had not yet told every holder of is lost if the server
  stops,** and starts below it are accepted again once the server is back.
- **Processes survive the user logging out only while the user's service
  manager lingers;** without it, the cgroups end at the last logout.
- **Nothing survives a restart of the machine.** Processes and holders end
  with it, and the tree starts empty. Deferred: starting the tree's processes
  again.
- **The processes below one that exited keep running** with no process
  controlling them; only the user, or a process above the one that exited,
  can end them.
