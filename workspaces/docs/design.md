# workspaces — design

Workspaces is godel's process topology: a tree of projects, sessions and
processes, kept running by holders that outlive its daemon, and kept in the
hub so that the tree comes back after the machine restarts. It makes projects,
starts, runs and ends processes, holds each one's terminal, and lets any
number of viewers watch it. It uses the hub
([system design](../../docs/design.md)).

It does not draw a screen, turn keys into bytes, carry messages between
processes, know what a process does, find a node by its label, or resume an
agent's conversation. None of these is part of its contract.

## 1. Contract

```
Workspaces {
  make   : Caller × Label × Folder         → Project       | Refused | Failed
  start  : Caller × Path × Label × Command × Kind × Folder? × Size?
                                           → Process       | Refused | Failed
  run    : Caller × Path × Command? × Size?
                                           → Process       | Refused | Failed
  rename : Caller × Path × Label           → ()            | Refused | Failed
  end    : Caller × Path                   → ()            | Refused | Failed
  send   : Caller × Path × Bytes           → ()            | Refused | Failed
  resize : Caller × Path × Size            → ()            | Refused | Failed
  attach : Caller × Path                   → Stream Output | Refused | Failed
  watch  : Caller × Path                   → Stream Event  | Refused | Failed
  own    : Caller × Identity               → ()            | Refused | Failed
  hand   : Caller                          → ()            | Refused | Failed
  take   : Identity × Folder               → Path?         | Refused | Failed
  swap   : Identity × Identity             → Path?         | Refused | Failed
  whose  : Identity                        → Path?
}

Caller  = Path
Command { argv : [Text]⁺, env : [(Text, Text)] }
Project { path : Path, label : Label, folder : Folder }
Process { path : Path, label : Label, command : Command, status : Status,
          kind : Kind, folder : Folder }
Kind    = Plain | Session
Identity { agent : Word, id : Word }
Word    = 1‥128 printable ASCII characters, none white space
Status  = Running | Exited(Code) | Saved
Code    = Exit(ℕ) | Signal(ℕ)
Size    { rows : 1‥500, cols : 1‥1000 }
Output  = Screen(Size, Bytes) | Bytes(Bytes) | Resized(Size) | Exited(Code)
Event   = Changed(Process) | Project(Project) | Ended(Path) | Live
Refused = OutOfReach | NotHere | Taken | Exists | Ending | Unknown | NotRunning
        | NotReading
Kept    = [Project { path, label, folder }
          | Process { path, label, command, kind, folder,
                      identity : Identity?, handing : 𝔹 }]
```

