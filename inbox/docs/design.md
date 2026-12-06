# inbox — design

The inbox is the one place for what the user wants to remember from outside
their terminal: a link saved on a phone, a note to self. Each item waits there
until the user sends it to the project it belongs to, so the agents working
there have it as context.

The inbox holds nothing. All its state is hub topics, and it speaks to the hub
through its `Topics` port as its caller. Its core is pure transitions from what
the hub holds to what to publish, and that one port.

```
caller ── add / send / dismiss / done ──▶ inbox core ──▶ hub
                                          held ◀── topics, then publish in order
```

## 1. Contract

### Data

```
ItemId    = a topic-name segment      -- Telegram: tg-<chat>-<message>, a negative
                                      -- chat written with n; drawn: t-<16 hex>
Source    = telegram | terminal | agent
Item      { source : Source, text : Text, links : [Url], received : ms }
Intake    = Unsorted Item | Sending { item : Item, to : Path }
          | Sent { to : Path } | Dismissed
Delivered = New { item : Item, sent : ms } | Done
Held      = [(Topic, Value)]          -- what the hub holds under the names read
```

On the wire each is tagged by a lowercase variant name, so a reader in another
part parses it: `{"unsorted": Item}`, `{"sending": {"item": Item, "to": "/p"}}`,
`{"sent": {"to": "/p"}}`, `{"dismissed": {}}`, `{"new": {"item": Item,
"sent": 1}}`, `{"done": {}}`.

### Topics

| owner | name | kind | written by | holds |
|---|---|---|---|---|
| whoever took the item in | `intake/<item>` | state | that writer (`Unsorted`); whoever sorts it (`Sending`, `Sent`, `Dismissed`) | `Intake` |
| project P | `inbox/<item>` | state | the sender (`New`); a session in P (`Done`) | `Delivered` |

Access is the hub's: a call out of the caller's reach is refused there. The
core does not check that a project exists; its callers name one they took
from the tree.

### Transitions

Each is `Held → Result<[(Topic, Value)], Refused>`, the topics to publish in
order; a call declares each topic, then publishes in that order and stops at the
first failure.

```
take    owner id item   Unsorted, unless owner already holds the id: nothing
send    id to now       Sending to; New in to unless to holds the id; Sent to
dismiss id              Dismissed; refused while Sending
done    project id      Done; nothing where it already is
```

`Refused = NoItem | NotUnsorted | SendingElsewhere { to } | NotDelivered`.
`SendingElsewhere { to }` is also what `dismiss` answers for a `Sending` item:
a cut send's only way on is to finish it to `to`.
`unsorted` lists the `Unsorted` and `Sending` items, newest received first;
`new_items` a project's `New` items, oldest sent first.

### Calls

`add`, `take_in`, `send_to`, `dismiss_item` and `mark_done` read what the hub
holds, apply the transition and write its result. `take_in` answers false where
nothing was new.

### Commands

`godel inbox <verb>` makes the calls above as its caller, one `HubTopics` for a
run, so its 5 s `DEADLINE` covers the whole command.

```
add <text>            add as the caller; prints the item id
list [--json]         as `/`: unsorted rows `<id>  <source>  <age>  <text cut to 80>`,
                      a `Sending` one ending `(sending to <path>)`;
                      as a session: its project's new items
send <item> <path>    send_to, once <path> is a project in the tree
dismiss <item>        dismiss_item
done <item>           mark_done in the caller's project
```

`add` takes the source `Terminal` for caller `/` and `Agent` for any other, and
as links every word of the text that starts `http://` or `https://`; its id is
drawn. `send` reads the tree by a watch of `/` up to `Live` and refuses
`no project at <path>` (exit 1) where no project is there. `done`, and `list`
from a session, are refused (1) where the caller has no project. A usage error
exits 64, a refused transition 1, a hub that fails or does not answer 2.

## 2. Invariants

| Property | Failure it prevents | Guard |
|---|---|---|
| A send delivers before it marks: `Sending`, then the project's `New`, then `Sent`. A send cut short leaves `Sending`, and only a send to the same project goes on, so an item is never in two projects and a `Done` item is not brought back. | An item marked sent that never arrived; one item in two projects; a done item told again | `a_send_delivers_before_it_marks`, `a_cut_send_finishes_to_the_same_project`, `a_repeated_send_changes_nothing`, `a_done_item_is_not_sent_again`, `a_send_failing_after_sending_leaves_sending` |
| Only an unsorted item is sent or dismissed; a `Sending` item cannot be dismissed, its only way on is to finish. | A sorted item reappearing; a half-delivered item stranded | `send_of_a_sent_item_is_refused`, `refusals_publish_nothing`, `a_sending_item_cannot_be_dismissed` |
| Taking an item twice is harmless: an id the owner holds is not written again. | Duplicates; a sorted item back to `Unsorted` | `a_retaken_update_writes_nothing_new`, `a_sorted_item_is_not_taken_again`, `take_in_twice_publishes_once` |
| `done` is idempotent, and only on what the project holds. | A second `done` failing; a mark on nothing | `done_marks_done`, `done_of_a_done_item_publishes_nothing`, `done_of_a_missing_item_is_refused` |
| Every topic is declared before it is published. | A write the hub refuses for want of a shape | `add_declares_then_publishes_unsorted`, `send_to_publishes_in_order_and_declares_each_topic_first` |
| An item id is one name segment, from a chat and message id or from drawn bytes. | A topic name that is not valid | `item_ids_are_name_segments` |
| The wire shapes are tagged as above. | A reader in another part misreading | `the_json_shapes_are_tagged`, `declared_shapes_describe_the_wire_tags` |
| The hub adapter makes every call as its caller, reads every owner at or below the path and no name outside the prefix, forgets removed topics, and fails a silent hub within `DEADLINE` (5 s, all of a value's calls together). | A call made as another owner; an item missed under a project; a removed item shown; a hung hub stalling the caller | `every_call_is_made_as_the_caller`, `held_reads_every_owner_below_and_only_names_below_the_prefix`, `held_drops_removed_topics`, `a_silent_hub_fails_within_the_deadline` |
| Lists show what the user can act on, in a fixed order. | A sorted item on the screen; an unstable order | `unsorted_lists_newest_first_and_skips_sorted`, `new_items_are_only_the_projects` |
| `godel inbox` reaches only projects, and draws an id and a source as above. | A send to a path that is no project, which no agent would read; an item taken as the wrong source | `send_to_a_path_that_is_no_project_is_refused`, `send_moves_it_to_the_project`, `add_then_list_shows_the_item`, `links_are_the_words_that_start_a_url` |
| A session sees only its project's items. | One project's items shown in another | `a_session_lists_only_its_project`, `done_marks_the_projects_item` |

## 3. Imports

`wire` only, with `serde`, `serde_json`, `schemars` and `thiserror`: no
runtime, socket, store or terminal crate, and no I/O, clock, thread or process
module in the source. Guard: `inbox_core_is_pure`.
