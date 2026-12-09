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
release id              Sending back to Unsorted; refused in any other state
done    project id      Done; nothing where it already is
```

`Refused = NoItem | NotUnsorted | SendingElsewhere { to } | NotDelivered
| NotSending`. `SendingElsewhere { to }` is also what `dismiss` answers for a
`Sending` item: a cut send's way on is to finish it to `to`, or, once `to` is
no longer a project in the tree, to `release` it. The core does not read the
tree, so `release` does not check that; each caller releases only after its
own tree shows `to` gone.
`unsorted` lists the `Unsorted` and `Sending` items, newest received first;
`new_items` a project's `New` items, oldest sent first.

### Calls

`add`, `take_in`, `send_to`, `dismiss_item`, `release_item` and `mark_done` read what the hub
holds, apply the transition and write its result. `take_in` answers false where
nothing was new.

### Commands

`godel inbox <verb>` makes the calls above as its caller; the hub adapter's
5 s `DEADLINE` covers the whole command.

```
add <text>            add as the caller; prints the item id
list [--json]         as `/`: unsorted rows `<id>  <source>  <age>  <text cut to 80>`,
                      a `Sending` one ending `(sending to <path>)`;
                      as a session: its project's new items
send <item> <path>    send_to, once <path> is a project in the tree
dismiss <item>        dismiss_item
done <item>           mark_done in the caller's project
setup telegram        connect the user's bot and start its intake
intake telegram --config <file>
                      the Telegram intake, as a godel process
```

`add` takes the source `Terminal` for caller `/` and `Agent` for any other, and
as links every word of the text that starts `http://` or `https://`; its id is
drawn. `send` reads the tree by a watch of `/` up to `Live` and refuses
`no project at <path>` (exit 1) where no project is there. `send` and
`dismiss` of an item `Sending` to a path that tree holds no project at release
it first, then go on as for an unsorted item. `done`, and `list`
from a session, are refused (1) where the caller has no project. A usage error
exits 64, a refused transition 1, a hub that fails or does not answer 2.

### The Telegram intake

`inbox-intake-telegram` takes in each message the user's bot gets from an
allowed chat, as an item of the process it runs in (`intake/tg-<chat>-<message>`).

```
Config   { token : Text, chats : [i64] }   -- the file, mode 0600
Update   { update_id, chat, message, date : i64, text : Text?,
           entities : [Entity], media : Text? }
Entity   { kind : Text, offset, length : UTF-16 units, url : Url? }
Bot      updates timeout  : getUpdates, no offset    → [raw update]
         confirm offset   : getUpdates offset, timeout 0, limit 1
         webhook_set      : getWebhookInfo's url is not empty
BotError = Conflict (409) | Unauthorized (401, 404) | Other Text
RunError = Unauthorized | Webhook
```

- **An update** is a `message` or a `channel_post`; any other is confirmed and
  skipped. Its text is `text`, else `caption`, with `entities`, else
  `caption_entities`. An item's links are each `url` entity's span of the text,
  cut by UTF-16 units, and each `text_link`'s `url`, in order; its text is the
  message's, else `[<media>]` for media with none (`[photo]`, `[video]`, ...),
  else `[message]`; `received` is Telegram's `date`.
