# bridge — conventions

The one blessed way each pattern of the bridge's own code is done. What spans
the parts is in the root [conventions](../../docs/conventions.md).

## Crates

Where each lives is in the root [Crates](../../docs/conventions.md#crates)
block; what each does:

- `bridge`: moments, `step`, what the agent is told, the guide's page, the
  settings, the conversation kept and resumed, the session's name, the `Topics`
  and `Names` ports.
- `bridge-topics-hub`: the `Topics` port, in the hub.
- `bridge-names-workspaces`: the `Names` port, in workspaces: a `watch` of the
  session's parent, read up to `Live`, giving the session's place.

`godel` reads a moment from stdin and drives the core; it reads the kept
conversation, and whether its transcript holds a message, before it execs the
agent; and it prints the guide for `godel guide`.

## Stack

| Concern | Choice | Why |
|---|---|---|
| the core | a pure `step` from a moment and what the hub holds to what to publish and tell | every rule is tested without a harness or a hub |
| the hub | through wire's client, as the caller `GODEL_PATH`, within one deadline for the moment, the start or the guide | the bridge has the session's reach and no more, and a stuck hub cannot hold up the agent |
| workspaces | read through wire's client, as the caller `GODEL_PATH`, within a deadline of its own: at a moment that can set the title or tells the agent, beside the hub's calls; for the guide, before the hub's, while the hub's deadline already runs | the name costs no call at a tool's moment, and neither a moment nor the guide waits out both deadlines in turn |
| a failed call | is left behind, the moment exits 0, and the agent is still told what it can be | a hook's failure must not reach the agent |
| harness settings | passed inline by `godel bridge claude` with `--settings`, each hook with a short `timeout`, and each command setting the session's `GODEL_PATH` itself | one binary; no file to install, plain `claude` stays untouched, and a hook acts as its session in whatever environment runs it |
| Codex's hooks | passed by `godel bridge codex` as `-c` overrides, each command the same in every session and reading `GODEL_PATH` from the environment Codex passes on | no file to install, plain `codex` stays untouched, and the user trusts the hooks once, since Codex keys its trust to a hook's text |
| opencode's plugin | written under the runtime directory, named after a hash of its text, loaded with `OPENCODE_CLI_CONFIG_CONTENT`, and forwarding each event to `godel bridge hook` | no file to install, plain `opencode` stays untouched, and every rule stays in the core |
