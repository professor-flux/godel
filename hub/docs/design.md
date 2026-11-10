# hub — design

The hub is godel's shared store. Processes declare topics, publish typed values
to them, read or subscribe to what others published, and remove topics no one
needs. A state topic holds one current value; a series topic holds every value
in time order. It uses no
other part ([system design](../../docs/design.md)).

It does not know what publishes to it, interpret a value beyond its shape,
carry requests between processes, or compute anything across topics. None of
these is part of its contract.

The hub is a pure core with three ports: a datastore, live delivery and a
clock (§4). Each is filled by an adapter, and a fourth adapter serves the
core's calls on the socket (§5). `godel daemon` wires them into a running hub.

## 1. Contract

```
Hub {
  declare   : Caller × Topic × Schema        → Version | Refused | Failed
  publish   : Caller × Topic × Value         → Entry   | Refused | Failed
  remove    : Caller × Path                  → [Topic] | Refused | Failed
  schema    : Caller × Topic × Version       → Schema  | Refused | Failed
  latest    : Caller × Topic                 → Entry?  | Refused | Failed
  range     : Caller × Topic × Span          → [Entry] | Refused | Failed
  subscribe : Caller × Path × Seq?           → Stream Event End | Refused | Failed
}

Caller  = Path
Topic   = Path
Kind    = State | Series
Version = ℕ
Seq     = ℕ
Time    = ℤ
Schema  { kind : Kind, shape : Shape }
Entry   { seq : Seq, time : Time, version : Version, value : Value }
Span    { from : Time, to : Time }
Event   = Declared(Seq, Topic, Version, Schema)
        | Published(Topic, Entry)
        | Removed(Seq, Topic)
        | Live(Seq)
End     = Behind | Closed
Refused = OutOfReach | Undeclared | KindFixed | WrongKind | BadShape
        | Mismatch | Ahead
```

| term | definition |
|---|---|
| `Path`, `parent(p)` | wire's `Path` ([wire](../../wire/docs/design.md)), as the [system design](../../docs/design.md#workspaces) defines it; the hub reads nothing else into a path |
| `Caller` | the path the call is made as; the user is `/` |
| `Shape` | a JSON Schema the value must satisfy |
| `Value` | a JSON value |
| `Version` | one declared shape of a topic, numbered from 1 at its path's first declare |
| `Seq` | the number the hub gives each `Declared`, `Published` and `Removed`; it only rises, may skip, and no two events share one |
| `Time` | an instant on the hub's clock, in nanoseconds since the Unix epoch; an entry's `time` is when the hub accepted it |
| `Span` | the times from `from`, included, to `to`, excluded |
| `Stream T E` | `T`s in order, until the caller ends it, or the hub ends it with an `E` |
| `Entry?` | an entry, or none |
| `Live(s)` | the stream has sent everything held up to `s`, the hub's last `Seq` when the subscription began; what follows happens as it happens |
| `Behind` | the subscriber fell behind; it resumes from the last `Seq` it saw |
| `Closed` | the hub could not go on sending; the subscriber resumes as for `Behind` |
| `OutOfReach` | the access rule does not let the caller touch the topic or path |
| `Undeclared` | a call on a topic, or a version of it, never declared, or removed |
| `KindFixed` | a declare that changes the topic's kind |
| `WrongKind` | a range on a state topic |
| `BadShape` | a declare whose shape is not a valid JSON Schema |
| `Mismatch` | a value that does not satisfy the current version's shape |
| `Ahead` | a subscribe from a `Seq` the hub has not reached |
| `Failed` | the hub could not complete the call, and changed nothing |

- **A topic's kind is fixed by its path's first declare.** A declare whose
  shape differs from the current version's, compared as JSON values, makes a
  new version, even if an older version had that shape; one with the current
  shape returns the current version and makes no event.
