# inbox — conventions

The one blessed way each pattern of the inbox's own code is done. What spans
the parts is in the root [conventions](../../docs/conventions.md).

## Crates

Where each lives is in the root [Crates](../../docs/conventions.md#crates)
block; what each does:

- `inbox`: the item types, the topics, the transitions and the `Topics` port
  with the calls that use it.
- `inbox-topics-hub`: the `Topics` port in the hub, as the caller, over `wire-rpc-socket`.

## Stack

| Concern | Choice | Why |
|---|---|---|
| the core | pure transitions from what the hub holds to what to publish, and one port | every rule is tested without a hub |
| a write | declare each topic, then publish in order, stopping at the first failure | a cut send leaves a state the next send finishes |
| wire shapes | a tagged enum with a private mirror that writes the empty variants as `{}` | the Rust variants stay plain; the JSON stays parseable by another part |
| an id | `ItemId`, made only by `parse`, `telegram` or `drawn` | a topic name cannot be invalid |
| the hub's reach | `inbox-topics-hub`: one subscribe at `under` with no name, keeping each topic whose owner is at or below `under` and whose name is at or below the prefix, until `Live`; all of a value's calls share one `DEADLINE` | a subscribe covers every owner below its path, so the filter is the adapter's; a silent hub fails the call rather than hanging it |
