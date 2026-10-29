# hub — conventions

The one blessed way each pattern of the hub's own code is done. What spans the
parts is in the root [conventions](../../docs/conventions.md).

## Stack

| Concern | Choice | Why |
|---|---|---|
| storage | `rusqlite` with `bundled` SQLite and `fallible_uint` | the most proven embedded store; time ranges and subtree scans are plain SQL; anyone can open the store with `sqlite3`; `fallible_uint` stores `Seq` and `Version` as `u64` and refuses one past `i64::MAX` rather than wrapping it |
| values | `serde_json` with `float_roundtrip` | values and shapes are stored as JSON text; a float must read back bit for bit, or a stored entry would differ from the accepted one and a redeclared shape would make a version |
| shapes | `jsonschema` with default features off, draft 2020-12 named explicitly | checks a schema against its meta-schema (`BadShape`) and a value against a schema (`Mismatch`); its default features resolve remote schemas over HTTP, which the hub never does; its docs state no default draft ([docs](https://docs.rs/jsonschema/0.60.2/jsonschema/)) |
| locations | `directories`: the socket in the runtime directory, the store in the state directory | the platform's standard places |
| tests | `proptest`, `tempfile`, `insta` | generated call sequences check the ordering guarantees and shrink a failure to its smallest case; a fresh store per test; snapshots pin the wire messages |

The bundled SQLite source is public domain. `cargo deny` sees only the crate's
own licence ([MIT](https://crates.io/crates/libsqlite3-sys)), so this is
recorded here rather than checked.
