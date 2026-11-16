# wire — design

wire is the call format every part of godel speaks, and the shapes the parts
share: a path, a hub topic, a call's answer, and the one description of a part's calls from
which its server, the command line and agent tools are built. It sits below
every part and holds no state or behaviour of its own
([system design](../../docs/design.md)).

It does not know any part's calls, check access, or decide what a call means.
Its socket server and client are an adapter, `wire-rpc-socket`; the types here do
no I/O.

## 1. Contract

```
Path     = [Segment]
Segment  = a name, as the system design defines it
Name     = [Segment], at least one
Topic    { owner : Path, name : Name }

Request  { id : Id, method : Name, params : { caller : Path, … } }
Reply    = Result(Id, Value) | Error(Id?, Fault)
Note     = Item(Value) | End(Fault?)
Fault    = Refused(Name, Text) | Failed(Text) | Malformed(Kind, Text)
Kind     = Parse | Invalid | Unknown | BadParams

Describe = [Call]
Call     { name : Name, help : Text, params : [Param],
           result : Schema, item : Schema? }
Param    { name : Name, help : Text, schema : Schema, required : Bool }

build    : Build → Matched(Build) | Mismatch(Build)
```

| term | definition |
|---|---|
| `Path`, `Segment` | as the [system design](../../docs/design.md#workspaces) defines them; wire holds the one type every part uses |
| `Name` | a hub topic's key under its owner, such as `report` or `memory/x`; never a `Path` and never compared to the tree, so it has no leading `/` |
| `Topic` | a hub topic: the node that owns it and its name there; wire holds it because the parts that write topics depend on wire, not the hub |
| `Request` | a JSON-RPC 2.0 request; `method` is the call's name as its part's contract names it, `params` are named, and `caller` is always among them |
| `Reply` | a JSON-RPC 2.0 response: the call's value, or a fault; a fault to a request whose id could not be read has none |
| `Note` | a JSON-RPC 2.0 notification sent after a stream call's `Result`: `item` with one value, or `end`, with the fault that ended the stream if one did |
| `Refused` | the part refused the call by its contract; `Name` is the refusal as the contract names it |
| `Failed` | the part could not complete the call; what that leaves behind is the part's contract |
| `Malformed` | the request itself was wrong, by JSON-RPC's own errors |
| `Schema` | a JSON Schema (2020-12) |
| `Describe` | every call a part offers, what each takes, what it answers, and, for a stream, what each item is; `caller` is never among a call's params, no call is named `build`, no name repeats, and no required param follows an optional one |
| `build` | the first call on every connection: the caller gives its build, and the daemon answers its own, as `Matched` or `Mismatch`; a build is text wire never reads, and the server is reached by whichever one it gives |

- **A request's fields are named,** the same names as in its part's contract, so a
  call reads the same as JSON, as a command line and as an agent tool.
- **A call is a stream when it has an `item` schema.** It answers `Result`, then
  sends `item` notes, then `end`, or closes the connection; its `Result` is
  `null`. The caller closing its side of the connection, even for writing only,
  stops the stream. A stream holds its
  connection alone: a request sent while it runs is answered after its `end`,
  and more than a line's limit sent while it runs is refused as a line past the
  limit. Other calls may share a connection.
- **A refusal and a failure are never confused:** a refusal says the caller may not
  or the state does not allow it, and is the caller's to act on; a failure says
  the part broke.
- **A daemon serves no call on a connection before `build` matched,** and a client
  calls nothing after a `Mismatch`. A client whose connection was lost stays lost.
- **A command line and agent tools are built from a `Describe` alone,** and fill in
  `caller` themselves.

## 2. Guarantees

Every guard is a test in `wire/tests/`, or in `wire-rpc-socket`'s tests where it
says so.

| guarantee | statement | guard |
|---|---|---|
| **One path rule** | A path parses only as the system design says, and prints as it parsed. | `only_segments_make_a_path`, `a_segment_is_exactly_the_rule`, `a_path_is_exactly_segments`, `the_schema_pattern_is_the_rule`, `paths_compare_by_whole_segments`, `parse_round_trips` |
| **One topic rule** | A name parses only as one segment or more joined by `/`, prints as it parsed, and compares by whole segments; one that starts with `/` is refused with a hint naming the owner flag; a topic encodes to its owner and its name. | `name_round_trips`, `name_refuses`, `name_prefix_is_whole_segments`, `name_schema_pattern_matches_parse`, `topic_json_shape`, `topics_order_by_owner_then_name` |
| **Faults round-trip** | Every fault encodes to its JSON-RPC error and decodes back to the same fault; no refusal decodes as a failure, and every other error code decodes as a failure. | `faults_round_trip`, `every_other_code_is_a_failure`, `a_refusal_without_its_name_is_a_failure` |
| **Values round-trip** | Every shared shape, bytes of any size included, encodes to the JSON below and decodes back the same. | `values_round_trip`, `messages_round_trip`, `requests_round_trip`, `messages_are_the_lines_the_design_shows` |
| **A bad request is answered as JSON-RPC says** | Not JSON, not a request, a `null` id or a batch is answered as below; a notification is answered by nothing. | `a_bad_request_is_answered_as_the_design_says`, `wire-rpc-socket`: `notifications_and_a_last_line_without_newline` |
| **A stream ends once** | A stream gives its `Result`, its items in order, then `end` once, or none if the connection closes first. | `wire-rpc-socket`: `stream_ends_once`, `a_daemon_closing_mid_stream_is_lost` |
| **A stream holds its connection** | No reply to another call arrives on a connection a stream holds; the caller closing its side, or sending past the limit, stops it. | `wire-rpc-socket`: `a_stream_holds_its_connection`, `a_half_close_stops_a_stream`, `flooding_a_stream_closes_it` |
| **No call before the build matches** | A daemon refuses every call on a connection until `build` matched, and a client refuses to go on after a `Mismatch`, or once lost. | `wire-rpc-socket`: `builds_must_match`, `a_lost_client_stays_lost` |
| **A line has a limit** | A line past the limit is refused as `Malformed(Invalid)` and closes the connection; nothing past it is read. | `wire-rpc-socket`: `overlong_line_is_refused` |
| **No line sent passes the limit** | A client refuses an overlong request unsent; an overlong value or item is sent as `Failed`; an overlong fault's text is cut. | `wire-rpc-socket`: `no_line_sent_passes_the_limit`, `a_client_sends_no_line_past_the_limit` |
| **The description is the contract** | A daemon serves a request only as its call's `Describe` says, each param valid by its schema; a command line and the agent tools built from a `Describe` accept exactly the calls and fields it describes, never take `caller` as an argument, and build the request a direct call would; their help shows a call's params as words, never as one object. | `a_request_is_served_only_as_described`, `a_description_never_takes_caller`, `command_line_matches_describe`, `help_needs_no_daemon_at_every_level`, `help_says_a_call_takes_words`, `tools_match_describe` |
| **Types only** | wire's crate and everything it pulls in names no runtime, socket, store or terminal crate, and its source names no I/O, clock, thread, process or environment module. | `wire_core_is_pure` |

## 3. Behaviour

**Imports.** No part.

**On the socket.** One object per line, at most 16 MiB. A part's socket is
`<runtime>/godel/<part>.sock`, where `<runtime>` is `$XDG_RUNTIME_DIR`,
empty counting as unset; on macOS without it, `~/Library/Caches`, since macOS
has no runtime directory of the user's.

```
request   {"jsonrpc":"2.0","id":7,"method":"publish",
           "params":{"caller":"/b","name":"state","value":{"x":1},"owner":"/a"}}
refused   {"jsonrpc":"2.0","id":7,"error":{"code":1,
           "message":"the topic is outside your reach",
           "data":{"refused":"OutOfReach"}}}
failed    {"jsonrpc":"2.0","id":7,"error":{"code":2,"message":"…"}}
item      {"jsonrpc":"2.0","method":"item","params":{"value":…}}
end       {"jsonrpc":"2.0","method":"end"}
end, why  {"jsonrpc":"2.0","method":"end","params":{"fault":{"code":2,"message":"…"}}}
build     {"jsonrpc":"2.0","id":0,"method":"build",
           "params":{"caller":"/","build":"…"}}
matched   {"jsonrpc":"2.0","id":0,"result":{"Matched":"…"}}
```

Any call before `build` matched is refused as `BuildFirst`. A request with no id
is a notification and is answered by nothing
([JSON-RPC 2.0 §4.1](https://www.jsonrpc.org/specification#notification)).
A `build` without its build is answered `BadParams`. An id is a signed 64-bit
whole number or a string; a `null` id, and a batch,
which JSON-RPC allows (§4, §6), are refused as `Malformed(Invalid)`, since no
part's caller sends either. A last line without its newline is read as a line.
No side sends a line past the limit: a client refuses to as
`Malformed(Invalid)` without sending, a value or item too long is sent as the
`Failed` that says so, and a fault whose text is too long has it cut.

**Shapes.**

| shape | JSON |
|---|---|
| `Path` | a string, `"/"` or `"/a/b"` |
| `Name` | a string, `"report"` or `"memory/x"`, with no leading `/` |
| `Topic` | `{"owner": "/a/b", "name": "memory/x"}`; written `/a/b:memory/x` in logs and errors only |
| a record | an object of its named fields |
| a sum | its variant's name alone when it carries nothing, as `"Running"`; else an object of one field, the name, holding what it carries, as `{"Exited":{"Exit":0}}` |
| bytes | base64 chunks, as an array of strings, each decoding to at most 64 KiB |
| an item | the object `{"value": …}` |

**Faults.**

| fault | JSON-RPC error |
|---|---|
| `Refused(n, t)` | code `1`, message `t`, `data.refused` = `n` |
| `Failed(t)` | code `2`, message `t`; any other code but those below decodes as this |
| `Malformed(Parse)` | `-32700`, id `null` |
| `Malformed(Invalid)` | `-32600`, id `null` when it could not be read |
| `Malformed(Unknown)` | `-32601` |
| `Malformed(BadParams)` | `-32602`, as for a path that is not one |

JSON-RPC leaves every code outside −32768 to −32000 to the application, and a
reply to a request whose id cannot be read carries `null`
([JSON-RPC 2.0 §5, §5.1](https://www.jsonrpc.org/specification#response_object)).

**The command line built from a `Describe`.**

| | rule |
|---|---|
| shape | `godel <part> <call>`, then the required params by position in contract order, then each optional one as `--name value` |
| values | a param whose schema is a string, as a path, as written; any other value as JSON text |
| flags | `--help` and `--json` are the command line's own, so no param takes those names |
| output | readable text; `--json` prints the result, or one JSON line per stream item |
| exit code | `0` done · `1` refused, its text on stderr · `2` failed · `3` no daemon of this build to reach · `64` usage, including a caller path that is not one |
| help | `--help` at every level, from the `Describe`, with no daemon needed; the top and part levels show a call's params as words, a value each, never as one object of params |
| caller | as the [system design](../../docs/design.md#reach) says |

**Agent tools built from a `Describe`.** Two tools: `godel`, taking the same words
as the command line, and `godel_help`, taking a path into the calls, such as
`hub publish`. A refusal is a tool result marked as an error, with its text; a
failure is a JSON-RPC error. Nothing offers these tools yet.

## 4. Open assumptions

- **A build is the whole binary,** so any upgrade means restarting the daemon,
  even if no call changed.
- **A stream's items are not numbered,** so a caller that loses its connection
  learns what it missed only from the part's own resume, where it has one.
- **The command line's readable text is a default shape per value,** not designed
  per call.
- **`wire_core_is_pure` checks a list of known I/O crates,** so it does not flag
  `getrandom`, which `jsonschema` pulls in to seed hash maps; nothing outside a
  map's order depends on the seed.
- **Readable output and tool error-marking have no guard;** nothing offers the
  tools yet. Exit codes are guarded by godel's `exit_codes_are_as_wire_says`
  and `a_caller_of_another_build_makes_no_call`, all but `2`, which no test
  reaches.
