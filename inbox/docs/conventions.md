# inbox — conventions

The one blessed way each pattern of the inbox's own code is done. What spans
the parts is in the root [conventions](../../docs/conventions.md).

## Crates

Where each lives is in the root [Crates](../../docs/conventions.md#crates)
block; what each does:

- `inbox`: the item types, the topics, the transitions and the `Topics` port
  with the calls that use it.
- Planned: `inbox-topics-hub`, the `Topics` port in the hub, and
  `inbox-intake-telegram`, which takes Telegram messages in.

## Stack

| Concern | Choice | Why |
|---|---|---|
| the core | pure transitions from what the hub holds to what to publish, and one port | every rule is tested without a hub |
| a write | declare each topic, then publish in order, stopping at the first failure | a cut send leaves a state the next send finishes |
| wire shapes | a tagged enum with a private mirror that writes the empty variants as `{}` | the Rust variants stay plain; the JSON stays parseable by another part |
| an id | `ItemId`, made only by `parse`, `telegram` or `drawn` | a topic name cannot be invalid |