- **The loop.** At start, and again after an error there until it answers, the
  bot is asked for a webhook: one set ends the run (`Webhook`). Then it
  long-polls `getUpdates` for 50 s with no `offset`; takes each update's item in
  where its chat is allowed; and once every item of the batch is stored,
  confirms the batch with `offset` one above its highest `update_id`. A batch
  with a store that failed is not confirmed. An error, `Conflict` ("another
  intake is reading this bot"), `Other` or a hub failure, prints one line and
  waits 1 s, doubling to 60 s, back to 1 s on a success. `Unauthorized` ends the
  run.
- **The token** is read from the config file at start; the process's command
  holds only the file's path. Every call goes to `https://api.telegram.org`
  and follows no redirect. A `BotError` says the status and Telegram's
  `description`, or only what kind of request failure it was, never the URL.
  `Token` shows as `Token(…)`, and a malformed config says only where it went
  wrong.
- **`godel inbox intake telegram --config <file>`** refuses to run as `/` ("run
  me as a godel process: godel inbox setup telegram", 1), on a config it
  cannot load (1), and on one that allows no chat ("no chat is allowed: run
  godel inbox setup telegram", 1), which would drop every message; it ends
  with 1 on `Unauthorized` or `Webhook`.
- **`godel inbox setup telegram`**, as `/`, first refuses (1) while the tree
  holds an intake, running or not: "end it first: godel workspaces end
  <path>". So there is one intake at most, and none polling while setup does.
  Then it asks for the token on the terminal, prints a one-time code and asks
  the user to send `/start <code>` to the bot. It takes only the chat of a
  message whose text is exactly `/start <code>`; every other update (an older
  message, a stranger, a channel post, a wrong code) is confirmed and ignored,
  and setup keeps waiting. Only then does it write
  `~/.config/godel/telegram.json` with that chat, made 0600 before anything is
  written to it, and confirm the update. Then it starts
  `godel inbox intake telegram --config <file>` as a plain process directly
  under `/`, labelled `INTAKE_LABEL` (`inbox`), and says that Telegram keeps a
  message at most 24 h while the intake is stopped. Where Telegram cannot be
  reached it stops, saying so (2), and the file is as it was.

## 2. Invariants

| Property | Failure it prevents | Guard |
|---|---|---|
| A send delivers before it marks: `Sending`, then the project's `New`, then `Sent`. A send cut short leaves `Sending`, and only a send to the same project goes on, so an item is never in two projects and a `Done` item is not brought back. | An item marked sent that never arrived; one item in two projects; a done item told again | `a_send_delivers_before_it_marks`, `a_cut_send_finishes_to_the_same_project`, `a_repeated_send_changes_nothing`, `a_done_item_is_not_sent_again`, `a_send_failing_after_sending_leaves_sending` |
| Only an unsorted item is sent or dismissed, but a `Sending` item is sent again to its own project to finish; a `Sending` item cannot be dismissed. | A sorted item reappearing; a half-delivered item stranded | `send_of_a_sent_item_is_refused`, `refusals_publish_nothing`, `a_sending_item_cannot_be_dismissed` |
| Only a `Sending` item is released, back to `Unsorted` with its item, and `godel inbox` releases it only where its project is no longer in the tree; a project gone from the tree holds nothing an agent reads, so the item is still in one project at most. | A cut send to an ended project stranded for good; a live send undone, leaving the item in two projects | `release_returns_a_sending_item_to_unsorted`, `release_of_any_other_state_is_refused`, `a_send_stuck_to_an_ended_project_is_released` |
| Taking an item twice is harmless: an id the owner holds is not written again. | Duplicates; a sorted item back to `Unsorted` | `a_retaken_update_writes_nothing_new`, `a_sorted_item_is_not_taken_again`, `take_in_twice_publishes_once` |
| `done` is idempotent, and only on what the project holds. | A second `done` failing; a mark on nothing | `done_marks_done`, `done_of_a_done_item_publishes_nothing`, `done_of_a_missing_item_is_refused` |
| Every topic is declared before it is published. | A write the hub refuses for want of a shape | `add_declares_then_publishes_unsorted`, `send_to_publishes_in_order_and_declares_each_topic_first` |
| An item id is one name segment, from a chat and message id or from drawn bytes. | A topic name that is not valid | `item_ids_are_name_segments` |
| The wire shapes are tagged as above. | A reader in another part misreading | `the_json_shapes_are_tagged`, `declared_shapes_describe_the_wire_tags` |
| The hub adapter makes every call as its caller, reads every owner at or below the path and no name outside the prefix, forgets removed topics, fails a read whose subscription ends before `Live`, and fails a silent hub within `DEADLINE` (5 s, all of a value's calls together). | A call made as another owner; an item missed under a project; a removed item shown; a partial read taken for the whole, so a sorted item is taken back in or a done item sent again; a hung hub stalling the caller | `every_call_is_made_as_the_caller`, `held_reads_every_owner_below_and_only_names_below_the_prefix`, `held_drops_removed_topics`, `a_subscription_that_ends_before_live_fails`, `a_silent_hub_fails_within_the_deadline` |
| Lists show what the user can act on, in a fixed order. | A sorted item on the screen; an unstable order | `unsorted_lists_newest_first_and_skips_sorted`, `new_items_are_only_the_projects` |
| `godel inbox` reaches only projects, and draws an id and a source as above. | A send to a path that is no project, which no agent would read; an item taken as the wrong source | `send_to_a_path_that_is_no_project_is_refused`, `send_moves_it_to_the_project`, `add_then_list_shows_the_item`, `links_are_the_words_that_start_a_url` |
| A session sees only its project's items. | One project's items shown in another | `a_session_lists_only_its_project`, `done_marks_the_projects_item` |
| An update is confirmed only once its item is stored, and never by a kept offset, so an `update_id` drawn lower after a quiet week is still taken. | An item lost when the intake dies between fetch and store, or confirmed unseen | `an_update_is_confirmed_after_its_item_is_stored`, `an_update_with_a_lower_id_is_still_taken`, `an_update_with_no_message_is_confirmed_and_skipped` |
| Only allowed chats get in: any other chat's message is confirmed and dropped. | Strangers filling the inbox | `a_stranger_is_dropped` |
| The token stays out of the hub: not in a topic, the process's command, a printed line or an error's text; a config open to group or others is refused, and setup makes it private before writing it. | A leaked bot token | `the_token_is_never_published`, `the_token_is_not_in_the_intake_command`, `an_error_never_holds_the_token`, `a_loose_config_is_refused`, `save_makes_an_existing_file_private_before_writing`, `setup_records_the_chat_that_sent_start` |
| A link is cut from the text by UTF-16 units, as Telegram counts. | A link cut wrong after an emoji | `a_url_after_emoji_is_cut_exactly`, `a_text_link_gives_its_url`, `media_without_caption_is_named` |
| The intake never exits for a network, API or hub error; it says each and backs off, 1 s doubling to 60 s; it stops, saying why, only on a webhook or a refused token. | A crash on a blip; a stopped intake with no reason; a hot retry loop | `a_conflict_is_reported_and_retried`, `the_backoff_doubles_to_a_minute_and_resets`, `a_webhook_stops_the_intake_saying_why`, `answers_are_read_by_status` |
| The intake runs only as a godel process, from its config; setup allows only the chat that sent `/start <code>` with its one-time code, and confirms and ignores every other update. | Items taken in as `/`; an intake with nobody allowed; an old message, a stranger, a channel post or a wrong code allow-listed | `the_intake_runs_only_as_a_godel_process_with_its_config`, `setup_records_the_chat_that_sent_start`, `setup_ignores_messages_before_the_code`, `setup_ignores_a_wrong_code`, `setup_with_no_token_is_a_usage_error` |
| One intake at most, and never one that drops every message: setup refuses while the tree holds the plain process under `/` labelled `inbox`, writes the config only once a chat is recorded, and the intake refuses a config that allows no chat. | A second intake fighting the first with 409s; a rerun of setup leaving an empty allow list that the next restart loads, so every message is confirmed and lost | `setup_refuses_while_an_intake_exists`, `the_intake_is_the_plain_process_under_the_root_labelled_inbox`, `setup_leaves_the_config_alone_until_a_chat_is_recorded`, `a_config_that_allows_no_chat_is_refused`, `the_intake_runs_only_as_a_godel_process_with_its_config` |

## 3. Imports

The core: `wire` only, with `serde`, `serde_json`, `schemars` and `thiserror`:
no runtime, socket, store or terminal crate, and no I/O, clock, thread or
process module in the source. Guard: `inbox_core_is_pure`.

Its adapters and commands import these parts' calls, each as its caller:

| Importer | Part | Calls |
|---|---|---|
| `inbox-topics-hub` | hub, over `wire-rpc-socket` | `declare`, `publish`, and `subscribe` with an owner and no name, up to `Live` |
| `inbox-intake-telegram` | none: the Telegram Bot API over HTTPS | `getUpdates`, `getWebhookInfo` |
| `godel inbox send`, `dismiss` | workspaces | `watch` of `/` up to `Live`, for the projects in the tree |
| `godel inbox setup telegram` | workspaces | `watch` of `/` up to `Live`, for an intake already there; `start` of the intake |
| `godel inbox done`, `list` from a session | bridge | `Session::project`, the project a session is in |

## 4. External facts

From the Telegram Bot API (https://core.telegram.org/bots/api, Bot API 10.5,
read 2026-12-06):

- An update is confirmed once `getUpdates` is called with an `offset` higher
  than its `update_id`; unconfirmed updates are kept at most 24 hours.
- `getUpdates` does not work while a webhook is set.
- `update_id` is unique and increasing; after a week with no updates the next
  is random.
- `text` / `caption` hold the text; `entities` / `caption_entities` mark `url`
  (the URL is the text at offset and length, in UTF-16 code units) and
  `text_link` (with a `url` field).
- `chat.id` and `from.id` are integers up to 52 significant bits.

## Open assumptions

- An update drawn at random below a batch's highest id (only after a week's
  silence) between storing the batch and confirming it would be confirmed
  unseen. The window is one call.
- Telegram answers a token that is not one with 404, which the intake reads as
  `Unauthorized`; a method name is never wrong, so no other 404 is expected.
- Telegram keeps unconfirmed updates 24 hours, so messages sent while the
  intake is stopped for longer are lost.
