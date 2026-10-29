# workspaces — design

Workspaces is godel's process topology: a tree of workspaces and the programs
in them, kept running by a server that outlives every viewer. It starts and
ends programs, holds each one's terminal, and lets any number of viewers watch
it. It uses no other part ([system design](../../docs/design.md)).

It does not draw a screen, turn keys into bytes, carry messages between
programs, or know what a program is. None of these is part of its contract.

## 1. Contract

```
Workspaces {
  start  : Caller × Path × Command × Size? → Program       | Refused
  end    : Caller × Path                   → ()            | Refused
  send   : Caller × Path × Bytes           → ()            | Refused
  resize : Caller × Path × Size            → ()            | Refused
  attach : Caller × Path                   → Stream Output | Refused
  watch  : Caller × Path                   → Stream Event  | Refused
}

Path    = [Segment]
Caller  = Path
Command { argv : [Text]⁺, env : [(Text, Text)] }
Program { path : Path, command : Command, status : Status }
Status  = Running | Exited(Code)
Code    = Exit(ℕ) | Signal(ℕ)
Size    { rows : ℕ⁺, cols : ℕ⁺ }
Output  = Screen(Bytes) | Bytes(Bytes) | Exited(Code)
Event   = Changed(Program) | Ended(Path) | Live
Refused = BadPath | OutOfReach | Exists | Ending | Unknown
        | NotRunning | NotReading
```

| term | definition |
|---|---|
| `Segment` | a non-empty name with no `/` or NUL that is not `.` or `..`; nothing else is a segment |
| `Path` | a place in the workspace tree; `/` is the root, with no segments |
| `parent(p)` | `p` without its last segment; `parent(/)` is `/` |
| `Caller` | the path the call is made as; the user is `/` |
| workspace | the workspace of a program at `p` is `parent(p)`; so a program's own path is the workspace of the programs it starts |
| folder | the folder of a workspace `w` is `~/godel` followed by `w`'s segments |
| `[T]⁺` | a list of at least one `T` |
| `Command` | the program's arguments, and the variables added to its environment |
| `Size?` | a size, or none for 24 rows by 80 columns |
| `Bytes` | terminal bytes, as a program writes or reads them |
| `Screen` | bytes that redraw the program's current screen, cursor and input modes on a blank terminal of its size |
| `Stream T` | `T`s in order, until workspaces or the caller ends it |
| `Changed` | a program's record as it now is |
| `Ended` | the program at the path is gone |
| `Live` | the stream has sent everything that exists; what follows happens as it happens |
| `BadPath` | a path with something that is not a segment in it |
| `OutOfReach` | the access rule does not let the caller touch the path |
| `Exists` | a start at a path that is claimed or whose program is running |
| `Ending` | a start at or below a path an end is removing |
| `Unknown` | no program at the path, or for `end`, none at or below it |
| `NotRunning` | a send or resize to a program that has exited |
| `NotReading` | a send to a program that has left too much unread input |

- **A program runs in its workspace's folder**, made if missing, with its own
  path in `GODEL_PATH`.
- **A path holds at most one program, and `/` holds none.** A start claims
  its path; a start at the path of an exited program runs the new command
  there, on a fresh screen.
- **A command that cannot run gives a program that has exited** with
  `Exit(127)`, the reason on its screen.
- **An exited program stays, with its last screen, until it is ended.**
- **An end removes every program at or below the path,** including one whose
  start has claimed its path but not yet run it, and sends `Ended` for each.
  A second end while one is removing the path returns when the first is done.
- **An attach sends the `Screen`, then each `Bytes` the program writes, then
  `Exited`, and ends;** nothing falls between the screen and the first bytes,
  and nothing is sent twice.
- **A program's questions to its terminal pass to viewers in its `Bytes`,
  but only workspaces answers them;** a viewer never sends a reply.
- **A watch covers every program at or below its path:** a `Changed` for each
  as it is now, then `Live`, then each change as it happens.
- **A program has one size; the latest start or resize sets it.**

## 2. Guarantees

Each is workspaces' share of a system invariant, or its own. Every guard is a
test in `workspaces/tests/` named here; none is written yet.

| guarantee | statement | guard |
|---|---|---|
| **Programs outlive the server** | Stopping the server the way it is run, its whole process group and service with it, and starting it again leaves every program running and attachable to the screen it has now. Serves invariant 1 ([system](../../docs/design.md)). | `program_outlives_the_server` |
| **One program per path** | Starts racing on one path give one program; the others are refused `Exists`. Only one server runs at a time. Serves invariant 5. | `concurrent_starts_give_one`, `one_server_at_a_time` |
| **Access follows the tree** | Every call is checked against the access rule before it touches anything, and a refused call changes nothing. Serves invariant 4. | `access` |
| **No folder outside the root** | A path with a segment that is empty, `.`, `..`, or holds `/` or NUL is refused `BadPath`, so no program runs outside `~/godel`. | `bad_segment_is_refused` |
| **End takes the subtree** | After an end, no program is left at or below its path, nor any process one of them started, even with starts racing the end. | `end_removes_the_subtree`, `end_kills_descendants` |
| **A lost holder ends its program** | A holder that dies takes its program with it, and the program's path gets `Ended`. | `holder_death_ends_its_program` |
| **An exit keeps the screen** | An exited program's last screen stays attachable until it is ended. What it wrote is in that screen if it arrives within a second of its exit. | `exited_program_keeps_its_screen`, `last_output_survives_exit` |
| **Children outlive an exit** | A program's exit leaves the programs below it running. | `programs_below_outlive_an_exit` |
| **Late attach sees now** | An attach at any moment gets the screen, cursor and input modes as they are, whether or not anyone was attached before. | `late_attach_sees_current_screen` |
| **Attach has no gap** | An attach gets every byte written after its screen, once, in order. | `attach_has_no_gap` |
| **Watch has no gap** | A watch misses no change between what exists and `Live`. | `watch_has_no_gap` |
| **A terminal answers with no viewer** | A program's questions to its terminal are answered, once, whether or not anyone is attached. | `queries_answered_once_with_no_viewer` |
| **No viewer stalls a program** | A viewer that does not read never delays a program; its stream ends instead. | `slow_viewer_never_stalls_a_program` |
| **One size** | A program's terminal and screen copy have the size the latest start or resize set. | `latest_resize_sets_the_size` |
| **A program knows its place** | A program runs in its workspace's folder; its environment holds its `GODEL_PATH` and none of the variables that mark another terminal multiplexer or agent session as its parent. | `program_runs_in_its_folder`, `no_nesting_variables_reach_a_program` |

