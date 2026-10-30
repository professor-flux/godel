# wire — conventions

The one blessed way each pattern of wire's own code is done. What spans the parts
is in the root [conventions](../../docs/conventions.md).

## Stack

| Concern | Choice | Why |
|---|---|---|
| schemas | `schemars` derives each call's `Schema` from its Rust types | one source for the types and their schemas; the official Rust MCP SDK reads the same derive ([rmcp](https://docs.rs/rmcp)) |
| param checks | `jsonschema` (2020-12, default features off) validates each param against its call's schema before a core sees it | the description is checked, not trusted; the hub already uses the same crate for its shapes |
| bytes | base64 with the `base64` crate, in chunks of at most 64 KiB; a line is at most 16 MiB | a line holds the screen of the largest terminal size workspaces allows with every cell styled; a third more bytes is small at a terminal's rate ([RFC 4648 §4](https://www.rfc-editor.org/rfc/rfc4648#section-4)) |
| socket | `wire-rpc-socket`: tokio, `tokio-util` `LinesCodec` with the line limit; one server serves any core through a `Describe` and a handler | the framing and runtime live in one adapter; a part adds its calls, not a server |
| tests | `proptest` for paths, faults and shapes; the stream, build and line guards against a real socket in `wire-rpc-socket` | the types are tested without a socket; the adapter with one |