| term | definition |
|---|---|
| `Path`, `Bytes` | [wire](../../wire/docs/design.md)'s |
| `Caller` | the path the call is made as; the user is `/` |
| node | a project or a process; every node below `/` has a path and a label |
| `Id`, `Label` | the [system design](../../docs/design.md#workspaces)'s; workspaces draws the id of each node it makes, again while a node is or is kept at the path it gives, or an end is removing, or failed, at or below it, and a caller never chooses one; a node an older build kept has the name it was kept at in place of an id |
| level | where a node may be made: a project directly under `/`; a session directly in a project; a plain process directly under `/`, a project or a session in a project |
| old level | a session kept directly under `/`, as an older build kept it, and the processes in it: shown, run and ended, but nothing new is made in it |
| workspace | the workspace of a process at `p` is `parent(p)`: `/`, a project, or the session it sits in |
| `Folder` | an absolute path where a process starts: a project's is the one its make gave, made by the first process that starts in it; a session's is the one its start gave, or its project's, made if missing; a plain process in a project or session has its parent's at its start; a process directly under `/` has the configured root, `~/godel` for the user |
| `Identity` | what names a session to its agent: the agent's name and the id of its conversation. A pair belongs to at most one session; a session has at most one pair. Only a session has one, kept with its node |
| handing | a session's identity is handing when its session has handed it over, so the next session of its agent in its folder may take it; the pair still names the session until then |
| `Kind` | `Session`: an agent CLI's process, which may hold processes. `Plain`: any other, which holds nothing |
| project | a node that holds sessions and plain processes and is never a process: it has no command, holder, terminal or status |
| holder | the OS process that holds one running process's terminal (§3 *Holding*) |
| claim | a path is claimed from a start or run's first step until its process runs, from an end's until it is done, or while a dead holder is cleaned up; a claimed path's label is claimed with it |
| reach | what the access rule lets a caller touch (§3 *Access*) |
| tool | a plain process directly in a project, in the reach of each session there (§3 *Access*) |
| `[T]⁺` | a list of at least one `T` |
| `Command` | the process's arguments, and the variables added to its environment |
| `Size?` | a size, or none for 24 rows by 80 columns |
| `Saved` | the process is kept but no holder holds it, as after the machine restarts; it runs again only when a `run` asks |
| `Screen` | `Screen(s, b)`: `b` redraws the rows that scrolled off the top of the process's main screen, then its current screen, the alternate screen if it is shown, cursor, input modes and keyboard flags on a blank terminal of size `s`, the process's size when the screen was taken |
| `Resized` | the process's size is now this, from this point in its `Bytes` on, where the screen copy was resized |
| `Stream T` | `T`s in order, until workspaces or the caller ends it |
| `Changed` | a process's record as it now is |
| `Project` | a project's record as it now is |
| `Ended` | the project or process at the path is gone |
| `Live` | the stream has sent everything that exists; what follows happens as it happens |
| keyboard flags | the [kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/)'s stack of how a process asked its keys to be sent, one stack for each screen |
| `Kept` | the tree as the hub keeps it, at the state topic `workspaces` of owner `/`: every project's path, label and folder, and every process's path, label, command, kind and folder, whatever its status |
| `OutOfReach` | the path is outside the caller's reach; for `own` and `hand`, a caller inside a session, which only the session itself speaks for |
| `NotHere` | a call the tree's levels do not allow: a session whose parent is not a project; a plain process whose parent is neither `/`, a project nor a session; a folder given to anything but a session; a start below a session of the old level, or below one a start, run or cleanup is under way on; a run, attach, send or resize of a project; an own by a caller that is not a session, or a hand by a session with no identity |
| `Taken` | a make, start or rename to a label a sibling has, or that a start under way claims; an own or take of an identity another session has |
| `Exists` | a run at a path that is claimed, whose process is running, or whose holder cannot be read |
| `Ending` | a start or run at or below a path an end is removing |
| `Unknown` | nothing at the path; for `attach`, `send`, `resize` or `rename`, a process a start, run or cleanup has claimed; for `end`, nothing at or below it |
| `NotRunning` | a send or resize to a process that is not running, or an attach to a saved one |
| `NotReading` | a send that would take the process's unread input past its limit |
| `Failed` | not a refusal: workspaces could not complete the call. A start, run, rename or end fails on, among others, a folder that cannot be made, a scope that cannot be started or stopped, a holder that does not answer in time, or a kept tree it needs and has not read (§3 *Keeping*); a make or start, on ids it cannot draw. What it did first stays done: a failed start or run may leave its folder, and an end that fails part-way leaves removed what it removed and its path ending, so starts there are refused `Ending`, or `NotHere` below a parent already removed; an end waiting on it fails with it, and a repeat end finishes it |

- **A make or start makes a new node,** at a path drawn below its parent, and
  answers it with that path. A path never changes once made, and no call
  takes one to make a node at.
- **A rename changes only the label,** of a project or a process: it stops,
  starts and redraws nothing, and the path, and so every topic, view and
  `GODEL_PATH` keyed by it, stays.
- **A process runs in its folder**, made if missing, with its own path in
  `GODEL_PATH`, which a plain process keeps
  ([system design](../../docs/design.md), *Reach*). A folder sets where a
  process starts and confines nothing.
- **A start or run that cannot make its folder fails, and leaves the path as it
  was,** where a command that cannot run gives a process that has exited.
- **A path holds at most one node, and `/` holds none:** a run, end or rename
  at `/` is refused `OutOfReach`, and a make or start below `/` makes a node
  directly under it.
- **A run starts a process again,** at a path whose process is saved or has
  exited, on a fresh screen: the command given, kept in place of the old, or
  else its kept command, as a start of that command would. A kept agent comes
  back as a new process: bringing back its conversation is for the command it
  was started with.
- **Every make and start is kept, and only an end removes what is kept.**
  Neither a process's exit nor its holder's death removes it; after the
  machine restarts, every kept process is saved, and every kept project is
  there.
- **A command that cannot run gives a process that has exited** with
  `Exit(127)`, the reason on its screen.
- **An exited process stays, with its last screen, until it is ended or run.**
- **An end removes every node at or below the path,** including a process
  whose start has claimed its path but not yet run it, and sends `Ended` for
  each, a project once nothing is left below it. A second end while one is
  removing the path returns when the first is done.
- **An attach sends the `Screen`, then each `Bytes` the process writes and
  a `Resized` at each resize, in the order they happened, then `Exited`, and
  ends;** nothing falls between the screen and the first bytes, and nothing
  is sent twice.
- **An attach ends with no fault** when its process exits or is ended, or
  its holder dies; **a watch, only when its caller or the daemon stops it.**
  Either ends with `Failed` when its caller falls behind.
- **A process's questions to its terminal pass to viewers in its `Bytes`,
  but only workspaces answers them;** a viewer must not send a reply, since
  workspaces cannot tell one from input.
- **A watch covers every node at or below its path:** a `Project` or
  `Changed` for each as it is now, then `Live`, then each change as it
  happens, a rename's included. A watcher that falls behind is dropped, as a
  viewer is.
- **A process has one size; the latest start, run or resize sets it.**
- **The calls are served as wire says,** each by its name above, with its
  fields named as here, a start's parent as `parent`; a refusal is wire's
  `Refused` with its name and the definition above as its text; anything not
  of a call's shape, a label that is not one included, never reaches it, as
  wire answers it `Malformed(BadParams)`.

## 2. Guarantees

Each is workspaces' share of a system invariant, or its own. Every guard is a
test named here: a seam test in `workspaces/tests/`, a unit test named by its
module, or an adapter's test named by its crate.

| guarantee | statement | guard |
|---|---|---|
| **Processes outlive the daemon** | Stopping the daemon the way it is run, its whole process group and service with it, and starting it again leaves every process running and attachable to the screen it has now. A holder of another version keeps its process running. Serves invariant 1 ([system](../../docs/design.md)). | `process_outlives_the_daemon`, `a_holder_of_another_version_keeps_its_process` |
| **An upgrade keeps every holder it can read** | A holder answers a daemon of any build whose holder version is its own, and no other; the version changes whenever the holder's calls do, or what a daemon finds a holder by: its slot, its files, its lock file's record, the daemon's lock and its scope's name: the unit on Linux, the scope file and its record of the holder on macOS. | `holder_calls_match_their_version`, `holder_files_match_their_version` |
| **A daemon finds its holders** | A daemon that starts stops the holders that never ran a command and those an end told it is ending, dropping what is kept for the latter, and keeps the rest; a holder with no command exits on its own. | `daemon_start_stops_holders_that_never_ran`, `daemon_start_finishes_told_ends`, `a_told_end_drops_what_is_kept`, `holder::tests::a_holder_with_no_command_exits` |
| **Nothing kept runs again unasked** | After the machine restarts, simulated by stopping every holder with the daemon and emptying the runtime directory, or keeping it as macOS does, every kept process is saved and none runs until a run asks. Serves the system rule of that name. | `a_restart_runs_nothing`, `a_restart_that_keeps_the_runtime_dir_runs_nothing`, `run_starts_the_kept_command` |
| **The tree is kept** | After each call that changes what is kept returns, the topic `workspaces` of owner `/` holds every project's path, label and folder, and every process's path, label, command, kind, folder, identity and whether it is handing, when the hub takes the write within its deadline. Serves the system rule *a part's kept state is current*. | `the_tree_is_kept_after_each_call`, `kept::tests::kept_is_what_a_node_needs_again`, `kept::tests::what_is_kept_again_keeps_the_identity`, `identity_is_kept_across_a_restart`, `a_run_keeps_its_folder`, `a_first_daemon_keeps_from_empty`, `a_hub_that_forgot_the_topic_is_declared_again` |
| **An outage loses no kept start** | A daemon never writes the kept tree before it has read it; once it has, what it writes holds every saved process and every start and end made meanwhile, unless the daemon or the machine stopped first. | `an_outage_loses_no_kept_start`, `an_end_before_the_read_removes_the_kept` |
| **The hub keeps the tree as the port says** | Through `workspaces-tree-hub`, every call is the user's, on the state topic `workspaces` of owner `/`, which it names in each call; a read gives the version and the shape the tree was written under, and none only when the hub says the topic holds nothing; a write the hub answers `Undeclared` says so; a call the hub does not answer within its deadline, connecting included, or fails or refuses, or one that reaches a hub of another build, is `Unreachable`; and `answers` resolves no sooner than 1 s on, and only once the hub takes a connection. Serves *the tree is kept*. | `workspaces-tree-hub`: `a_tree_is_read_as_it_was_kept`, `an_entry_reads_with_the_shape_it_was_written_under`, `a_topic_never_declared_reads_none`, `a_declared_topic_with_no_entry_reads_none`, `a_failed_read_is_unreachable_not_none`, `a_refused_read_is_unreachable_not_none`, `the_kept_topic_is_a_state`, `every_call_is_the_users_on_the_kept_topic`, `a_silent_hub_is_unreachable_within_the_deadline`, `a_wedged_hub_is_unreachable_within_the_deadline`, `a_failed_or_refused_write_is_unreachable`, `a_publish_to_an_undeclared_topic_says_so`, `a_hub_of_another_build_is_unreachable`, `answers_waits_before_it_tries`, `answers_gives_up_on_a_try_that_hangs`, `answers_once_a_stopped_hub_is_back` |
| **An older tree is read, a newer one never overwritten** | A kept tree in a shape an older build wrote is read, each node's label its last segment where the shape had none, made a label where that is not one; one read in a shape this build does not know is never replaced, nor is one the tree does not fit, declared after the first write while the hub keeps the topic. Serves invariant 3. | `an_older_kept_shape_is_read`, `an_unlabelled_kept_shape_is_read_with_labels`, `kept::tests::an_entry_without_labels_takes_each_from_its_last_segment`, `kept::tests::an_entry_without_identities_reads_as_having_none`, `kept::tests::a_segment_that_is_no_label_is_made_one`, `the_older_kept_shapes_stay_known`, `a_newer_kept_shape_is_never_overwritten`, `a_shape_declared_after_the_first_write_is_never_overwritten`, `kept_shape_is_pinned` |
| **A made path is drawn** | A make or start answers a path below its parent whose last segment is an id made of the bytes the `ids` port drew, drawn again while a node is or is kept at the path it gives, or an end is removing, or failed, at or below it, up to 16 draws before it fails, so no node made takes a path a caller chose or one a node has, once the kept tree is read; before it, §4 *A make, or a plain start directly under `/`, before the read*. Serves the system rule *a made node never takes a kept node's path*. | `a_made_path_is_drawn`, `a_draw_that_never_gives_a_new_id_fails`, `daemon::tests::what_an_end_left_is_made`, `id::tests::an_id_is_eight_of_the_alphabet`, `id::tests::uneven_bytes_are_skipped`, `id::tests::every_character_is_as_likely`, `workspaces-ids-urandom`: `draws_differ` |
| **An identity names one session** | `own` gives the caller, which must be a session (`NotHere` otherwise), the identity in place of the one it had, and it hands over no more; an identity another session has is `Taken`. `hand` marks the caller's identity handing, `NotHere` if the caller is no session or has none; the pair still resolves. `take` gives the identity to the one session handing over an identity of its agent in the folder given and answers its path, and the session hands over no more; with no such session, or two, it adopts none and answers none; an identity another session has is `Taken`. `swap` gives the session `from` names, while its process runs, the identity in place of `from`, and answers its path; with no such session, or one whose process does not run, it gives nothing and answers none, and of two swaps from one identity exactly one names the session, as each is answered whole under one lock; an identity another session has is `Taken`. `whose` answers the path of the session an identity names, or none, as the kept tree stands. An identity is kept with the tree, so it outlives the daemon and a machine restart, and goes with its session's end. `own` and `hand` are made by the session itself, and a process inside the session is `OutOfReach`; `take`, `swap` and `whose` are made as any caller, `/` and plain processes included ([system design](../../docs/design.md), *Reach*). Over the wire an identity is `{agent, id}`, and one that is no identity is refused as malformed. | `own_and_hand_reach_only_the_session_itself`, `the_identity_calls_round_trip_on_the_wire`, `own_then_whose_names_the_session`, `a_second_own_replaces_the_first`, `a_pair_owned_elsewhere_is_taken`, `own_from_root_or_a_plain_process_is_not_here`, `an_ended_session_owns_nothing`, `identity_is_kept_across_a_restart`, `a_rerun_session_keeps_its_identity`, `take_adopts_only_a_session_handing_over_in_that_folder`, `take_with_two_sessions_handing_over_adopts_neither`, `swap_passes_a_running_sessions_identity_on_once`, `swap_passes_nothing_from_a_session_whose_process_has_ended`, `whose_of_an_unknown_pair_is_none`, `hand_needs_an_identity` |
| **A rename keeps the path** | A rename changes the label alone: the process keeps running at its path, its viewers stay attached, and watchers and the kept tree see the new label. Serves the system rule *a rename changes only the label*. | `a_rename_keeps_the_path` |
| **One process per path** | Runs racing on one path give one process; the others are refused `Exists`. Only one daemon runs at a time. Serves invariant 5. | `concurrent_runs_give_one`, `one_daemon_at_a_time` |
| **Siblings' labels differ** | Makes or starts racing with one label below one parent give one node; the others are refused `Taken`, as is a rename to a sibling's label. A label is trimmed, and one empty, longer than 64 characters, or holding a control character or one that shows nothing or reorders the text, so that two labels it alone sets apart look alike (`is_unseen`), never reaches a call; the zero-width joiner and non-joiner stay, since scripts and emoji need them. Siblings' labels may still meet in the cases §4 names. | `concurrent_same_label_starts_give_one`, `concurrent_same_label_makes_give_one`, `a_rename_to_a_siblings_label_is_taken`, `tests::a_label_is_trimmed_and_bounded`, `tests::a_label_holds_nothing_unseen` |
| **Access follows the tree** | Every call is checked against the access rule before it touches anything, and a refused call changes nothing. Serves invariant 4. | `access`, `a_session_controls_its_projects_plain_processes` |
| **Only the tree's levels exist** | A start the levels do not allow is refused `NotHere`, and starts nothing; a session of the old level is shown, run and ended, but nothing new starts in it; a project is never run, attached, sent input or resized. | `levels_are_refused_elsewhere`, `an_old_level_session_holds_nothing_new`, `a_project_is_no_process`, `a_start_below_a_session_being_run_is_refused` |
| **A process runs in its folder** | A session runs in the folder its start gave, or its project's; a plain process in its parent's, or the root directly under `/`; a run uses the folder kept. | `process_runs_in_its_folder`, `a_run_keeps_its_folder` |
| **A run can change the command** | A run given a command runs it, and keeps it in place of the old, which a later run without one then runs. | `run_takes_a_new_command` |
| **A folder that cannot be made changes nothing** | A start that cannot make its folder leaves nothing, and a run an exited process where one was. | `a_failed_start_leaves_the_path_as_it_was` |
| **A stopped holder leaves no files** | Once a holder's scope is stopped, by an end, the holder's death, a failed start or a daemon's start, no lock file, socket or scope file of it is left, so the runtime directory does not grow with every id made. | `an_end_removes_the_holder_files`, `a_failed_start_leaves_the_path_as_it_was`, `daemon_start_stops_holders_that_never_ran`, `daemon_start_finishes_told_ends`, `workspaces-holders-socket`: `forget_removes_the_lock_and_socket` |
| **End takes the subtree** | After an end, no project or process is left at or below its path, nor any OS process one of them started, nor anything kept for them, even with starts racing the end. A second end of the path returns only once the first is done. A holder that does not answer is ended all the same. | `end_removes_the_subtree`, `end_kills_descendants`, `end_takes_a_frozen_holder` |
| **A lost holder saves its process** | A holder that dies, of this version or another, takes its OS processes with it, on macOS only those the hang-up of its terminal ends (§4), and its process is saved with the command kept at its path. | `holder_death_saves_its_process`, `a_holder_of_another_version_that_dies_is_saved`, `a_holder_that_stopped_answering_and_dies_is_saved`; that its OS processes end is checked on Linux alone |
| **A holder of another version stays kept** | The kept entry of a process whose holder is of another version is written back as it was read. | `a_holder_of_another_version_stays_kept` |
| **An exit keeps the screen** | An exited process's last screen stays attachable until it is ended or run. What it wrote is in that screen if it arrives within a second of its exit; on macOS, if it was written before the exit (§4). | `exited_process_keeps_its_screen`, `last_output_survives_exit` |
| **A command that cannot run exits** | As §1. | `command_that_cannot_run_exits_127` |
| **Children outlive an exit** | A process's exit leaves the processes below it running. | `processes_below_outlive_an_exit` |
| **Late attach sees now** | An attach at any moment gets the screen, cursor and input modes as they are, whether or not anyone was attached before, unless its holder is of another version. | `late_attach_sees_current_screen` |
| **Attach has no gap** | An attach gets every byte written after its screen, once, in order. | `attach_has_no_gap` |
| **Watch has no gap** | A watch misses no change between what exists and `Live`. | `watch_has_no_gap` |
| **A watch shows projects** | A watch gives each project at or below its path, then each make, rename and end of one, with its label. | `watch_reports_projects` |
| **A terminal answers with no viewer** | A process's questions to its terminal are answered, once, whether or not anyone is attached. | `queries_answered_once_with_no_viewer` |
| **Keyboard flags follow the protocol** | Each screen has its own stack, and push, pop and set change it as the [protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) says. | `keys::tests::each_screen_has_its_stack`, `keys::tests::a_pop_goes_back_and_an_empty_stack_resets`, `keys::tests::a_set_follows_its_mode`, `keys::tests::a_full_stack_evicts_its_oldest`, `keys::tests::a_huge_pop_empties_a_full_stack`, `keys::tests::only_known_flags_are_kept`, `workspaces-screen-vt100`: `names_the_screen_and_parameters_of_keyboard_flags` |
| **A process is promised no keys a viewer does not send** | The keyboard flags' question goes unanswered, so a process that asks uses its older forms. | `keyboard_flags_go_unanswered` |
| **A late viewer knows the keys** | A viewer attached after a process changed its keyboard flags, on either screen, is given the bytes that build the same stacks, unless its holder is of another version, though no viewer reads them yet; a process that changed none adds nothing to the screen. | `late_attach_sees_keyboard_flags`, `keys::tests::a_replay_gives_back_full_stacks`, `a_process_that_sets_no_flags_gets_no_replay` |
| **A send is bounded** | A send past the limit of unread input is refused `NotReading`. | `a_send_past_the_limit_is_refused`, `term::tests::unread_input_is_bounded` |
| **Answers are bounded** | The answers to a process's terminal questions never take its unread input past the limit a send has. | `term::tests::unread_input_is_bounded` |
| **No viewer stalls a process** | A viewer that does not read never delays a process; its stream ends with `Failed` instead. A viewer that drops its stream is let go at once, even by a quiet process. | `slow_viewer_never_stalls_a_process`, `dropped_attach_lets_go`, `workspaces-rpc-socket`: `forward_lets_a_quiet_stream_go_with_its_caller` |
| **No watcher stalls the tree** | A watcher that does not read never delays a change, and never silently misses one; its stream ends with `Failed` instead. | `slow_watcher_is_dropped` |
| **One size** | As §1. | `latest_resize_sets_the_size` |
| **A screen always fits** | The screen of the largest size, every cell styled, fits one line of wire. | `workspaces-screen-vt100`: `largest_screen_fits_a_line` |
| **A viewer knows the size** | A viewer gets the size its screen was taken at, and a `Resized` before the first byte written at a new size, so a copy kept from its stream matches the process's screen. | `viewer_sees_every_resize` |
| **A process knows its place** | Its environment holds its `GODEL_PATH` and none of the nesting variables. | `process_runs_in_its_folder`, `no_nesting_variables_reach_a_process` |
| **The calls are served as described** | Each call over the socket is checked against `calls::describe`, so a malformed one reaches no call, is made as the caller its connection gives, and answers what the direct call does, a refusal by its name with its definition as its text; values are in wire's shapes. An attach ends with no fault when its process exits or is ended, and with `Failed` when its viewer falls behind. | `every_call_is_served_as_described`, `the_identity_calls_round_trip_on_the_wire` |
| **The core is pure** | The `workspaces` crate and everything it pulls in names no runtime, socket, store or terminal crate, and no source file under it names an I/O, clock, thread, process or environment module. Serves invariant 6. | `workspaces_core_is_pure` |

## 3. Behaviour

**Imports.** The core imports wire alone, for `Path`, `Bytes` and the call
format. The hub is reached only through the `tree` port, whose adapter,
`workspaces-tree-hub`, reads the topic `workspaces` of owner `/` with `latest`
and `schema`, declares it as a state topic of the shape `Kept`, and publishes
to it, all as the user `/`, since only the user writes a topic of owner `/`.

**Access.** A caller `c` has the workspace `w = parent(c)`. Paths compare as
the [system design](../../docs/design.md#workspaces) says. The user reaches
every node with every call; no node is ever at `/`, which a make or start
names only as the parent of what it makes, and an attach or watch as where
it looks. A session `c` in a project `w` reaches `w`'s tools too.

```
control : make           reaches what it makes directly under `/`, so c
                           must be `/`
          start            reaches what it makes below the parent it is
                           given: that parent must be at or below c, or
                           be w, for a session starting a plain process
          run, end, rename reach a path below c, or for a session, a
                           tool of w
view    : attach, watch    reach a path at or below w
input   : send, resize     reach c itself
```

A process controls what is below itself, and a session also its project's
tools, so it can start a project's board or any shared tool, which outlives
it. Nothing else widens: no other session, nothing in another project or
directly under `/`, nothing for a process that is not a session in a
project, and no input, since nothing types into a process but the process
itself and the user; the
[system design](../../docs/design.md#reach)'s project table follows
(`access::tests::what_is_made_is_controlled_by_the_caller`,
`access::tests::a_session_controls_its_projects_plain_processes`, `access`,
`a_session_controls_its_projects_plain_processes`). The rule takes a
node's kind from the kept tree, never from the plain kind a holder found
before the read shows (`daemon::tests::what_the_tree_knows_of_a_node`). A
call the paths, and the kind a start asks for, alone put out of reach is
refused whatever the tree knows,
and one with a node the tree knows to be of another kind is refused even
while another is unread (`access::tests::an_unread_kind_the_rule_needs_fails`).

A call is checked in this order, and the first failure is its refusal; a make
or start draws its id once its reach is checked, and checks the rest after:

| call | checks |
|---|---|
| `make` | `OutOfReach`, `Taken` |
| `start` | `OutOfReach`, unless a session's reach in its project needs the kind of the session or its project, the tree is unread and no node it needs is known to be of another kind, which fails; `NotHere` by its parent and folder, unless the tree is unread and that needs it, which fails (§3 *Keeping*), `Ending`, `Taken` |
| `run` | `OutOfReach`, failing as `start`'s does, the tool's kind counting too, `Ending`, `Unknown`, `NotHere`, `Exists` |
| `rename` | `OutOfReach`, failing as `start`'s does, the tool's kind counting too, `Unknown`, then a failure while the tree is unread or if the holder cannot be read, `Taken` |
| `end` | `OutOfReach`, failing as `start`'s does, the tool's kind counting too, `Unknown` |
| `attach` | `OutOfReach`, `Unknown`, `NotHere`, `NotRunning` |
| `send` | `OutOfReach`, `Unknown`, `NotHere`, `NotRunning`, `NotReading` |
| `resize` | `OutOfReach`, `Unknown`, `NotHere`, `NotRunning` |
| `watch` | `OutOfReach` |
| `own` | `OutOfReach` for a caller inside a session, `NotHere` unless the caller is a session, a failure while the tree is unread, `Taken` |
| `hand` | `OutOfReach` for a caller inside a session, `NotHere` unless the caller is a session with an identity, a failure while the tree is unread |
| `take` | a failure while the tree is unread, `Taken`; made as any caller |
| `swap` | a failure while the tree is unread, `Taken`; made as any caller |
| `whose` | none; made as any caller, and answers none while the tree is unread |

**Shape.** Workspaces is a pure core and the adapters that fill its ports
(system design, *Cores, ports and adapters*). The daemon, in `godel daemon`,
is the core's daemon with its adapters; a holder is `godel` run again as one
process's holder, with the core's holder and its adapters. The runtime
supplies the core its configuration: the folder root and the runtime
directory. Where holders run, as the slice on Linux, and the program a holder
runs as, since workspaces cannot name the binary, are the scope adapter's; the grace period
of a stop is a constant of the core, handed to it.

```
callers ──wire──▶ rpc-socket ──▶ daemon (core)
                                   ├─ holders-socket ─wire─▶ holder (core)
                                   ├─ scope-systemd, on Linux     ├─ terminal-pty
                                   ├─ scope-macos, on macOS       └─ screen-vt100
                                   ├─ tree-hub ─wire─▶ hub
                                   └─ ids-urandom
```

| port | what the core needs or offers | adapter |
|---|---|---|
| `rpc` | the daemon's calls, served as wire says from the core's `Describe`, as the build the runtime gives | `workspaces-rpc-socket`, on `wire-rpc-socket` |
| `holders` | both ends of the seam between the daemon and its holders: the one-daemon lock; finding the holders that run, by their lock files; calling one; learning when one dies; serving the daemon from a holder | `workspaces-holders-socket`, on `wire-rpc-socket` |
| `scope` | to start a holder in a scope of its own, holding the OS processes it starts, and stop that scope: on Linux a cgroup; on macOS the holder's process group, and the processes a stop finds from it | `workspaces-scope-systemd` on Linux, `workspaces-scope-macos` on macOS |
| `tree` | to read the kept tree's latest entry, with its version and that version's shape; to declare `Kept`; to replace the tree, or learn the hub has no such topic; to learn when the hub answers again | `workspaces-tree-hub`, on `wire-rpc-socket` |
| `terminal` | to run a command on a terminal in its folder, made if missing, with its environment, and to read, write, resize and wait on it | `workspaces-terminal-pty` |
| `screen` | a copy of the screen: take bytes, resize, give the bytes that redraw it, and name each sequence it does not handle, with the cursor's place and the screen shown when it came | `workspaces-screen-vt100` |
| `ids` | bytes drawn at random, of which the core makes each id, taking only those that map evenly onto its characters | `workspaces-ids-urandom`, reading `/dev/urandom` |

The core holds every rule and decision: the tree and its claims, labels and
levels, access, the order of each call, how an id is made of drawn bytes, what is kept and when it is written, the answers to a
terminal's questions, and the limits on input and on every stream. It names
each holder by a slot it derives from the runtime directory and the path,
and hands that slot to every port that needs it. It reads no clock: each
deadline is a constant of the core, handed to the port that waits. It reads
no environment: it says which variables to remove and add, and the terminal
adapter applies that to the environment the holder was started with. Work
that runs beside the calls, such as following each holder, writing the kept
tree and passing changes to watchers, is one future: the runtime runs a
daemon's beside its server, and a holder's serves inside it.

**Holding.** Each process that runs is held by a holder, which owns the
process's terminal and a copy of its screen, and lives until the process is
ended or saved, running each command started or run at its path. Each holder
runs in a scope of its own, outside the daemon's, so stopping the daemon
signals no holder, and stopping a holder's scope ends every OS process its
processes started; on macOS, every one a stop can find (§4). The daemon holds no process: it keeps the tree, finds
every holder again when it starts, and runs as the only daemon. The daemon and
a holder speak wire, with the holder's version in place of the build, so a new
build of `godel` reaches every holder whose calls did not change. A holder of
another version, or one that does not answer within 3 s when the daemon
starts, is one the daemon cannot read.

**Keeping.** What runs is what the holders hold; the kept tree adds the
projects, and the processes no holder holds, as saved. A kept tree is read when its entry's
shape, as `schema` gives it for the entry's version, is one this build knows,
compared as JSON: its own, or an older one it reads as its own. A topic never
declared, or declared with no entry, is read as the empty tree. Until the
daemon has read the kept tree, it writes nothing; once it has, it writes the
tree after every call that changes what is kept, declaring `Kept` before its
first write and again once the hub answers that it has no such topic, and
answers that call once the hub has taken the write. One
writer sends only the latest tree (`the_writer_sends_only_the_latest`). A
read, declare or write the hub does not take within 3 s, whether it is down,
of another build, or slow, or a write it answers it has no such topic for,
leaves the hub unreachable: the call answers without
it, as every later call does at once until the hub answers again, and the
writer then writes the tree as it then is. A kept tree found in a shape this
build does not know is never taken as a tree, declared over or written.

Until the daemon has read the kept tree, a path it knows nothing of may still be
saved, so a run, attach, send or resize there fails rather than being
refused `Unknown`; and every rename of a path not claimed fails, since a
sibling's label, or the node's own, may be in the tree alone
(`a_found_session_takes_its_kind_from_the_tree`,
`a_found_session_that_dies_before_the_read_stays_a_session`,
`a_start_before_the_read_runs`). A make, or a plain start directly under `/`, runs, its id
and label checked against what the daemon knows (`a_start_before_the_read_runs`). A
session's call on its project's tools fails while the kind of the session,
its project or the tool is in the tree alone and none it needs is known to
be of another kind, which refuses
(`a_session_controls_its_projects_tools_once_the_tree_is_read`).
A start below anything else that is not a project made since fails, since the
kind and folder of its parent are in the tree alone
(`a_start_below_a_session_before_the_read_fails`). An end removes what holders hold
at or below its path, and once the tree is read, removes what it kept there
too; an end at a path where the daemon knows of nothing at or below fails.

| when | workspaces |
|---|---|
| `make` | draws an id, again while a node is or is kept at it, or an end is removing, or failed, at or below it; checks the label against `/`'s children; keeps the project; sends `Project`. Its folder is not made: the terminal adapter makes it when the first process that starts in it starts |
| `start` | draws an id below the parent as `make` does, and claims that path and the label before starting anything; starts a holder in a new scope, first stopping any scope a cut-short start left for the path, which runs the process in its folder on a new terminal of the given size; keeps the command; sends `Changed`. An end that began meanwhile then removes the process |
| `run` | claims the path; as a start of the command given, or of the kept one, keeping the one given, and for a process that has exited through the holder it has |
| `rename` | sets the label where the daemon holds it, keeps it, and sends `Changed` or `Project`; a holder knows no label, so none is called |
| a process's environment is made | takes that of the daemon that started its holder, removes the nesting variables, adds the command's, then `GODEL_PATH` and `TERM=xterm-256color`; `GODEL_WORKSPACES_HOLDER`, which marks a holder, never reaches a process, even when the command sets it (`env::tests::plan_strips_and_adds`) |
| the process writes | updates the screen copy and the keyboard flags, answers the process's terminal questions from the copy, and passes the bytes to each viewer without waiting; an answer is input like any other, dropped if it would take the unread input past its limit |
| a viewer or watcher falls behind | ends its stream with `Failed` |
| a holder does not answer a call within 3 s | the call fails; an end stops the holder's scope all the same |
| `send` | queues the bytes for the process without waiting |
| `resize` | sets the terminal and the screen copy together, and puts `Resized` in each viewer's stream at that point |
| the process exits | waits up to a second for its last output; marks it exited; sends `Exited` to viewers and `Changed` to watchers; processes below it keep running |
| `end` | claims every path at or below, so starts there are refused `Ending`; tells each holder it is ending; stops each holder's scope, hanging up its OS processes and killing those left after a grace period; removes each from what is kept, a project once nothing is left below it; removes the lock file and socket of each holder it stopped, the scope adapter having removed the scope file, and stops each saved process's scope again and removes its files, failing if that stop fails; sends `Ended` for each |
| a holder dies | stops its scope, so its process ends with all it started, and removes its lock file and socket; marks the process saved and sends `Changed`, or with nothing kept for it, removes it and sends `Ended` |
| a holder cannot be read | leaves its process running, out of reach, at the path its lock file records, and keeps its entry as the kept tree held it: a run at its path is refused `Exists`, an attach, send, resize or rename fails, a watch opened after does not show it, and an end removes it |
| a holder gets no command within a minute | exits, and its scope ends with it; this is a start a stopping daemon cut short |
| the daemon starts | takes the one-daemon lock, waiting until no other daemon runs; rebuilds the tree from the holders it finds; stops the scopes of holders that died while it was down, that never ran a command, and that an end told they are ending, which finishes those ends, so what is kept for them is dropped from what is read; reads the kept tree, waiting up to 3 s; then serves |
| the kept tree is read | reads an entry an older build wrote with no labels with each node's last segment as its label, and one older still as `Plain` in the root (`kept::tests::the_oldest_entry_reads_as_plain_in_the_root`); gives each holder found at the start its label, kind and folder, sending `Changed` if they differ; adds each kept project, sending `Project`; saves each kept process no holder holds, drops what an end made meanwhile removed, sends `Changed` for each saved process, and writes the tree if it differs from what was read |

**Limits.** Unread input is at most 1 MiB per process, a viewer's unread
output at most 4 MiB, and a watcher's unread events at most 1024.

## 4. Open assumptions

- **On macOS a holder can be started holding a socket of the daemon's,**
  since sockets there, like pipes, are made and marked close-on-exec in two
  steps, and a holder started between them keeps one; the daemon's `ps` reads
  avoid this by using files (guard:
  `workspaces-scope-macos`: `a_capture_never_waits_on_a_process_started_beside_it`), but a client's or a
  holder's connection made in that moment stays open in the new holder, so its
  peer may not see it close until that holder ends. Closing what a holder
  inherits would take `unsafe`, which godel forbids. Unseen so far. Default:
  accepted.
- **A node's label, and a session's kind and folder, are kept only in the hub,**
  not by its holder, and so is a project, so while the tree cannot be read
  nothing can start in a kept project or session, and nothing can be renamed.
  Default: they fail until the hub answers.
- **The old level stays until the user ends it.** An older build kept no
  projects, and kept its sessions directly under `/`, with their processes
  below them. This build reads each where it was kept, outside the levels:
  `watch` reports it, and it is run, renamed and ended as any node is, a run
  starting it with the command, kind and folder it was kept with, or as
  plain in the root from the oldest shape. Nothing new is made in it: a
  start below such a session, or below a process an older build kept below a
  plain one or deeper than the levels, is refused `NotHere`
  (`an_old_level_session_holds_nothing_new`). No call moves it into a
  project; the user moves a session by hand, as the
  [system design](../../docs/design.md) says. Default: accepted.
- **Two siblings kept can read back with one label,** since a kept label is
  read as it shows, as is the last segment that labels a node an older build
  kept: each control or unseen character becomes `?`, it is trimmed and cut
  to 64 characters, and it is `?` if nothing is left, as `a` and ` a` are, or
  `a\u{200B}` and `a\u{2060}`. So a tree kept under looser rules than these
  stays readable
  (`kept::tests::a_kept_label_that_is_no_label_is_read_as_one`,
  `kept::tests::a_segment_that_is_no_label_is_made_one`). Siblings' labels
  then differ only once one is renamed. Default: accepted; such labels are
  rare, and a rename to either label is refused `Taken` until then.
- **A holder's update, and a holder adopted again, keep the label, kind and
  folder the daemon has at that moment,** under the same lock as they are
  applied and sent, so a rename or the read landing between a holder's
  change and its applying is not undone. No test makes that moment happen.
  Default: accepted.
- **A stop that fails when a daemon starts is tried again only by a run, an
  end, or the next daemon's start:** a run stops its slot's scope before it
  starts a holder, and an end of a saved process stops it again and removes
  its files, failing, with the path left ending, if that stop fails. No test
  makes a stop fail. Default: accepted.
- **A session that crashes stays,** with its processes running, as any process's
  children do.
- **An agent that starts an agent gets a plain process under its session,**
  since a session is refused `NotHere` there. `Kind` is the caller's word: nothing
  checks that a session runs an agent.
- **A process read from the oldest kept shape shows the root,** whichever folder
  it started in, and a run starts it there
  (`kept::tests::the_oldest_entry_reads_as_plain_in_the_root`). Default:
  accepted.
- **A holder found by a starting daemon shows as plain in the root, labelled by
  its last segment, until the tree is read,** then `Changed` gives its label,
  kind and folder
  (`a_found_session_takes_its_kind_from_the_tree`, `a_found_session_that_dies_before_the_read_stays_a_session`, `kept::tests::a_found_holder_takes_its_label_kind_and_folder_from_the_tree`). Until then a run or rename of it fails (`a_found_process_under_a_newer_tree_is_not_run`). If
  the tree is in a shape this build does not know, it stays so, and a
  session's calls on it as its project's tool fail. Default: accepted.
- **A start below a session that is claimed is refused even if it stays a session,**
  since it may not be one once that settles. Only a run's has a guard
  (`a_start_below_a_session_being_run_is_refused`); a start's and a cleanup's do
  not. Default: refused.
- **A make, or a plain start directly under `/`, before the read checks its id
  and label only against what the daemon knows,** so once the tree is read it
  may share its label with a kept sibling until one is renamed, and its id may
  be a kept node's, by a chance of about n / 2.8 × 10¹² over n kept nodes, the
  one made winning at that path. Default: accepted.
- **A holder found with nothing in the tree shows plain in the root,** even below a
  session, as one started in an outage before a daemon restart does; a run starts
  it there, and directly in a project, it is a tool in its sessions' reach.
  Default: accepted; unguarded.
- **A new tool is out of its sessions' reach until its start settles,** since
  nothing is kept for a new process until then. Default: a run, end or rename
  of it by a session is refused `OutOfReach`
  (`daemon::tests::what_the_tree_knows_of_a_node`,
  `access::tests::a_session_controls_its_projects_plain_processes`).
- **A told end cut short leaves what was not told,** so a process can stay held
  below a session that has gone, until it is ended.
- **A caller's path is taken as given.** A process can name any path, so
  access stops mistakes, not a process that lies about where it is. Deferred:
  `Caller` becomes a pass workspaces can verify.
- **A holder that exits before it listens is found only at the start's
  deadline.** The `scope` port's `launch` returns once the holder is started,
  so a start whose holder dies at once fails after the 10 s the daemon waits
  for it to listen, not sooner. Default: wait; the failed start stops the
  scope.
- **A hub that refuses a call of the tree is taken as unreachable.** The
  hub refuses one on a bug, such as a value it finds `Mismatch`, or once a
  process calling as the user has redeclared the topic `workspaces`, as the
  [system design](../../docs/design.md#open-assumptions) allows; then every
  later write is refused `Mismatch` for as long as that shape stands. The
  adapter answers `Unreachable`, and `answers` resolves no sooner than 1 s
  on, so a refusal that persists costs one try of the read, the declare or
  the write each second. Default: retried, never given up on. The retry
  itself has no guard.
- **A shape another writer declares before the daemon's first write, or
  after the hub lost the topic, is declared over.** The hub has no
  conditional declare, and the daemon reads the topic only when it starts.
  Default: it is, and the write replaces what that writer kept.
- **A shape another writer declares that the tree also fits goes
  unnoticed,** since the hub takes the write. Default: the write lands.
- **A hub that lost the topic has it back only at the next change,** since
  the daemon looks at the topic only when it writes. A machine restart
  before then loses the tree. Default: it waits for the change.
- **`workspaces-tree-hub`'s guards use a stand-in hub.** Each call they make
  is checked against `hub::describe`, but the answers (a topic never declared
  refused `Undeclared`, one declared with no entry read as none, an unchanged
  declare keeping its version) are written to match the hub's design. Against
  a real hub only a tree kept over a daemon restart is guarded, by `godel`'s
  `a_process_whose_holder_died_comes_back_saved`.
- **A daemon's start costs one scope stop per dead lock file,** a
  `systemctl stop` on Linux; on macOS one read of the process table, or none
  once an earlier stop removed the scope file. A holder's lock file and
  socket are removed once its scope is stopped after an end, its death, a
  failed start or a daemon's start, so only those of holders whose scope
  would not stop, and of starts a stopping daemon cut short, are left; the
  next daemon's start removes the latter. Default: every one is stopped, as
  a scope a dead holder left may still be loaded.
- **A kept tree in a shape this build does not know leaves the tree unread
  for as long as it is there:** a run, attach, send or resize at a path it
  knows nothing of fails, a start below anything but `/` or a project made
  since fails, every rename of a path not claimed fails, an end where the
  daemon knows of nothing at or below fails, and no make or start is kept. Default: so it stays until the user replaces the topic or
  runs a build that knows the shape.
- **A panic in work beside the calls is a bug, not a contained failure.**
  Every such task of a role shares its one background future, so a panic
  in one stops that daemon's or holder's background. Default: none is
  caught; a daemon whose background stops ends, and its service starts it again; a
  holder's ends the holder, and its process is saved.
- **A holder that does not answer when the daemon starts stays out of
  reach,** as one of another version, until it is ended, even if it answers
  later.
- **A told end whose scope does not stop when the daemon starts drops
  nothing:** what is kept for its path stays, so the path comes back saved
  once the tree is read, and a later run there starts its holder in the same
  unit, stopping that unit first. Default: it is kept, as if no end had been
  told.
- **An end that the daemon had begun telling holders of is never finished**
  if an upgrade that changes the holder's calls comes between, since the new
  daemon cannot ask those holders whether they are ending.
- **A process runs through workspaces as it runs in a terminal directly.** No
  guard checks it, and it is not yet shown. It is to be shown by hand for one
  agent CLI, side by side with it run directly: the trust prompt, a
  streaming reply, the permission dialog, Shift-Tab, a multi-line paste, a
  resize, detaching mid-reply and attaching again, and quitting then a
  resumed start. Modified keys such as Shift-Enter are out of it: see
  *The keyboard flags' question goes unanswered*.
- **The terminal answers only the questions it knows:** the device
  attributes, the cursor position and its version. Colour and keyboard
  flag questions go unanswered, so a process uses its fallback. A process
  that waits on an unanswered question waits.
- **The keyboard flags' question goes unanswered until a viewer sends keys
  by them.** Workspaces keeps the flags and does not turn keys into bytes,
  so an answer would tell a process to expect a form it does not get: by
  the [protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/)'s
  detection, an answer means support. A process could then offer Shift-Enter
  for a new line, a key it never receives as one, and drop its fallback. A
  modified key such as Shift-Enter reaches a process in the older form. A process that sets flags
  unasked gets the older forms too. Deferred: answering, in the change that
  has a viewer follow the flags from the `Bytes` and the `Screen`.
- **A terminal reset (`ESC c`) leaves the keyboard flags as they are,** since
  the screen copy handles it and does not report it. The protocol states no
  rule, but expects a typed `reset` to recover a terminal a crashed process
  left in its mode. Deferred: clearing them. Default: flags outlast a reset,
  so a later viewer is replayed them.
- **`?1047h` is not seen as the alternate screen** by the screen copy, so
  flags set under it go on the main stack. Default: they do.
- **A late viewer gets the screen and only the latest history above it.**
  The screen copy keeps the rows that scroll off the top of the main screen,
  up to 2000 rows and 2 MiB, so that the screen and its history still redraw
  within a line. Older rows are dropped. Rows that leave the alternate
  screen, or that are erased rather than scrolled off, are not kept. A kept
  row loses whether it wrapped onto the next.
- **A late viewer of a process on its alternate screen gets that screen,
  not the main screen behind it,** so when the process leaves the alternate
  screen that viewer shows a blank main screen until the process redraws.
- **The nesting variables are those observed:** those that mark a terminal
  multiplexer, and those an agent CLI sets for its own child OS processes, as
  their parent. One a later version adds passes through.
- **A holder of another version is out of reach** until an end removes it, so
  an upgrade that changes the holder's calls leaves every process running
  before it out of reach until it is ended. One started while the hub was
  unreachable has no kept entry, so a restart of the machine loses it.
- **A holder the daemon cannot read leaves no command to save** but the
  one kept for its path. When one dies, of another version or one that
  stopped answering, with no command kept for its path, as while the tree
  is unread, or when it started while the hub was
  unreachable, its process is removed and `Ended` is sent; one the tree
  keeps comes back saved once the tree is read. Default: removed
  (`a_holder_of_another_version_with_nothing_kept_that_dies_is_ended`).
- **A kept entry whose value is not of the shape it names** is read as a
  tree in a shape this build does not know. Default: never read or
  written over.
- **The shape `Kept` is compared as JSON,** as `schemars` writes it for
  the kept tree's own types, which carry no descriptions, so a change to
  `schemars`' output alone makes a new shape. Default: it is handled as any
  new shape, as the [conventions](conventions.md) say.
- **A call that changes what is kept waits up to about three of the hub's
  3 s deadlines** against a hub that is slow but answers: the write before
  it, its own declare and its own write. Default: it waits.
- **A write the hub applies after the `tree` adapter has given up on it
  can land after a later write.** The hub's `publish` takes no condition,
  and the adapter opens a new connection for each call, so workspaces cannot
  make a late write lose to a newer one; that needs a capability the hub
  does not offer, such as publishing only while the latest entry is still a
  given one. Default: a late write may land; the next write replaces it.
- **A start or end made while the hub is unreachable is lost** if the daemon
  or the machine stops before the hub answers again.
- **A holder's scope that will not stop is stopped again for as long as it
  will not,** once its holder has died, no sooner than 5 s after the last
  try, so a stop that keeps failing costs one `systemctl` call each 5 s on
  Linux, and on macOS, where a stop fails once anything of the scope is left
  10 s after it began, each try then costs 10 s of `ps` reads, one every
  50 ms, with kills in the last 5 s. Default:
  it is retried, never given up on. The pause is pinned by
  `workspaces-holders-socket`: `follow_other_waits_its_after`; the retry,
  a failed call's, has no guard, as below.
- **What a failed call leaves has no guard** for a part-way end, or a start
  whose scope or holder fails, since no test makes a scope stop fail, or a holder
  fail mid-start. Such a start at an exited process's path may leave the new
  command running if only its answer was lost, a holder the daemon cannot read if
  it stopped answering, or a saved process, or none, if its holder has gone. At a
  new or saved path, a scope that will not stop leaves a holder out of reach.
- **The order of a call's checks has no guard of its own.** `access` pins reach
  first, and `end_takes_a_frozen_holder` pins `Ending` ahead of `Unknown`.
- **The viewer and watcher sizes in *Limits* have no guard.** No test pins 4 MiB or 1024; the tests
  of a viewer or watcher that falls behind pin only that it is dropped.
- **An OS process that moves itself to another cgroup escapes an end,** as a
  process does when it starts a service of its own.
- **On macOS, an OS process escapes its scope once no process of the scope
  is its parent or shares its process group.** A stop finds the scope's
  processes from its holder, as children and as members of their groups, and
  keeps each one found, so a child whose parent dies first is still found;
  but one that leaves its group and loses its parent between two reads, 50 ms
  apart, is not; and a stranger that leads a new group under the id of one
  of the scope's that ended between two such reads is taken for the scope's.
  When a holder dies, a stop has nothing to start from: the hang-up of its
  terminal ends the process and what shares its terminal,
  unless they ignore it, and every other process it started keeps running,
  as an agent's tool shells, each in a session of its own, do. What keeps
  running is shown saved, out of reach, and a run starts the command again
  beside it. Default: accepted; a watcher beside each holder is deferred
  until leaks are seen.
- **On macOS a process's last output reaches its screen only if written
  before it exits.** The exit of a terminal's controlling process revokes the
  terminal, so a child it leaves writing gets an error
  ([_exit(2)](https://keith.github.io/xcode-man-pages/_exit.2.html)); on
  Linux it writes on until the holder's second ends. Default: accepted.
- **An end the daemon had not yet told every holder of is lost if the daemon
  stops,** and starts below it are accepted again once the daemon is back.
- **Processes survive the user logging out only while the user's service
  manager lingers;** without it, the cgroups end at the last logout, and the
  tree comes back saved. On macOS the daemon, a launchd agent, ends at
  logout, and its holders, in groups of their own, are not signalled by
  launchd; whether the session's end reaches them is unverified. Default:
  accepted; what it ended comes back saved.
- **The processes below a session that exited keep running** with no process
  controlling them; only the user can end them.
