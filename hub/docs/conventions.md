# hub — conventions

The one blessed way each pattern of the hub's own code is done, in its core
and its adapters. What spans the parts is in the root
[conventions](../../docs/conventions.md).

## Stack

| crate | concern | choice | why |
|---|---|---|---|
| core | values | `serde_json` with `float_roundtrip` | a float must read back bit for bit, or a stored entry would differ from the accepted one and a redeclared shape would make a version |
| core | shapes | `jsonschema` with default features off, draft 2020-12 named explicitly | checks a schema against its meta-schema (`BadShape`) and a value against a schema (`Mismatch`); its default features resolve remote schemas over HTTP, which the hub never does; its docs state no default draft ([docs](https://docs.rs/jsonschema/0.60.2/jsonschema/)) |
| core | calls | `schemars` derives the `Describe`'s schemas from the hub's types | wire's own choice; one source for the types and their schemas ([wire](../../wire/docs/conventions.md)) |
| core | one lock | `std::sync::Mutex`; clippy's `await_holding_lock`, in the denied `all` group, keeps it out of any `await` | it names no runtime; a subscription awaits its listener outside it |
| `hub-datastore-sqlite` | storage | `rusqlite` with `bundled` SQLite and `fallible_uint` | the most proven embedded store; time ranges and subtree scans are plain SQL; anyone who can write its directory can open the store with `sqlite3`; `fallible_uint` stores `Seq` and `Version` as `u64` and refuses one past `i64::MAX` rather than wrapping it |
| `hub-datastore-sqlite` | journal | `journal_mode=WAL` with `synchronous=FULL` | a commit syncs one log rather than a rollback journal and the file, so it needs far fewer syncs ([WAL](https://www.sqlite.org/wal.html)), and stays durable; `NORMAL` is faster still but a commit "might roll back following a power loss", which would hand a seen `Seq` out again ([`synchronous`](https://www.sqlite.org/pragma.html#pragma_synchronous)) |
| `hub-datastore-sqlite` | location | `directories`: `godel/hub.db` in the state directory, or the local data directory where the platform has no state directory, unless the runtime names a file, with its `-wal` and `-shm` files beside it, which move or copy with it ([WAL](https://www.sqlite.org/wal.html)); the runtime makes the directory, since `open` does not (`open_in_a_missing_dir_fails`) | the platform's standard place; only Linux has a state directory ([`BaseDirs::state_dir`](https://docs.rs/directories/6.0.0/directories/struct.BaseDirs.html#method.state_dir)) |
| `hub-live-tokio` | delivery | a `tokio` broadcast channel, `sync` feature only | it never waits on a receiver, and tells one that lagged ([docs](https://docs.rs/tokio/1.54.1/tokio/sync/broadcast/index.html)) |
| `hub-clock-system` | time | `std::time::SystemTime` | the wall clock, with no dependency |
| `hub-rpc-socket` | serving | `wire-rpc-socket`'s `Handler`; each core call runs in `tokio::task::spawn_blocking` | a core call may wait on SQLite under the lock, and blocking code belongs on tokio's blocking pool, not its workers ([docs](https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html)) |
| tests | | `proptest`, `tempfile` | generated call sequences check the ordering guarantees and shrink a failure to its smallest case; a fresh store per test |

The bundled SQLite source is public domain. `cargo deny` sees only the crate's
own licence ([MIT](https://crates.io/crates/libsqlite3-sys)), so this is
recorded here rather than checked.

## Ports

- **A port trait is synchronous, except `Listener::next`, which returns a
  future.** Why: SQLite and the clock answer at once; only waiting for a live
  event needs to wait, and a future names no runtime.
- **The core's tests hold a store in memory and a clock they set, each able
  to be told to fail;** both live in `hub/tests/common/`, never in the core's
  crate. Why: the rules are tested with no disk, at any time and through any
  failure, and no test double ships.

## Tests

- **The guarantee suite is written once and run against every store:** each
  test in `hub/tests/guarantees.rs` takes the store it runs on, and runs with
  the memory store and with `hub-datastore-sqlite`, both with `hub-live-tokio`,
  except the one only the memory store can fail
  ([design §2](design.md#2-guarantees)).
  The core's tests name these adapters as dev-dependencies, as the root
  [conventions](../../docs/conventions.md#crates) allow. Why: a rule proven in
  memory but broken by SQLite is caught where the rule is named.
- **An adapter's own guarantees are tested in its own crate's `tests/`,**
  except one only its private state shows, tested beside it. Why: each
  crate's tests use only what it and the crates below it offer.
