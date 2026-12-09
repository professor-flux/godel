# bridge — design

The bridge connects an agent CLI, Claude Code, [pi](#pi), opencode,
[Codex](#codex) or [agy](#agy), to godel. It records a session's
state in the hub as the session runs, and it teaches the agent to publish what
only the agent knows: its reports, its tasks and its memories. So the hub holds
what the user needs to come back to a session after a break
([system design](../../docs/design.md)). It tells the agent the items the user
sent its project's [inbox](../../inbox/docs/design.md), at a start and at each
prompt that has new ones. It also names the session in the agent
after its label in workspaces, so the agent's own lists show what godel shows.
And it writes the guide, the one page `godel guide` prints for any agent in a
session, whatever its CLI.

The bridge holds nothing. It runs once for each moment the agent's harness
reports, reads and writes the hub, and exits; and once for each `godel guide`,
which reads workspaces and the hub and writes nothing. It decides nothing about
a process: that is workspaces' alone. It never reads the screen. It uses the
hub, and reads workspaces only for where the session is placed and which session
an agent's id names, both over wire. Its core is a pure `step`;
`bridge-topics-hub` fills its `Topics` port, `bridge-names-workspaces` its
`Names` port, and `godel` drives it.

```
frontend ── start ──▶ workspaces ──▶ godel bridge <agent> ◀── conversation ──▶ hub
                                        └─ exec ─▶ claude, under an id its session owns,
                                                   or pi, under an id its session owns,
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
godel install claude [--remove]
                             write godel's hooks and status line into Claude Code's
                             settings, or take them out
godel bridge claude [arg…]   exec claude in the session's conversation, under an id
                             the session owns, passing arg… on
godel install codex [--remove]
                             write godel's hooks into codex's hooks.json, or take
                             them out
godel bridge codex [arg…]    exec codex on its shared server in the session's
                             thread, under an id the session owns; see Codex
godel install opencode [--remove]
                             write the plugin into opencode's config folder and
                             list it in cli.json, or take both out
godel bridge opencode [arg…] exec opencode in the session's conversation, under an id
                             the session owns, passing arg… on; see opencode's moments
godel bridge hook [codex]    read one moment from stdin, as the session GODEL_PATH
                             names (the launch-time form); print what the agent is
                             told, and the title it takes
godel bridge hook --by-id <agent>
                             the same, as the session the id in the moment names
godel bridge line [codex]    read the harness's usage from stdin; print the line
godel bridge line --by-id <agent> [--then <command>]
                             the same, as the session the id on stdin names; outside
                             godel, print what <command> prints from the same stdin
godel bridge pi [arg…]       exec pi, under an id its session owns; see pi
godel install agy [--remove] write godel's plugin into agy's plugins folder, or
                             delete it
godel bridge agy [arg…]      exec agy in the session's conversation, handed a token
                             its session owns, spent by agy's first moment; see agy
godel guide                  print the guide's page for the session a godel call
                             is made as
godel guide board            print the board page for that session
```

A new session runs `godel bridge <agent>`, its agent `claude`, `pi`, `opencode`, `codex` or `agy`,
so a kept session starts the same way again, with what the build that starts it
gives the agent: the ids of claude, pi, opencode, Codex and agy, as their
sections below say. Inside a session `claude` runs the agent with
`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` and picks the conversation it runs:

```
kept conversation that can be resumed   --resume <its id>
none                                    --session-id <a fresh UUID v4>
arg… name one                           nothing; arg… alone
arg… hold --fork-session                --resume <its id> where one is kept, else nothing
```

It resumes the conversation the session's topic `conversation` keeps
([CLI reference](https://code.claude.com/docs/en/cli-reference.md)) while that
conversation's transcript is a plain file holding a message among its first
1,000 records and 16 MiB. It first marks the conversation `resuming`, and the resumed
session's start keeps it again, so a resume the agent refuses before its start
is not tried a second time; where the hub does not take the mark, the next
start tries it again. It starts a new conversation where none is
kept, where the kept one reads as none or is still marked `resuming`, where the
transcript is gone, is no plain file or holds no message, or where the hub
does not answer. The fresh id is 16 bytes of `/dev/urandom` with the version
and variant bits of a v4 UUID set, the shape Claude Code takes for
`--session-id`. Where arg… name a conversation themselves with
`--resume`, `-r`, `--continue`, `-c`, `--session-id`, `--from-pr`, `--teleport`
or `--cloud` (`names_claude`), the agent runs that one, and `claude` neither
reads the kept one nor picks an id. A `--fork-session` (`forks_claude`) has the
agent resume the kept conversation under a new id of its own drawing, which
`claude` cannot know first, so it registers none.

Before it execs the agent, `claude` has the session own the id it picked with
`godel`'s `register`, so the hooks in the user's settings find the session from
the agent's first moment. Where workspaces does not take it, as where another
session owns the id or no daemon answers, it says so on one line of stderr
and execs the agent all the same. It passes the agent no settings: godel's
hooks and status line are the user's own, which `godel install claude` writes,
each the same in every session:

```
<godel> bridge hook --by-id claude                         every moment in EVENTS, timeout 5 s
<godel> bridge line --by-id claude [--then <their line>]   the status line
```

`hook_by_id` and `line_by_id` give them, the program and the user's line each
quoted as one word for `sh -c`, which runs a hook's command given with no
`args` or `shell` on macOS and Linux
([hooks](https://code.claude.com/docs/en/hooks.md)); `is_hook` and `is_line`
recognise godel's own, run by a program at any absolute path, so an install
replaces them. Where the settings lack godel's hooks as this binary installs
them, `claude` prints `godel's hooks are not installed for claude; run godel
install claude` to stderr and runs the agent all the same. A hook finds its
session from the id in its input, so it acts as its session wherever the
agent runs it, even in a background job the agent moves the conversation to,
which runs in the environment of the user's terminal; a `GODEL_PATH` that
environment holds does not change it.

`godel install claude` edits Claude Code's user settings,
`$CLAUDE_CONFIG_DIR/settings.json` where that is set, else
`~/.claude/settings.json`, making it where there is none. To every moment in
`EVENTS` it adds godel's hook, after the user's own, with the bridge's timeout,
taking out any hook of godel's first, of either form and any path; its status
line becomes `'<godel>' bridge line --by-id claude --then '<theirs>'`, and the
user's own status line is kept, as it was, under `"godel": {"statusLine": …}`.
`<godel>` is the path `godel install` writes for the service. Installing twice
changes nothing more, and `--remove` takes out godel's hooks and line and puts
the user's line back, so the settings are as they were wherever they held none
of godel's. The new text is written whole beside the file and renamed over it,
through a link to the file a link names, keeping its permissions, and on disk
before the rename. A file that is not a JSON object, or whose `hooks`, a
moment's hooks or `godel` has a shape an edit would overwrite (`hooks` or
`godel` no object, a moment's hooks no list), is left as it is, with a one-line
error and exit 2.

`line --by-id` reads its stdin whole and, within the by-id hook's budget,
publishes the usage and prints the session's line where the agent's id names a
session. Otherwise it runs `--then`'s command with `sh -c`, gives it the same
stdin, and lets its output out unchanged, so plain `claude` shows the user's
own line; with no `--then` it prints nothing. Outside a session `claude` execs
the agent unchanged. A `claude` that
cannot be run exits 127, as any command workspaces cannot run does.

Every launcher (`claude`, `pi`, `opencode`, `codex`, `agy`) reads its session from
`GODEL_PATH`, which workspaces gave it, and takes `GODEL_PATH` and every agent's
id variable from the environment of the agent it execs. An agent never carries
`GODEL_PATH`: its `godel` calls are made by the id it sets itself, as the
session workspaces keeps that id under, and where the launcher could not
register the id they are refused. The agent's own id variable is set by the
agent, so removing it loses nothing.

### A session's topics

A hub topic is an owner, a node's path, and a name under it
([hub](../../hub/docs/design.md)). Every topic the bridge names is owned by the
session, so the hub's access rule lets only that session, the processes below
it, and the user write it. A session in a project also writes its project's
topics, and the agent keeps the project's memories and facts there, shared:
any session in the project may declare, publish or remove them, with no author
kept. A state topic holds the current value; a series holds a log.

| owner | name | kind | written by | holds |
|---|---|---|---|---|
| session | `status` | state | bridge | `Status` |
| session | `turn` | state | bridge | nothing; its entry's time is when the current turn began |
| session | `usage` | state | bridge | `Usage` |
| session | `conversation` | state | bridge | `Conversation`, the one the session last ran |
| session | `inbox-told` | state | bridge | `InboxTold`, the ids of the inbox's items the agent was told |
| session | `report` | series | agent | `Report` |
| session | `tasks` | state | agent | `Tasks`, the whole current list |
| session | `facts/<name>` | state | agent | any shape the agent declares |
| session | `memory/<name>` | state | agent | `Memory` |
| project | `facts/<name>` | state | any session in it | any shape a session declares |
| project | `memory/<name>` | state | any session in it | `Memory` |
| project | `inbox/<item>` | state | the [inbox](../../inbox/docs/design.md); the bridge only reads it | `Delivered`, the inbox's |

`Session::topic` gives a topic of the session; a session directly under `/`
has no project (`Session::project` is none), so it has only its own.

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
InboxTold { told : [Text] }
InboxItem { id : Name, text : Text, links : [Text] }
```

The core names no inbox crate (`bridge_core_is_pure`), so `InboxItem::read`
reads an `inbox/<item>` value itself, by the shape the inbox writes: some only
for `{"new": {"item": {"text", "links", …}, …}}`, and none for `{"done": {}}`
or any other value. A godel test, `every_inbox_item_reads_as_the_item_the_bridge_tells`,
holds the two to one shape, and `an_inbox_item_reads_what_the_inbox_core_writes`
reads a value the inbox core printed.

| term | definition |
|---|---|
| `worked` | whether a tool ran in this turn |
| `id` | Claude Code's, pi's or Codex's `session_id`, or agy's `conversationId`, a UUID, or opencode's `session`, `ses_` and 24 alphanumerics: anything else reads as none |
| `transcript` | the harness's `transcript_path`, the file the conversation is kept in: pi's session file, Codex's rollout, or agy's `transcriptPath` |
| `resuming` | whether `claude`, `pi` or `codex` began a resume of it that has not started; absent reads as `false`; `agy` never marks one |
| a message | a transcript record whose `type` is `user` or `assistant` |
| `Mark` | `Missing` when a tool ran in the turn and no report's `Seq` follows `turn`'s |
| `needs_you` | what is the user's to do, or empty |
| `Usage` | what the harness gives: Claude Code's [status line](https://code.claude.com/docs/en/statusline.md), pi's or opencode's cost and context share, what Codex's rollout records, or agy's status line's cost and context share; a limit is absent until known, and where the harness does not report it |

### Claude Code's moments

| harness event ([hooks](https://code.claude.com/docs/en/hooks.md)) | the bridge |
|---|---|
| `SessionStart` | declares its topics, keeps the conversation, publishes `Idle`, then, in a project, `inbox-told` with every new item's id; tells the agent who it is, its rules, tasks, last report, its memories and its project's, and its project's new inbox items; and sets its title; after compaction, which can fall mid-turn, it only tells |
| `UserPromptSubmit` | keeps the conversation, publishes `turn`, then `Working`; in a project, where the inbox holds items `inbox-told` does not name, tells the agent those and publishes `inbox-told` with every new item's id; and sets the title where it changed |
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

opencode is bridged by a TUI plugin, not by hook settings. opencode's TUI
connects to one shared background server for the user, and loads the TUI part
of each plugin its `cli.json` lists, in its own process, whether the server is
local or remote; a package with only a TUI part is listed there, and the
server's `opencode.json` is left alone. `godel install opencode` writes the
plugin, `tui.js` and a `package.json` that exports it as `./tui`, into
`godel-opencode` in opencode's config folder, and adds that folder's path to
`plugins` in `cli.json` (`$OPENCODE_CONFIG_DIR/cli.json` where that is set,
else `opencode/cli.json` in `$XDG_CONFIG_HOME`, else `~/.config/opencode`).
`tui.js` begins with a line that marks it godel's:

```
// godel: written by `godel install opencode`; `godel install opencode --remove` deletes it
```

Each file is written whole to a hidden name, synced and renamed over its place,
the plugin before it is listed; a `tui.js` without the marker, a `cli.json`
that has a comment or no JSON object, and a `plugins` that is no list are left
as they are, with one line and exit 2, for install and `--remove` alike.
`--remove` unlists exactly that path, drops a list it empties, and deletes
`tui.js` and `package.json`, and the folder if nothing else is in it.

`godel bridge opencode` runs opencode unchanged outside a session, on the
shared server as ever. Inside one it picks the conversation and has its session
own the conversation's id, with `register`, before opencode starts, so the
plugin finds it; it says on stderr where the plugin is not installed as this
build writes it (`godel's plugin is not installed for opencode; run godel
install opencode`):

| kept conversation | opencode runs | id registered |
|---|---|---|
| one opencode kept | `--session <its id>` | the kept id |
| none | `--session <new id>` | the new id: `ses_` and 24 alphanumerics |
| arguments that name one (`--session`, `-s`, `--continue`, `-c`, `--fork`) | the arguments alone | none |

A registration that fails leaves one line on stderr and opencode starts all the
same, as it would outside godel.

The plugin is the same in every opencode, in godel or not, and runs `godel
bridge hook --by-id opencode` for each event below, and `godel bridge line
--by-id opencode` at a turn's end, each with one JSON object on stdin that
carries `session`, the id of the event's own session. It never reads
`GODEL_PATH`: godel finds the session from the id alone, and an opencode
session workspaces does not know gets nothing from a hook that prints nothing.
One plugin instance is one TUI's, and the server sends it the events of every
session on it, the user's own terminals' too. The plugin therefore reports only
the sessions its TUI hosts: the one in its `--session` argument, and each the
TUI's route has shown since (a child session counts with its main one), and
sends the start for each once, before its first event. A session on the server
that this TUI never showed is another TUI's to report. There is no session the
plugin holds as current: each payload carries its own event's session, and what
the plugin keeps (title, text still to say, cost, tokens, context limit) is
kept per session.

| opencode event | the plugin forwards |
|---|---|
| the first event of a session this TUI hosts, or the TUI's start on one | `session_started` |
| `session.inbox.enqueued` of a user's message | `prompt` |
| `permission.asked` | `permission_asked`, with `tool` as `title`, `type` or `a tool` |
| `session.tool.success`, `.failed` | `tool_end` |
| `session.execution.succeeded` | `turn_end` |
| `session.execution.failed`, `.interrupted`, `session.error` | `turn_failed` |
| `session.compaction.ended` | `compacted` |
| plugin cleanup (each session started), `session.deleted` | `session_end` |

Each event carries the session's id and a `parent`, null for the session's own.
The plugin forwards and carries no rule: the bridge finds the godel session by
the id, refuses an event of a child's, and decides what to publish, so every
rule is a pure Rust function. A call that has not ended in 5 s is killed, so a
stuck hook never holds up opencode.

The plugin applies the hook's answer: `told` goes as one synthetic message once the
session exists (kept for the session's `session.created` where it does not yet),
and `title` is set on the session. At a prompt (`session.inbox.enqueued` of a
user's message) that message carries the inbox's new items: a synthetic message
is one the model reads as user input, delivered by default as `steer`, before
the agent's next model call, even mid-work ([API](https://opencode.ai/docs/server/),
`session.synthetic`, `Session.Inbox.Delivery`;
`pi_and_opencode_are_told_new_items_at_a_prompt`). opencode titles a session itself
after its first turn, so the plugin re-asserts the label's title at each rename.

Usage is published at each turn end: cost from `session.usage.updated`, and the
context share from the last step's tokens over the model's context limit. It
reports no plan limits, so those stay absent. Drawing the line in opencode's footer
is deferred.

`Conversation { session }` is kept at a start and a prompt. A reopen passes the
kept id to `--session`, which continues it or creates it. An argument that names
a conversation wins, and the bridge owns no id for that run: no id is
registered, so the plugin's events for it find no session and it is not told,
not titled and not recorded, and the kept conversation is left alone.

opencode's `/new` and `/clear` take the TUI to its home route, and the session
is created at the next prompt, with a `session.created` that names no session it
replaces. The plugin cannot tell that new session from one the user opened
beside the first, so it hands nothing over: the session goes on under the id it
was registered with, and the new conversation is not tracked until the session
is relaunched, which resumes the last conversation it kept.

A launch-time plugin, loaded for an opencode that carries `GODEL_PATH`, is the
only plugin its private server loads; it reads `GODEL_PATH` and
`GODEL_OPENCODE_SESSION`, and it speaks to the bare hook, which reads the moment
for that one session. The installed plugin finds the id of such a session
unowned, since no launcher registered one, and sends nothing, so no event is
told twice.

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

The memories follow, each as `- <name>: <title>: <text>`: the session's own
under `Your memories:`, then its project's under `Your project's memories
(owner <project>):`. Its rules show no `godel hub` call; the guide holds those.
Only a list of memories cut short to fit says how to read one, with `godel hub
latest NAME --owner OWNER`, in the header of the session's own; a session
with no memories of its own shows only its project's line and titles. The name is read as for the title, so a session
workspaces does not name is told its path alone.

In a project, the inbox's new items close the start text, and at a prompt
the items new since the agent was last told are all it is told:

```
Your inbox (godel inbox done ITEM when used):      at a start; every new item
New in your inbox:                                 at a prompt; only the untold
- <id>: <first link, or nothing>  <text>           one line each, in the hub's order
…and N more: godel inbox list                      where the rest do not fit
```

An item's text is cut to 200 characters and each control character in it, or
in its link, is a space, so an item is one line. The whole is within `LIMIT`:
at a start the memories leave room for the inbox's header and count
(`inbox_told_fits_the_limit`). `inbox-told` holds the ids told; a start sets
it to every new item, and a prompt that tells sets it to every new item, so an
item is told at a start and then at no prompt until the next start
(`inbox_told_at_start_lists_new_items`, `a_prompt_tells_only_new_items`); a
prompt with nothing new tells nothing and prints what it printed before
(`a_prompt_with_nothing_new_tells_nothing`). A compaction tells every new item
again and publishes nothing. A session with no project reads no inbox
(`a_session_without_a_project_has_no_inbox`). How each harness takes the text
at a prompt: Claude Code adds a `UserPromptSubmit` hook's plain stdout, or its
`additionalContext`, to the model's context
([hooks](https://code.claude.com/docs/en/hooks.md), *UserPromptSubmit
decision control*), so where the title is set too, the one object names
`UserPromptSubmit` (`a_prompt_answer_names_user_prompt_submit`); Codex, pi and
opencode as their sections say.

### pi

pi ([`@earendil-works/pi-coding-agent`](https://pi.dev/docs/latest)) runs
through the same bridge: the same topics, moments, start text, title and guide.
What differs is how it reaches the bridge. pi has no hook commands; it runs
TypeScript or JavaScript extensions in its own process, each event's handlers
awaited in turn ([extensions](https://pi.dev/docs/latest/extensions)). So
`godel install pi` writes one extension into pi's global extensions folder,
which pi loads in every session it runs, and `godel bridge pi` starts pi under
an id its godel session owns:

```
godel install pi [--remove]   write <pi's agent dir>/extensions/godel.ts, or delete it
godel bridge pi [arg…]        exec pi --session-id <new id> arg…, or
                              pi --session <file> arg…, inside a session;
                              pi unchanged outside one
```

pi's agent folder is `$PI_CODING_AGENT_DIR` where that is set (a leading `~`
reads as the home folder), else `~/.pi/agent`; pi loads a `.ts` or `.js` file
directly in its `extensions` folder. The file is the bridge core's text with
the program's path in it, after a first line that marks it godel's:

```
// godel: written by `godel install pi`; `godel install pi --remove` deletes it
```

It is written whole to a name pi does not load beside the file, synced, and
renamed over it, so pi never loads half of it, and through a link, the file the
link names changes. An install replaces a file with the marker, whatever
godel wrote it, and does nothing where the text is as it would write it. A file
without the marker on its first line is someone else's: install and `--remove`
both refuse it, with one line and exit 2, and leave it. `--remove` deletes the
file, or the link to it, and the folder stays. Its only import is
`node:child_process`.

The extension is the same in every pi, in godel or not, and runs `godel bridge
hook --by-id pi` for each event below, with one JSON object on stdin that
carries `session: ctx.sessionManager.getSessionId()`, and a deadline of 5
seconds, after which the call is killed. It never reads `GODEL_PATH`: godel
finds the session from the id alone, and a pi workspaces does not know gets
nothing, no text and no title, from a hook that prints nothing. A pi outside
godel therefore costs one short process for each event. The calls run one at a
time, in the order of the events. A handler awaits its call only where pi must
take its answer (a start, a compaction, a prompt), where pi is idle (the end of
a run) or where pi may exit after it (`session_shutdown`), and then for at most
the deadline, however many calls are queued before its own; an answer later
than that is dropped. The rest return at once, so a tool never waits on the
hub. The extension holds the id of the session pi last ran in the process's
`globalThis`, not in its own module, since pi loads the extension afresh for
each session it opens; the calls that have no context of their own send it.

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
PiMoment { agent : "pi", session : Text, event : Text, reason : Text?,
           handed : Text?, failed : Bool?, title : Text?, kind : Text?,
           session_id : Text?, session_file : Text?, session_title : Text? }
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
after a compaction. At a prompt the extension awaits the hook in
`before_agent_start`, and pi counts as busy while a run starts, including
`before_agent_start`, so a message sent meanwhile goes into the starting run
([extensions](https://pi.dev/docs/latest/extensions), *Lifecycle Overview*):
the inbox's new items reach the model with the prompt
(`pi_and_opencode_are_told_new_items_at_a_prompt`). `title` goes to `pi.setSessionName`, and the input's
`session_title` is `pi.getSessionName()`, so the title is set only where it
changed, as for Claude Code. The conversation is pi's
`sessionManager.getSessionId()` and `getSessionFile()`, kept at a start and a
prompt; its id is a UUID, as pi draws one, and its file an absolute path, and
anything else reads as none.

Inside a session `godel bridge pi` says so on stderr where the installed file
is not as this build writes it (`godel's extension is not installed for pi;
run godel install pi`), and picks the conversation, then has its session own
the conversation's id, with `register`, before pi starts, so the extension's
hooks find it:

| kept conversation | pi runs | id registered |
|---|---|---|
| one pi can resume | `--session <file>` | the kept id |
| none, or one pi refused | `--session-id <new id>` | the new id |
| arguments that name one | the arguments alone | none |

A new id is a version 4 UUID from the kernel's random bytes, which pi's
`--session-id` accepts (letters, digits, `.`, `_` and `-`, starting and ending
with a letter or digit). A registration workspaces refuses (the id is another
session's, the daemon is down, or the session is not one it knows) is said in
one stderr line and pi starts anyway; its hooks then find no session until the
conversation is registered. If the kernel gives no random bytes, pi starts
with no id of godel's.

`godel bridge pi` resumes the kept conversation by its file, with
`--session <file>`, so pi opens exactly the session checked, never another
folder's of the same id, while
its session file is a plain file holding a message among its first 1,000
records and 16 MiB. A pi message is a record whose `type` is `message` and
whose `message.role` is `user` or `assistant`. It adds no `--session` or
`--session-id`, reads no kept conversation and registers nothing where
arg… name one with `--session`, `--session-id`, `--continue`, `-c`,
`--resume`, `-r`, `--fork` or `--no-session`. The resume is marked as for
Claude Code, so one pi refuses is not tried again, and starts under a new id.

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
godel install codex [--remove]
                            write godel's handlers into $CODEX_HOME/hooks.json
                            (~/.codex by default), or take them out
godel bridge codex [arg…]   exec codex resume <id> arg…, inside a session, the id
                            registered first; codex unchanged outside one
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

`godel install codex` writes the handlers into `$CODEX_HOME/hooks.json`,
`CODEX_HOME` defaulting to `~/.codex`, a file Codex reads at every start. Its
shape is Codex's own `HooksFile`: a `hooks` object, whose keys are events and
whose values are lists of matcher groups, each a `hooks` list of `{"type":
"command", "command", "timeout"}` handlers, and, besides, only an optional
`description` (Codex's loader refuses any other top-level key). godel adds one
group to each of the seven events above after the user's own, replacing any
handler of its own in either form, a launch-time `<godel> bridge hook codex` or
an installed one, of any path; the user's handlers, groups and other keys stay.
A file that is no JSON object, whose `hooks` is no object or whose event holds
no list is left as it is, with a one-line error and exit 2. The new text is
written beside the file, on disk, and renamed over it; `--remove` takes godel's
handlers out and the events and `hooks` they leave empty, and writes back what
remains, `{}` where nothing does; it never deletes the file. Codex runs a hook
that is not managed only once the user trusts it in `/hooks`, and keys that
trust to the hook's text, so each command is the same in every session: `<godel>
bridge hook --by-id codex`, and for `Stop` and `Interrupt` also `<godel> bridge
line --by-id codex`, the program quoted where it needs it, each with `timeout`
3, the most Codex allows a session's end and an interrupt, so it warns of no
clamp. Install prints `Open codex and trust godel's hooks once in /hooks.`;
until the user has, Codex runs and godel hears nothing from it. The commands
carry no `GODEL_PATH` and never read it: each finds its session by the
`session_id` in its input, and says nothing where none owns it. The line handler
reads the usage from the rollout `transcript_path` names, as the launch-time one
does, publishes it and prints nothing; it never runs a user's status line. Codex
runs a hook through the user's login shell, `$SHELL -lc`, so the profile's time
counts against it, and a profile that prints breaks a `Stop` hook's output.

`godel bridge codex`, inside a session, runs codex in its normal mode, on the
shared server with remote control, and passes no `-c` of any kind. The
conversation it runs, and what it registers (the session, as `codex`'s id):

```
kept conversation that can be resumed   register its id; codex resume <id> arg…
none, and the server answers            start a thread in the session's folder, named
                                        <project>/<label> (the session's path where
                                        workspaces does not list it); register its id;
                                        codex resume <id> arg…
none, and the server does not answer    codex arg…, nothing registered, and one line
                                        to stderr: codex's shared server is not
                                        reachable; this session runs unregistered,
                                        and its godel calls do not act as the session
arg… name a thread or a subcommand      codex arg… alone: nothing started or registered
```

The server is the socket
`$CODEX_HOME/app-server-control/app-server-control.sock`. A thread is started by
`thread/start` and named by `thread/name/set`, since an unnamed empty thread
cannot be resumed once the connection that started it closes; the whole exchange
is held to 5 s. The arguments name a thread of their own, or are no interactive
run, where any is `resume`, `fork` or `--last`, or the first word that is no
option, and no value of one of codex's options that takes one, is a codex
subcommand (`exec`, `review`, `mcp`, …). A prompt is neither: `godel bridge
codex "fix this"` runs `codex resume <id> fix this`. A registration that fails
(the id is another session's, workspaces does not answer) prints one line and
starts codex all the same. Every launcher whose arguments name a conversation of
the agent's own leaves it unregistered, and says so once: with no `GODEL_PATH`,
its godel calls do not act as the session (`says_unregistered`, in each
launcher's `…_args_name_is_neither_minted_nor_registered` test). Where
`hooks.json` lacks godel's handlers as this binary writes them, it prints
`godel's hooks are not installed for codex; run godel install codex`.

The hook prints what the agent is told as plain text, which Codex adds to the
model's context at a start and a compaction, and at a prompt, where a
`UserPromptSubmit` hook's plain stdout is added as extra developer context
([hooks](https://developers.openai.com/codex/hooks), *UserPromptSubmit*), so
the inbox's new items reach it there (`codex_is_told_new_items_at_a_prompt`).
Codex takes no title from a hook, so the session is not titled in Codex; its
label shows in godel.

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
`response_item` of type `message` whose role is `user` or `assistant`, its id
the thread's. A reopen resumes it, marked `resuming` first, as the table above
says.

### agy

agy, the Antigravity CLI, runs lifecycle hooks of its own
([hooks](https://antigravity.google/docs/hooks.md)): a command given one JSON
object on stdin, whose keys are camelCase (`conversationId`, `transcriptPath`,
`hookEventName`, `cwd`), that prints one JSON object. Hooks load from a
`hooks.json` in a plugin's folder, among other places, never from its
`settings.json`. So `godel install agy` writes one plugin, and `godel bridge
agy` starts agy in the session's conversation:

```
godel install agy [--remove]   write ~/.gemini/config/plugins/godel/{plugin.json,
                               hooks.json}, or delete them
godel bridge agy [arg…]        exec agy [--conversation <id>] --settings <line> arg…
                               with GODEL_AGY_HANDED=<a token the session owns>;
                               agy unchanged outside a session, but for an
                               inherited token, which it drops
```

agy loads every plugin in `~/.gemini/config/plugins` in every run. godel's
folder is `godel`; its `plugin.json` is `{name, version, description}`, the
description `godel: written by \`godel install agy\`; \`godel install agy
--remove\` deletes it`. A manifest named `godel` whose description begins
`godel: written by \`godel install agy\`` marks the folder godel's, whatever
build wrote the rest, so an install replaces an older one. Its `hooks.json` holds
one named hook, `godel`, running `<godel> bridge hook --by-id agy`, with
`timeout` 5, in seconds, as agy's shipped `hooks.md` gives a handler's
`timeout`, at each event below; a tool's event matches every tool (`*`).
Each file is written whole to a hidden name, synced and renamed over its place,
`hooks.json` before `plugin.json`, which makes the folder a plugin, so agy never
loads half of one; an install changes nothing where both are as it would write
them. A `plugin.json` without that mark is someone else's, and so is a
`hooks.json` with no `plugin.json` beside it that holds anything but the hook
named `godel`: install and `--remove` both refuse either, with one line and
exit 2, and leave the folder.
`--remove` deletes `plugin.json`, then `hooks.json`, then the folder if nothing
else is in it.

| agy event | the bridge |
|---|---|
| `SessionStart` | `Started` |
| `PreInvocation` with `invocationNum` 0, as a number or a numeric string (protojson writes an int64 either way), or none, as protojson leaves a zero out; any other value is a later call | `Prompted`: the turn's first model call |
| `PostToolUse` | `Ran` |
| `Stop` | `Stumbled` where `terminationReason` is `ERROR`, else `Stopped`: `MAX_INVOCATIONS` and the other limits read `Done`, as a turn that ended, and `USER_CANCELED`, the user's cancel, too |

A later `PreInvocation` of the same turn is no moment. A subagent's hook names
its own conversation and its root's, `rootConversationId`; one whose root is
not its own moves nothing, takes nothing and keeps no conversation. The hook
always prints one JSON object, since agy reads its output as one: `{}` where
there is nothing to say, as for a conversation godel does not own, or, at a
start, what the agent is told as a system message, and at a prompt, in a
project, the inbox's items new to it, as the other agents are told them:

```
AgyAnswer { injectSteps : [{ systemMessage : { systemMessage : Text } }] }
```

which agy keeps in the conversation. agy takes no title from a hook, so the
session is not titled in agy; its label shows in godel.

agy cannot start a conversation under an id it is given: `--conversation`
resumes one it knows and, for one it does not, starts a new one under an id it
draws. So, inside a session, `godel bridge agy` picks:

| kept conversation | agy runs | the session |
|---|---|---|
| one whose transcript holds a message | `--conversation <its id>` | owns a token it draws, and hands agy it |
| none | no id | owns a token it draws, and hands agy it |
| arguments that name one (`--conversation`, `-r`, `--resume`, `--continue`, `-c`) | the arguments alone | nothing registered or handed, and one stderr line says so |
| a subcommand first (`plugin`, `mcp`, `conversations`, …), which runs no session | the arguments alone | nothing, and nothing said |

The token is a UUID v4 the launcher draws for this launch alone, never a
conversation's id. It is handed to agy in `GODEL_AGY_HANDED`, no agent's id
variable, and agy's hooks inherit it; every path of the launcher, inside a
session or not, first drops one it inherited, so an agy started from an
agent's shell is never handed its parent's. The hook adds it to every agy
moment's input as `handed`. The first moment of a conversation no session
owns, carrying `handed`, renames the session the token names to that
conversation (`Renames`, as pi's `/new` does; see *The ids an agent
carries*), a start or, where a resume sends none, any other. The session then
owns the conversation's id in the token's place, so the token names nothing:
it is spent, and a later start carrying it, as an agy started from the agent's
shell or a `/new` inside the same agy, takes nothing. Spending it is one
workspaces call, `swap`, so of two moments carrying one token exactly one
renames the session and the other takes nothing. A token renames only while
its session's process runs: a launch whose agy ended with no moment leaves its
token unable to rename, and the kept conversation, untouched, is what the next
launch resumes. The token ties the
conversation to its own agy process, never to a folder: a moment with no
`handed`, as a plain agy's, takes nothing, whatever session waits, and two
sessions launched in one folder each keep their own. A later launch's token
replaces an unspent one, so a start lost to a crash leaves the next launch
tracking. A resume is not marked `resuming`: agy does not refuse an id it
cannot resume but starts afresh under an id of its own, which the token's
rename names all the same. An agy
message is a transcript record whose `type` is `USER_INPUT` or
`PLANNER_RESPONSE`. A registration workspaces does not take is said in one
stderr line, nothing is handed, and agy starts anyway. Where the plugin is not
as this build writes it, the launcher says `godel's plugin is not installed for
agy; run godel install agy`, registers nothing and hands nothing, since no hook
of godel's would run.

The status line is agy's own `statusLine` setting, a command given the session's
state on stdin ([status line](https://antigravity.google/docs/cli/statusline.md)).
The launcher gives it for that run only, with `--settings`, an inline JSON
object of `settings.json` keys that agy never saves, so the user's
`settings.json` is read and never written. agy does not say whether
`--settings` merges with the user's settings or replaces them, so the object
carries every key of the user's, with the line in place of theirs:

```
{<the user's keys>,
 "statusLine": {<the user's statusLine keys>, "type": "command",
                "command": "<godel> bridge line --by-id agy [--then <theirs>]",
                "enabled": true}}
```

`--then` carries the user's own command, run with `sh -c` as agy runs a status
line, unless they turned their line off (`enabled: false`). A `settings.json`
that is no JSON object gives agy none of the user's settings, said in one
stderr line. Where the arguments give `--settings` of their own, they are the
user's, and the launcher gives none. The line finds its session by the conversation's id,
the input's `conversationId`, else `conversation_id`, else `session_id`, its
older name, and publishes the usage, `cost.total_usd` and
`context_window.used_percentage`, and prints the session's line; outside a
session it prints the user's line, as Claude Code's does. agy's quota names no
window, so `limit_5h` and `limit_week` stay absent. agy has no hook for a
tool that waits for the user's confirmation; its status line input carries
`tool_confirmation_pending`, and where that is true the line also runs
`Asked { tool: "a tool" }`, so the session reads `Waiting`; where it is not
and the session reads `Waiting`, the confirmation was answered, and the line
publishes `Working`, keeping `worked` (`answered`).

agy sets `ANTIGRAVITY_CONVERSATION_ID` in the agent's shell, so the agent's
`godel` calls find the session by it.

### The ids an agent carries

The core's `identity` module reads which agent a call or hook comes from, by
the agent's own session id, and never does I/O. `VARS` names the variable each
agent's id is passed in: `CLAUDE_CODE_SESSION_ID` (claude), `PI_SESSION_ID`
(pi), `OPENCODE_SESSION_ID` (opencode), `CODEX_SESSION_ID` (codex) and
`ANTIGRAVITY_CONVERSATION_ID` (agy); never Codex's thread id. `carried` gives
the `(agent, id)` pairs a process's variables hold, and an empty or blank value
is no id. `hooked` gives the pair a hook's input carries: `session_id` for
claude and codex, none for a subagent's event (it has `agent_id`), the
`session` field godel's own pi extension and opencode plugin send, and for agy
`conversationId`, none where `rootConversationId` names another, or its status
line's `conversation_id`, else `session_id`.

`resolve` takes each carried pair beside the session workspaces keeps it under,
if any, which the caller looked up with workspaces' `whose`, and gives:

- `Root`, where none is carried;
- `Session`, where every known pair names one session, so one known id wins
  among unknown ones, as where Codex runs in a Claude Code session;
- `Unowned`, where some are carried and none is known; it names the agent and
  id, "codex session <id> is not a godel session; run it from a godel pane", and
  the caller may fall back to a path it was given;
- `Refused`, where known pairs name different sessions; no fallback applies.

`godel` reads `VARS` for each call and `godel guide`, and finds the caller in
the order [system design](../../docs/design.md) *Reach* gives. A hook finds its
session by its command's form:

```
<godel> bridge hook [codex]         GODEL_PATH, as each session's launch-time hooks
                                    name it; nothing where it is not set
<godel> bridge hook --by-id <agent> only the session workspaces keeps
                                    hooked(agent, input) under; never GODEL_PATH
```

The `--by-id` form serves a hook that is the same in every session: where the
input carries no id, workspaces owns none, or it does not answer, the hook
prints nothing and exits 0. `bridge-names-workspaces` makes `whose`, `take` and
`swap` as `/`, and `own` and `hand` as the session, each within 1 s from connecting to
its answer; an id workspaces cannot read as an identity names no session. A
`--by-id` hook is held to 2.5 s from its start, the `whose` and the moment's own
calls together, and prints nothing past it, so it ends inside Codex's 3 s, which
also counts its login shell's start. The launch-time forms keep only the
moment's own deadlines. `godel`'s `register` has a session own its agent's id.

A `--by-id` hook carries a session over from one conversation to the next in
the same place, as if the old one stopped and a new one started there.
`identity::handover` reads what an event does:

```
handover : agent × input → Hands | Takes { folder } | Renames { from } | none

claude  SessionEnd    reason clear | resume   Hands
claude  SessionStart  source clear | resume   Takes { cwd }
codex   SessionStart  source clear | resume   Takes { cwd }
agy     any moment    its root's own, handed  Renames { handed }
pi      session_start reason new, handed old  Renames { old }
```

`Hands`, for an id workspaces knows, has its session `hand` its id over
before the moment runs; the old id still names it until a start takes it.
`Takes`, for an id workspaces does not know, has the one session handing over
an id of the agent's in `folder` `take` the new id; the moment then runs as
that session, so a start keeps the new conversation and prints the start text.
A start from `startup`, a compact, which keeps its id, and a fork, which may
leave its parent running, take nothing; so does a subagent's event. An id
another session owns names that session, so a resume of it moves nothing.
Codex ends every session for the reason `other`, so no end of Codex's hands
over, and a Codex start takes only a session handed over some other way.
agy names no source for a start and no end at all, so nothing of agy's hands
over or takes; an agy start renames instead, as below.
The hand and the take are inside the hook's 2.5 s; a take workspaces made
after it keeps the conversation at the session's next prompt.

pi's `/new` ends one session and starts another in the same process, so its
extension sends `handed`, the id the process held before the switch, with the
new id as `session`. For an id workspaces does not know, `Renames` has
workspaces `swap` the old id for the new one on the session the old names,
while its process runs, in one call, which replaces the old and clears any
handing, and the moment runs as that session; of two moments carrying one old
id, exactly one wins, and the other is told nothing. An old id workspaces does
not know, or one of a session whose process has ended, a `handed` that is blank or equal to the new id, and any start that
is not a `new` rename nothing, and the hook prints nothing. No `hand` or
`take` is paired, as the one hook holds both ids. agy's first moment renames
the same way, its old id the token `godel bridge agy` handed its process in
`GODEL_AGY_HANDED`, which the hook adds to the input as `handed`; a moment
whose `handed` is missing, blank or its own id renames nothing, and so does
one whose token is spent, since it names no session, or whose launch has
ended unspent, since its session's process no longer runs.

### The guide

`godel guide` prints one page of at most 40 lines for the session a `godel`
call is made as, read as that session each time it runs:

- where it is: its project's label and path, its own label and path, its folder;
- who is nearby: the other sessions in its parent, each with its label, path and
  what it is doing, and the call that reads one's last report;
- what it may do: read at or below its parent, change only below itself, and
  in a project, its project's topics, and start, run, rename or end its
  project's plain processes, and read its project's inbox with `godel inbox
  list` and mark an item used with `godel inbox done ITEM`
  (`the_guide_names_inbox_list_and_done`);
- what to publish, `report`, `tasks`, `memory` and `facts`, each with when to use
  it and the exact `godel hub` calls, so the agent declares each topic it
  names; in a project, that its project's memory and facts are the same calls
  with `--owner <project>`, which any session in it may write or remove, with
  one such call. Each call is a line of its own with nothing after it but the
  project's `--owner`. A call names its topic, never a path: the hub takes the
  caller as a topic's owner where none is given, and the project's path is
  quoted for a shell where it needs it.
- where to find more: `godel guide board`, when the user asks for a live
  board, then `godel hub --help`, `godel workspaces --help`.

What the agent fills in is a bare word, `NAME` or `SESSION_PATH`, as are the
start text's `NAME` and `OWNER`, and the values are left as `...`, so a call
pasted unfilled holds no shell redirect.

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

A part that does not answer is left out: without workspaces the page shows the
path and no labels or siblings, and without the hub each running sibling reads
`running`. Outside a session, where that caller is `/`, it says it is meant to
run inside one and exits 1; where its agent's id is no session's and
`GODEL_PATH` is unset, or its ids name two sessions, it is refused as a call is,
and where workspaces does not say whose its ids are and `GODEL_PATH` is unset it
says so; each exits 1. A `GODEL_PATH` that is no path exits 64. The page names
no agent CLI, so it serves any agent that runs in a session; what is Claude
Code's alone, the hooks and the status line, stays in `godel bridge`. Its text
is the bridge core's, since it teaches the bridge's own topics and reads both
parts below it, and the runtime holds no part's rules.

### The board page

`godel guide board` prints, for the same session and at its real paths, how
its agent builds the user a live board: a small program that reads the hub's
topics and redraws in a pane of the project's tab. Past finding its caller it
reads neither the hub nor the tree. The page:

1. reads the topics with `godel hub subscribe --owner <project> --json`: each
   topic's shape (`Declared`) and each state's current value (`Published`),
   then `Live`, then each new shape, publish or removal; the stream never ends
   by itself, so an agent reading it stops at `Live`;
2. has the program run that subscribe, keep each topic's latest value, drop a
   removed one, draw a frame that says it is waiting for the hub until `Live`,
   so its pane is never blank, its first frame at `Live` and then after each
   event, and
   where the subscribe exits forget what it kept and subscribe again, since a
   fresh stream sends no removals; a board only reads. Given a file of events
   as its argument instead, it draws one frame of plain lines and exits, so it
   can be checked with no stream and read with no escape codes;
3. gives the rules every frame is drawn by, each one checkable in the output
   rather than a matter of taste, so a board fits and reads well on its first
   draw and not only after the user asks again: the size asked of the terminal
   before every frame, since an inherited `COLUMNS` or `LINES` can be stale,
   and taken from them only in the file check; no line wider than the
   columns less one, since `ESC[K` after a character in the last column
   erases it, and no frame longer than the rows, cut and folded rather than
   wrapped or run off; every control character in a value replaced with a
   space before it is measured or drawn, since values come from other
   sessions and a newline or escape in one would add rows or reach the
   user's terminal as written; a value of an unexpected type shown as
   missing, never a crash, since any session declares its own topics'
   shapes; widths by display
   width and capped by the pane; colour only with a meaning; and a frame
   redrawn in place and the terminal restored, so it neither flickers nor is
   left changed. The guards below pin each rule's words;
4. has it checked before it starts, on a sample of the stream seeded with long
   labels, control characters and more rows than fit, at a small size and at 24 by 80, the size a
   board starts at. The check call holds no shell redirect, so pasted unfilled
   it writes no file;
5. starts it as a plain process directly in the project, with
   `godel workspaces start <project> board '<command>' '"Plain"'`, never as a
   change to the agent's own interface. Only there does it read the whole
   project: a process reads at or below its parent, and a session in a project
   may start the project's plain processes. It runs in the project's folder,
   so the command gives the program's full path, `BOARD_FILE`, after its
   runner, `python3` in the page's example, which the check calls use too.
   Each start draws a new path, `BOARD_PATH`, the `"path"` of the JSON the
   start prints;
6. has the agent look at the running board before it tells the user it is
   done, with `godel screen BOARD_PATH`
   ([godel](../../docs/design.md#daemon)): its size, whether it has exited,
   as `exited CODE` or `exited signal N`, and its screen as text. A board starts at 24 by 80 and takes its pane's
   size only once a view shows the project's tab, so a look at 24 by 80, or
   at a blank frame, has not seen it in its pane: the agent looks again a few
   times, then asks the user to open the project's tab and looks again. A
   frame still blank at the pane's size is a bug in the board, since step 2
   draws a waiting frame, so the agent fixes it. It
   checks again at the size it sees, and ends, starts and looks at the board
   again until nothing overflows or is out of line, since a board checked
   only at sizes the agent chose can still wrap in the real pane. It reports
   done only once it has seen a frame at another size, or the user says the
   tab is open;
7. changes it by editing, checking, ending it at its `BOARD_PATH`, starting it
   again with the same call, and looking again at the new path that start
   prints: a start draws its path, and a run cannot bring back an ended
   process.

The board page is at most 77 lines, longer than the guide's one page, since
its drawing rules and the look at the running board, until it is seen at its
pane's size, are what it is for, and it is read only when a board is asked
for. Every line but a call is at most 79 display columns, so the page reads
whole in an 80-column terminal and keeps the rule it teaches; its title names
no path, so no session's path widens it. A call is never wrapped, so it stays
pasteable.

A session kept directly under `/` has no project: its board reads, and lives,
below the session. The guide's last line points to this page, so the guide
stays one page.

## 2. Guarantees

| property | failure it prevents | guard |
|---|---|---|
| **The bridge calls only as its agent** | one session writing as another | `HubTopics` is made only from a `Session`, read from `GODEL_PATH` or, for `--by-id`, from `whose`; `every_call_is_made_as_godel_path`, `moments_reach_the_real_hub`, `a_hook_resolves_its_session_from_the_input_id`, `godel_guide_names_the_session_its_agent_id_names` |
| **A clear or a resume carries its session over** | a session that loses its agent's id at `/clear` or `/resume`, or one that takes the id of a conversation in another folder, a fresh start or another session's | `clear_hands_the_session_to_the_new_id`, `a_resume_inside_a_pane_hands_the_session_to_the_resumed_id`, `a_start_in_another_folder_takes_nothing`, `a_fresh_start_with_no_handover_takes_nothing`, `a_resume_of_an_id_another_session_owns_moves_nothing`, `codex_takes_a_handed_session_at_a_clear_or_resume_start`, the labels: `claude_hands_over_at_a_clear_or_a_resume`, `a_start_after_a_clear_or_a_resume_takes_in_its_folder`, `codex_ends_for_no_reason_that_hands_over` |
| **A hook by id never acts as `GODEL_PATH`** | a session that carries `GODEL_PATH` and an id godel does not own firing each moment twice, once by its launch-time hook and once by the installed one | `a_hook_with_an_unknown_id_prints_nothing_and_exits_0`; the launch-time forms still read it: `a_codex_hook_still_reads_godel_path` |
| **A hook acts as its session wherever the agent runs it** | a session moved to a background job publishing nothing and taking no title, or calling as a session its environment names | `a_backgrounded_session_still_acts_as_itself`, `the_by_id_commands_keep_odd_words_whole` |
| **A conversation `claude` starts is its session's before the agent starts** | the agent's first moments finding no session | `a_new_claude_session_is_registered_before_claude_starts`, `a_resumed_claude_session_registers_the_kept_id` |
| **A conversation the arguments name is left alone** | an id the user chose registered as the session's, or overridden | `a_conversation_claudes_args_name_is_neither_minted_nor_registered`, `claudes_own_flags_are_recognised` |
| **A fork registers no id** | the session owning the id the fork left while the agent runs under another | `a_forked_claude_session_resumes_the_kept_one_and_registers_nothing`, `claudes_fork_flag_is_recognised` |
| **A registration that fails still starts the agent** | a taken id or a stopped daemon keeping the session from starting | `an_id_that_cannot_be_registered_still_starts_claude` |
| **A session whose hooks are not installed says so** | a session that silently publishes nothing | `claude_says_when_godels_hooks_are_not_installed` |
| **The status line is godel's inside godel and the user's outside it** | plain `claude` losing the user's line, or a session showing it | `the_installed_status_line_prints_godels_line_inside_godel_and_theirs_outside`, and godel's `the_status_line_outside_godel_prints_the_users_line` |
| **godel's own commands are recognised** | an install that adds a second hook, or takes away a user's | `godels_own_commands_are_recognised_whatever_program_runs_them` |
| **Outside godel the bridge does nothing** | plain `claude` publishing as the user | `no_godel_path_publishes_nothing` |
| **A moment never stops the agent** | a hub that is down, a failed call or a failed start holding up or breaking the session | `a_failed_call_still_exits_zero`, `a_hook_with_no_daemon_exits_0_within_a_second`, `a_by_id_hook_ends_within_codexs_limit_whatever_the_daemon_does`, `a_hung_workspaces_ends_an_identity_call`, `a_moment_never_exits_2` |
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
| **Settings name every moment** | a moment the table lists never reaching the bridge | `every_event_is_a_moment_the_bridge_reads`; the installed ones: godel's `install_keeps_the_users_hooks_and_status_line`, `a_missing_file_is_made` |
| **`godel install claude` keeps the user's settings and is reversible** | the user's hooks or status line lost, godel's added twice, a file Claude Code reads half written, or a file godel cannot edit rewritten | `install_keeps_the_users_hooks_and_status_line`, `install_twice_adds_nothing`, `remove_restores_the_file_exactly`, `unsettings_undo_settings`, `settings_twice_are_settings_once`, `godels_entry_from_another_place_is_replaced_not_added`, `an_install_replaces_godels_hook_from_another_place`, `a_file_that_is_no_json_is_left_alone`, `hooks_that_are_no_object_are_left_alone`, `a_moments_hooks_that_are_no_list_are_left_alone`, `a_godel_key_that_is_no_object_is_left_alone`, `a_linked_file_is_written_through_its_link`, `claude_config_dir_names_the_file`, `a_missing_file_is_made` |
| **Built-in memory is off in the agent `claude` starts** | two sources of memory | `claude_runs_without_auto_memory` |
| **What is told fits** | the rules lost to the harness's limit | `the_rules_always_fit` |
| **The start's rules are short and show no hub call** | instructions that crowd the agent's context all session | `the_start_rules_are_short_and_show_no_hub_call` |
| **The start's one call holds no shell redirect** | the memories' read call, pasted unfilled, writing a stray file | `the_rules_always_fit` |
| **The start text says who the agent is** | an agent that does not know its project or label | `the_start_names_the_session_by_its_labels_and_path`, `what_is_told_names_the_session_even_where_its_title_is_shown`, `a_session_is_named_after_its_label_and_a_rename_reaches_it` |
| **The start sends the agent to the guide** | the guide never found | `the_start_sends_the_agent_to_the_guide`, `godel_help_names_the_guide_and_screen` |
| **Nothing is said in both the start and the guide** | two copies that drift | `nothing_is_said_in_both_the_start_and_the_guide`, which finds a sentence repeated word for word, not one reworded |
| **The guide is one page** | a guide too long to read, however many sessions are nearby | `the_guide_fits_one_page_however_many_are_nearby`, `godel_guide_works_inside_a_session` |
| **The guide is read live** | a page that shows an old label or misses a sibling | `the_guide_shows_where_you_are_and_who_is_nearby`, `a_session_is_placed_with_its_folder_and_the_sessions_beside_it`, `godel_guide_works_inside_a_session` |
| **The guide's calls are the caller's** | an agent publishing to a path that is not its own, or one the shell splits, or a call line with more after it, or one whose placeholder a shell reads as a redirect | `the_guides_commands_use_the_callers_path`, `a_path_the_shell_would_split_is_quoted`, `the_guide_gives_the_reach_rule_at_the_real_paths`, `each_call_line_is_only_the_call`, `no_call_in_the_guide_holds_a_shell_redirect` |
| **The guide reads as the session, within its reach** | a guide that reads above the session or as the user | `the_guide_reads_its_place_and_the_shown_sessions_status_only`, `the_parent_is_watched_as_the_session`, `godel_guide_works_inside_a_session` |
| **The guide names no agent CLI** | a page that serves only one agent | `the_guide_is_agent_neutral` |
| **The board page's calls start a board that reads the project** | a board started below the session, which the hub refuses the project, or one pasted with a kind that is not JSON | `the_board_page_gives_each_call_at_the_projects_path`, `a_board_of_a_session_with_no_project_lives_below_it`, `godel_guide_board_gives_calls_that_start_end_and_restart_a_board` |
| **The board page needs no daemon** | a board page lost with the daemon down | `godel_guide_board_needs_no_daemon` |
| **A board is a plain process that only reads** | a board built into one agent's interface, one that publishes, or one stuck on a stream it never leaves | `the_board_is_a_plain_process_that_only_reads` |
| **The board page teaches a board that fits and reads on its first draw** | a board that overflows or wraps in its pane, loses the character in its last column, adds rows or writes escape codes from a published value, crashes on a value of another type, runs a cut value into the next column, runs off the bottom, misaligns its columns, keeps a stale size, flickers or scrolls, draws once per snapshot line, leaves the terminal changed, shows colour with no meaning, or a blank pane, before `Live` too | `the_board_page_teaches_a_board_that_fits_its_pane`, `the_board_page_has_control_characters_replaced`, `the_board_page_shows_a_value_of_another_type_as_missing`, `the_board_page_teaches_padding_and_alignment`, `the_board_page_teaches_drawing_a_whole_frame`, `the_board_page_draws_at_live_then_on_each_event`, `the_board_page_teaches_hierarchy_and_meaningful_colour` |
| **The board page has a board checked before it starts** | a board first seen broken by the user, a check of an empty or short sample, a check frame full of escape codes; a check call that, pasted unfilled, writes a stray file | `the_board_page_has_the_board_checked_before_it_starts` |
| **The board page has the running board looked at before it is done** | a board designed for a size its pane is not, reported done unseen, or done after a look at its start size, at an exited board or at a frame blank in its pane; a restarted board looked for at its old path | `the_board_page_has_the_board_looked_at_before_it_is_done`, `the_board_page_says_each_start_gives_a_new_path`, and the page's own look call run as the session on a started board, at 24 by 80 and again once a view's resize sets its pane's size, and on the new path a restart prints: `godel_guide_board_gives_calls_that_start_end_and_restart_a_board` |
| **The board page keeps its length and width** | a page too long to read, or one a long session path widens | `the_board_page_keeps_its_own_width_rule`, measured by `display_width` (`display_width_counts_columns_not_characters`), `the_board_page_gives_each_call_at_the_projects_path` |
| **The guide points to the board page** | a board an agent cannot find how to build | `the_guide_points_to_the_board_page` |
| **The guide teaches without the daemon, and only inside a session** | an agent left with nothing when a part is down, a page that claims to be live with nothing read, or a page printed for no session | `the_guide_without_workspaces_still_teaches`, `a_page_with_nothing_read_claims_nothing_live`, `a_guide_workspaces_cannot_place_reads_no_hub`, `godel_guide_without_a_daemon_still_teaches`, `godel_guide_outside_a_session_says_so` |
| **The core is pure** | a rule that cannot be tested without a hub or a harness | `bridge_core_is_pure` |
| **A deleted memory is never told** | stale text returning to the agent | `a_deleted_memory_stays_out` |
| **The agent is told its project's new inbox items, each once a session at a prompt** | an item the user sent that no agent hears of, a used item told again, or the same items repeated at every prompt | `inbox_told_at_start_lists_new_items`, `a_prompt_tells_only_new_items`, `a_prompt_with_nothing_new_tells_nothing`, `inbox_told_is_declared` |
| **What the inbox tells fits, one line an item** | an agent flooded, the text moved to a file it does not read, or an item's newline or escape adding lines | `inbox_told_fits_the_limit`, `an_items_text_stays_on_its_line` |
| **Only a session in a project has an inbox** | a session under `/` reading or keeping one | `a_session_without_a_project_has_no_inbox` |
| **The bridge reads the items the inbox writes** | a change to the inbox's shape leaving every agent untold, unseen | `every_inbox_item_reads_as_the_item_the_bridge_tells` (godel), `an_inbox_item_reads_what_the_inbox_core_writes` |
| **Each harness takes the inbox at a prompt** | new items reaching the agent only at its next start | `a_prompt_answer_names_user_prompt_submit`, `codex_is_told_new_items_at_a_prompt`, `pi_and_opencode_are_told_new_items_at_a_prompt` |
| **A start tells the session's memories, then its project's, and no one else's** | a session that never learns what its project kept, a project's memories shown as its own, a sibling's or a process's memories told, or a session under `/` told the user's | `start_loads_project_memories`, `start_without_project_memories`, `session_under_root_loads_no_project`, `project_memories_cut_short_stay_under_the_projects_line`, `below_takes_the_exact_owner_and_the_names_at_or_below`, `a_start_holds_its_own_memories_then_its_projects`, `a_session_writes_its_projects_memory_and_every_session_in_it_is_told` |
| **Every topic the bridge declares is the session's own** | the bridge writing its state into the project or `/` | `the_conversation_is_declared` |
| **The agent is named after the label** | a session the agent lists with no name, or with the name it had before a rename | `a_session_is_named_after_its_label_and_a_rename_reaches_it`, `a_session_is_titled_by_its_project_and_label`, `a_session_is_named_by_its_label_and_its_projects`, `a_session_kept_under_the_root_has_no_project` |
| **Only a start, a compaction and a prompt read the name** | a workspaces call at every tool moment | `a_start_a_compaction_and_a_prompt_read_the_name`, `a_start_and_a_prompt_set_the_title`, `no_other_moment_sets_a_title` |
| **A title the agent shows is not set again** | a rename written to the transcript at every message | `a_title_the_agent_shows_is_not_set_again`, `the_shown_title_is_read_from_the_hook_input` |
| **The name is read as the session** | one session reading as another | `the_parent_is_watched_as_the_session` |
| **A name that cannot be read only leaves the labels out: the title stays, and the agent is told its path** | a workspaces that is down, hung or does not list the session holding up the moment, changing the title, or leaving the agent untold | `a_session_workspaces_does_not_name_keeps_its_title`, `a_session_workspaces_does_not_list_is_not_named`, `a_watch_that_ends_before_live_fails_the_read`, `an_unknown_event_fails_the_read`, `a_hung_workspaces_ends_the_read`, `no_workspaces_is_a_failed_read`, `with_no_title_the_told_text_is_printed_as_it_is`, `what_is_told_names_the_session_even_where_its_title_is_shown` |
| **The two reads wait side by side** | a hung hub and workspaces holding a start for both deadlines in turn | `a_hung_hub_and_workspaces_hold_up_a_start_once` |
| **`pi` registers its conversation's id, inside godel only** | a pi session the hooks cannot find, an id minted or registered for arguments that name a conversation, or plain `pi` changed outside godel | `pi_execs_the_agent_under_an_id_it_registered`, `a_resumed_pi_session_registers_the_kept_id`, `a_conversation_pis_args_name_is_neither_minted_nor_registered`, `arguments_that_name_a_conversation_are_pis_own`, `a_missing_pi_exits_127` |
| **A registration that fails still starts pi, with one line** | a pi that does not start for a refused id or a down daemon, or one that fails silently | `an_id_that_cannot_be_registered_still_starts_pi` |
| **The launcher says where the extension is not installed** | a pi that runs with no godel extension and no word of it | `pi_says_when_godels_extension_is_not_installed` |
| **Each pi event gives its moment** | a pi session whose status the hub never shows, or a shutdown into a new session read as its end | `every_pi_event_gives_its_moment`, `a_dialog_with_no_title_waits_on_its_kind`, `a_shutdown_into_another_session_ends_nothing`, `another_event_or_another_agent_is_no_pi_moment`, `pi_moments_reach_the_real_hub`, `the_extension_listens_to_every_event_it_reads` |
| **The extension carries pi to the hub** | an extension that loads and does nothing, tells the model nothing, or loses a run's end | `the_extension_carries_pis_events_to_the_hub`, `the_extension_names_the_session_after_its_label`, `pi_moments_carry_the_pi_session` |
| **The extension speaks for its pi's id alone** | a pi outside godel, or in a session's environment but unowned, getting text, a title or a status; or the extension reading `GODEL_PATH` | `the_extension_does_nothing_for_a_pi_godel_does_not_own`, `the_installed_extension_is_marked_and_reads_no_godel_path` |
| **A pi `/new` goes on as the same session** | a cleared pi session lost to godel until relaunch, or one that takes another's id | `a_pi_new_session_hands_over_by_its_old_id` (godel and bridge) |
| **A launch-time extension keeps working** | a pi session that carries `GODEL_PATH` losing its hooks | `an_extension_started_before_the_upgrade_still_reaches_the_hub` |
| **`godel install pi` is atomic, godel's own, and reversible** | half a file loaded by pi, someone else's `godel.ts` replaced or deleted | `install_pi_writes_and_removes_the_extension`, `pi_coding_agent_dir_names_the_folder`, `a_file_that_is_not_godels_is_never_replaced_or_removed` |
| **A hung godel never holds pi up** | a stuck call, or a child it left holding the output, freezing pi, which awaits its handlers | `a_hung_godel_never_holds_pi_up` |
| **A reopened pi session resumes its conversation** | a pi session coming back fresh, or a session file with no message, a Claude Code transcript or a refused resume tried at every start | `a_reopened_pi_session_resumes_its_conversation`, `a_pi_conversation_is_its_session_id_and_file`, `a_pi_message_is_a_user_or_assistant_record`, `a_kept_pi_conversation_is_resumed_by_its_session`, `a_conversation_pis_args_name_wins` |
| **What the hook prints for pi is one object** | the extension reading half an answer | `what_the_hook_prints_for_pi_is_one_object` |
| **pi's usage reaches the hub** | a pi session with no cost or context shown | `pis_usage_is_its_cost_and_context`, `pis_line_publishes_its_usage` |
| **The extension runs the program it names** | an extension that runs another godel | `the_extension_runs_the_program_it_names` |
| **A title and what is told go out as one object** | the harness reading the output as plain text and dropping the title | `a_title_is_printed_as_one_hook_output_object` |
| **`codex` registers the id of the thread it resumes, inside godel only** | a Codex session its hooks cannot find, a thread started or registered for arguments that name one, a `-c` override that puts Codex in embedded mode, an unnamed thread, or plain `codex` changed outside godel | `a_new_codex_session_is_registered_and_resumed_by_id`, `the_codex_launcher_passes_no_config_overrides`, `a_codex_whose_args_name_a_thread_starts_and_registers_none`, `a_codex_prompt_is_resumed_in_the_new_thread`, `args_that_name_a_thread_are_left_alone`, `a_missing_codex_exits_127` |
| **A codex without its shared server still runs, and says so** | a session that cannot start for want of a server, or one that runs unregistered unsaid | `a_codex_that_finds_no_server_runs_as_it_is_and_says_so`, `a_folder_that_is_no_text_is_an_err_not_a_panic` |
| **The launcher says where godel's hooks are missing** | a Codex session that runs and is never heard from, unsaid | `codex_says_when_godels_hooks_are_not_installed` |
| **Codex's installed line reads its rollout and prints nothing** | a Codex hook input read as Claude's status line, an all-empty usage published, or a line printed into a `Stop` hook's output | `codexs_installed_line_publishes_the_rollouts_usage_and_prints_nothing` |
| **`godel install codex` keeps the user's hooks and is reversible** | the user's handlers, groups or keys lost, godel's handlers added twice, a file Codex refuses written, or a file left half written | `install_codex_keeps_the_users_hooks_json`, `install_codex_replaces_godels_handlers_from_another_form_or_place`, `a_remove_never_deletes_hooks_json`, `a_hooks_json_that_is_no_hooks_file_is_left_alone`, `codex_home_names_the_folder` |
| **The handlers are one text in every session** | the user asked to trust Codex's hooks again at every session | `the_handlers_run_this_godel_by_id_the_same_in_every_session`, `a_program_with_a_quote_stays_one_word`, `godels_own_handlers_are_known_in_either_form` |
| **Each Codex event gives its moment** | a Codex session whose status the hub never shows, or a subagent's moving it | `every_codex_event_gives_its_moment`, `a_subagents_moment_moves_nothing`, `every_event_the_hooks_name_is_read`, `codex_moments_reach_the_real_hub` |
| **A reopened Codex session resumes its conversation** | a Codex session coming back fresh, a rollout with no message or a refused resume tried at every start, or the user's own subcommand overridden | `a_reopened_codex_session_resumes_its_conversation_and_registers_it`, `a_codex_conversation_is_its_session_and_rollout`, `a_rollout_message_is_the_users_or_the_assistants` |
| **Codex's usage is what its rollout records** | a Codex session with no context or limits shown, or a limit read from the wrong window | `the_last_token_count_gives_the_usage`, `limits_are_read_by_their_window_not_their_place`, `a_rollout_with_no_token_count_gives_no_usage`, `codexs_line_publishes_the_usage_its_rollout_holds` |
| **A usage is what the harness gives** | a status line read as opencode's usage, or the reverse | `the_status_line_publishes_usage`, `opencode_line_publishes_its_usage` |
| **`opencode` registers its conversation's id, inside godel only** | an opencode session the plugin cannot find, an id minted or registered for arguments that name a conversation, a private server or a config the launcher sets, or plain `opencode` changed outside godel | `opencode_execs_the_agent_under_an_id_it_registered`, `a_resumed_opencode_session_registers_the_kept_id`, `a_conversation_opencodes_args_name_is_neither_minted_nor_registered`, `opencode_runs_without_godel` |
| **A registration that fails still starts opencode, with one line** | an opencode that does not start for a refused id or a down daemon, or one that fails silently | `an_id_that_cannot_be_registered_still_starts_opencode` |
| **The launcher says where the plugin is not installed** | an opencode that runs with no godel plugin and no word of it | `opencode_says_when_godels_plugin_is_not_installed` |
| **The opencode plugin acts only for a session godel owns** | plain opencode, or a session of the user's own, publishing as the user; or the plugin reading `GODEL_PATH` | `the_plugin_does_nothing_for_an_opencode_godel_does_not_own`, `the_plugin_reads_no_godel_variable_and_asks_by_id` |
| **Each opencode moment carries its own session** | a moment sent as another session, or as the one the TUI started on | `opencode_moments_carry_their_session`, `two_sessions_on_one_server_resolve_apart` |
| **The opencode plugin reports only the sessions its TUI hosts** | two TUIs on one server each telling a session's start and moments | `a_plugin_reports_only_the_sessions_its_tui_hosts`, `the_plugin_reports_only_sessions_its_tui_hosts` |
| **A start text waits for a session that does not exist yet** | a fresh session's start text lost | `a_start_text_waits_for_a_fresh_session_to_exist` |
| **A launch-time plugin keeps working** | an opencode session that carries `GODEL_PATH` losing its hooks, or its moments told twice | `an_opencode_plugin_started_before_the_upgrade_still_reaches_the_hub`, `a_moment_with_no_owner_is_the_sessions_its_id_names` |
| **`godel install opencode` is atomic, godel's own, and reversible** | half a file loaded by opencode, a `cli.json` with comments or a `plugins` that is no list rewritten, someone else's plugin folder replaced or deleted, or a user's file not given back | `install_opencode_edits_and_restores_the_config`, `a_list_godel_made_goes_when_it_empties_and_theirs_stays`, `a_cli_json_with_comments_is_left_alone`, `a_cli_json_that_is_no_json_is_left_alone`, `a_plugins_key_that_is_no_list_is_left_alone`, `a_plugin_folder_that_is_not_godels_is_never_replaced_or_removed`, `opencodes_config_folder_follows_its_own_variables` |
| **The opencode plugin acts only for the sessions it moves** | a subagent writing one status | `a_child_session_moves_nothing`, `a_moment_with_no_owner_is_the_sessions_its_id_names` |
| **A stuck hook never holds up opencode** | a hung hub | `the_plugin_bounds_every_call`: every call dies at 5 s |
| **A kept opencode id is only an id** | a value in a session's reach read as a flag | `an_opencode_id_that_is_no_id_is_refused` |
| **Every kept Claude conversation still reads** | an upgrade losing every open session's history | `a_held_conversation_reads_back` |
| **opencode's rules are testable without opencode** | rules only a JS test could reach | the plugin forwards and decides nothing but which sessions its TUI hosts; every other rule is in `bridge/src/opencode.rs`, and `bridge_core_is_pure` holds the core to types |
| **An opencode session is named after its label** | opencode's own title replacing the label's | `the_plugin_undoes_a_rename` |
| **The exit publishes `Ended`** | a closed session reading `Working` forever | `the_plugin_forwards_every_moment` (`session_end` on cleanup) |
| **Each agy event gives its moment** | an agy session whose status the hub never shows, a later model call read as a new prompt, or a subagent's moving it | `every_agy_event_gives_its_moment`, `a_subagents_moment_moves_nothing`, `every_event_the_hooks_name_is_read`, `agy_moments_reach_the_real_hub` |
| **A new agy conversation goes on as its own session** | an agy session whose hooks never find it, since agy draws its id after it starts; a start taken by another session in the same folder, or by a plain agy; a lost start leaving the session untracked | `a_new_agy_session_is_renamed_by_the_id_its_launcher_handed`, `two_new_agy_sessions_in_one_folder_each_keep_their_own`, `a_relaunch_after_a_lost_start_still_tracks`, `an_agy_start_renames_the_id_its_launcher_handed`, `a_hook_carries_the_id_its_launcher_handed`, `a_conversation_agys_args_name_is_neither_handed_nor_registered` |
| **The token agy is handed is one launch's, spent once by its first moment** | an agy the agent starts from its shell, or a `/new` inside agy, renaming its parent session away from its conversation; two moments racing on one token both renaming it; a token outliving a launch that ended unspent; a resumed agy sending no start left untracked; a nested launcher passing an inherited token on | `of_two_moments_with_one_token_one_alone_renames`, `a_token_whose_launch_ended_unspent_claims_nothing`, `swap_passes_a_running_sessions_identity_on_once`, `swap_passes_nothing_from_a_session_whose_process_has_ended`, `a_reopened_agy_session_resumes_its_conversation_by_id`, `a_resume_agy_forgot_renames_the_session_to_agys_new_id`, `a_new_or_resume_inside_a_resumed_agy_moves_nothing`, `a_nested_agy_launcher_drops_an_inherited_token`, `an_agy_start_renames_the_id_its_launcher_handed` |
| **An agy launcher that cannot register says so and hands nothing** | a session that runs untracked unsaid, or a plugin-less agy registered under an id no hook will use | `an_agy_session_godel_cannot_name_says_so`, `an_agy_without_godels_plugin_registers_nothing_and_says_so` |
| **A reopened agy session resumes its conversation** | an agy session coming back fresh, or a transcript with no message of agy's resumed | `a_reopened_agy_session_resumes_its_conversation_by_id`, `an_agy_conversation_is_its_id_and_transcript`, `an_agy_message_is_a_user_input_or_a_planner_response`, `a_kept_agy_conversation_is_resumed_by_its_id` |
| **Arguments that name an agy conversation, or a subcommand, are agy's own** | a `--conversation` or `-c` the user gave overridden, or an id registered for a run that is no session | `args_that_name_a_conversation_or_a_subcommand_are_agys_own`, `a_conversation_agys_args_name_is_neither_handed_nor_registered` |
| **The agy hook always prints one object** | agy reading no output, or half of one, as a failed hook | `what_the_hook_prints_for_agy_is_always_one_object`, `an_agy_hook_outside_godel_prints_an_empty_object` |
| **agy's line publishes its usage, and a waiting tool reads `Waiting` until answered** | an agy session with no cost or context shown, one waiting on the user that reads `Working`, one answered that reads `Waiting`, or a line read as another conversation's | `agys_status_line_gives_its_cost_and_context`, `a_pending_tool_confirmation_asks`, `a_confirmation_no_longer_pending_works_again`, `agy_hooks_carry_the_conversation_id_and_its_line_the_session_id`, `agys_line_publishes_its_usage_and_a_pending_confirmation_waits` |
| **agy's status line is godel's only in a session, and the user's file is never written** | the user's agy settings rewritten, or their line lost | `the_launch_settings_put_godels_line_in_front_of_the_users`, `the_agy_launcher_shows_the_users_line_outside_godel`, `args_that_set_settings_are_left_alone` |
| **`godel install agy` is atomic, godel's own, and reversible** | half a plugin loaded by agy, someone else's `godel` plugin or lone `hooks.json` replaced or deleted, an older godel's plugin left in place, or a user's file in the folder removed | `install_agy_writes_and_removes_the_plugin`, `agys_hooks_are_written_before_the_manifest_that_makes_them_a_plugin`, `the_agy_plugin_is_marked_last_and_unmarked_first`, `an_agy_plugin_folder_that_is_not_godels_is_never_replaced_or_removed`, `a_hooks_json_that_is_not_godels_is_never_replaced_or_removed`, `an_older_godel_plugin_for_agy_is_upgraded`, `a_file_the_user_put_in_the_agy_plugin_folder_stays`, `the_plugin_is_known_by_its_manifest` |
| **The agy plugin runs this godel by id** | a plugin that runs another godel or reads `GODEL_PATH` | `the_hooks_run_this_godel_by_id_for_every_event` |
| **`agy` runs the agent, unchanged outside godel** | a session that does not start, or plain `agy` changed | `agy_runs_unchanged_outside_godel`, `a_missing_agy_exits_127`, `agy_says_when_godels_plugin_is_not_installed` |

## 3. Behaviour

**The agent's built-in memory is off.** `godel bridge claude` sets
`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` ([memory](https://code.claude.com/docs/en/memory.md)),
so a session's memories have one source. Everything else about the agent stays
the user's: godel's hooks sit in the user's settings beside their own and
any project's, which Claude Code runs together.

**What is told fits the harness's limit.** A hook's text past 10,000 characters is
moved to a file, with a short preview in its place. The rules come first, then
the tasks and last report, then all memories if they fit, the session's own
before its project's, within the limit less the room the inbox's header and
count need; then the inbox's items that fit. Otherwise each memory's name and title follow in the same
order, the project's under their line, as many as fit, and the agent reads the
rest with `godel hub latest` or `subscribe`. The memories are read as two
`subscribe`s up to `Live`, one at the session and one at its project, each kept
to the topics of exactly that owner whose name is at or below `memory`, so a
process's topics below the session, or a sibling's, are never told.

**The stock shapes stay fixed.** A new declare replaces a shape, so the bridge's
next declare would undo any the agent changed. What the agent grows are the separate `facts`
topics.

**Delete is a publish.** A state keeps only its latest value, so `Deleted` erases
a memory's text. Only its name stays, and it is never told.

**The bridge observes; it does not enforce.** A `Missing` report is marked, and
the agent is not sent back. That costs no tokens: `Stop` compares two `Seq`s the
hub holds, and no model runs.

**An upgrade reaches a session's topics at its next message.** A hook runs
the `godel` at the path installed, so
until the daemon restarts its calls find no daemon of that build and do nothing.
After it, the session's topics keep their declared shapes until `UserPromptSubmit`
declares the new ones, and an agent that read the old guide gets `Mismatch`
until it runs the guide again. The bridge treats a status, memory or
conversation it does not know as none, and tells the agent its tasks and last
report as they stand.

## 4. Open assumptions

- **A handover pairs an end and a start by agent and folder alone,** with no
  window in time: a session whose clear never reached a start stays handing
  over, and the next clear or resume of its agent in its folder, in any
  terminal, takes it. The folder is compared as text, so a start whose `cwd`
  spells the session's folder another way, through a symbolic link, takes
  nothing. Claude Code is taken to run a clear's end hook before the next
  start's.
- **A session `claude` starts with `--fork-session` is not known by its id,**
  since Claude Code draws the fork's id itself and a fork's start takes
  nothing; its `--by-id` hooks find no session until it is reopened.
- **A Codex `/clear` or `/resume` inside a session hands nothing over,** since
  Codex names no end's reason; its `--by-id` hooks then find no session for
  the new conversation, and reopening the session resumes the one before it.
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
- **Loading memories reads the owner's whole subtree and filters on the client,**
  so a project with many sessions makes the start's read longer, and one past
  its deadline tells no project memories.
- **A connection that fails while opening is tried again by the next call,** so a
  read can fail and a later one succeed. A `Stop` can then miss `worked` and mark a
  missing report `Ok`, which no later moment corrects, and a `Waiting` can lose
  `worked`.
- **`line` without `--by-id` outside godel has no test of its own;** it makes
  the same `GODEL_PATH` check as `hook`, which `no_godel_path_publishes_nothing`
  pins.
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
- **A plain process below a session writes the session's topics,** memories
  included, as the hub's access rule lets it, and one directly in a project
  writes the project's memories and facts as a session there does.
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
- **A process the agent starts that fires moments with the conversation's
  `session_id` and without `agent_id`** would move the session's status and
  conversation as its own. A background job running the
  session's own conversation does, as it should; no other has been seen.
- **A background job finds the daemon from the environment of the user's
  terminal, not the session's,** so its moments reach the daemon only where
  every process of the user finds the same runtime directory
  ([design](../../docs/design.md), *Open assumptions*); elsewhere they do
  nothing.
- **In a background job only the hooks and the status line find the session,**
  by the id in their input. The agent's own `godel` calls there have no
  `GODEL_PATH`, so they call as the session its id is kept under, are refused
  where no session owns it, and call as the user where they carry no id
  ([design](../../docs/design.md), *Open assumptions*), and its built-in memory
  is on again, since `claude` sets `CLAUDE_CODE_DISABLE_AUTO_MEMORY` only in the
  environment it execs the agent with.
- **The status line's shell is not named by the harness**
  ([status line](https://code.claude.com/docs/en/statusline.md)); its command is
  quoted for a POSIX shell, as a hook's is for `sh -c`.
- **Of a session's topics, only `status` has a reader that relies on its
  shape** ([mux](../../mux/docs/design.md)): its `state` tags are a contract,
  checked by godel test `every_bridge_status_reads_as_its_activity`. The other
  topics are read by hand, through `godel hub latest`.
- **A folder the harness does not trust, or `disableAllHooks`, silences the bridge.**
- **The user's status line shows only outside godel;** inside a session godel's
  line takes its place. A status line a project's or a managed settings file
  sets wins over the user's, and godel's line is then not shown.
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
- **The kept memories are the session's and its project's.** A new session
  starts with its project's, and without another session's own.
- **A project's memories and facts have no author and no lock:** two sessions
  that publish one at once leave the later, and either may delete or remove what
  the other wrote.
- **The installed hooks and status line have not run in real Claude Code;**
  their commands have been run as `sh -c` runs them. Claude Code is taken to
  read `CLAUDE_CONFIG_DIR/settings.json` where that is set, else
  `~/.claude/settings.json`, and to give a status line's command its
  `session_id`.
- **`StopFailure` has not been seen firing;** the rest of the moments, the
  session's path reaching hooks and the agent's commands, a project's hooks kept
  beside the bridge's, usage with both limits, and memories told and deleted
  across a restart were seen with real Claude Code, started by the frontend's
  keys. A conversation kept and resumed, keeping its id, was seen with real
  Claude Code run by `godel bridge claude -p`; a resume of an interactive
  session reopened from the frontend has not been seen. A session moved to a
  background job was seen with Claude Code 2.1.319 to keep its settings; the
  hooks that find it by id have not run in a real background job.
- **pi has been run only as a stand-in.** The extension's events, its
  context, `sendMessage`, `setSessionName` and `setStatus` follow pi 1.5.2's
  documentation and types, and are exercised by a node stand-in that loads
  the file `godel install pi` writes; a real pi, with a model, has not yet run
  it. The global extensions folder, the id `--session-id` takes and the
  `session_start` events follow pi 1.5.2's source, not a run.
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
  the id or the resume, so pi reads them as a prompt. The frontend
  starts sessions without arguments; a command the user gives may hold any.
- **A start whose answer comes after the deadline tells the model nothing,**
  as a backlog behind a slow hub can make it; the next start or compaction
  tells it again.
- **A pi outside godel runs the extension too,** as it is global: one short
  process for each event, which finds no session and prints nothing.
- **A pi launched with the launch-time extension** keeps it, which reads
  `GODEL_PATH`, until it is relaunched; the installed extension finds no
  session for its id, so no event is told twice.
- **A `/new` hands over only what the process held:** the extension keeps the
  last id in `globalThis`, so a pi that never started the extension in the
  process (a `/new` first thing after a reload) renames nothing and the session
  goes untracked until it is relaunched.
- **A pi session needs `node`'s runtime only as pi does;** the extension
  imports nothing but `node:child_process`.
- **The hub's store is not encrypted,** so a secret an agent publishes would sit
  in it; the rule against that is only text.
- **What is told at a prompt has been seen in no real harness;** each follows
  the harness's documentation read on 2026-12-06, cited above.
- **opencode's synthetic message at a prompt can start a run of its own:** it
  starts the agent unless it is busy ([API](https://opencode.ai/docs/server/),
  `session.synthetic`), so where a turn ends before the hook answers, the new
  items start another turn.
- **A prompt whose `inbox-told` read fails tells every new item again,** as one
  that reads none; a start whose inbox read fails keeps an empty `inbox-told`,
  so the next prompt tells every new item.
- **`inbox-told` is published before the harness shows the answer:** the hook
  marks the items told, then prints them. Where that answer is lost, the hook
  killed at the harness's timeout or by opencode's plugin at 5 s, those items
  are marked told yet never seen, until the next start tells every new item.
  The item is not lost: it stays `New` in its project and in `godel inbox list`.
- **A compaction tells every new item and keeps nothing,** so an item first
  told there is told again at the next prompt.
- **Each prompt in a project reads the project's whole inbox,** a `subscribe`
  up to `Live`, inside the moment's one deadline; a hub too slow for it tells
  nothing new at that prompt.
- **opencode's `permission.asked` payload** is taken from the API schema (`title`,
  `type`); no probe asked for a permission.
- **A plugin cleanup means the TUI is going:** whether a reload also disposes the
  plugin, letting a running session read `Ended`, is unverified.
- **opencode's synthetic message** exists on the TUI client and carries the start
  text; its rendering and lifetime in context were not inspected.
- **Codex reads `hooks.json` as its source says,** the shape above taken from
  its loader (`codex-rs/hooks/src/engine/discovery.rs`, `HooksFile` in
  `codex-rs/config/src/hook_config.rs` and `HookEventsToml` in
  `codex-rs/protocol/src/hooks.rs`); no run has shown that it lists godel's
  handlers in `/hooks`, that the trust holds for the next run, or that a hook's
  `session_id` is the id of the thread godel started and named.
- **`godel bridge codex` starts a thread by the shared server's protocol as a
  probe found it,** `thread/start {cwd}` then `thread/name/set`; a Codex that
  changes either leaves its sessions unregistered, said on stderr.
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
- **opencode's TUI plugin API is young** (its OpenTUI peer moved 0.5 to 0.6);
  the adapter is kept thin: it forwards, filters by hosted session, and applies
  the answer.
- **opencode has been run only as a stand-in.** The plugin loads from a
  `plugins` entry in `cli.json`, the config folder follows `OPENCODE_CONFIG_DIR`
  and `XDG_CONFIG_HOME`, `data.listen` carries every session's events, `/new`
  goes to the home route, and the shell tool sets `OPENCODE_SESSION_ID`; these
  follow opencode v2's documentation, source and binary, and a node stand-in
  loads the plugin, not a real opencode.
- **Which sessions a TUI hosts is read from its argument and its route:** a
  session shown only by a route the plugin cannot read, and not named by
  `--session`, is not reported; a session two TUIs both show is reported by
  both.
- **A `/new` in opencode is not followed:** see above; the session goes
  untracked after it until relaunched.
- **An opencode outside godel runs the plugin too,** as it is global: one short
  process for each event of a session it shows, which finds no session and
  prints nothing.
- **agy has been run only as a stand-in.** The hook events, their camelCase
  input and output, the plugin folder, `--settings`, the status line's input
  and `ANTIGRAVITY_CONVERSATION_ID` follow agy 1.5.25's documentation, its
  release notes and strings in its binary; agy 1.5.25 was seen to list and
  validate the plugin `godel install agy` writes, in a home with no sign-in. No
  agy with a model has run a hook of godel's, since agy runs no hook before its
  sign-in.
- **agy has no end, compaction or permission hook.** A closed agy session
  keeps the status its last moment left, until the tree shows it stopped; it is
  never `Ended`. A compaction tells the agent nothing again: what the start told
  it is a system message agy keeps, which a compaction may summarize away. A
  tool waiting for the user's confirmation reads `Waiting` only through the
  status line, which agy runs while it draws its interface, so not in `-p`
  runs, and `Waiting` lasts until the next moment.
- **`SessionStart` is taken to fire once per conversation, before its first
  model call,** so a resumed conversation may send none: it then keeps its
  conversation at its next prompt, and is told nothing new, its start text
  already in the conversation.
- **`invocationNum` is taken to count the model calls of one turn from 0,** as
  its documentation says; a `Stop` hook of the user's own that keeps the agent
  going may start a count again and read as a new prompt.
- **agy's hook processes are taken to inherit agy's environment,** so they see
  `GODEL_AGY_HANDED`; agy documents a plugin hook's added variables, not what
  it keeps. Where they did not, no moment would rename the session from its
  token, and the session would run untracked, resumed or not.
- **A resumed agy is untracked until its first moment,** since the session
  owns the launch's token, not the kept id, until a moment carrying the token
  renames it: a status line drawn before it shows the user's line.
- **How agy applies `--settings` has not been seen:** its help says only "a
  JSON object of settings.json keys, inline or as a file path", and its shipped
  docs say nothing more, so the launcher passes every key of the user's
  settings. Whether the line it gives replaces theirs, and whether the user's
  keys are applied twice harmlessly, needs a signed-in agy to see.
- **An agy `/clear`, `/new` or `/resume` inside a session is not followed,**
  since agy names no source for a start, and the token handed is spent by
  then and names no session: the new conversation goes untracked until the
  session is
  relaunched, which resumes the last conversation it kept.
- **`ANTIGRAVITY_CONVERSATION_ID` is taken to name the main conversation in
  its shell;** where a subagent's shell carries the subagent's own id, which no
  session owns, the `godel` calls made there are refused as unowned.
- **agy's quota is not a plan limit:** its buckets name no window, so
  `limit_5h` and `limit_week` stay absent.
- **The user's agy status line is read only from `~/.gemini/antigravity-cli/settings.json`;**
  a line set elsewhere, such as an admin's, is not shown outside godel in a
  session's run.

## 5. Deferred

- Sending the agent back once when it skips a report, if `Missing` shows too many
  gaps.
- The agent's calls as tools, through wire's `Describe`. Agents use
  `godel <part> <call>` until then.
- The board, and a key on it that deletes a memory.
- Following an opencode `/new`, if opencode's session-created event ever names
  the session it replaces.
- opencode's own todo tool feeding the session's `tasks`.
- opencode's usage line drawn in its footer.
- Driving opencode over ACP.
- A Codex session titled after its label, if Codex lets a hook name its thread.
- Codex's cost, which its rollout does not record.
- Allowing godel's runtime directory in Codex's sandbox, so the agent's calls
  need no approval, if the user wants their sandbox opened for it.
- An agy session titled after its label, if agy lets a hook name its
  conversation.
- Following an agy `/clear` or `/resume`, if agy's start names its source.
