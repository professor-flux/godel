# godel — design

godel is a place to run many agent sessions and commands at once: it keeps them
alive in a tree, stores the data they publish, and shows them in a
multiplexer the user works in. Its first user is its author: CLI-first, running many
agent sessions at once, and falling back to a bare agent CLI whenever an
alternative adds friction.

This document is the system overview. It treats every part as opaque: what it is,
what it depends on, and what flows between parts. What a part holds, and its seam,
is defined in that part's own `docs/design.md`.

## Scope

godel is:

- a tree of agent sessions and the processes beside them, which stay alive and
  whose startups are kept, to run again when the user asks;
- a shared store of the data those processes publish;
- a multiplexer: views of the tree that the user works in, drawn by a frontend;
- one set of calls that the user, agents and tests all make the same way, from a
  command line;
- a program for Linux, under systemd, and macOS, under launchd: where the two
  differ, a port takes an adapter for each, as workspaces' scope does, or an
  adapter branches.

godel is not:

- **an agent.** Agents run as godel's processes; godel never runs a model loop.
- **one OS process.** `godel daemon` holds the hub, workspaces and mux, wiring
  each part's core to its adapters; each process godel runs has a holder outside
  it, and each frontend and bridge is a process of its own.
- **a reinvention of solved parts.** Terminal emulation, process holding, drawing,
  transport and agent tool protocols come from maintained open-source packages and
  open standards.

## Parts

```
godel = Hub × Workspaces × Mux × [Bridge]
```

| Part | Is |
|---|---|
| hub | the shared store of published data |
| workspaces | the tree of sessions and processes, kept alive, and the tree kept in the hub; godel's process topology |
| mux | the user's views of the tree: tabs, how each arranges its panes, and the user's actions on them; a frontend draws them |
| bridge | what ties one agent CLI to godel: it records the session's state in the hub and teaches the agent to publish its reports, tasks and memories |

Agents and commands are not parts: they are processes that workspaces runs.
`wire` is not a part either: it is the [call format](../wire/docs/design.md) every part speaks, with no
state or behaviour of its own.

A process belongs in workspaces when it reads or writes the hub:

| process | uses the hub to |
|---|---|
| agent session | have its state published by its bridge, and publish and read data itself |
| renderer | read a topic and draw it in a pane, such as a queue of work; a stock board showing each session's status is planned |
| publishing command | publish what it produces, such as test results |

Work that matters only to the agent that runs it, such as a build it checks,
runs under the agent's own harness instead. Nothing enforces this: it is how
godel is used.

### Cores, ports and adapters

```
adapter   impure: a socket server, a store, terminals, scopes,
   │      a frontend, the clock
   │ implements
port      a trait the core declares for what it needs outside itself
   │ is used by
core      pure: the part's types, rules and decisions
```

Each part is a core with its ports. Every effect on the world outside the core,
and every fact it needs from there, crosses a port, so a core is tested with no
socket, store, terminal or clock. An adapter is driven, filling a port the core
calls out through, such as a store, or driving, calling the core in, such as a
server or a frontend; a driving adapter may run in an OS process of its own and
reach its core over the call format. State an adapter keeps, such as a
frontend's focus, is pure logic of its own beside its effects.

**A core names no other part.** What a part needs from a part below it is a
port in its own terms, such as workspaces' "keep my tree", and the adapter that
fills it is the only code that knows the other part: it translates to that
part's contract, which the part's core exports at its root, and reaches the
running part over the call format. A change inside one part then touches at most
the adapters at its border, never another core.

