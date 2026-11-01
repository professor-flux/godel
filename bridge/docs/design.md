# bridge — design

The bridge connects one agent CLI, Claude Code, to godel. It records a session's
state in the hub as the session runs, and it teaches the agent to publish what
only the agent knows: its reports, its tasks and its memories. So the hub holds
what the user needs to come back to a session after a break
([system design](../../docs/design.md)).

The bridge holds nothing. It runs once for each moment the agent's harness
reports, reads and writes the hub, and exits. It decides nothing about a process:
that is workspaces' alone. It never reads the screen. It uses only the hub, over
wire. Its core is a pure `step`; `bridge-topics-hub` fills its `Topics` port, and `godel`
drives it.

```
frontend ── start ──▶ workspaces ──▶ godel bridge claude
                                        └─ exec ─▶ claude, with hooks and status line

claude ── a moment ──▶ godel bridge hook ── status, turn ──▶ hub
       ── a message ─▶ godel bridge line ── usage ─────────▶ hub
       ── its calls ─▶ godel hub <call> ── report, tasks, facts, memory ─▶ hub
```

## 1. Contract

### Commands

```
godel bridge claude [arg…]   exec claude with the session's settings, passing arg… on
godel bridge hook            read one moment from stdin; print what the agent is told
godel bridge line            read the status line's input from stdin; print the line
```

`claude` is the command a new session runs, so a kept session starts the same
way again, with the settings of the build that starts it. `hook` and `line` are
what those settings name. Where `GODEL_PATH` is not set, `hook` and `line` do
nothing, and `claude` execs the agent unchanged. A `claude` that cannot be run
exits 127, as any command workspaces cannot run does.

### A session's topics

Every topic sits under the session's own path, so the hub's access rule lets
only that session and the user write it. A state topic holds the current value; a series
holds a log.

| topic | kind | written by | holds |
|---|---|---|---|
| `<session>/status` | state | bridge | `Status` |
| `<session>/turn` | state | bridge | nothing; its entry's time is when the current turn began |
| `<session>/usage` | state | bridge | `Usage` |
| `<session>/report` | series | agent | `Report` |
| `<session>/tasks` | state | agent | `Tasks`, the whole current list |
| `<session>/facts/<name>` | state | agent | any shape the agent declares |
| `<session>/memory/<name>` | state | agent | `Memory` |

```
Status = Idle | Working { worked } | Waiting { waiting_on, worked }
       | Done { report : Mark } | Failed | Ended
Mark   = Ok | Missing
Usage  { cost_usd : Number?, context_pct : Number?,
         limit_5h : Number?, limit_week : Number? }
Report { summary : Text, produced : Text, checks : Text, needs_you : Text }
Tasks  { tasks : [Task] }
Task   { title : Text, state : Todo | Doing | Blocked | Done }
Memory = Kept { title : Text, text : Text } | Deleted
```

| term | definition |
|---|---|
| `worked` | whether a tool ran in this turn |
| `Mark` | `Missing` when a tool ran in the turn and no report's `Seq` follows `turn`'s |
| `needs_you` | what is the user's to do, or empty |
| `Usage` | what the harness's [status line](https://code.claude.com/docs/en/statusline.md) gives; a limit is absent until the first reply, and on plans that do not report it |

### Moments

