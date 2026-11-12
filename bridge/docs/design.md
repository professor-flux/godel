# bridge — design

The bridge connects an agent CLI, Claude Code, [pi](#pi), opencode or
[Codex](#codex), to godel. It records a session's
state in the hub as the session runs, and it teaches the agent to publish what
only the agent knows: its reports, its tasks and its memories. So the hub holds
what the user needs to come back to a session after a break
([system design](../../docs/design.md)). It also names the session in the agent
after its label in workspaces, so the agent's own lists show what godel shows.
And it writes the guide, the one page `godel guide` prints for any agent in a
session, whatever its CLI.

The bridge holds nothing. It runs once for each moment the agent's harness
reports, reads and writes the hub, and exits; and once for each `godel guide`,
which reads workspaces and the hub and writes nothing. It decides nothing about
a process: that is workspaces' alone. It never reads the screen. It uses the
hub, and reads workspaces only for where the session is placed, both over
wire. Its core is a pure `step`; `bridge-topics-hub` fills its `Topics` port,
`bridge-names-workspaces` its `Names` port, and `godel` drives it.

```
frontend ── start ──▶ workspaces ──▶ godel bridge <agent> ◀── conversation ──▶ hub
                                        └─ exec ─▶ claude, with hooks and status line,
                                                   or pi, with its extension,
                                                   resuming the session's conversation

claude ── a moment ──▶ godel bridge hook ── status, turn, conversation ──▶ hub
       ◀── a title ───────────┴──────────── the session's label ◀── workspaces
       ── a message ─▶ godel bridge line ── usage ─────────▶ hub
       ── its calls ─▶ godel hub <call> ── report, tasks, facts, memory ─▶ hub
agent  ── godel guide ◀── its place ◀── workspaces; its siblings' status ◀── hub
```

opencode's TUI runs the same hook and line as its own plugin's calls:

```
opencode ── a plugin event ──▶ godel bridge hook ── status, turn, conversation ──▶ hub
        ◀── told, title ─────────┴─────────── the session's label ◀── workspaces
        ── a turn ends ──────▶ godel bridge line ── usage ─────────▶ hub
```

## 1. Contract

### Commands

```
godel bridge claude [arg…]   exec claude with the session's settings, resuming its
                             conversation, passing arg… on
godel bridge codex [arg…]    exec codex with the session's hooks; see Codex
godel bridge opencode [arg…] exec opencode with the session's TUI plugin and its
                             conversation, passing arg… on
godel bridge hook [codex]    read one moment from stdin; print what the agent is told,
                             and the title it takes
godel bridge line [codex]    read the harness's usage from stdin; print the line
godel bridge pi [arg…]       exec pi with the session's extension; see pi
godel guide                  print the guide's page for the session GODEL_PATH names
```

A new session runs `godel bridge <agent>`, its agent `claude`, `pi`, `opencode` or `codex`,
so a kept session starts the same way again, with what the build that starts it
gives the agent: claude's settings, pi's extension, opencode's plugin or Codex's hooks, as their
sections below say. Inside a session
`claude` resumes the conversation `<session>/conversation` keeps,
with `--resume <id>`
([CLI reference](https://code.claude.com/docs/en/cli-reference.md)), while that
conversation's transcript is a plain file holding a message among its first
1,000 records and 16 MiB. It first marks the conversation `resuming`, and the resumed
session's start keeps it again, so a resume the agent refuses before its start
is not tried a second time; where the hub does not take the mark, the next
start tries it again. It adds no `--resume` where none is
kept, where the kept one reads as none or is still marked `resuming`, where the
transcript is gone, is no plain file or holds no message, or where the hub does not answer, so the
agent starts a new conversation; nor where arg… name one themselves with
`--resume`, `-r`, `--continue`, `-c`, `--session-id`, `--from-pr`, `--teleport`
or `--cloud`, so the agent runs that one. `hook` and `line` are
what claude's settings name, each with the session's path set in its own command:

```
GODEL_PATH=<session> <godel> bridge hook
GODEL_PATH=<session> <godel> bridge line
```

The path and the program are each quoted as one word for `sh -c`, which runs a
hook's command given with no `args` or `shell` on macOS and Linux
([hooks](https://code.claude.com/docs/en/hooks.md)). So a hook acts as its
session wherever the settings go, even in a background job the agent moves the
conversation to, which runs in the environment of the user's terminal. A
`GODEL_PATH` that environment holds does not override the command's own. Where
`GODEL_PATH` is not set, `hook` and `line` do nothing, and `claude` execs the
agent unchanged. A `claude` that cannot be run exits 127, as any command
workspaces cannot run does.

### A session's topics

Every topic sits under the session's own path, so the hub's access rule lets
only that session and the user write it. A state topic holds the current value; a series
holds a log.

| topic | kind | written by | holds |
|---|---|---|---|
| `<session>/status` | state | bridge | `Status` |
| `<session>/turn` | state | bridge | nothing; its entry's time is when the current turn began |
| `<session>/usage` | state | bridge | `Usage` |
| `<session>/conversation` | state | bridge | `Conversation`, the one the session last ran |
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
Conversation = Claude { id : Text, transcript : Text, resuming : Bool }
             | Opencode { session : Text }
```

| term | definition |
|---|---|
| `worked` | whether a tool ran in this turn |
| `id` | Claude Code's, pi's or Codex's `session_id`, a UUID, or opencode's `session`, `ses_` and 24 alphanumerics: anything else reads as none |
| `transcript` | the harness's `transcript_path`, the file the conversation is kept in: pi's session file, or Codex's rollout |
| `resuming` | whether `claude`, `pi` or `codex` began a resume of it that has not started; absent reads as `false` |
| a message | a transcript record whose `type` is `user` or `assistant` |
| `Mark` | `Missing` when a tool ran in the turn and no report's `Seq` follows `turn`'s |
| `needs_you` | what is the user's to do, or empty |
| `Usage` | what the harness gives: Claude Code's [status line](https://code.claude.com/docs/en/statusline.md), pi's or opencode's cost and context share, or what Codex's rollout records; a limit is absent until known, and where the harness does not report it |

### Claude Code's moments

| harness event ([hooks](https://code.claude.com/docs/en/hooks.md)) | the bridge |
|---|---|
| `SessionStart` | declares its topics, keeps the conversation, publishes `Idle`, tells the agent who it is, its rules, tasks, last report and memories, and sets its title; after compaction, which can fall mid-turn, it only tells |
| `UserPromptSubmit` | keeps the conversation, publishes `turn`, then `Working`, and sets the title where it changed |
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

### opencode's moments

opencode is bridged by a TUI plugin, not by hook settings. `godel bridge opencode`
writes the plugin under godel's runtime directory, named after a hash of its text,
and execs `opencode --standalone --session <id>`, with
`OPENCODE_CLI_CONFIG_CONTENT` naming the plugin and `GODEL_OPENCODE_SESSION` the
session it owns. A private server is the session's, since the user's shared one is
theirs and its port may be taken by a session of their own.

| opencode event | the plugin forwards |
|---|---|
| plugin setup | `session_started` |
| `session.inbox.enqueued` of a user's message | `prompt` |
| `permission.asked` | `permission_asked`, with `tool` as `title`, `type` or `a tool` |
| `session.tool.success`, `.failed` | `tool_end` |
| `session.execution.succeeded` | `turn_end` |
| `session.execution.failed`, `.interrupted`, `session.error` | `turn_failed` |
| `session.compaction.ended` | `compacted` |
| plugin cleanup, `session.deleted` | `session_end` |

Each event carries the session's id and a `parent`, null for the session's own. The
plugin forwards and carries no rule: the bridge maps the names, refuses an event of
another session or a child's, and decides what to publish, so every rule is a pure
Rust function. A call that has not ended in 5 s is killed, so a stuck hook never
holds up opencode.

The plugin applies the hook's answer: `told` goes as one synthetic message once the
session exists, and `title` is set on the session. opencode titles a session itself
after its first turn, so the plugin re-asserts the label's title at each rename.

Usage is published at each turn end: cost from `session.usage.updated`, and the
context share from the last step's tokens over the model's context limit. It
reports no plan limits, so those stay absent. Drawing the line in opencode's footer
is deferred.

`Conversation { session }` is kept at a start and a prompt. A reopen passes the
kept id to `--session`, which continues it or creates it. An argument that names a
conversation (`--session`, `-s`, `--continue`, `-c`, `--fork`) wins, and the bridge
owns no id for that run: it loads no plugin, so it is not told, not titled and not
recorded, and it leaves the kept conversation alone.

### The session's name

The agent shows the session's name in `/resume` and in the terminal's title
([CLI reference](https://code.claude.com/docs/en/cli-reference.md), `--name`), and
on its prompt bar, as `/rename` does ([hooks](https://code.claude.com/docs/en/hooks.md),
`sessionTitle`). The bridge sets it from the session's label:

```
title = <project's label>/<session's label>
      | <session's label>          for a session at the old level, under /
```

At `SessionStart` and at `UserPromptSubmit`, the bridge reads the session's
label and its project's with a `watch` of the session's parent, as the session,
up to `Live`. After compaction the name only goes into what the agent is told,
and sets no title. Where the title differs from the hook
input's `session_title`, which both events carry when the agent has a title, or
that is absent, the hook prints one JSON object whose `hookSpecificOutput` carries
`sessionTitle`, and what the agent is told as `additionalContext`
([hooks](https://code.claude.com/docs/en/hooks.md)). Where it is the same, or
workspaces does not list the session or does not answer, the hook prints what the
agent is told as plain text. So a rename in workspaces reaches the agent at its
next message. The harness takes a `SessionStart` title from a start, resume or
fork, not from a clear, so a cleared conversation takes it at its next message.
The label is the name: a `/rename` inside the agent lasts until the next message.
The workspaces read has its own deadline, beside the hub's, so a moment waits
for the slower of the two, not for both in turn.

### What the agent is told

What the agent learns comes in three layers, and no instruction is in two of
them:

| layer | when | holds |
|---|---|---|
| the start text | printed at `SessionStart`, so in the agent's context all session | who it is, its rules, and where to learn the rest |
| `godel guide` | when the agent runs it, read live | where it is, who is nearby, what it may do, what to publish and how |
| `--help` on each call | when the agent asks | every call's full detail |

The start text is five lines, then the tasks, last report and memories, as
data, printed as a hook's context for Claude Code and sent as one synthetic message
for opencode:

```
You run in godel as <project>/<label> (<session>).   or <session> alone, unnamed
After a turn of real work, before you end it, publish a report.
Keep your task list current, and publish it whole each time.
Never publish a secret.
Run `godel guide` before you use the hub: …
```

Its rules show no `godel hub` call; the guide holds those. Only a list of
memories cut short to fit says how to read one, with `godel hub latest`. The
name is read as for the title, so a session workspaces does not name is told
its path alone.

### pi

pi ([`@earendil-works/pi-coding-agent`](https://pi.dev/docs/latest)) runs
through the same bridge: the same topics, moments, start text, title and guide.
What differs is how it reaches the bridge. pi has no hook commands; it runs
TypeScript or JavaScript extensions in its own process, each event's handlers
awaited in turn ([extensions](https://pi.dev/docs/latest/extensions)). So
`godel bridge pi` writes one extension and loads it for that run only:

```
godel bridge pi [arg…]   exec pi -e <runtime dir>/godel/pi-<hash>.js
                         [--session <file>] arg…, inside a session; pi unchanged outside one
```

The file is the bridge core's text with the program's path in it, named by a
hash of that text and written whole before it is renamed into place, so two
starts at once, or two builds, never read half a file. `-e` loads in a folder
pi does not trust and beside `--no-extensions`, and nothing of the user's pi
settings changes. Its only import is `node:child_process`.

The extension runs `godel bridge hook` for each event below, with the
session's path set in the command's own environment, one JSON object on stdin
and a deadline of 5 seconds, after which it is killed. The calls run one at a
time, in the order of the events. A handler awaits its call only where pi must
take its answer (a start, a compaction, a prompt), where pi is idle (the end of
a run) or where pi may exit after it (`session_shutdown`), and then for at most
the deadline, however many calls are queued before its own; an answer later
than that is dropped. The rest return at once, so a tool never waits on the
hub.

| pi event | sent as `event` | the bridge's moment |
|---|---|---|
| `session_start`, any `reason` | `session_start` | `Started` |
| `session_compact` | `session_compact` | `Compacted` |
| `before_agent_start` with `messageType` `user` | `before_agent_start` | `Prompted` |
| `ui_prompt_start` | `ui_prompt_start`, with its `title` or `kind` | `Asked`, on that title |
| `tool_execution_end` | `tool_execution_end` | `Ran` |
| `agent_settled` | `agent_settled`, `failed` where the last `turn_end` had `outcome` `error` | `Stopped`, or `Stumbled` where `failed` |
| `session_shutdown` with `reason` `quit` | `session_shutdown` | `Ended` |

```
PiMoment { agent : "pi", event : Text, reason : Text?, failed : Bool?,
           title : Text?, kind : Text?, session_id : Text?,
           session_file : Text?, session_title : Text? }
```

`agent_settled` is pi's last word on a run: `agent_end` can be followed by a
retry, a compaction or a queued message ([extensions](https://pi.dev/docs/latest/extensions)).
A `session_shutdown` for any other reason, a new, resumed or forked session or a
reload, is followed by that session's `session_start`, so it ends nothing.

What the hook prints for pi is one JSON object, or nothing:

```
PiAnswer { told : Text?, title : Text? }
```

The extension gives `told` to the model with `pi.sendMessage`, as a custom
message that is not displayed: pi keeps it in the session and sends it with
the next model call, so it is in the context after a resume, and is sent again
after a compaction. `title` goes to `pi.setSessionName`, and the input's
`session_title` is `pi.getSessionName()`, so the title is set only where it
changed, as for Claude Code. The conversation is pi's
`sessionManager.getSessionId()` and `getSessionFile()`, kept at a start and a
prompt; its id is a UUID, as pi draws one, and its file an absolute path, and
anything else reads as none.

`godel bridge pi` resumes the kept conversation by its file, with
`--session <file>`, so pi opens exactly the session checked, never another
folder's of the same id, while
its session file is a plain file holding a message among its first 1,000
records and 16 MiB. A pi message is a record whose `type` is `message` and
whose `message.role` is `user` or `assistant`. It adds no `--session` where
arg… name one with `--session`, `--session-id`, `--continue`, `-c`,
`--resume`, `-r`, `--fork` or `--no-session`. The resume is marked as for
Claude Code, so one pi refuses is not tried again.

The status line is the extension's footer: after each of pi's replies and at
a start, it runs `godel bridge line` with

```
PiUsage { agent : "pi", cost_usd : Number?, context_pct : Number? }
```

the cost summed over the session's replies, the one that just ended
included, which pi keeps only once its handlers have run, and the context from
`ctx.getContextUsage()`, and shows what it prints with `ctx.ui.setStatus`. pi
reports no plan limits, so `limit_5h` and `limit_week` stay absent.

pi has no permission prompts: a tool runs as soon as the model calls it
([security](https://pi.dev/docs/latest/security)). A dialog an extension opens
is the only wait for the user, and it reads `Waiting`.

### Codex

Codex ([CLI](https://developers.openai.com/codex/cli)) has hooks of Claude Code's
shape: the same event names, `session_id`, `transcript_path`, `source` and
`tool_name` ([hooks](https://developers.openai.com/codex/hooks)). So it runs
through the same moments, read by `codex::moment`, which adds `Interrupt`.
What differs is how the hooks reach it, its title and its usage.

```
godel bridge codex [arg…]   exec codex -c hooks.<Event>=[…] … [resume <id>] arg…,
                            inside a session; codex unchanged outside one
```

| Codex event | the bridge |
|---|---|
| `SessionStart` | `Started`, or `Compacted` where `source` is `compact` |
| `UserPromptSubmit` | `Prompted` |
| `PermissionRequest` | `Asked { tool }` |
| `PostToolUse` | `Ran` |
| `Stop` | `Stopped`, and `godel bridge line codex` |
| `Interrupt` | `Stopped`: the user ended the turn; and `godel bridge line codex` |
| `SessionEnd` | `Ended` |

The hooks are `-c` overrides for that run alone, so nothing is written into the
user's `~/.codex`. Codex runs a hook that is not managed only once the user
trusts it in `/hooks`, and keys that trust to the hook's text and place. So
each command is the same in every session, `<godel> bridge hook codex`, the
program quoted where it needs it: it carries no `GODEL_PATH`, which the hook reads from the environment Codex passes
on, and the user trusts the hooks once, at the first Codex session, for every
later one until godel's path or the hooks change. Until then Codex runs and
godel hears nothing from it. Each hook's `timeout` is 3 s, the most Codex allows
a session's end and an interrupt, so it warns of no clamp. Codex runs a hook
through the user's login shell, `$SHELL -lc`, so the profile's time counts
against it, and a profile that prints breaks a `Stop` hook's output.

The hook prints what the agent is told as plain text, which Codex adds to the
model's context at a start and a compaction. Codex takes no title from a hook, so
the session is not titled in Codex; its label shows in godel.

Codex has no status line command. At each `Stop` and `Interrupt` the line reads the last
`token_count` record in the last MiB of the rollout `transcript_path` names:
the context share as the last request's tokens over the model's context window,
and the plan limits by their window, 300 minutes for `limit_5h` and 10,080 for
`limit_week`. The share is the raw one; Codex's own footer leaves out a
baseline of 12,000 tokens, so the two differ a little. It reports no cost, so
`cost_usd` stays absent. A tail with no `token_count` publishes nothing, so a
known usage stays. It prints nothing, as Codex reads a `Stop` hook's output.

Codex runs the agent's commands in its sandbox, which on macOS refuses a
connection to a unix socket outside its allowlist: a probe of
`codex sandbox -- godel hub latest …` was refused, and passed with godel's
runtime directory allowed. So inside Codex the agent's `godel guide` and its
publishes run only once the user approves them out of the sandbox, as Codex
asks for any such command; the bridge leaves the user's sandbox as it is.

`Conversation { id, transcript }` is kept as for Claude Code, a message being a
`response_item` of type `message` whose role is `user` or `assistant`. A reopen
puts `resume <id>` before arg…, marked `resuming` first. Where arg… begin with
a word, a subcommand such as `resume`, `fork` or `exec`, or a prompt, they run
as given and no resume is added.

### The guide

`godel guide` prints one page of at most 40 lines for the session `GODEL_PATH`
names, read as that session each time it runs:

- where it is: its project's label and path, its own label and path, its folder;
- who is nearby: the other sessions in its parent, each with its label, path and
  what it is doing, and the call that reads one's last report;
- what it may do: read at or below its parent, change only below itself, and
  in a project, start, run, rename or end its project's plain processes;
- what to publish, `report`, `tasks`, `memory` and `facts`, each with when to use
  it and the exact `godel hub` calls, so the agent declares each topic it
  names. Each call is a line of its own with nothing after it, and carries the
  session's path, quoted for a shell where it needs it.
- where to find more: `godel hub --help`, `godel workspaces --help`.

What the agent fills in is a bare word, `NAME` or `SESSION_PATH`, as is the
start text's `TOPIC`, and the values are left as `...`, so a call pasted
unfilled holds no shell redirect.

It reads the same `watch` of the parent as the title, then, from the hub, the
`status` of each sibling it lists that runs. It lists at most 8 siblings,
running ones first, then by label, and counts the rest, with how many of them
run:

```
doing = stopped                          its process does not run
      | running                          it runs, and the hub holds no status
      | idle | working | waiting for the user | done | done, with no report
      | failed | ended                   its Status
```

A part that does not answer is left out: without workspaces the page shows
the path and no labels or siblings, and without the hub each running sibling
reads `running`. Outside a session, where `GODEL_PATH` is unset or `/`, it says
it is meant to run inside one and exits 1; a `GODEL_PATH` that is no path exits
64. The page names no agent CLI, so it serves any agent that runs in a session;
what is Claude Code's alone, the hooks and the status line, stays in
`godel bridge`. Its text is the bridge core's, since it teaches the bridge's
own topics and reads both parts below it, and the runtime holds no part's
rules.

## 2. Guarantees

| property | failure it prevents | guard |
|---|---|---|
| **The bridge calls only as its agent** | one session writing as another | `HubTopics` is made only from a `Session`, read from `GODEL_PATH`; `every_call_is_made_as_godel_path`, `moments_reach_the_real_hub` |
| **A hook acts as its session wherever its settings go** | a session moved to a background job publishing nothing and taking no title, or calling as a session its environment names | `a_backgrounded_session_still_acts_as_itself`, `a_backgrounded_session_is_still_named`, `a_hook_calls_as_the_session_its_settings_name`, `the_settings_carry_the_session_as_one_word` |
| **Outside godel the bridge does nothing** | plain `claude` publishing as the user | `no_godel_path_publishes_nothing` |
| **A moment never stops the agent** | a hub that is down, a failed call or a failed start holding up or breaking the session | `a_failed_call_still_exits_zero`, `a_moment_never_exits_2` |
| **A status is what the moment says** | a state worked out from the screen | `every_moment_gives_its_status` |
| **A report is judged against the turn** | a report looking old because a later tool moved `status`'s time | `a_report_after_a_tool_is_ok` |
| **A turn with no tool owes no report** | a chat reply marked `Missing` | `a_turn_without_a_tool_owes_nothing` |
| **Compaction leaves the turn alone** | a mid-turn compaction reading as `Idle`, and losing `worked` | `compaction_only_tells` |
| **A subagent moves nothing** | background work turning `Done` back into `Working`, or replacing the session's conversation | `a_subagents_moment_is_ignored`, `a_subagents_conversation_is_not_the_sessions` |
| **A hung hub ends the moment** | a stuck call holding up the agent | `a_hung_hub_ends_the_moment`; each hook has a short `timeout`, and each moment one deadline for all its calls |
| **A prompt declares the topics** | a lost `SessionStart` leaving every publish refused | `a_prompt_declares_the_topics` |
| **A status, memory or conversation of unknown shape reads as none** | an upgrade's old value breaking a moment or a start | `an_unknown_value_reads_as_none`, `a_held_conversation_reads_back` |
| **A reopened session resumes its conversation** | a session coming back with only its report, and none of its history | `a_reopened_session_resumes_its_conversation`, `a_start_and_a_prompt_keep_the_conversation`, `only_a_start_and_a_prompt_keep_it`, `a_kept_conversation_is_resumed` |
| **A conversation that cannot be resumed starts fresh** | a session that never starts again because its transcript is gone, holds no message, or is refused by the agent | `a_lost_transcript_starts_fresh`, `a_transcript_with_no_message_starts_fresh`, `a_resume_that_never_started_is_not_tried_again`, `a_begun_resume_is_not_tried_again`, `a_new_session_starts_fresh`, and `claude_execs_the_agent` with no hub |
| **A resume that starts is kept again** | one refusal-proofing mark leaving every later reopen fresh | `a_resume_that_never_started_is_not_tried_again`, `keeping_a_conversation_ends_its_resume` |
| **A pipe or device named as the transcript cannot hold up a start** | a value in the session's reach hanging every reopen | `a_transcript_that_is_no_file_starts_fresh_at_once` |
| **A refused declare leaves the others** | a topic the session fixed to another kind leaving the conversation, or another topic, undeclared | `a_refused_declare_leaves_the_others` |
| **A kept id is only an id** | a value in a session's reach read as a flag, a name or a search | `an_id_that_is_no_id_is_refused` |
| **A conversation the arguments name wins** | a `--continue` or `--session-id` overridden by the kept one | `a_conversation_the_args_name_wins` |
| **The conversation never holds up the status** | a refused conversation publish leaving `status` unmoved | `a_conversation_is_kept_after_the_status` |
| **`claude` runs the agent** | a session that does not start, or starts changed outside godel | `claude_execs_the_agent`, `a_missing_claude_exits_127` |
| **Settings name every moment** | a moment the table lists never reaching the bridge | `settings_name_every_moment` |
| **Built-in memory is off in the agent `claude` starts** | two sources of memory | `claude_runs_without_auto_memory` |
| **What is told fits** | the rules lost to the harness's limit | `the_rules_always_fit` |
| **The start's rules are short and show no hub call** | instructions that crowd the agent's context all session | `the_start_rules_are_short_and_show_no_hub_call` |
| **The start's one call holds no shell redirect** | the memories' read call, pasted unfilled, writing a stray file | `the_rules_always_fit` |
| **The start text says who the agent is** | an agent that does not know its project or label | `the_start_names_the_session_by_its_labels_and_path`, `what_is_told_names_the_session_even_where_its_title_is_shown`, `a_session_is_named_after_its_label_and_a_rename_reaches_it` |
| **The start sends the agent to the guide** | the guide never found | `the_start_sends_the_agent_to_the_guide`, `godel_help_names_the_guide` |
| **Nothing is said in both the start and the guide** | two copies that drift | `nothing_is_said_in_both_the_start_and_the_guide`, which finds a sentence repeated word for word, not one reworded |
| **The guide is one page** | a guide too long to read, however many sessions are nearby | `the_guide_fits_one_page_however_many_are_nearby`, `godel_guide_works_inside_a_session` |
| **The guide is read live** | a page that shows an old label or misses a sibling | `the_guide_shows_where_you_are_and_who_is_nearby`, `a_session_is_placed_with_its_folder_and_the_sessions_beside_it`, `godel_guide_works_inside_a_session` |
| **The guide's calls are the caller's** | an agent publishing to a path that is not its own, or one the shell splits, or a call line with more after it, or one whose placeholder a shell reads as a redirect | `the_guides_commands_use_the_callers_path`, `a_path_the_shell_would_split_is_quoted`, `the_guide_gives_the_reach_rule_at_the_real_paths`, `each_call_line_is_only_the_call`, `no_call_in_the_guide_holds_a_shell_redirect` |
| **The guide reads as the session, within its reach** | a guide that reads above the session or as the user | `the_guide_reads_its_place_and_the_shown_sessions_status_only`, `the_parent_is_watched_as_the_session`, `godel_guide_works_inside_a_session` |
| **The guide names no agent CLI** | a page that serves only one agent | `the_guide_is_agent_neutral` |
| **The guide teaches without the daemon, and only inside a session** | an agent left with nothing when a part is down, a page that claims to be live with nothing read, or a page printed for no session | `the_guide_without_workspaces_still_teaches`, `a_page_with_nothing_read_claims_nothing_live`, `a_guide_workspaces_cannot_place_reads_no_hub`, `godel_guide_without_a_daemon_still_teaches`, `godel_guide_outside_a_session_says_so` |
| **The core is pure** | a rule that cannot be tested without a hub or a harness | `bridge_core_is_pure` |
| **A deleted memory is never told** | stale text returning to the agent | `a_deleted_memory_stays_out` |
| **The agent is named after the label** | a session the agent lists with no name, or with the name it had before a rename | `a_session_is_named_after_its_label_and_a_rename_reaches_it`, `a_session_is_titled_by_its_project_and_label`, `a_session_is_named_by_its_label_and_its_projects`, `a_session_kept_under_the_root_has_no_project` |
| **Only a start, a compaction and a prompt read the name** | a workspaces call at every tool moment | `a_start_a_compaction_and_a_prompt_read_the_name`, `a_start_and_a_prompt_set_the_title`, `no_other_moment_sets_a_title` |
| **A title the agent shows is not set again** | a rename written to the transcript at every message | `a_title_the_agent_shows_is_not_set_again`, `the_shown_title_is_read_from_the_hook_input` |
| **The name is read as the session** | one session reading as another | `the_parent_is_watched_as_the_session` |
| **A name that cannot be read only leaves the labels out: the title stays, and the agent is told its path** | a workspaces that is down, hung or does not list the session holding up the moment, changing the title, or leaving the agent untold | `a_session_workspaces_does_not_name_keeps_its_title`, `a_session_workspaces_does_not_list_is_not_named`, `a_watch_that_ends_before_live_fails_the_read`, `an_unknown_event_fails_the_read`, `a_hung_workspaces_ends_the_read`, `no_workspaces_is_a_failed_read`, `with_no_title_the_told_text_is_printed_as_it_is`, `what_is_told_names_the_session_even_where_its_title_is_shown` |
| **The two reads wait side by side** | a hung hub and workspaces holding a start for both deadlines in turn | `a_hung_hub_and_workspaces_hold_up_a_start_once` |
| **`pi` runs pi with the extension, and only inside godel** | a pi session godel never hears from, or plain `pi` changed outside godel | `pi_execs_the_agent_with_its_extension`, `a_missing_pi_exits_127`, `the_extension_does_nothing_outside_godel` |
| **Each pi event gives its moment** | a pi session whose status the hub never shows, or a shutdown into a new session read as its end | `every_pi_event_gives_its_moment`, `a_dialog_with_no_title_waits_on_its_kind`, `a_shutdown_into_another_session_ends_nothing`, `another_event_or_another_agent_is_no_pi_moment`, `pi_moments_reach_the_real_hub`, `the_extension_listens_to_every_event_it_reads` |
| **The extension carries pi to the hub** | an extension that loads and does nothing, tells the model nothing, or loses a run's end | `the_extension_carries_pis_events_to_the_hub`, `the_extension_names_the_session_after_its_label` |
| **A hung godel never holds pi up** | a stuck call, or a child it left holding the output, freezing pi, which awaits its handlers | `a_hung_godel_never_holds_pi_up` |
| **A reopened pi session resumes its conversation** | a pi session coming back fresh, or a session file with no message, a Claude Code transcript or a refused resume tried at every start | `a_reopened_pi_session_resumes_its_conversation`, `a_pi_conversation_is_its_session_id_and_file`, `a_pi_message_is_a_user_or_assistant_record`, `a_kept_pi_conversation_is_resumed_by_its_session`, `a_conversation_pis_args_name_wins` |
| **What the hook prints for pi is one object** | the extension reading half an answer | `what_the_hook_prints_for_pi_is_one_object` |
| **pi's usage reaches the hub** | a pi session with no cost or context shown | `pis_usage_is_its_cost_and_context`, `pis_line_publishes_its_usage` |
| **The extension's file follows its text** | two builds or two programs loading each other's extension | `the_extension_runs_the_program_it_names`, `the_extensions_name_follows_its_text` |
| **A title and what is told go out as one object** | the harness reading the output as plain text and dropping the title | `a_title_is_printed_as_one_hook_output_object` |
| **`codex` runs Codex with the hooks, and only inside godel** | a Codex session godel never hears from, or plain `codex` changed outside godel | `codex_execs_the_agent_with_its_hooks`, `a_missing_codex_exits_127` |
| **The hooks are one text in every session** | the user asked to trust Codex's hooks again at every session | `the_hooks_run_this_godel_the_same_in_every_session`, `a_program_with_a_quote_stays_one_word` |
| **Each Codex event gives its moment** | a Codex session whose status the hub never shows, or a subagent's moving it | `every_codex_event_gives_its_moment`, `a_subagents_moment_moves_nothing`, `every_event_the_hooks_name_is_read`, `codex_moments_reach_the_real_hub` |
| **A reopened Codex session resumes its conversation** | a Codex session coming back fresh, a rollout with no message or a refused resume tried at every start, or the user's own subcommand overridden | `a_reopened_codex_session_resumes_its_conversation`, `a_codex_conversation_is_its_session_and_rollout`, `a_rollout_message_is_the_users_or_the_assistants`, `a_kept_conversation_resumes_unless_the_args_name_their_own` |
| **Codex's usage is what its rollout records** | a Codex session with no context or limits shown, or a limit read from the wrong window | `the_last_token_count_gives_the_usage`, `limits_are_read_by_their_window_not_their_place`, `a_rollout_with_no_token_count_gives_no_usage`, `codexs_line_publishes_the_usage_its_rollout_holds` |
| **A usage is what the harness gives** | a status line read as opencode's usage, or the reverse | `the_status_line_publishes_usage`, `opencode_line_publishes_its_usage` |
| **The opencode plugin acts only inside a godel session** | plain opencode publishing as the user | `the_plugin_needs_a_session`; the probe saw it inert without both variables |
| **The opencode plugin acts only for its own session** | two opencode sessions, or a subagent, writing one status | `another_session_moves_nothing`, `a_child_session_moves_nothing` |
| **A stuck hook never holds up opencode** | a hung hub | `the_plugin_bounds_every_call`: every call dies at 5 s |
| **A kept opencode id is only an id** | a value in a session's reach read as a flag | `an_opencode_id_that_is_no_id_is_refused` |
| **Every kept Claude conversation still reads** | an upgrade losing every open session's history | `a_held_conversation_reads_back` |
| **opencode's rules are testable without opencode** | rules only a JS test could reach | the plugin forwards and decides nothing; every rule is in `bridge/src/opencode.rs`, and `bridge_core_is_pure` holds the core to types |
| **An opencode session is named after its label** | opencode's own title replacing the label's | `the_plugin_undoes_a_rename` |
| **The exit publishes `Ended`** | a closed session reading `Working` forever | `the_plugin_forwards_every_moment` (`session_end` on cleanup) |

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
declares the new ones, and an agent that read the old guide gets `Mismatch`
until it runs the guide again. The bridge treats a status, memory or
conversation it does not know as none, and tells the agent its tasks and last
report as they stand.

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
- **A plain process an older build kept at `<session>/memory` could write under
  that path,** as anything in a session's reach could. A drawn id never sits
  there, since no topic the bridge names is 8 characters long.
- **A session that crashes publishes nothing,** so `status` goes stale, and only
  the tree shows it stopped.
- **The kept conversation is the last one started or prompted in the session,**
  so after a `/clear`, a fork or a `/resume` inside it, the session resumes the
  new one.
- **A session that starts fresh keeps the new conversation at its first start or
  message,** so after a transcript that moved, or a hub that did not answer, the
  old conversation is reached only by `/resume` inside the session.
- **Between replacing `godel` and restarting the daemon, a session starts fresh
  and its new conversation is not kept,** since its hooks reach no daemon of
  their build; once the builds match, the conversation kept before is resumed,
  and the one run between is reached only by `/resume`.
- **The agent refuses a resume before its start,** so a refusal costs one start:
  the session exits, and its next start is fresh. Claude Code exits with "No
  conversation found" for an unknown id, before any moment. A
  resume that fails for another reason before the agent's start, such as a
  sign-in that ended, also makes the next start fresh. An agent that fails after
  its start, on a transcript it cannot load, would fail at every start, until the
  transcript is moved away.
- **A message in the transcript is taken as resumable;** the harness's own rule
  is not published, so a record of another shape could make the agent refuse.
- **A session's conversation is kept at its start or its next message,** so one
  closed before either starts fresh.
- **A session whose path an ended one had inherits its topics,** since a topic
  stays until it is removed, and so continues that session's conversation, in
  whatever folder it starts, as `--resume <id>` looks in every project from
  Claude Code 2.1.223 ([CLI reference](https://code.claude.com/docs/en/cli-reference.md)).
  Workspaces draws each path, so this needs a drawn id that matches an ended
  one's ([design](../../docs/design.md), *Open assumptions*).
- **A transcript swapped for a pipe between its check and its open** could still
  hold up that start.
- **A hung hub delays a session's start by up to the bridge's deadline;** no
  test hangs the hub at `claude`.
- **A `/rename` inside the agent never reaches workspaces,** since the agent
  sends no moment for it.
- **What is told at a start that sets a title rests on the harness taking
  `sessionTitle`,** since both go out in one object; Claude Code 2.1.319 was seen
  to take both. A harness that refused the object would start the agent untold.
- **A title the harness stores changed, cut or trimmed** would never equal the
  label's, so the bridge would set it again at every message.
- **A `SessionStart` before workspaces lists the session sets no title,** so the
  session takes it at its first message.
- **The Remote Control name has not been seen to follow the title,** so a
  session started with `--remote-control <name>` may keep that name there.
- **Arguments that name a conversation in a cluster of short flags,** such as
  `-pc`, are not recognised, so the agent receives both, and its own parsing
  decides; nor are subcommands such as `attach`, which then receive `--resume`
  and spend the mark. The frontend starts sessions without arguments; a
  command the user gives may hold any.
- **A process the agent starts that inherits the session's settings, which
  carry its path, and fires moments without `agent_id`,** would move the
  session's status and conversation as its own. A background job running the
  session's own conversation does, as it should; no other has been seen.
- **A background job finds the daemon from the environment of the user's
  terminal, not the session's,** so its moments reach the daemon only where
  every process of the user finds the same runtime directory
  ([design](../../docs/design.md), *Open assumptions*); elsewhere they do
  nothing.
- **In a background job only the hook and status line commands carry the
  session.** The agent's own `godel` calls there have no `GODEL_PATH`, so they
  call as the user ([design](../../docs/design.md), *Open assumptions*), and its
  built-in memory is on again, since `claude` sets
  `CLAUDE_CODE_DISABLE_AUTO_MEMORY` only in the environment it execs the agent
  with.
- **The status line's shell is not named by the harness**
  ([status line](https://code.claude.com/docs/en/statusline.md)); its command is
  quoted for a POSIX shell, as a hook's is for `sh -c`.
- **Nothing draws a session's topics yet,** so they read through `godel hub latest`.
- **A folder the harness does not trust, or `disableAllHooks`, silences the bridge.**
- **A status line the user set is replaced** inside a session.
- **The agent reporting rests on its following what it is told.** Only a
  missing report after tool use is marked.
- **Memories, and facts for a repeated question, rest on the agent running the
  guide,** since only the guide says when to publish them and how; the start
  text tells it to.
- **The guide waits about one deadline however slow workspaces and the hub
  are.** A workspaces that does not answer leaves the hub unread; one that
  answers late leaves the hub what is left of its deadline, since `HubTopics`
  is made first, so a running sibling can then read `running`. No test hangs
  either for the guide, as `a_hung_hub_and_workspaces_hold_up_a_start_once`
  does for a start.
- **A folder or path that holds a newline adds lines to the guide.** A folder
  is any absolute path, so one can at any time; a path can only where an older
  build kept it, since workspaces draws ids of a-z0-9.
- **The kept memories are the session's.** A new session starts without another's.
- **`StopFailure` has not been seen firing;** the rest of the moments, the
  session's path reaching hooks and the agent's commands, `--settings` keeping a
  project's hooks, usage with both limits, and memories told and deleted across a
  restart were seen with real Claude Code, started by the frontend's keys. A
  conversation kept and resumed, keeping its id, was seen with real Claude Code
  run by `godel bridge claude -p`; a resume of an interactive session reopened
  from the frontend has not been seen. A session moved to a background job was
  seen with Claude Code 2.1.319 to keep its settings and lose `GODEL_PATH`; its
  commands carrying the path have been run as `sh -c` runs them, not yet in a
  real background job.
- **pi has been run only as a stand-in.** The extension's events, its
  context, `sendMessage`, `setSessionName` and `setStatus` follow pi 1.5.2's
  documentation and types, and are exercised by a node stand-in that loads
  the file `godel bridge pi` writes; a real pi, with a model, has not yet run
  it.
- **A pi interrupt reads `Done`.** pi settles an aborted run as any other, so
  a turn the user stopped is marked as one that ended, with its report judged
  as usual.
- **Only an extension's dialog reads `Waiting`,** since pi asks no permission;
  a question the model asks in plain text reads `Done`, as for Claude Code.
  `ui_prompt_end` is not sent, so `Waiting` lasts until the next moment.
- **The told text is a custom message pi keeps,** so each start adds one more
  to the session, as each `SessionStart` does for Claude Code; a compaction
  summarizes the older ones away.
- **pi's cost is summed from the session's replies,** at list price as pi
  reports it; a reply pi does not cost adds nothing.
- **Arguments that start with a pi subcommand,** such as `install`, follow
  the extension and the resume, so pi reads them as a prompt. The frontend
  starts sessions without arguments; a command the user gives may hold any.
- **A start whose answer comes after the deadline tells the model nothing,**
  as a backlog behind a slow hub can make it; the next start or compaction
  tells it again.
- **The extension's files stay** in the runtime directory, one per build and
  program, a few kilobytes each; nothing removes old ones.
- **A pi session needs `node`'s runtime only as pi does;** the extension
  imports nothing but `node:child_process`.
- **The hub's store is not encrypted,** so a secret an agent publishes would sit
  in it; the rule against that is only text.
- **opencode's `permission.asked` payload** is taken from the API schema (`title`,
  `type`); no probe asked for a permission.
- **A plugin cleanup means the TUI is going:** whether a reload also disposes the
  plugin, letting a running session read `Ended`, is unverified.
- **opencode's synthetic message** exists on the TUI client and carries the start
  text; its rendering and lifetime in context were not inspected.
- **Codex keeps a session-flag hook's trust across runs:** a probe saw Codex
  list the `-c` hooks as new and ask to trust them; that the trust it then
  writes holds for the next run, keyed to `<session-flags>/config.toml`, is
  read from its source, not yet seen.
- **Codex passes `GODEL_PATH` to its hooks:** its hooks run in the session's
  environment, filtered by its names it never passes on, which are read from
  its source; no run has shown it.
- **Codex's rollout format** (`token_count`, `response_item`) is read from a
  rollout on disk; Codex does not document it.
- **Codex's usage can lag a turn:** Codex flushes the rollout before an
  interrupt's and a session end's hooks, and not before `Stop`'s, so the last
  `token_count` may reach the file after the line reads it; the next turn's
  line catches it up.
- **What Codex is told fits its context hook:** Codex saves a hook's context of
  more than about 2,500 tokens to a file and shows the model a preview; the
  start text is capped at 10,000 characters, so a tail of memories in a script
  of many bytes to a token may go that way.
- **opencode's TUI plugin API is young** (its OpenTUI peer moved 0.5 to 0.6); the
  adapter is kept thin: it forwards, filters by session, and applies the answer.

## 5. Deferred

- Sending the agent back once when it skips a report, if `Missing` shows too many
  gaps.
- Memories at project level, written by a project's sessions; only the user
  writes a project's own topics.
- The agent's calls as tools, through wire's `Describe`. Agents use
  `godel <part> <call>` until then.
- The board, and a key on it that deletes a memory.
- An opencode server-part plugin, if opencode ever exposes per-session config.
- opencode's own todo tool feeding `<session>/tasks`.
- opencode's usage line drawn in its footer.
- Driving opencode over ACP.
- A Codex session titled after its label, if Codex lets a hook name its thread.
- Codex's cost, which its rollout does not record.
- Allowing godel's runtime directory in Codex's sandbox, so the agent's calls
  need no approval, if the user wants their sandbox opened for it.
