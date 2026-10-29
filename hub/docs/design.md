# hub — design

The hub is godel's shared store. Programs declare topics, publish typed values
to them, and read or subscribe to what others published. A state topic holds
one current value; a series topic holds every value in time order. It uses no
other part ([system design](../../docs/design.md)).

It does not know what publishes to it, interpret a value beyond its shape,
carry requests between programs, or compute anything across topics. None of
these is part of its contract.

## 1. Contract

```
Hub {
  declare   : Caller × Topic × Schema        → Version | Refused | Failed
  publish   : Caller × Topic × Value         → Entry   | Refused | Failed
  schema    : Caller × Topic × Version       → Schema  | Refused | Failed
  latest    : Caller × Topic                 → Entry?  | Refused | Failed
  range     : Caller × Topic × Span          → [Entry] | Refused | Failed
  subscribe : Caller × Path × Seq?           → Stream Event | Refused | Failed
}

Caller  = Path
Topic   = Path
Kind    = State | Series
Version = ℕ
Schema  { kind : Kind, shape : Shape }
Entry   { seq : Seq, time : Time, version : Version, value : Value }
Span    { from : Time, to : Time }
Event   = Declared(Seq, Topic, Version, Schema)
        | Published(Topic, Entry)
        | Live(Seq)
Refused = OutOfReach | Undeclared | KindFixed | WrongKind | BadShape
        | Mismatch | Ahead
```

| term | definition |
|---|---|
| `Path` | a place in the workspace tree, as segments; `/` is the root, and the hub reads nothing else into it |
| segment | a non-empty name with no `/` or NUL that is not `.` or `..`; nothing else is a segment |
| `parent(p)` | `p` without its last segment; `parent(/)` is `/` |
| `Caller` | the path the call is made as; the user is `/` |
| `Shape` | a JSON Schema the value must satisfy |
| `Value` | a JSON value |
| `Version` | one declared shape of a topic, numbered from 1 |
| `Seq` | the number the hub gives each event; it only rises, may skip, and no two events share one |
| `Time` | an instant on the hub's clock; an entry's `time` is when the hub accepted it |
| `Span` | the times from `from`, included, to `to`, excluded |
| `Stream T` | `T`s in order, until the hub or the caller ends it |
| `Entry?` | an entry, or none |
| `Live(s)` | the stream has sent everything held up to `s`, the hub's last `Seq` when the subscription began; what follows happens as it happens |
| `OutOfReach` | the access rule does not let the caller touch the topic or path |
| `Undeclared` | a call on a topic, or a version of it, never declared |
| `KindFixed` | a declare that changes the topic's kind |
| `WrongKind` | a range on a state topic |
| `BadShape` | a declare whose shape is not a valid JSON Schema |
| `Mismatch` | a value that does not satisfy the current version's shape |
| `Ahead` | a subscribe from a `Seq` the hub has not reached |
| `Failed` | the hub could not complete the call, and changed nothing |

- **A topic's kind is fixed by its first declare.** A declare whose shape
  differs from the current version's, compared as JSON values, makes a new
  version, even if an older version had that shape; one with the current
  shape returns the current version and makes no event.
- **An entry names the version it was written under;** `schema` gives that
  version's shape to any reader.
- **A state topic keeps its latest entry; a series keeps every entry.**
- **A subscription covers every topic at or below its path.** With no `Seq` it
  sends, per topic, the `Declared` of the current version and, for a state,
  its entry; with a `Seq` it sends every held event after it, and each
  topic's current `Declared`. Either way it adds the `Declared` of each
  version an entry it sends names, so a resumed stream may repeat a
  `Declared`. All of it in `Seq` order, then `Live`, then each change as it
  happens. Its `Declared` events are the list of topics; a topic declared
  later appears when it is.
- **A topic's `Declared` always comes before any entry under that version.**
- **Publish never waits on a subscriber.** A subscriber that falls behind has
  its stream ended, and resumes from the last `Seq` it saw, `Live`'s
  included.

## 2. Guarantees

Each is the hub's share of a system invariant, or its own. Every guard is a
test in `hub/tests/guarantees.rs` named here.

| guarantee | statement | guard |
|---|---|---|
| **Schema first** | No subscriber receives an entry before the `Declared` of its version. Serves invariant 3 ([system](../../docs/design.md)). | `schema_first` |
| **Nothing is edited** | An accepted entry is never changed. A series loses none; a state's entry is only replaced by a newer one. Serves invariant 3. | `nothing_is_edited` |
| **Access follows the tree** | Every call is checked against the access rule before it touches anything, and a refused call changes nothing. Serves invariant 4. | `access` |
| **Every value fits** | An accepted value satisfies the shape of the version it names. | `every_value_fits_its_version` |
| **Kind is fixed** | A topic's kind never changes. | `kind_is_fixed` |
| **One order** | `Seq` only rises and no two events share one; every stream delivers in `Seq` order. | `one_order` |
| **Resume has no gap** | A subscription after `s` gets every held event after `s`, then `Live`. | `resume_has_no_gap` |
| **Publish never waits** | A subscriber that does not read never delays a publish; its stream ends instead. | `publish_never_waits_on_a_slow_subscriber` |

## 3. Behaviour

**Imports.** No other part.

**Access.** A caller `c` has the workspace `w = parent(c)`. Paths compare by
whole segments, so `/a/bc` is not below `/a/b`. No topic is `/`, since a
write reaches only below its caller.

```
reads  : schema, latest, range, subscribe   reach a path at or below w
writes : declare, publish                   reach a topic below c
```

A call is checked in this order, and the first failure is its refusal:

| call | checks |
|---|---|
| `declare` | `OutOfReach`, `KindFixed`, `BadShape` |
| `publish` | `OutOfReach`, `Undeclared`, `Mismatch` |
| `schema`, `latest` | `OutOfReach`, `Undeclared` |
| `range` | `OutOfReach`, `Undeclared`, `WrongKind` |
| `subscribe` | `OutOfReach`, `Ahead` |

| when | the hub |
|---|---|
| `declare` of a new topic | makes version 1; sends `Declared` |
| `declare` with the current shape | returns the current version; sends nothing |
| `declare` with a new shape, same kind | makes the next version; sends `Declared` |
| `publish` | stamps `seq`, `time` and the current version; a state replaces its entry, a series appends; sends `Published` |
| `latest` | returns a state's entry or a series' last; none if nothing is published yet |
| `range` | returns a series' entries whose `time` is in the span, in `Seq` order |
| an event is accepted | stores it first; only a stored event reaches a subscriber |
| `subscribe` | registers for live events before reading what is held, and drops live events at or below the `Seq` its `Live` carries, so nothing falls between the two |
| a subscriber leaves more live events unsent than a fixed bound, counted over all topics, not only its path; the number is in the code | ends its stream |

## 4. Open assumptions

- **A caller's path is taken as given.** A program can name any path and the
  hub believes it, so access stops mistakes, not a program that lies about
  where it is. Deferred: `Caller` becomes a pass the hub can verify.
- **A series keeps every entry, and nothing bounds it.**
- **A subscriber of a quiet path that does not read is ended by traffic
  elsewhere.**
- **A resumed subscription sees only a state's current entry,** not the ones
  it replaced while the subscriber was away.
- **`Time` is the wall clock.** It can step back, so a later `Seq` can carry
  an earlier `time`, and a `range` follows the clock, not the order.
- **A topic is never removed.** Deferred: a `remove` under the write rule, and
  an event telling subscribers the topic ended.