- **A removed topic is gone.** `remove` ends every topic at or below its
  path, and answers them, none if it found none. No call shows a removed
  topic again, nor any version or entry it had: `schema`, `latest`, `range`
  and `publish` answer `Undeclared`, and a subscription leaves it out. Each
  live subscriber at or above a removed topic hears its `Removed`, and a
  resumed one hears the `Removed` of each such removal after its `Seq`.
- **A declare at a removed path starts a fresh topic,** with no entries, under
  the version after the path's last, of the kind its path's first declare
  fixed. A `(Topic, Version)` names one shape for ever, so a reader that kept
  a schema is never wrong about it.
- **An entry names the version it was written under;** `schema` gives that
  version's shape to any reader, until its topic is removed.
- **A state topic keeps its latest entry; a series keeps every entry.**
- **A subscription covers every topic at or below its path.** With no `Seq` it
  sends, per topic, the `Declared` of the current version and, for a state,
  its entry; with a `Seq` it sends every held event after it, `Removed`
  included, and each topic's current `Declared`. Either way it adds the
  `Declared` of each version an entry it sends names, so a resumed stream may
  repeat a `Declared`. All of it in `Seq` order, then `Live`, then each change
  as it happens. Its `Declared` events are the list of topics; a topic
  declared later appears when it is, and one removed leaves with its
  `Removed`.
- **A topic's `Declared` always comes before any entry under that version.**
- **Publish never waits on a subscriber.** A subscriber that falls behind has
  its stream ended with `Behind`, and resumes from the last `Seq` it saw,
  `Live`'s included.

**On the wire** ([wire](../../wire/docs/design.md)). The core's `describe()`
is the hub's `Describe`: it offers the seven calls by these names, with params
named `topic`, `schema`, `value`, `version`, `span`, `path` and, for
`subscribe`'s `Seq`, `after`, the only optional one. `subscribe` is a stream
whose items are `Event`s. `Hub::call` makes one call by its name and params,
and answers a value, a stream, or a `Fault`.

| hub | wire |
|---|---|
| `Refused` | `Refused`, named as above, its text the refusal's definition |
| `Failed` | `Failed` |
| `End` `Behind` | `end` with `Refused("Behind", …)`, its text `Behind`'s definition |
| `End` `Closed` | `end` with `Failed`, its text `Closed`'s definition |

## 2. Guarantees

Each is the hub's share of a system invariant, or its own. Every guard is a
test in `hub/tests/` named here; those in `guarantees.rs` run once with a
store held in memory and once with `hub-datastore-sqlite`, except
`a_failed_port_changes_nothing`, which runs with the memory store alone, the
only one a test can tell to fail.

| guarantee | statement | guard |
|---|---|---|
| **Schema first** | No subscriber receives an entry before the `Declared` of its version. Serves invariant 3 ([system](../../docs/design.md)). | `schema_first` |
| **Nothing is edited** | An accepted entry is never changed. A series loses none; a state's entry is only replaced by a newer one. Serves invariant 3. | `nothing_is_edited` |
| **A removed topic is gone** | After a `remove`, no call shows the topics it ended, nor any version or entry of theirs; every subscriber at or above one hears its `Removed`, live or on resume. | `a_removed_topic_is_gone` |
| **A removed path starts fresh** | A declare at a removed path makes a topic with no entries and none of the old versions, under the next version, and refuses another kind. | `a_removed_path_starts_fresh` |
| **Access follows the tree** | Every call is checked against the access rule before it touches anything, and a refused call changes nothing. Serves invariant 4. | `access` |
| **Every value fits** | An accepted value satisfies the shape of the version it names. | `every_value_fits_its_version` |
| **Kind is fixed** | A path's kind never changes, across its removals too. | `kind_is_fixed`, `a_removed_path_starts_fresh` |
| **One order** | `Seq` only rises and no two events share one; every stream delivers in `Seq` order. | `one_order` |
| **Resume has no gap** | A subscription after `s` gets every held event after `s`, then `Live`. | `resume_has_no_gap` |
| **Publish never waits** | A subscriber that does not read never delays a publish; its stream ends with `Behind` instead. | `publish_never_waits_on_a_slow_subscriber` |
| **A failure changes nothing** | A call whose store or clock fails answers `Failed`, saves nothing and sends nothing. A port that panics before it saves unwinds into its caller and leaves the store as it was. Either way the next call works. | `a_failed_port_changes_nothing` |
| **Faults keep the contract's names** | Each refusal, `Failed` and each `End` reach the wire as §1 maps them, by name and text. | `faults_map_as_the_contract_says`, in `hub/tests/faults.rs` |
| **The core is pure** | The core's normal dependencies, and everything they pull in, name no runtime, socket, store or terminal crate, and its source names no I/O, clock, thread or process module. Serves invariant 6. | `hub_core_is_pure`, in `hub/tests/purity.rs` |