## 3. Behaviour

**Imports.** No other part.

**Access.** A caller `c` has the workspace `w = parent(c)`. Paths compare by
whole segments, so `/a/bc` is not below `/a/b`. The user reaches every path
with every call; no program is ever at `/`.

```
control : start, end      reach a path below c
view    : attach, watch   reach a path at or below w
input   : send, resize    reach c itself
```

A program controls only what it started below itself, and nothing types
into a program but the program itself and the user.

A call is checked in this order, and the first failure is its refusal:

| call | checks |
|---|---|
| `start` | `BadPath`, `OutOfReach`, `Ending`, `Exists` |
| `end`, `attach` | `BadPath`, `OutOfReach`, `Unknown` |
| `send` | `BadPath`, `OutOfReach`, `Unknown`, `NotRunning`, `NotReading` |
| `resize` | `BadPath`, `OutOfReach`, `Unknown`, `NotRunning` |
| `watch` | `BadPath`, `OutOfReach` |

**Holding.** Each program is held by a holder process of its own. The holder
owns the program's terminal and a copy of its screen, and lives until the
program is ended, running each command started at its path. Each holder
runs in a cgroup of its own, outside the server's, so stopping the server
signals no holder, and stopping a holder's cgroup ends every process its
programs started. The server holds no program: it keeps the tree, finds
every holder again when it starts, and runs as the only server.

| when | workspaces |
|---|---|
| `start` | claims the path before starting anything; makes the workspace folder; starts a holder in a new cgroup, or for an exited program uses its holder, which runs the program on a new terminal of the given size; sends `Changed` |
| a program's environment is made | takes the server's, removes the nesting variables, adds the command's, then `GODEL_PATH` and `TERM=xterm-256color` |
| the program writes | updates the screen copy, answers the program's terminal questions from it, and passes the bytes to each viewer without waiting |
| a viewer falls behind | ends its stream |
| `send` | queues the bytes for the program without waiting |
| `resize` | sets the terminal and the screen copy together |
| the program exits | waits up to a second for its last output; marks it exited; sends `Exited` to viewers and `Changed` to watchers; programs below it keep running |
| `end` | claims every path at or below, so starts there are refused `Ending`; tells each holder it is ending; stops each holder's cgroup, hanging up its processes and killing those left after a grace period; sends `Ended` for each |
| a holder dies | stops its cgroup, so its program ends with all it started; sends `Ended` for its path |
| the server starts | waits until no other server runs; rebuilds the tree from the holders it finds; stops the cgroups of holders that died while it was down, and finishes the ends its holders were told of |

## 4. Open assumptions

- **A caller's path is taken as given.** A program can name any path, so
  access stops mistakes, not a program that lies about where it is. Deferred:
  `Caller` becomes a pass workspaces can verify.
- **A program runs through workspaces as it runs in a terminal directly.** No
  guard checks it. It is shown by hand for one agent CLI, side by side with
  it run directly: the trust prompt, a streaming reply, the permission
  dialog, Shift-Tab, a multi-line paste, a resize, detaching mid-reply and
  attaching again, and quitting then a resumed start. Not shown: modified
  keys such as Shift-Enter.
- **The terminal answers only the questions it knows:** the device
  attributes, the cursor position and its version. Colour and keyboard
  protocol questions go unanswered, so a program uses its fallback, and a
  modified key such as Shift-Enter reaches it in the older form. A program
  that waits on an unanswered question waits.
- **A late viewer gets the screen, not the terminal's scrollback.** A program
  that leaves output above its screen, rather than redrawing it, loses that
  output for a viewer who attaches later.
- **A viewer of a size other than the latest is drawn at the wrong size.**
- **The nesting variables are those observed:** a terminal multiplexer's, and
  those an agent CLI sets for its own child processes. One a later version
  adds passes through.
- **The protocol between the server and its holders never breaks.** A change
  an older holder cannot answer leaves its program running, but out of reach
  until it ends.
- **A process that moves itself to another cgroup escapes an end,** as a
  program does when it starts a service of its own.
- **An end the server had not yet told every holder of is lost if the server
  stops,** and starts below it are accepted again once the server is back.
- **Programs survive the user logging out only while the user's service
  manager lingers;** without it, the cgroups end at the last logout.
- **Nothing survives a restart of the machine.** Programs and holders end
  with it, and the tree starts empty. Deferred: starting the tree's programs
  again.
- **The programs below one that exited keep running** with no program
  controlling them; only the user, or a program above the one that exited,
  can end them.
