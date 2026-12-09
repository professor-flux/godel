# bridge — conventions

The one blessed way each pattern of the bridge's own code is done. What spans
the parts is in the root [conventions](../../docs/conventions.md).

## Crates

Where each lives is in the root [Crates](../../docs/conventions.md#crates)
block; what each does:

- `bridge`: moments, `step`, what the agent is told, its project's inbox items
  read by their shape, the guide's page and the board's, the settings, the
  conversation kept and resumed, the session's name, the `Topics` and `Names`
  ports.
- `bridge-topics-hub`: the `Topics` port, in the hub.
- `bridge-names-workspaces`: the `Names` port, in workspaces: a `watch` of the
  session's parent, read up to `Live`, giving the session's place; and, beside
  the port, the identity calls `whose`, `own`, `hand` and `take`.

`godel` reads a moment from stdin and drives the core; it reads the kept
conversation, and whether its transcript holds a message, before it execs the
agent; and it prints the guide for `godel guide` and the board page for
`godel guide board`.

## Stack

| Concern | Choice | Why |
|---|---|---|
| the core | a pure `step` from a moment and what the hub holds to what to publish and tell | every rule is tested without a harness or a hub |
| the hub | through wire's client, as the session the hook resolves (the one its `--by-id` input id names, or the launch-time `GODEL_PATH`), within one deadline for the moment, the start or the guide | the bridge has the session's reach and no more, and a stuck hub cannot hold up the agent |
| workspaces | read through wire's client, as the session the hook resolves, within a deadline of its own: at a moment that can set the title or tells the agent, beside the hub's calls; for the guide, before the hub's, while the hub's deadline already runs | the name costs no call at a tool's moment, and neither a moment nor the guide waits out both deadlines in turn |
| a failed call | is left behind, the moment exits 0, and the agent is still told what it can be | a hook's failure must not reach the agent |
| harness settings | installed once in the user's own settings by `godel install claude`, each hook `bridge hook --by-id claude` with a short `timeout`, and the status line `bridge line --by-id claude`, showing the user's own outside godel; `godel bridge claude` registers its conversation's id before it starts | the commands are the same in every session, so the agent needs no path set for it and a hook acts as its session in whatever environment runs it; plain `claude` runs them too, and they do nothing there but show the user's line |
| Codex's hooks | installed in `$CODEX_HOME/hooks.json` by `godel install codex`, each `bridge hook --by-id codex`; `godel bridge codex` passes no `-c` and runs `codex resume <id>` on a thread it started on Codex's shared server | the commands are one text in every session, so the user trusts them once, since Codex keys its trust to a hook's text, and the id in each hook's input finds the session |
| opencode's plugin | installed by `godel install opencode`: `tui.js` and `package.json` in `godel-opencode` in opencode's config folder, listed in `cli.json`, forwarding each event to `bridge hook --by-id opencode` | opencode's TUI loads what its `cli.json` lists in every run, and the plugin does nothing for a session godel does not own, so every rule stays in the core |
| agy's plugin | `plugin.json` and `hooks.json` in `~/.gemini/config/plugins/godel`, written by `godel install agy`, each hook `bridge hook --by-id agy`; the status line given per run with `--settings`, never written to the user's `settings.json` | agy loads every plugin of that folder in every run and reads hooks only from a `hooks.json`, and a run's own settings leave the user's file as it is |
| pi's extension | `extensions/godel.ts` in pi's agent folder (`~/.pi/agent`), written by `godel install pi`, forwarding each event to `bridge hook --by-id pi` | pi loads every file of that folder in every run, and the extension does nothing for a session godel does not own, so every rule stays in the core |