## 3. Behaviour

**Imports.** No other part; from wire, `Path`, `Fault`, its `Kind`, `decode`
and the description types.

**Access.** A caller `c` has the workspace `w = parent(c)`, and paths compare
as the [system design](../../docs/design.md#workspaces) says. A write reaches
only below its caller, so no topic is `/` and only the user writes a topic of
one segment.

```
reads  : schema, latest, range, subscribe   reach a path at or below w
writes : declare, publish, remove           reach a topic or path below c
```

A call is checked in this order, and the first failure is its refusal:

| call | checks |
|---|---|
| `declare` | `OutOfReach`, `KindFixed`, `BadShape` |
| `publish` | `OutOfReach`, `Undeclared`, `Mismatch` |
| `remove` | `OutOfReach` |
| `schema`, `latest` | `OutOfReach`, `Undeclared` |
| `range` | `OutOfReach`, `Undeclared`, `WrongKind` |
| `subscribe` | `OutOfReach`, `Ahead` |

Only `OutOfReach` is checked before the store is read; a store that fails
answers `Failed` in place of any later refusal. The clock is read only after
every check passes, so it never hides a refusal
(`a_failing_clock_does_not_hide_a_refusal`).

| when | the hub |
|---|---|
| `declare` of a new topic | makes version 1; sends `Declared` |
| `declare` with the current shape | returns the current version; sends nothing |
| `declare` with a new shape, same kind | makes the next version; sends `Declared` |
| `declare` at a removed path, same kind | makes the version after the path's last, whatever its shape; sends `Declared` |
| `publish` | stamps `seq`, `time` and the current version; a state replaces its entry, a series appends; sends `Published` |
| `remove` | stamps one `seq` per topic at or below the path, in path order, segment by segment; saves them all at once; sends a `Removed` for each; with none, saves and sends nothing |
| `latest` | returns a state's entry or a series' last; none if nothing is published yet |
| `range` | returns a series' entries whose `time` is in the span, in `Seq` order |
| an event is accepted | asks the store and the clock all it needs, then saves, then sends; only a saved event reaches a subscriber, and nothing after the save can fail |
| `subscribe` | listens for live events before reading what is held, and drops live events at or below the `Seq` its `Live` carries, and those outside its path, so nothing falls between the two |
| the live port reports a listener `Behind` or `Closed` | ends its stream with that `End` |

Every call runs under one lock the core holds, so saving and sending an event,
and listening and reading what is held, are each one step that no other call
comes between. The lock is the core's, not the runtime's, so one order is the
hub's own rule. A call that panics poisons no later call; the core takes the
lock back (`a_failed_port_changes_nothing`).

## 4. Ports

The core decides; a port only fetches a fact or carries out an order. A
datastore or clock call may fail, and the core answers `Failed` for it; a
`Live` call never fails.

```
Datastore {
  head    : → Seq
  current : Topic → Standing?
  version : Topic × Version → Schema?
  latest  : Topic → Entry?
  range   : Topic × Span → [Entry]
  topics  : Path → [Topic]
  held    : Path × Seq? → Held
  save    : Change → ()
}
Current  { seq : Seq, version : Version, schema : Schema }
Standing = Present(Current) | Removed(Current)
Held     { versions : [(Topic, Current)], entries : [(Topic, Entry)],
           removals : [(Topic, Seq)] }
Change   = Declare(Topic, Current) | Append(Topic, Entry) | Replace(Topic, Entry)
         | Remove([(Topic, Seq)])

Live     { send : Event → (), listen : → Listener }
Listener { next : → Event | End }

Clock    { now : → Time }
```

| term | definition |
|---|---|
| present | a topic's versions and entries saved after its path's last removal; a topic is removed while it has none |
| `head` | the last `Seq` saved, `0` before any |
| `current` | the path's newest version, with the `Seq` of its `Declared`: `Present` while the topic is, `Removed` once it is removed |
| `version`, `latest`, `range` | read the present only |
| `range` | the entries in the span, in `Seq` order |
| `topics` | every present topic at or below the path |
| `held` | every present version of every topic at or below the path, and, with a `Seq`, every present entry and every removal after it, or with none, each present state topic's entry; the core picks from it what a subscription sends |
| `save` | makes the whole change or none of it; `Replace` is the core's order for a state, and replaces only its present entry, `Append` for a series; `Remove` keeps every row and marks each topic removed at its `Seq` |
| `send` | gives the event to every listener without waiting on any; with none, it does nothing |
| `listen` | a listener that hears every event sent after it was made |
| `next` | the next event, or `Behind` once the listener left more unheard than the live adapter's bound (§5), or `Closed` |

## 5. Adapters

| crate | fills | with |
|---|---|---|
| `hub-datastore-sqlite` | `Datastore` | one SQLite file, whose triggers refuse to change or delete a version or a removal, change an entry, or delete a series' entry, so nothing is edited even by a hand that opens it ([CREATE TRIGGER, `RAISE`](https://www.sqlite.org/lang_createtrigger.html)); written ahead to a log, with each commit synced before it returns ([WAL](https://www.sqlite.org/wal.html), [`synchronous`](https://www.sqlite.org/pragma.html#pragma_synchronous)) |
| `hub-live-tokio` | `Live` | a tokio broadcast channel of `hub_live_tokio::BOUND` = 1024 events, counted over all topics; a listener the channel has overwritten hears `Behind` ([`RecvError::Lagged`](https://docs.rs/tokio/1.54.1/tokio/sync/broadcast/error/enum.RecvError.html#variant.Lagged)) |
| `hub-clock-system` | `Clock` | the system's wall clock |
| `hub-rpc-socket` | the core's calls, driving it | `wire-rpc-socket`'s server, from the core's `Describe`: it reads each call's params, runs the core, and turns its answers, refusals and stream ends into wire's as §1 says; a call that panics answers `Failed` |

| guarantee | statement | guard |
|---|---|---|
| **Saved survives** | Everything saved is read back the same after the file is closed and opened again, and `head` keeps rising across it. | `hub-datastore-sqlite`: `saved_survives_reopen` |
| **The file refuses edits** | A change or delete of a version or a removal, a change of any entry, or a delete of a series' entry, made on the file directly, is refused. | `hub-datastore-sqlite`: `the_file_refuses_edits` |
| **A removal deletes nothing** | A `Remove`, and a `Replace` in a topic's fresh start, delete no row of the file, so a removal hides a topic and keeps its history. Serves invariant 3. | `hub-datastore-sqlite`: `a_removal_deletes_nothing` |
| **A save is whole** | A save that fails leaves the file as it was. | `hub-datastore-sqlite`: `a_failed_save_changes_nothing` |
| **The file keeps a log** | `open` makes the file write ahead to a log, or fails. | `hub-datastore-sqlite`: `open_without_a_log_fails` |
| **A save outlives a power cut** | A save that returned is on disk, so a power cut or system crash loses none, and no `Seq` a subscriber saw is handed out again. | `hub-datastore-sqlite`: `each_commit_is_synced_to_the_log` (the setting only; §6) |
| **A listener hears what follows** | A listener hears what is sent after it was made, and nothing sent before. | `hub-live-tokio`: `a_listener_hears_what_is_sent_after_it` |
| **Past the bound is `Behind`** | A listener that leaves `BOUND` events unheard still hears the first; one that leaves more hears `Behind`. | `hub-live-tokio`: `a_listener_past_the_bound_is_behind` |
| **A dropped live is `Closed`** | A listener of a dropped `Broadcast` hears `Closed`. | `hub-live-tokio`: `a_listener_of_a_dropped_live_is_closed` |
| **The clock is the wall clock** | `now` is the system's time since the Unix epoch, in nanoseconds. | `hub-clock-system`: `now_is_the_wall_clock_in_nanoseconds` |
| **The socket speaks the contract** | Over the socket, `declare`, `publish`, `latest`, `schema` and a non-empty `range` answer as the same calls on the core, `remove` answers the topics it ended and they read as removed, a refusal arrives by name and text, a subscription's events arrive as the core's, and a subscriber that does not read ends with `Refused("Behind", …)`. | `hub-rpc-socket`: `socket_matches_core` |
| **The description is the contract's** | The `Describe` names the seven calls in contract order, `subscribe` a stream, and `after` its only optional param. | `hub-rpc-socket`: `the_description_names_the_seven_calls` |
| **Bad params are malformed** | A call whose params do not decode answers `Malformed(BadParams, …)`. | `hub-rpc-socket`: `bad_params_are_malformed` |
| **A closed stream frees its pump** | A stream whose caller closed frees its pump, and a new subscriber still reaches `Live`. | `hub-rpc-socket`: `a_closed_stream_frees_its_pump` |
| **A panic answers `Failed`** | A call that panics answers `Failed`, and the connection serves the next call. | `hub-rpc-socket`: `a_call_that_panics_answers_failed` |

## 6. Open assumptions

- **A caller's path is taken as given.** A process can name any path and the
  hub believes it, so access stops mistakes, not a process that lies about
  where it is. Deferred: `Caller` becomes a pass the hub can verify.
- **A series keeps every entry, and nothing bounds it.**
- **A subscriber of a quiet path that does not read is ended by traffic
  elsewhere,** since `hub-live-tokio` counts its bound over all topics.
- **A resumed subscription sees only a state's current entry,** not the ones
  it replaced while the subscriber was away.
- **`hub-clock-system` gives the wall clock.** It can step back, so a later
  `Seq` can carry an earlier `time`, and a `range` follows the clock, not the
  order.
- **A `Time` is 64 bits of nanoseconds,** about the years 1677 to 2262;
  `hub-clock-system` answers `Failure` for a clock outside them.
- **A port that panics mid-save leaves its last whole save** only because the
  port makes it so: `hub-datastore-sqlite`'s unfinished transaction rolls back
  when dropped ([`Transaction`](https://docs.rs/rusqlite/0.41.1/rusqlite/struct.Transaction.html)).
  No test panics a port mid-save.
- **A save outlives a power cut** only as SQLite's `synchronous=FULL` promises;
  `each_commit_is_synced_to_the_log` checks the setting, and no test cuts power.
  FULL is also the bundled SQLite's default, so the check pins it against a
  change of setting or build, not against a missing line.
- **The store's file is on a local disk.** Its log needs every process that
  opens it on one host, and does not work over a network filesystem
  ([WAL](https://www.sqlite.org/wal.html)).
- **A removed topic's rows stay in the file,** so a removal frees no space,
  as a series' entries already do not.
- **The user can remove a topic another part keeps,** such as the kept tree
  at `/workspaces` or a live view at `/mux-<name>`, since the hub reads
  nothing into a path and so cannot tell one apart. Default: accepted, the
  user's call, like any write at `/`.
- **A hub built before `remove` shows removed topics again** if it opens a
  file this one wrote, since the file names no version of its own tables.
- **A resumed subscriber hears every removal after its `Seq`,** one per life
  a path ended, though each says only to drop what it holds of the topic.
