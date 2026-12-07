<div align="center">

# godel

**Live dashboards into everything your agents are doing.**

[License: Apache-2.0](LICENSE) · [Design](docs/design.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [For agents](AGENTS.md)

https://github.com/user-attachments/assets/2f4e5b18-fc4f-490c-9f9f-b31aa219f96e

</div>

Run many coding-agent sessions at once, in workspaces that stay alive. Tell
your agents what to keep track of, and ask any of them for a board: it builds
one in a pane, in whatever shape you want, and it stays live as they work.

- **Many sessions, kept alive.** Projects and the agent sessions in them live
  in a tree, survive closing the window, and start again where they were.
- **You decide what is tracked.** Agents report what you ask for, in a shape you
  describe: a PR's status and why it is blocked, an experiment's score, a job
  application's next step.
- **You decide how it looks.** A board is a small program an agent writes on
  request: a kanban, a leaderboard, a timeline. Ask for a change and it redraws.
- **Live, not polled.** A board subscribes to the hub, so it redraws the moment
  any agent publishes anything it shows: no refresh, no polling, no stale view.
- **Works with the agents you use:** Claude Code, Codex, opencode, pi and agy.

## How it works

```
  your agents                    the hub                     your boards
  ───────────                    ───────                     ───────────
  dev/feature-a  ──┐                                    ┌──▶ dev: kanban of PRs
  dev/feature-b  ──┼─ report ──▶ typed topics, kept ────┼──▶ research: top ideas
  research/runs  ──┘  as they      and live             └──▶ job hunt: next steps
                      work
```

Every topic in the hub has a declared shape (a JSON Schema). That is what makes
a board cheap: an agent asked for one reads the shapes, knows exactly what each
topic holds, and writes a program that subscribes to them. Nothing is scraped
from a screen and nothing is guessed.

godel is one daemon that holds the first three, and a bridge for each agent:

| Part | Holds |
|---|---|
| **hub** | the topics your agents and boards publish and subscribe to |
| **workspaces** | the tree of projects, sessions and processes, kept alive |
| **mux** | your views of the tree: tabs and panes, drawn in your terminal |
| **bridge** | what teaches each agent to report into the hub |

## Quick start

godel runs on macOS (launchd) and Linux (systemd), on Apple silicon, Intel
and arm64. The Linux builds need glibc 2.35 or newer (Ubuntu 22.04, Debian 12,
or later).

```sh
curl -fsSL https://github.com/professor-flux/godel/releases/latest/download/install.sh | sh
godel                    # open the view
```

The script comes from the latest release and installs that release's `godel`
for your machine: it checks the download against the release's `SHA256SUMS`
and puts `godel` in `~/.local/bin`, naming each step before it starts. Then it
asks, one question at a time, whether to start the daemon as your user service
(`godel install`) and to hook up each agent it finds on your `PATH`
(`godel install claude`, and likewise `codex`, `opencode`, `pi` and `agy`), and runs
each step you say yes to with the `godel` it just installed. Set
`GODEL_SETUP=all` to run them all without asking, or `GODEL_SETUP=none` to run
none; with no terminal to ask at, it runs none and prints the steps for you to
run. Set `GODEL_VERSION=0.1.0` for another release (an older one may lack a
step the script offers; that step fails and says so), or `GODEL_INSTALL_DIR`
for another folder. It never asks for root. It needs curl 7.52 or newer
(macOS 10.13, Ubuntu 18.04). Its output has colour and symbols only where it
is a terminal, `NO_COLOR` is unset or empty, and `TERM` is set and not
`dumb`; else it is plain words.

If another `godel` is already in use, as an older `cargo install` left, first
on your `PATH` or run by your daemon, the script names it and asks whether to
switch your daemon and agents to the new one, `no` by default; no leaves them
as they are and prints the commands to switch later, and `GODEL_SETUP=all`
never switches. Once switched, put `~/.local/bin` first on your `PATH` or
remove the old one (`cargo uninstall godel`): the daemon answers only the
`godel` it runs, and a `godel` it refuses says which one it runs and how to
switch.

To upgrade, run the script again, and say yes to `godel install`, which
restarts the daemon on the new binary; until then the old daemon keeps
running, and answers only its own build. An upgrade asks this as before,
even where an older `godel` comes first on your `PATH`.

From source, with Rust 1.95 or newer:

```sh
cargo install --locked --git https://github.com/professor-flux/godel godel
```

In the view, `Ctrl+Space` opens the menu, and a guide of every key shows
above the bar at the foot; every key there can be clicked, and a right click
on a row, a tab or a pane shows what it can do. Make a project (`Ctrl+Space`,
then `w`, then Enter), start a session in it (`Ctrl+Space`, then `a`, then
Enter), and work as you normally would. `Ctrl+Space`, then `Space` finds any
project or session by a few letters of its name; `Ctrl+Space`, then `:` runs a
command by name; `Ctrl+Space`, then `?` lists every key. Then ask the agent
for something like:

> For every PR you open, track its status, why it is blocked, and the
> reviewer's feedback. Then build me a live board of it in a new pane.

## Make your own board

You never have to write this yourself; it is what an agent does when you ask.
A topic is declared once with its shape, then published to as work happens:

```sh
godel hub declare facts/pr/142 --owner /PROJECT '{"kind":"State","shape":{
  "type":"object","required":["title","status"],
  "properties":{"title":{"type":"string"},
    "status":{"enum":["open","review","blocked","merged"]},
    "blocked_by":{"enum":["ci","review","conflict","me"]},
    "feedback":{"type":"array","items":{"type":"string"}}}}}'

godel hub publish facts/pr/142 --owner /PROJECT \
  '{"title":"auth refresh","status":"blocked","blocked_by":"ci","feedback":[]}'
```

A board is any program that subscribes and draws. The hub sends it every
publish as it happens, from every agent in the project, so it redraws on each
one. This one keeps each PR's latest state and redraws whenever any PR is
published:

```python
import json, subprocess

hub = subprocess.Popen(["godel", "hub", "subscribe", "--owner", "/PROJECT", "--json"],
                       stdout=subprocess.PIPE, text=True)
prs = {}
for line in hub.stdout:
    event = json.loads(line)
    if "Published" in event and event["Published"]["topic"]["name"].startswith("facts/pr/"):
        published = event["Published"]
        prs[published["topic"]["name"]] = published["entry"]["value"]
        print("\033[2J\033[H", end="")
        for name, pr in sorted(prs.items()):
            print(f'{name[9:]:>5}  {pr["status"]:<8} {pr.get("blocked_by", ""):<9} {pr["title"]}', flush=True)
```

`godel guide`, run inside a session, shows the session's project path, who is
nearby, what it may read and change, and the exact calls to publish.
`godel hub --help` lists every call.

## Status

godel is early and built by one person for daily use. It runs every day on
macOS; the Linux service is written but not yet run on a real machine. Expect
the shapes of the built-in topics and the command line to change.

## For agents

Working on this repository? Read [AGENTS.md](AGENTS.md) and
[docs/conventions.md](docs/conventions.md) before making changes.

## License

[Apache-2.0](LICENSE).
