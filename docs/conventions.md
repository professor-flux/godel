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
| command line | `clap` (derive), in `godel` only | one command-line surface |
| serialization | `serde`, `serde_json` | the data on every seam is JSON |
| seam wire | JSON-RPC 2.0, one object per line, over a Unix socket, framed by `tokio-util` `LinesCodec` with a maximum length | a standard any tool can speak; a socket reaches only this machine |

A part's own libraries (terminal, layout, agent protocol) are named in that part's
conventions.

## Crates

```
Cargo.toml          workspace: members, shared dependency versions, lints
hub/                library
workspaces/         library
mux/                library
bridge/             library
godel/              binary: wires the parts; every OS process godel starts runs it
```

- **Every part is a library; `godel` is the only binary.** Why: parts are reused
  as code but run as one executable, one per role (`godel hub`, `godel mux`, …).
- **A part's manifest names only the parts below it in the dependency order**
  (design, invariant 2), and uses only what that part exports at its root. Why:
  Cargo then refuses any other dependency at build time.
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
- **Unit tests sit beside the code; tests across a part's seam go in its `tests/`.**
  Why: seam tests use only what other parts can use.

## Checks

- **`scripts/check.sh` is the one gate:** `cargo fmt --check`, `cargo clippy
  --all-targets -- -D warnings`, `cargo test`, `cargo deny check`. Humans, hooks and
  agents all run it. Why: one command means everyone passes the same bar.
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
