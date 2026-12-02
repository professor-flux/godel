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

The maintainer releases from `main`, following this checklist.

**Versions** are 0.x SemVer: a minor bump (0.2.0) for a release with
features, a patch (0.2.1) for one with fixes only.

**When:** on demand, once a batch of user-visible changes has landed on
`main`.

**Steps**, for version `X.Y.Z`:

- [ ] Bump `version` in `godel/Cargo.toml` and run `cargo build` so
      `Cargo.lock` follows, in the batch's last pull request or in one of its
      own, and merge it.
- [ ] Tag a release candidate on the merged commit of `main` and push it:
      `git tag vX.Y.Z-rc.1 && git push origin vX.Y.Z-rc.1`.
- [ ] Once its release is published, install it with the candidate's own
      installer, which is stamped with the candidate, so the stamp is what
      is tried:
      `curl -fsSL https://github.com/professor-flux/godel/releases/download/vX.Y.Z-rc.1/install.sh | sh`.
      It says `installing godel X.Y.Z-rc.1`; `godel --version` shows
      `godel X.Y.Z (<commit>)`, where `<commit>` is the start of the tagged
      commit's hash (`git rev-parse vX.Y.Z-rc.1`). Then try `godel install` and
      open the view (`godel`). A fix means a new candidate, `-rc.2`, on the
      fixed commit.
- [ ] Tag the same commit `vX.Y.Z` and push it.

A tag starts `.github/workflows/release.yml`, which refuses a tag that is
not `v` and godel's version, or a candidate `v<version>-rc.<n>` of it, or whose
commit is not on `main`. It builds the binaries for macOS and Linux, on Apple
silicon, Intel and arm64, stamps a copy of `install.sh` with the tag's version
(failing the run if the stamp does not take), and publishes them as a GitHub
release with a `SHA256SUMS` file listing all of them and notes listing the
commits since the release before, written by `scripts/release-notes.sh`: a
release's since the last release, past its candidates, and a candidate's since
the last tag of either kind (the first release's notes say only that, with the
install line). The users' install line,
`curl -fsSL https://github.com/professor-flux/godel/releases/latest/download/install.sh | sh`,
fetches the latest release's installer, which installs that release. A tag with
a `-`, as `vX.Y.Z-rc.1`, is published as a pre-release, so it is never the
latest. If the workflow fails, re-run it: over a release that already exists it
uploads the files again and publishes it, should the failed run have left it a
draft.

## Licence

godel is licensed under [Apache-2.0](LICENSE). By submitting a contribution you
agree it is licensed under the same terms, as section 5 of the licence says.