The runtime picks each core's adapters and wires them. Every part in the daemon
offers its calls through one server that serves any core, answered for that core by a
driving adapter of its own, `<part>-rpc-socket`; the command line and agent
tools are built from one description of those calls. Adapters are named and
placed as the [conventions](conventions.md#crates) say.

### Dependency order

```
runtime     godel ─────▶ every part and adapter

layer 3     bridge ────▶ hub
layer 2     mux ─────┬─▶ workspaces
                     └─▶ hub
layer 1     workspaces ─▶ hub
layer 0     hub          depends on no part

foundation  wire ◀────── every part
```

A part depends only on parts in layers below it, and on the foundation, and
only through its adapters: a core depends on the foundation alone; an adapter,
on its own core, the foundation, the cores of parts below it for their
contracts, the socket adapter `wire-rpc-socket`, and the crates its port needs. Parts in one layer
never depend on each other, so each layer's parts are built side by side, lowest
first. The runtime holds no part's rules: it wires cores to adapters, starts each
in its role, and owns its sockets and exit codes.

**The hub is godel's one store.** A part above it keeps its own state there,
rather than in a store of its own: workspaces keeps the tree at the state topic
`/workspaces`, and the mux keeps each view at `/mux-<name>`, each replaced after
every operation that changes it. A state topic holds what is, not how it came to
be; that history is the logs' (`tracing`). Only the user can write a topic of one
segment, and each part writes its own as the user.

### Daemon

```
godel daemon        hub, workspaces and mux in one process, each part with
                    its adapters, its own server and its own socket
  └─ holder         one per process, with its terminal and screen, each in a scope of its own
godel [view]        the user's frontend: a driving mux adapter that draws
                    a view, `main` unless named; no view takes a
                    part's name, `daemon` or `board`, so `godel <part>`
                    is always the part
                    (guard: `a_view_named_as_a_part_is_refused`)
godel <part> <call> one call, from the command line
godel bridge <verb>  a session's start and its moments, each a process that exits
```

`godel daemon` is one user service, started again if it stops. Its parts start
in dependency order, keep their own sockets and meet only over wire, so a part
is the same part whatever process it shares. A part's server or background that
stops ends the process and the service starts it again; holders are not in that
process, so every process keeps running (invariant 1). A second daemon refuses a
socket that answers and takes over one that does not (guards:
`a_second_daemon_leaves_the_first_alone`,
`a_process_and_its_view_outlive_the_daemon`). The bridge runs once for each moment
its agent's harness reports, and is not in the daemon.

**Upgrading.** The user restarts the daemon after replacing `godel`, whose build
is its file's size and time; holders keep
every process running across it (invariant 1). Every connection starts by
comparing builds, and a caller and a daemon of different builds make no call
rather than misread one (guard: `a_caller_of_another_build_makes_no_call`). A holder is the one exception: it is reached by the
version of its own calls in place of the build, so a holder started before an
upgrade stays reachable while those calls, and what a daemon finds it by, are
unchanged (workspaces tests `holder_calls_match_their_version`,
`holder_files_match_their_version`). A part reads state it kept under an older
shape it knows through the hub's versions (invariant 3); what it does with a
shape it does not know is that part's contract.

## Topologies

### Workspaces

```
/ (global)
├─ process
├─ session
│  ├─ process
│  └─ process
└─ session
```

| level | holds |
|---|---|
| global `/` | sessions, processes |
| session | processes |
| process | nothing |

A session is an agent CLI's process, marked as one; it has a folder, its own or the root, and
its processes run there. A process is mostly a dashboard, showing hub data beside
the agents: one directly under `/` reads everything, and one in a session reads
that session. An agent's background work stays inside the agent.

Every process godel runs sits at one place in this tree, and that place is its
identity across all parts; a process's parent is its workspace: the data it
publishes is placed under the process itself, and what it may read is scoped by
its workspace. `/` runs in `~/godel`, never the user's home, since a process there would
start in everything the user owns.

A place is a `Path`, a list of segments; `/` is the root, with none. A segment is
a non-empty name with no `/` or NUL that is not `.` or `..`; nothing else is a
segment. `parent(p)` is `p` without its last segment, and `parent(/)` is `/`.
Paths compare by whole segments, so `/a/bc` is not below `/a/b`.

### Mux

```
view (one per name)             workspaces tree
├─ tab: /                       the plain processes directly under /
│  ├─ pane ·················▶  process
│  └─ pane ·················▶  process
└─ tab: a session               the session's own process and those below it
   ├─ pane ·················▶  process
   └─ hidden pane ··········▶  process

                                a pane is tiled, hidden, or floating
```

Only `/` and sessions are tabs, as the frontend offers them. A process is a pane
of one tab: its session's, or `/` for a plain process directly under it; a
session's own process is a pane of its session's tab.
A tab holds how the user arranged its panes, which the mux keeps in the view; a
tab with none is laid out by a rule from the tree's shape. A hidden pane is not
drawn, and its process keeps running. A pane shows one process; a process is
shown in any number of views, or in none. A frontend draws one view, and any
number of frontends may draw the same one. A view's tabs and their arrangements
are its own and never change the workspaces tree.

## Reach

```
user ── keys ──▶ frontend ──▶ mux ─────────────▶ hub
                    └── keys, screens, starts ─▶ workspaces
user ── godel <part> <call> ──── as / ─────────▶ any part
agent ── godel <part> <call> ── as its path ───▶ any part, within its reach
bridge ── moments ────── as the agent's path ──▶ hub
command ── godel <part> <call> ── as itself ───▶ any part, within its reach
```

- **A call is made as a caller,** the path whose reach it has. Every `godel`
  command calls as `GODEL_PATH`, the path workspaces gives each process it runs,
  and as `/` only where it is not set; a value that is not a path is a usage
  error (guards: `a_command_calls_as_godel_path`,
  `exit_codes_are_as_wire_says`). The frontend refuses to start where it is set, so it always calls as
  `/`. The bridge calls as `GODEL_PATH` too, and does nothing where it is not set.
- **Every part checks its own access rule** on every call, whoever makes it;
  which views a caller may change is the mux's rule.
- **Focus is the frontend's alone,** and only the user moves it, or a process, a
  tab or the layout leaving it. Agents may open, close and arrange a view's tabs
  within their reach.

## Data flow

```
user ──keys──▶ frontend ──input──▶ workspaces ──▶ process
user ◀─screen─ frontend ◀─output── workspaces ◀── process

user ──action──▶ frontend ──▶ workspaces           start, end processes
                         └──▶ mux ──▶ hub           open, close, arrange, save the view
workspaces ──▶ hub                                  keep the tree

agent ──▶ bridge ──▶ hub                            publish its state and usage

agent, command ──▶ godel ──▶ hub                    publish, subscribe
                         ├─▶ workspaces             start, end, watch processes
                         └─▶ mux                    open, close, arrange tabs
```

1. **Work.** Keys reach the focused process, and mouse reports a process that
   asked for them; a process's output returns to every frontend showing it. The
   mux holds no screen and is never on this path.
2. **Orchestration.** The user and agents ask workspaces for processes; workspaces
   alone decides whether a process exists, runs or ends.
3. **State.** An agent's state is what its bridge last published for it, at
   `<session>/status`; godel never infers it from the screen. A process that shows
   more reads more topics, so godel never changes for new data.
4. **Knowledge.** Processes publish data placed under themselves; any process or pane
   with access subscribes to it.
5. **Coming back.** What runs is what the holders hold; the tree kept in the hub
   adds only the processes no holder holds. So after the machine restarts,
   workspaces shows every process it kept as kept but not running, and none runs
   until the user, or a caller within reach, asks it to. A session run again
   resumes, where it can, the conversation its
   [bridge](../bridge/docs/design.md) kept.

## Governing invariants

1. **Processes outlive godel.** Restarting or upgrading the daemon leaves every
   process running.
2. **A part meets another only through that part's seam**, and only along the
   dependency order.
3. **Nothing is edited in place, and every reader learns of a change in the shape of
   data before it receives data in that shape.**
4. **Access follows the workspaces tree**: a process reads at and below its own
   workspace, writes only what is placed under itself, and acts only within its
   reach. The user reaches everything.
5. **One decision, one place.** Whether a process exists, runs or ends is decided by
   workspaces alone.
6. **Cores are pure.** A part's core makes no effect and reads no fact except
   through its ports; every effect is an adapter's.

| Invariant | Failure it prevents | Guard |
|---|---|---|
| 1 | an upgrade kills every running agent | workspaces tests `process_outlives_the_daemon`, `a_holder_of_another_version_keeps_its_process`; godel test `a_process_and_its_view_outlive_the_daemon` |
| 2 | a change inside one part breaks another | planned: structure check: a core's normal dependencies name no part's crate but the foundation, and an adapter's no part's crate but its own core, the cores of parts below it, the foundation and `wire-rpc-socket` |
| 3 | data rewritten; a reader misreading data in a shape it never checked | hub tests `schema_first`, `nothing_is_edited` |
| 4 | one process corrupting another's data or ending another's process | hub, workspaces and mux tests `access` |
| 5 | two requests starting the same process twice | workspaces test `concurrent_starts_give_one`; frontend test `only_end_ends_a_process` (the mux's share) |
| 6 | a rule that can only be tested with a real socket, store or terminal, and an effect hidden where no test sees it | wire test `wire_core_is_pure` (wire, the foundation every core names), hub test `hub_core_is_pure` (the hub), workspaces test `workspaces_core_is_pure` (workspaces), bridge test `bridge_core_is_pure` (the bridge), mux tests `mux_core_is_pure`, `frontend_logic_has_no_effects` (the mux); each checks that its core's normal dependencies, and everything they pull in, name no runtime, socket, store or terminal crate, and its source names no I/O, clock, thread or process module |

The access rule is a guardrail against mistakes, not a security boundary: every
process runs as the user.

The rules that span parts, each guarded in the part that keeps it:

| rule | guard |
|---|---|
| nothing kept runs again unasked | workspaces test `a_restart_runs_nothing` (workspaces' share, with a fake tree) |
| a part's kept state is current after each operation | workspaces test `the_tree_is_kept_after_each_call` (workspaces' share, with a fake tree); mux test `the_topic_holds_the_view_after_each_call` |
| a bridge calls only as its agent | bridge test `every_call_is_made_as_godel_path` |
| only the user moves focus | frontend tests `only_the_user_moves_focus`, `focus_follows_the_layout` |
| the mux is never on the work path | mux tests `mux_core_is_pure`, `no_mux_call_carries_bytes` |
| only the levels of the tree exist | workspaces test `levels_are_refused_elsewhere` |
| the board marks a session that is gone, and works before any bridge | planned: godel test `the_board_marks_a_gone_session` |
| a process and its view outlive the daemon, while the view's shape is unchanged | godel test `a_process_and_its_view_outlive_the_daemon` |
| a kept process outlives its holder | godel test `a_process_whose_holder_died_comes_back_saved` |

## Open assumptions

- **One process holds every part,** so a fault in one restarts the others and
  drops every frontend's streams, which are made again; only an upgrade makes a
  frontend exit. A part that hangs is not restarted, one that starves the shared
  runtime stalls the others, and a panic while serving one connection ends only
  that connection. Nothing tests the part-stops path, `godel.service` or
  `godel.plist` itself; restarting the service leaves holders running by
  systemd's rules, since their scopes are outside its cgroup, and on macOS since
  launchd kills only the job's process group, which holds no holder
  ([launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)
  `AbandonProcessGroup`; checked by hand on 2026-11-04 with `launchctl
  kickstart -k` and `bootout`), but only a killed daemon is tested.
- **Installing is by hand:** `cargo install --path godel`, then on Linux copy
  `godel.service` to `~/.config/systemd/user/`, `systemctl --user enable --now
  godel`, and `loginctl enable-linger`, without which logging out stops every
  process; on macOS `sed "s|@HOME@|$HOME|g" godel/godel.plist >
  ~/Library/LaunchAgents/godel.plist` and `launchctl bootstrap gui/$(id -u)
  ~/Library/LaunchAgents/godel.plist`, after which the daemon runs while the
  user is logged in, its errors in `~/Library/Logs/godel.log`. The plist
  makes it an interactive job, since launchd throttles the CPU and I/O of a
  job that does not say what it is
  ([launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)
  `ProcessType`); whether the processes godel runs escape that throttling
  too is unverified. Default: accepted.
- **A process's environment is the service's, not the shell's it was started
  from:** `godel.service` and `godel.plist` set `PATH`, and the plist `LANG`,
  since launchd gives an agent almost none; anything else a shell exports, such
  as an API key, is missing unless given to the start.
- **On macOS the build is read from the binary's path,** so a binary replaced
  between a process's start and that read reports the new file's build; Linux
  reads the running file.
- **On macOS a process godel starts may be asked for folder permissions** as
  the `godel` binary, for folders such as `~/Documents` and `~/Desktop`, and
  again after each `cargo install`, since a local build is signed afresh.
  Unverified. Default: work in folders outside them, as `~/Repos`.
- **Between replacing `godel` and restarting the daemon, a start runs the new file
  as a holder of the old daemon,** which works while their holder versions match.
- **A runtime directory's path has a limit** the operating system sets on socket
  paths, 108 bytes on Linux and 104 on macOS: the daemon refuses at start a
  runtime directory in which a holder's socket would not fit
  (godel test `a_long_runtime_dir_is_refused`). The usual `/run/user/<id>`
  and macOS's `~/Library/Caches` are well within it. On macOS the runtime
  directory outlives a restart, which the holders' lock files make safe, and
  the scope files' start times keep a stop from signalling a stranger that
  reused a holder's pid (workspaces test
  `a_restart_that_keeps_the_runtime_dir_runs_nothing`,
  `workspaces-scope-macos` test `stop_spares_a_reused_pid`). Emptying it, as
  a cleaner may empty `~/Library/Caches`, while holders run leaves them
  running out of reach. Default: accepted.
- **Every process of the user must find the same runtime directory.** On
  macOS a shell that exports `XDG_RUNTIME_DIR` sends the command line there,
  while the launchd daemon, which has none, listens in `~/Library/Caches`,
  and the two never meet. Default: leave it unset on macOS, or set the same
  value in `godel.plist`.
- **One daemon at a time rests on the service starting one:** two started at once
  can race for the sockets.
- **Sessions read each other's topics,** since all sit directly under `/`. They can
  neither write to nor control one another.
- **No grouping of sessions exists,** so a dashboard shows one session or everything.
- **A process's screen survives re-attaching end to end**, so a newly opened
  frontend sees its current state: workspaces guards its share
  (`late_attach_sees_current_screen`), and the frontend draws each pane from the
  screen its attach begins with (`mux-frontend-tui` `tests/draw.rs`
  `the_example_tab`), but no test runs a frontend against a real workspaces.
- **A process that clears the path workspaces gave it calls as the user,** and so
  can overwrite or redeclare the state a part keeps, such as `/workspaces`, which
  that part then reads back as it was left.
- **A process has one size,** so frontends showing it at different sizes share it:
  the one that resized it last sets it, and the others cut or pad it.
- **A kept start holds the command's environment,** and so whatever secrets it was
  given, in the hub's store, whose folder only the user can read (guard:
  `only_the_user_reads_the_store`). The store is not encrypted.
