# godel — design

godel is a place to run many agent sessions and commands at once: it keeps them
alive in a tree of workspaces, stores the data they publish, and shows them in a
multiplexer the user works in. Its first user is its author: CLI-first, running many
agent sessions at once, and until now always falling back to a bare agent CLI
because every alternative added friction.

This document is the system overview. It treats every part as opaque: what it is,
what it depends on, and what flows between parts. What a part holds, and its seam,
is defined in that part's own `docs/design.md`.

## Scope

godel is:

- a tree of workspaces whose processes — agent sessions and commands — stay alive;
- a shared store of the data those processes publish;
- a multiplexer the user works in, which shows processes and acts as the user.

godel is not:

- **an agent.** Agents run as godel's processes; godel never runs a model loop.
- **one OS process.** Each part is a library with its own seam; one runtime, `godel`,
  wires them, and each part runs in its own OS process of that runtime.
- **a reinvention of solved parts.** Terminal emulation, process holding, drawing,
  transport and agent tool protocols come from maintained open-source packages and
  open standards.

## Parts

```
godel = Hub × Workspaces × [Mux] × [Bridge]
```

| Part | Is |
|---|---|
| hub | the shared store of published data |
| workspaces | the workspace tree and the processes in it, kept alive; godel's process topology |
| mux | the user's view and interface: shows processes and acts as the user |
| bridge | the adapter for one agent CLI: how its agent reaches the other parts |

Agents and commands are not parts: they are processes that workspaces runs.

A process belongs in workspaces when it reads or writes the hub:

| process | uses the hub to |
|---|---|
| agent session | publish its state and data, and read what others publish, through its bridge |
| renderer | read a topic and draw it in a pane, such as a queue of work |
| publishing command | publish what it produces, such as test results |

Work that matters only to the agent that runs it, such as a build it checks,
runs under the agent's own harness instead. Nothing enforces this: it is how
godel is used.

### Dependency order

```
runtime    godel ───────▶ every part

layer 1    mux ─────┬──▶ workspaces
                    └──▶ hub
           bridge ──┬──▶ workspaces
                    └──▶ hub

layer 0    workspaces     depends on nothing
           hub            depends on nothing
```

Parts in one layer never depend on each other, so each layer's parts are built
side by side, layer 0 first. The runtime holds no behaviour of its own: it only
starts each part in its role.

## Topologies

### Workspaces

```
root workspace
├─ process
├─ process
└─ workspace
   ├─ process
   ├─ process
   └─ workspace
      └─ process
```

Every process godel runs sits at one place in this tree, and that place is its
identity across all parts; a process's place is also the workspace of the
processes it starts: the data it publishes is placed under it, and what it may
read and act on is scoped by it. The root workspace lives in `~/godel`, never the
user's home, since an agent there would be trusted with everything the user owns.

A place is a `Path`, a list of segments; `/` is the root, with none. A segment is
a non-empty name with no `/` or NUL that is not `.` or `..`; nothing else is a
segment. `parent(p)` is `p` without its last segment, and `parent(/)` is `/`.
Paths compare by whole segments, so `/a/bc` is not below `/a/b`.

### Mux

```
mux (one per screen)            workspaces tree
├─ tab
│  ├─ pane ·················▶  process
│  ├─ pane ·················▶  process
│  └─ float ················▶  process
└─ tab
   └─ pane ·················▶  process

not shown ··················▶  process
```

A pane shows one process; a process is shown in any number of panes, on any number
of screens, or in none. The mux's arrangement is its own and never changes the
workspaces tree.

## Data flow

```
user ──keys──▶ mux ──input──▶ workspaces ──▶ process
user ◀─screen─ mux ◀─output── workspaces ◀── process

user ──command──▶ mux ──▶ workspaces          start, end, attach processes
                      └─▶ hub                 read, publish

agent ──▶ bridge ──▶ workspaces               start, end, watch processes
                 └─▶ hub                      publish its state and data, read

command ─────────▶ hub                        publish, subscribe
```

1. **Work.** Keys reach the focused process; its output returns to every pane
   showing it.
2. **Orchestration.** The user and agents ask workspaces for processes; workspaces
   alone decides whether a process exists, runs or ends.
3. **State.** An agent's state is what its bridge last published for it; godel never
   infers it from the screen.
4. **Knowledge.** Processes publish data placed under themselves; any process or pane
   with access subscribes to it.

## Governing invariants

1. **Processes outlive godel.** Restarting or upgrading any part leaves every process
   running.
2. **A part meets another only through that part's seam**, and only along the
   dependency order.
3. **Nothing is edited in place, and every reader learns of a change in the shape of
   data before it receives data in that shape.**
4. **Access follows the workspaces tree**: a process reads at and below its own
   workspace, writes only what is placed under itself, and acts only within its
   reach. The user reaches everything.
5. **One decision, one place.** Whether a process exists, runs or ends is decided by
   workspaces alone.

| Invariant | Failure it prevents | Guard |
|---|---|---|
| 1 | an upgrade kills every running agent | workspaces tests `process_outlives_the_server`, `an_unreadable_holder_keeps_its_process`; planned: a process keeps running and stays attachable after every godel part restarts |
| 2 | a change inside one part breaks another | planned: structure check: a part's manifest names only the parts below it |
| 3 | data rewritten; a reader misreading data in a shape it never checked | hub tests `schema_first`, `nothing_is_edited` |
| 4 | one process corrupting another's data or ending another's process | hub and workspaces tests `access` |
| 5 | two requests starting the same process twice | workspaces test `concurrent_starts_give_one` |

The access rule is a guardrail against mistakes, not a security boundary: every
process runs as the user.

## Open assumptions

- **Only the hub's and workspaces' seams are coded**; each other seam is
  defined in its part's design before code.
- **A process's screen survives re-attaching**, so a newly opened mux sees its
  current state. Workspaces guards its share (`late_attach_sees_current_screen`);
  the mux's is not yet verified.

## Deferred

- Unloading code inside a running part without a restart.
- An in-house agent that godel drives with deep control.
- Turning how godel is used into processes and tools worth keeping.
- Bridges for agents other than Claude Code.
- Sharing tools across a group of users.
- Each process holding a pass to its own path that the hub can verify, signed
  with a secret `godel` gives the hub and workspaces, so neither calls the
  other.
