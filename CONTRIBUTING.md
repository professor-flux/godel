# Contributing

Thanks for wanting to help. godel is early and built by one person, so the
easiest way in is to **open an issue first** for anything bigger than a small
fix, and say what you would like to change and why.

## Build and check

You need Rust; `rust-toolchain.toml` pins the version, and `rustup` installs it
for you. Then:

```sh
git config core.hooksPath .githooks   # format and lint on commit, the full gate on push
scripts/check.sh                      # formatting, lints, tests, cargo deny, shellcheck
```

`scripts/check.sh` is the one gate: CI runs the same script on every pull
request, on Linux and on macOS, and the Linux job, `check`, must pass before a
pull request is merged. It needs `cargo install --locked cargo-deny`,
`shellcheck` (`brew install shellcheck`, or your package manager's) for the
shell scripts, and on Linux a running user service manager (`systemd --user`).

## How the code is laid out

Read [AGENTS.md](AGENTS.md) and [docs/conventions.md](docs/conventions.md)
before changing anything. Each part (`wire`, `hub`, `workspaces`, `mux`,
`bridge`) has its own `docs/design.md` and `docs/conventions.md`, which are its
contract; the root `docs/` covers the `godel` binary and what spans the parts. A
change that alters a part's behaviour updates its contract in the same pull
request.

## Pull requests

- One change per pull request, with its tests and docs.
- The title is the squashed commit's subject: `<part>: <what changed>`,
  imperative, at most 72 characters, no trailing period; `godel` for the root
  or several parts. For example `hub: keep a series' last entry on restart`.
- Pull requests are squash-merged once the check passes and the maintainer
  approves.

## Releasing

The maintainer releases from `main`:

1. Bump `version` in `godel/Cargo.toml`, run `cargo build` so `Cargo.lock`
   follows, and merge that as a pull request.
2. Tag the merged commit and push the tag:
   `git tag v0.2.0 && git push origin v0.2.0`.

The tag starts `.github/workflows/release.yml`, which refuses a tag that is
not `v` and godel's version or whose commit is not on `main`, builds the
binaries for macOS and Linux, on Apple silicon, Intel and arm64, and publishes
them as a GitHub release with a `SHA256SUMS` file and notes listing the commits
since the last tag (the first release's notes say only that, with the install
line). A tag with a `-`, as `v0.2.0-rc.1`, is published as a pre-release, so
`install.sh` does not take it as the latest. If the workflow fails, re-run it:
over a release that already exists it uploads the files again and publishes
it, should the failed run have left it a draft.

## Licence

godel is licensed under [Apache-2.0](LICENSE). By submitting a contribution you
agree it is licensed under the same terms, as section 5 of the licence says.