- **Only the user reaches the sockets,** whose folder in the runtime directory
  the daemon opens to the user alone, as mode 0700 (guard:
  `only_the_user_reaches_the_sockets`), whatever the directory above it
  allows, as when `XDG_RUNTIME_DIR` names a shared one. Any process of the
  user can call every part.
- **While a call to the hub fails, workspaces keeps every process running but
  cannot keep the tree,** so a start then is kept only once a call succeeds, and a
  machine restart meanwhile loses it.
- **An agent that opens, closes or arranges a tab changes a view under the user's
  eyes.**
- **A change to a holder's own calls strands the holders started before it:** their
  processes keep running, but no daemon of the new version reaches them until
  they end.
- **The footprint is unmeasured.** The idle daemon is expected to use no
  CPU, and each process a holder of a few megabytes. Planned guards: the idle daemon
  add no CPU time over ten seconds, and twenty processes stay within a memory
  budget set once it is measured.

## Deferred

- Unloading code inside a running part without a restart.
- An in-house agent that godel drives with deep control.
- Turning how godel is used into programs and tools worth keeping.
- Bridges for agents other than Claude Code.
- An agent's calls as its tools, rather than from a command line.
- Waking an idle agent when something it waits on changes.
- Frontends other than the terminal, such as a web page or a remote screen.
- Sharing tools across a group of users.
- Each process holding a pass to its own path that the hub can verify, signed
  with a secret `godel` gives the hub and workspaces.
