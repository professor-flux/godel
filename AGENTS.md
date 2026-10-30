# Agent Instructions

The body of this file is a verbatim copy of the environment-wide baseline at
`~/Work/config/AGENTS.md`, vendored here so this repository is self-contained
for any agent that reads a repository-root `AGENTS.md`. Keep it verbatim.
Project-local rules go in the final section and in the canonical docs.

---

## Baseline (vendored)

## Scope and Precedence

Project-local instructions and canonical project docs extend this file and win on
conflict. When a local rule conflicts with this one, follow the local rule and say
so. This file holds only what is true in every project.

## Approval Boundaries

Do not create, delete, publish, post, commit, push, or run destructive or
outward-facing commands unless the user asked for that action. Approval for one
action does not extend to the next.

When the user asks for investigation, review, planning, or a proposal, stop at that
deliverable and wait for approval before implementing.

## Before Acting

Load the relevant local instructions, canonical docs, and nearby code before
editing or answering. Load what bears on the task, not everything.

Follow the patterns the repo already has. If live code and canonical docs disagree,
stop and report the drift — do not normalize it silently.

## Making Changes

Make the smallest coherent change that solves the problem. No drive-by refactors,
speculative abstractions, compatibility shims, or new dependencies unless the task
requires them or the user approves. Match the surrounding code's idiom.

## Design Stance

First judge whether the work will evolve. A one-off or a repetitive script with no
future can be simple and direct — do not over-engineer it.

When the work will grow or change — even as a prototype — define the system before
building it: model the domain so invalid states cannot be represented, push
invariants into the type system so they hold by construction rather than by runtime
checks or convention, and prefer pure functions with side effects confined to the
edges. Plans and design for evolving work must reflect this.

Before a design is final, walk a few of its most important flows through it,
step by step: what the user or a caller does, and what each part does in
return. Fix every gap the walk exposes; a step the design cannot answer is a
gap, not a detail for later.

## Canonical Documentation — the Human–Agent Contract

Canonical docs are the contract between human and agent: the human-reviewed source
of truth for what the system must be. Documentation drift is a defect.

Two documents, in `docs/`:

1. **`design.md`** — what the system is and why: scope and what it deliberately is
   not, governing invariants, shape and seams, and each decision beside the thing it
   justifies.
2. **`conventions.md`** — the one blessed way each recurring pattern is done, with a
   one-line why.

When a repo holds several projects, components, or sub-systems, the root `docs/`
holds the overall contract and each part holds its own pair, linking up rather than
repeating it. A part's docs state its own contract, behaviour and imports only —
never the inner workings of a part it uses or one that uses it; read those from
that part's own docs. An optional `docs/reference/` holds facts about external systems the
project depends on, each with its source.

**Current state, not history.** The docs — `design.md` above all — describe the
system as it is now, never how it got here: no "previously", "was changed to",
migration notes, or superseded designs kept for context. Git holds that path;
narrating it is context bloat. A rejected alternative stays only as a present-tense
decision beside the thing it justifies. When something changes, rewrite the doc to
the new truth; do not append. Deferred work is labelled deferred;
unverified assumptions and known gaps go under **Open assumptions**, stated plainly.

**Design from a governing invariant.** Name the few invariants everything serves and
let them decide where behaviour belongs, rather than choosing case by case.

**Every correctness property names its guard** — the failure it prevents and the test
or structural check that pins it. A property with no guard is an open assumption.

**Enforce by structure before convention:** a type that makes the wrong state
unrepresentable, then a sole constructor, then a machine check (import boundary,
guard test), and only then a written convention. A rule a machine check already
enforces is cited by that check's name, never restated in prose.

**Conventions are opinionated and self-evolving.** Record one when a pattern is first
established, revise it in the change that alters the pattern, and label deliberate
divergences from an upstream's conventions. Capture the decision and its why, never a
tutorial or a copy of the code; self-evident code needs no convention. A doc grows
only from a gap an agent actually hit — never bulk-generated or pre-filled for cases
that have not come up.

Keep docs **formal but not formally complete** and **not a second codebase**: precise
notation where it removes ambiguity, small definitions over prose, nothing that
restates what the code computes. Where a closed type does remove ambiguity, write it
as a minimal algebraic data type — `T = A | B` (sum), `T { f : X }` (record),
`f : A → B` (total function) — and no more of the domain than the claim needs. When precision needs more than a line, write an
executable check instead.

Update the contract in the same change that alters it — never afterward.

## Reference Authority

When a system is built on an external framework or protocol, its official
documentation is the authority for that behaviour. Verify against current docs and
cite them when they settle a choice — never answer from memory, in design,
implementation or review. Consume a framework as a dependency; fork or vendor it
only as a recorded decision.

## Verification

Tie "done" to the design's properties and their guards, not to your own report. A
green test suite does not by itself mean the change is correct. A guard never seen to
fail proves nothing — show it failing against the defect it targets.

Before claiming completion, run the smallest authoritative checks over the changed
surface, or state exactly why they could not be run. Report the command, its result,
and any skipped gate with its reason — evidence, not assertion.

You may mark a property or acceptance check passed or failed; you may not reword,
weaken, or delete one. Prefer having work checked from a fresh perspective over
self-certifying.

## Review Mode

When asked for a review, lead with findings ordered by severity. Focus on
correctness, safety, privacy, contract drift, missing tests, and verification gaps.

## Artifact Hygiene

Canonical docs hold the current design and conventions only. Plans, brainstorming,
review drafts, scratch notes, and run logs live in a gitignored directory in the
repo, never under `docs/`.
Promote a process artifact into canonical docs only deliberately. Never commit
secrets, credentials, or generated scratch/run output.

## Environment and Tooling

Prefer project-local tooling, caches, and environments over global installs. Do not
install dependencies globally unless asked. When a sandbox or permission issue
blocks a legitimate project command, retry with the repo-local environment first.

## Communication and Pacing

Be direct and concise; lead with the outcome. Define specialized terms before using
them. For large requirement or design work, present one section at a time and wait
for approval before continuing — do not seek one blanket approval on a large contract.

## Attribution

Do not add assistant watermarks, generated-by footers, or co-author trailers to
commits, docs, or artifacts unless the user explicitly asks.

---

## Project-Local

This repository holds godel's parts, each in its own folder with its own
`docs/` pair. Work inside a part's folder follows that folder's docs as well as
this file; a part has its own `AGENTS.md` only for agent rules of its own. The
root
[`docs/design.md`](docs/design.md) and [`docs/conventions.md`](docs/conventions.md)
hold only what spans the parts.

Before the user is asked to merge a change, it gets two audits, each from a
fresh context that did not write it: a **docs audit** of every changed canonical
doc against this file, and a **code audit** of the changed code against
[`docs/conventions.md`](docs/conventions.md) and the conventions of each part it
touches. Every finding is fixed, or named in the pull request with why it stays.
