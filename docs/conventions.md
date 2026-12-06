# godel — conventions

The one blessed way each pattern that spans the parts is done. Each part's own
`docs/conventions.md` holds the patterns that are only its own and links here.

## Stack

| Concern | Choice | Why |
|---|---|---|
| language | Rust, stable, edition 2024, pinned in `rust-toolchain.toml` | one toolchain for every part, every machine and every agent |
| async runtime | tokio | the agent tool protocol's Rust SDK requires it; one runtime for all parts |
| errors | `thiserror` in libraries, `anyhow` in `godel` only | a library's errors are part of its seam; only the binary may erase them |
| logging | `tracing`; the subscriber is set up in `godel` only | libraries emit, the binary decides where it goes |
| daemon | one user service, restarted when it stops: on Linux the systemd unit `godel/godel.service`, on macOS the launchd agent `godel/godel.plist`, each a template the binary carries | the user's service manager already supervises and restarts; godel adds no supervisor |
| install | the binary from `install.sh` (a release, checked against its `SHA256SUMS`, into a folder of the user's, plain POSIX `sh` so it runs before anything else is installed) or `cargo install`; then `godel install`, for a first install and every upgrade; `godel install <agent> [--remove]` for an agent's own config, as pure edits in `agents.rs` and one atomic writer (the whole file beside it, synced, renamed over it); a file that is not godel's is left alone, and what is godel's is known by a marker or by its command's form | one command wherever the binary lives, the service files stay the one source of how the daemon runs, and an install or a remove leaves the user's own entries as they were and no agent loading half a file |
| codex's shared server | a hand-written WebSocket client over its Unix socket, in `godel`: one upgrade, masked text frames, the accept key unchecked because the socket is the user's own; it adds `base64` and tokio's `io-util` to `godel` | one thread started and named is the only call, so no WebSocket crate is needed, and only the user can reach the socket |
| command line | wire's `Parts::read`, in `godel`, built from the calls' one description; no argument parser crate | the command line and any agent tools read words through one reader, never written twice |
| serialization | `serde`, `serde_json` | the data on every seam is JSON |
| seam wire | JSON-RPC 2.0, one object per line, over a Unix socket, as [wire](../wire/docs/design.md) defines; framed by `tokio-util` `LinesCodec` with a maximum length, in `wire-rpc-socket` only | a standard any tool can speak; a socket reaches only this machine; the framing's runtime stays out of every core |

A part's own libraries (terminal, layout, agent protocol) are named in that part's
conventions.

## Crates

```
Cargo.toml                    workspace: members, shared dependency versions, lints
wire/                         foundation: the call format, types only
wire/adapters/rpc-socket/           crate wire-rpc-socket: serves any core, and calls any part
hub/                          core
hub/adapters/rpc-socket/            crate hub-rpc-socket
hub/adapters/datastore-sqlite/      crate hub-datastore-sqlite
hub/adapters/live-tokio/            crate hub-live-tokio
hub/adapters/clock-system/          crate hub-clock-system
workspaces/                   core
workspaces/adapters/rpc-socket/     crate workspaces-rpc-socket
workspaces/adapters/tree-hub/       crate workspaces-tree-hub
workspaces/adapters/<port>-<adapter>/   crate workspaces-<port>-<adapter>
mux/                          core
mux/adapters/rpc-socket/            crate mux-rpc-socket
mux/adapters/views-hub/             crate mux-views-hub
mux/adapters/frontend-tui/          crate mux-frontend-tui
inbox/                        core
inbox/adapters/topics-hub/          crate inbox-topics-hub
inbox/adapters/intake-telegram/     crate inbox-intake-telegram
bridge/                       core
bridge/adapters/topics-hub/          crate bridge-topics-hub
bridge/adapters/names-workspaces/    crate bridge-names-workspaces
godel/                        binary: wires cores to adapters; every OS process godel starts runs it
```

- **Every part is a core crate, and each adapter its own crate named
  `<component>-<port>-<adapter>`,** in `<component>/adapters/<port>-<adapter>/`.
  The port is what the core needs or offers (`datastore`, `live`, `clock`,
  `terminal`, `screen`, `scope`, `holders`, `tree`, `ids`, `views`, `topics`,
  `names`, `frontend`, `intake`, `rpc`);
  the adapter is what fills it (`sqlite`, `tokio`, `system`, `pty`, `vt100`,
  `systemd`, `macos`, `urandom`, `tui`, `socket`), or the part or service it
  reaches, as `telegram` in `inbox-intake-telegram` and
  `hub` in `workspaces-tree-hub`. Every core is served by its own
  `<component>-rpc-socket`, which implements `wire-rpc-socket`'s `Handler` for
  it. Why: a name says which core it serves and which port it fills, a
  second adapter for a port sits beside the first, and one session owns a
  component's directory whole.
- **Every crate is a library; `godel` is the only binary.** Why: parts are reused
  as code but run as one executable, one per role (`godel daemon`, a holder, `godel [view <name>]`).
- **A core's normal dependencies name no part's crate but `wire`** (design,
  invariant 2), and no runtime, socket, store or terminal crate (invariant 6);
  pure libraries such as `serde` or `thiserror` it may name. Its dev-dependencies
  may name its own adapters, so one test suite runs against each. An adapter's
  dependencies name no part's crate but its own core's, `wire`, `wire-rpc-socket`, and the
  cores of parts below its own in the dependency order, of which it uses only the
  contract they export at their root, beside the crates its port needs. Why:
  Cargo then refuses any other dependency at build time, no core reaches an
  adapter or another part, and only the adapters at a border change when a part
  below changes.
- **Dependency versions live once, in the root `[workspace.dependencies]`;** a
  part names a dependency with `workspace = true`. Why: no two parts drift onto
  different versions of one crate.
- **A new dependency is added only when a task needs it, and named in the
  change.** Why: every crate is code we run and must keep updated.

## Code

- **Lints live in the root `[workspace.lints]`:** `unsafe_code = "forbid"`, clippy
  `all` and `unwrap_used` denied outside tests. Why: one rule set, and the
  long-running processes fail by returning errors, never by panicking.
- **Public items of a part's root are documented** (`missing_docs` warned). Why: a
  part's root is its seam, and the seam is a contract.
- **An adapter that reaches another part is tested against a stand-in of that
  part,** served on `wire-rpc-socket` with the part's own `describe()`. Why:
  every call it makes is checked against the part's contract, and a stand-in can
  be made to hang, fail or stop on cue.
- **Unit tests sit beside the code; tests across a part's seam go in its `tests/`.**
  Why: seam tests use only what other parts can use.

## Checks

- **`scripts/check.sh` is the one gate:** formatting, lints, tests, `cargo
  deny` and `shellcheck` over the shell scripts, and on Linux it needs a
  running user service manager. Humans, hooks and agents all run it, and CI
  runs it on every pull request and every push to `main`
  (`.github/workflows/check.yml`), on Linux as the job `check` and on macOS as
  `check-macos`. Why: one command means everyone passes the same bar, on both
  systems godel runs on.
- **A release is a pushed tag `v<godel's version>`, or a release candidate
  `v<godel's version>-rc.<n>`, on a commit of `main`;**
  `.github/workflows/release.yml` builds `godel` for aarch64 and x86_64 macOS
  (both on an Apple-silicon runner, x86_64 cross-compiled) and x86_64 and
  aarch64 Linux (on Ubuntu 22.04 runners, so glibc 2.35 is the floor), packs
  each as `godel-<tag's version>-<target>.tar.gz` with `godel` and `LICENSE`
  at its top, stamps `install.sh` with the tag's version
  (`scripts/stamp-install.sh`, which fails the run if the stamp does not take),
  and publishes them with a `SHA256SUMS` of all of them and, as notes, the
  commit subjects since the release before (`scripts/release-notes.sh`: a
  release's since the last release, past its candidates; a candidate's since
  the last tag of either kind); a tag with a `-` is a pre-release, and a run
  over a release that exists uploads its files again and publishes it if it
  is a draft. Only its publishing job may write to the repository; every
  action is pinned by commit, as in every workflow. Tests hold these: the
  stamp script (`a_stamped_copy_installs_its_own_release`,
  `a_stamp_that_does_not_take_fails`); that the workflow runs it on
  `dist/install.sh` before `SHA256SUMS` is written, sums `install.sh` with
  the archives, and uploads `dist/*`
  (`the_release_stamps_its_installer_and_sums_it`); the notes script
  (`a_releases_notes_run_from_the_last_release_and_a_candidates_from_any_tag`,
  `a_first_release_after_candidates_is_a_first_release`) and that the
  workflow writes the notes with it
  (`the_release_notes_come_from_the_notes_script`). The rest, the tag checks,
  the builds, the targets, pre-releases, re-runs and permissions, is held by
  the workflow's own steps, not by a test. The steps a maintainer follows are
  CONTRIBUTING's release checklist. Why: a
  user installs without Rust, a checksum proves the download, the installer
  comes from the release whose binary it installs, and a tag that disagrees
  with the version or is not on `main` is refused before anything is built.
- **Formatting is `rustfmt` with no config file.** Why: the default is what every
  Rust reader expects; nothing to argue about.
- **`cargo deny` checks advisories and licences.** Why: a known-vulnerable or
  wrongly licensed crate is caught before it lands.
- **Git hooks live in `.githooks/`, enabled with `git config core.hooksPath
  .githooks`:** `pre-commit` runs the format and lint steps, `commit-msg` checks the
  message format, `pre-push` runs the whole gate. Why: fast checks on every commit,
  the full gate before code leaves the machine, with no hook-manager dependency.

## Git

- **Commit subjects are `<part>: <what changed>`**, imperative, at most 72
  characters, no trailing period, a blank line before any body; `godel` for the
  root or several parts. Why: the log reads per part.
- **Every change reaches `main` as a pull request, squash-merged; the PR title is
  the squashed commit's subject**, in the same format. Why: `main` holds one commit
  per change, each with its docs and tests, so it never shows a half-done state.
  GitHub's `main` ruleset enforces it: no direct push, force-push or deletion,
  linear history, squash only, the `check` job passing; an admin may merge a pull
  request past a failing check.
- **Nothing is merged without the user's approval.** Why: the user owns what
  becomes the shared history.

## Agents

- **Every agent is bound by the same files, whatever its harness:** `AGENTS.md` for
  instructions, the git hooks and `scripts/check.sh` for enforcement. No
  harness-specific configuration is committed; a harness's own directory is
  gitignored. Why: a rule that lives in one harness's settings binds only that
  harness.
- **Each agent works in its own git worktree, never the shared checkout.** Why:
  parallel agents never edit the same files.