| harness event ([hooks](https://code.claude.com/docs/en/hooks.md)) | the bridge |
|---|---|
| `SessionStart` | declares its topics, publishes `Idle`, and tells the agent its rules, tasks, last report and memories; after compaction, which can fall mid-turn, it only tells |
| `UserPromptSubmit` | publishes `turn`, then `Working` |
| `PermissionRequest` | publishes `Waiting` |
| `PostToolUse`, `PostToolUseFailure` | publishes `Working { worked : true }` |
| `Stop` | publishes `Done`, with the `Mark` |
| `StopFailure` | publishes `Failed` |
| `SessionEnd` | publishes `Ended` |

`SessionStart` also fires on resume, clear, fork and after compaction, so the agent
is told again each time. Only the session's own moments count: a moment that
carries a subagent's `agent_id` is ignored, so background work never moves `status`.
`UserPromptSubmit` declares the topics too, since a declare of the same shape
changes nothing, so a lost `SessionStart` does not leave them undeclared.

### What the agent is told

The agent's rules are text the bridge prints at `SessionStart`:

- publish a report before ending a turn of real work;
- keep `tasks` current;
- when the user asks for the same thing twice, make it a fact and keep it
  current;
- publish what lasts as a memory, one topic each, declaring it first; publish
  `Deleted` over what is stale or repeated;
- never store a secret.

The text gives the exact `godel hub` calls and shapes, with the session's path
filled in, so the agent declares each topic it names.

## 2. Guarantees

| property | failure it prevents | guard |
|---|---|---|
| **The bridge calls only as its agent** | one session writing as another | `HubTopics` is made only from a `Session`, read from `GODEL_PATH`; `every_call_is_made_as_godel_path`, `moments_reach_the_real_hub` |
| **Outside godel the bridge does nothing** | plain `claude` publishing as the user | `no_godel_path_publishes_nothing` |
| **A moment never stops the agent** | a hub that is down, a failed call or a failed start holding up or breaking the session | `a_failed_call_still_exits_zero`, `a_moment_never_exits_2` |
| **A status is what the moment says** | a state worked out from the screen | `every_moment_gives_its_status` |
| **A report is judged against the turn** | a report looking old because a later tool moved `status`'s time | `a_report_after_a_tool_is_ok` |
| **A turn with no tool owes no report** | a chat reply marked `Missing` | `a_turn_without_a_tool_owes_nothing` |
| **Compaction leaves the turn alone** | a mid-turn compaction reading as `Idle`, and losing `worked` | `compaction_only_tells` |
| **A subagent moves nothing** | background work turning `Done` back into `Working` | `a_subagents_moment_is_ignored` |
| **A hung hub ends the moment** | a stuck call holding up the agent | `a_hung_hub_ends_the_moment`; each hook has a short `timeout`, and each moment one deadline for all its calls |
| **A prompt declares the topics** | a lost `SessionStart` leaving every publish refused | `a_prompt_declares_the_topics` |
| **A status or memory of unknown shape reads as none** | an upgrade's old value breaking a moment | `an_unknown_value_reads_as_none` |
| **`claude` runs the agent** | a session that does not start, or starts changed outside godel | `claude_execs_the_agent`, `a_missing_claude_exits_127` |
| **Settings name every moment** | a moment the table lists never reaching the bridge | `settings_name_every_moment` |
| **Built-in memory is off** | two sources of memory | `claude_runs_without_auto_memory` |
| **What is told fits** | the rules lost to the harness's limit | `the_rules_always_fit` |
| **The core is pure** | a rule that cannot be tested without a hub or a harness | `bridge_core_is_pure` |
| **A deleted memory is never told** | stale text returning to the agent | `a_deleted_memory_stays_out` |

## 3. Behaviour

**The agent's built-in memory is off.** `godel bridge claude` sets
`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` ([memory](https://code.claude.com/docs/en/memory.md)),
so a session's memories have one source. Everything else about the agent stays
the user's: `--settings` adds the bridge's hooks to the project's and the user's.

**What is told fits the harness's limit.** A hook's text past 10,000 characters is
moved to a file, with a short preview in its place. The rules come first, then
the tasks and last report, then all memories if they fit. Otherwise each
memory's topic and title follow, as many as fit, and the agent reads the rest
with `godel hub latest` or `subscribe`.

**The stock shapes stay fixed.** A new declare replaces a shape, so the bridge's
next declare would undo any the agent changed. What the agent grows are the separate `facts`
topics.

**Delete is a publish.** A state keeps only its latest value, so `Deleted` erases
a memory's text. Only its name stays, and it is never told.

**The bridge observes; it does not enforce.** A `Missing` report is marked, and
the agent is not sent back. That costs no tokens: `Stop` compares two `Seq`s the
hub holds, and no model runs.

**An upgrade reaches a session's topics at its next message, and its settings at
its next start.** A hook runs the new `godel`, so
until the daemon restarts its calls find no daemon of that build and do nothing.
After it, the session's topics keep their declared shapes until `UserPromptSubmit`
declares the new ones, and an agent told the old rules gets `Mismatch` until it
is told again. The bridge treats a status or memory it does not know as none,
and tells the agent its tasks and last report as they stand.

## 4. Open assumptions

- **A key press that interrupts a turn sends no moment,** so `status` stays
  `Working` until the next message corrects it.
- **`Waiting` can outlast the approval.** An approved tool reads `Waiting` until it
  ends, and a refused one until the next moment.
- **Only tool permissions read as `Waiting`.** A question the agent asks in plain
  text reads as `Done`, and its report's `needs_you` carries it.
- **A moment lost to a stopped daemon or an upgrade is gone.** The next one corrects
  the state `status` shows, but a lost `worked` or `turn` can leave a missing report
  marked `Ok`.
- **A session started with `--agent` may read as a subagent,** so its moments
  could be ignored; godel does not start one so.
- **A subagent's permission prompt does not read `Waiting`,** since its moments are
  ignored.
- **A connection lost during a moment stays lost for that moment,** so its other
  calls on that connection fail, with the same effect as a lost moment. Reading the
  memories opens its own connection, so they can still be told. No test drops a
  connection partway through a moment.
- **A connection that fails while opening is tried again by the next call,** so a
  read can fail and a later one succeed. A `Stop` can then miss `worked` and mark a
  missing report `Ok`, which no later moment corrects, and a `Waiting` can lose
  `worked`.
- **`line` outside godel has no test of its own;** it makes the same `GODEL_PATH`
  check as `hook`, which `no_godel_path_publishes_nothing` pins.
- **A lost `SessionStart` leaves the agent untold** until the next `SessionStart`;
  its topics are declared at the next message all the same.
- **A refused permission can read `Waiting`,** since `PermissionRequest` also fires
  for a call denied without asking; the next moment corrects it.
- **Moments can arrive out of order** when tools run in parallel, so `status` shows
  the last written, and a `Waiting` can lose `worked`, so that turn reads as owing
  no report; the last moment of a turn is `Stop`.
- **A session runs the `godel` on its `PATH`,** so a daemon run from elsewhere can
  be another build, and its moments then publish nothing.
- **Any tool counts as work,** so a turn that only runs `ls` owes a report.
- **A plain process at `<session>/memory` could write under that path,** as anything
  in a session's reach could.
- **A session that crashes publishes nothing,** so `status` goes stale, and only
  the tree shows it stopped.
- **A reopened session is a new conversation.** Its kept command does not resume
  the old one, so the agent has only what the hub tells it.
- **A reused session name inherits the old topics,** since a topic is never
  removed.
- **Nothing draws a session's topics yet,** so they read through `godel hub latest`.
- **A folder the harness does not trust, or `disableAllHooks`, silences the bridge.**
- **A status line the user set is replaced** inside a session.
- **The agent reporting, and noticing a repeated question, rest on its following
  what it is told.** Only a missing report after tool use is marked.
- **The kept memories are the session's.** A new session starts without another's.
- **`StopFailure` has not been seen firing;** the rest of the moments, the
  session's path reaching hooks and the agent's commands, `--settings` keeping a
  project's hooks, usage with both limits, and memories told and deleted across a
  restart were seen with real Claude Code, started by the frontend's keys.
- **The hub's store is not encrypted,** so a secret an agent publishes would sit
  in it; the rule against that is only text.

## 5. Deferred

- Sending the agent back once when it skips a report, if `Missing` shows too many
  gaps.
- Memories at project level, once workspaces has projects.
- The agent's calls as tools, through wire's `Describe`. Agents use
  `godel <part> <call>` until then.
- The board, and a key on it that deletes a memory.
