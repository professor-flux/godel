# godel — design

godel is a place to run many agent sessions and commands at once: it keeps them
alive in a tree, stores the data they publish, and shows them in a
multiplexer the user works in. Its first user is its author: CLI-first, running many
agent sessions at once, and falling back to a bare agent CLI whenever an
alternative adds friction.

This document is the system overview. It treats every part as opaque: what it is,
what it depends on, and what flows between parts. What a part holds, and its seam,
is defined in that part's own `docs/design.md`.

## Scope

godel is:

- a tree of projects, the agent sessions in them and the processes beside
  them, which stay alive and whose startups are kept, to run again when the
  user asks;
- a shared store of the data those processes publish;
- a multiplexer: views of the tree that the user works in, drawn by a frontend;
- one set of calls that the user, agents and tests all make the same way, from a
  command line;
- a program for Linux, under systemd, and macOS, under launchd: where the two
  differ, a port takes an adapter for each, as workspaces' scope does, or an
  adapter branches.

godel is not:

- **an agent.** Agents run as godel's processes; godel never runs a model loop.
- **one OS process.** `godel daemon` holds the hub, workspaces and mux, wiring
  each part's core to its adapters; each process godel runs has a holder outside
  it, and each frontend and bridge is a process of its own.
- **a reinvention of solved parts.** Terminal emulation, process holding, drawing,
  transport and agent tool protocols come from maintained open-source packages and
  open standards.

## Parts

```
godel = Hub × Workspaces × Mux × Inbox × [Bridge]
```

| Part | Is |
|---|---|
| hub | the shared store of published data |
| workspaces | the tree of projects, sessions and processes, kept alive, and the tree kept in the hub; godel's process topology |
| mux | the user's views of the tree: tabs, how each arranges its panes, and the user's actions on them; a frontend draws them |
| inbox | the place items from outside the terminal wait until the user sends each to a project: the items and their topics in the hub, and the transitions between them |
| bridge | what ties an agent CLI, Claude Code, pi, opencode, Codex or agy, to godel: it records the session's state in the hub, teaches the agent to publish its reports, tasks and memories, tells it the items the user sent its project's inbox, names the session in the agent after its label, and writes the guide any agent in a session reads |

Agents and commands are not parts: they are processes that workspaces runs.
`wire` is not a part either: it is the [call format](../wire/docs/design.md) every part speaks, with no
state or behaviour of its own.

A process belongs in workspaces when it reads or writes the hub:

| process | uses the hub to |
|---|---|
| agent session | have its state published by its bridge, and publish and read data itself |
| renderer | read a topic and draw it in a pane, such as a queue of work; the board, a renderer showing each session's status, is planned |
| publishing command | publish what it produces, such as test results |

Work that matters only to the agent that runs it, such as a build it checks,
runs under the agent's own harness instead. Nothing enforces this: it is how
godel is used.

### Cores, ports and adapters

```
adapter   impure: a socket server, a store, terminals, scopes,
   │      a frontend, the clock
   │ implements
port      a trait the core declares for what it needs outside itself
   │ is used by
core      pure: the part's types, rules and decisions
```

Each part is a core with its ports. Every effect on the world outside the core,
and every fact it needs from there, crosses a port, so a core is tested with no
socket, store, terminal or clock. An adapter is driven, filling a port the core
calls out through, such as a store, or driving, calling the core in, such as a
server or a frontend; a driving adapter may run in an OS process of its own and
reach its core over the call format. State an adapter keeps, such as a
frontend's focus, is pure logic of its own beside its effects.

**A core names no other part.** What a part needs from a part below it is a
port in its own terms, such as workspaces' "keep my tree", and the adapter that
fills it is the only code that knows the other part: it translates to that
part's contract, which the part's core exports at its root, and reaches the
running part over the call format. A change inside one part then touches at most
the adapters at its border, never another core.

The runtime picks each core's adapters and wires them. Every part in the daemon
offers its calls through one server that serves any core, answered for that core by a
driving adapter of its own, `<part>-rpc-socket`; the command line and agent
tools are built from one description of those calls. Adapters are named and
placed as the [conventions](conventions.md#crates) say.

### Dependency order

```
runtime     godel ─────▶ every part and adapter

layer 3     bridge ──┬─▶ workspaces
                     └─▶ hub
layer 2     mux ─────┬─▶ workspaces
                     ├─▶ inbox
                     └─▶ hub
layer 1     workspaces ─▶ hub
            inbox ──────▶ hub
layer 0     hub          depends on no part

foundation  wire ◀────── every part
```

A part depends only on parts in layers below it, and on the foundation, and
only through its adapters: a core depends on the foundation alone; an adapter,
on its own core, the foundation, the cores of parts below it for their
contracts, the socket adapter `wire-rpc-socket`, and the crates its port needs. Parts in one layer
never depend on each other, so each layer's parts are built side by side, lowest
first. The runtime holds no part's rules: it wires cores to adapters, starts each
in its role, and owns its sockets and exit codes.

**The hub is godel's one store.** A part above it keeps its own state there,
rather than in a store of its own: workspaces keeps the tree at the state topic
`workspaces` of owner `/`, and the mux keeps each view at `mux-<name>` of owner
`/`, each replaced after every operation that changes it. A state topic holds
what is, not how it came to be; that history is the logs' (`tracing`). Only the
user can write a topic of owner `/`, and each part writes its own as the user.

### Daemon

```
godel daemon        hub, workspaces and mux in one process, each part with
                    its adapters, its own server and its own socket
  └─ holder         one per process, with its terminal and screen, each in a scope of its own
godel               the user's frontend: a driving mux adapter that draws
godel view <name>   the view `main`, or the one named; no view takes a
                    part's name, `daemon`, `board`, `install`, `guide`, `view`
                    or `screen`, so a view's name never reads as one of godel's words
                    (guard: `a_view_named_as_a_part_is_refused`); any
                    other first word is a usage error, so every word
                    after `godel` is a command and a new one takes no
                    view's name (guard: `a_bare_word_is_no_view`)
godel --version     the release, and the short commit when built from a
                    git checkout of godel, as `godel 0.1.0 (a954913)`,
                    with no daemon; `-V` is the same (guards:
                    `version_names_the_release_and_its_commit`, and
                    `a_git_build_carries_its_commit` where CI sets
                    `GODEL_EXPECT_COMMIT=1`)
godel install       installs this binary's daemon as the user's service
                    and starts it again; run again to upgrade
godel install claude [--remove]
                    installs godel's hooks and status line into Claude
                    Code's user settings, or takes them out
godel install pi [--remove]
                    installs godel's extension into pi's global extensions
                    folder, or deletes it
godel install opencode [--remove]
                    installs godel's plugin into opencode's config folder
                    and lists it in its `cli.json`, or takes both out
godel install codex [--remove]
                    installs godel's hooks into codex's `hooks.json`, or
                    takes them out
godel install agy [--remove]
                    installs godel's plugin into agy's global plugins
                    folder, or deletes it
godel guide         inside a session, the bridge's one page for its agent
godel guide board   inside a session, how its agent builds the user a live
                    board: a plain process in the project that subscribes
godel screen <path> a process's screen as text, for a reader that cannot see
                    a pane: `ROWSxCOLS` for a running process, or
                    `ROWSxCOLS exited CODE` or `ROWSxCOLS exited signal N`
                    for one that has exited, then each row with no escape
                    codes and its trailing spaces trimmed. It attaches as a
                    call would, so its reach is attach's and a saved process
                    is refused (1); renders the first screen with `vt100`,
                    the emulator the view uses, through
                    `workspaces-screen-vt100`; reads on for 200 ms, taking
                    the output and resizes that follow the screen, until the
                    `Exited` an exited process's attach sends; and drops the
                    attach, which detaches, without waiting for it to end.
                    An attach that gives no screen fails (2). `--help` or
                    `-h` prints its usage (guards:
                    `screen_prints_a_process_s_size_and_text`,
                    `screen_says_whether_the_process_runs`,
                    `screen_answers_as_attach_does`,
                    `a_process_whose_holder_died_comes_back_saved`,
                    `screen_help_prints_its_usage`, and the unit tests
                    `a_running_process_is_read_and_let_go`,
                    `an_exited_process_says_how`,
                    `an_exit_after_the_last_output_is_still_seen`,
                    `no_screen_fails_with_2`).
                    Not a workspaces call: `godel <part> <call>` is read
                    from the calls' one description, and this renders on
                    the caller's side
godel inbox <verb>  the inbox, as the caller: `add <text>` takes an item in and prints
                    its id; `list [--json]` shows the user the unsorted items,
                    and a session its project's new ones; `send <item> <path>`
                    sends an item to a project, refused (1) where no project is
                    at the path; `dismiss <item>`; `done <item>` marks the
                    session's project's item done; `setup telegram` connects
                    the user's bot and starts its intake; `intake telegram
                    --config <file>` is that intake. A line it cannot read
                    prints its usage (64) ([inbox](../inbox/docs/design.md))
godel <part> <call> one call, from the command line
godel bridge <verb>  a session's start, for claude, pi, opencode, codex or agy, and its moments,
                    each a process that exits
```

**What an agent learns** is the [bridge](../bridge/docs/design.md#what-the-agent-is-told)'s:
a short start text, `godel guide`, and `--help` on each call. `godel --help`
lists godel's commands after the parts, all but the bridge's verbs, which are
its harness's (guard: `godel_help_names_the_guide_and_screen`).

`godel daemon` is one user service, started again if it stops. Its parts start
in dependency order, keep their own sockets and meet only over wire, so a part
is the same part whatever process it shares. A part's server or background that
stops ends the process and the service starts it again; holders are not in that
process, so every process keeps running (invariant 1). A second daemon refuses a
socket that answers and takes over one that does not (guards:
`a_second_daemon_leaves_the_first_alone`,
`a_process_and_its_view_outlive_the_daemon`). The bridge runs once for each moment
its agent's harness reports, and once for each `godel guide`, and is not in the
daemon.

**Getting the binary.** `install.sh`, at the repository's root, is served
from each release and run as
`curl -fsSL https://github.com/professor-flux/godel/releases/latest/download/install.sh | sh`;
it puts a release's `godel` in
`$GODEL_INSTALL_DIR` or `~/.local/bin`, as the user, never as root (guard:
`the_installer_never_asks_for_root`). Its body is one function called on its
last line, so a download cut short runs nothing
(`a_script_cut_short_does_nothing`). The installer and the binary it installs
come from the same release, so a script never offers a step its binary lacks:
a release's copy is stamped with the release's version, its one line
`release=` given that value by `scripts/stamp-install.sh`, which writes nothing
and fails if the stamp does not take; the repository's copy is unstamped
(`a_stamped_copy_installs_its_own_release`, `a_stamp_that_does_not_take_fails`).
`GODEL_VERSION` lifts that: it picks another release's binary, while the
setup steps offered stay this script's, so a step an older binary lacks fails
and is reported as any failed step is.
A release folder is `<base>/download/v<version>/` for `GODEL_VERSION`, or else
for the stamped release, and `<base>/latest/download/` for `GODEL_VERSION=latest`
or an unstamped copy with no `GODEL_VERSION`, where `<base>` is GitHub's releases, fetched
over HTTPS only, or `GODEL_DOWNLOAD_URL`, fetched with any scheme curl takes
(`the_default_download_is_https_only`). Its `SHA256SUMS` line for this
machine's target names the archive and its checksum; a name that is not
`godel-<version>-<target>.tar.gz`, a plain file name, is refused
(`an_archive_name_that_leaves_its_folder_is_refused`), and the release's own
`install.sh` line is passed over
(`a_checksums_line_for_the_installer_is_passed_over`). With no latest release
to read, the error points at building from source
(`no_latest_release_points_at_building_from_source`). It picks the target from
`uname`, the arm64 build for an Intel shell under Rosetta, and refuses any
platform without a release, a Linux on musl and a 32-bit userland, each
pointing at `cargo install` (guards: `each_platform_gets_its_own_archive`,
`an_unsupported_platform_is_refused`, `a_musl_or_32_bit_linux_is_refused`,
`a_release_without_this_platforms_archive_is_refused`,
`a_version_is_fetched_from_its_own_folder`). The Linux builds need glibc 2.35
or newer (Ubuntu 22.04, Debian 12), since they are built on Ubuntu 22.04; a
Linux whose `getconf GNU_LIBC_VERSION` names an older glibc is refused, the
message naming the version found (`a_glibc_older_than_the_builds_is_refused`).
A Linux is musl only when it is not glibc and its `ldd` says musl or a musl
loader is in `/lib`, so a glibc Linux with musl's loader installed beside its
own installs (`a_glibc_as_new_as_the_builds_installs_even_beside_musl`). An
archive whose checksum differs installs nothing
(`a_checksum_mismatch_is_refused_and_installs_nothing`); the binary is moved
in whole over the old one, so a running daemon keeps its own file
(`a_running_godel_keeps_its_own_file`, `an_install_replaces_the_binary_there`,
`the_install_dir_is_honoured`). It names a folder not on `PATH`, comparing
each folder as written, the install folder first made absolute and rid of
`./`, `../` and a trailing `/`, its symlinks kept
(`the_next_steps_are_printed_and_a_folder_off_path_is_named`,
`a_path_entry_is_matched_literally`).

Every download gives up on an address that does not answer within 10
seconds, so curl tries the host's next one, and tries again three times, a
second apart, on a timeout, a refused connection or a transient HTTP error
(408, 429, 500, 502, 503, 504), never on a missing file
(`--connect-timeout 10 --retry 3 --retry-delay 1 --retry-connrefused`, as
[curl(1)](https://curl.se/docs/manpage.html) gives them, each in curl since
7.52, so the installer needs curl 7.52 or newer: macOS 10.13 or newer,
Ubuntu 18.04 or newer; `--retry-all-errors` is not used, since it needs 7.71
and would retry a missing release; guards:
`every_download_gives_up_on_a_dead_address_and_tries_again`, and
`the_default_download_is_https_only` for GitHub's own), so one dead address
of a release host costs seconds, not minutes. Each step is named before it
starts and ended with its outcome, so a slow one is never silent
(`each_step_is_named_before_it_starts`).

The output is fancy where it is a terminal, `NO_COLOR` is unset or empty,
and `TERM` is set and not `dumb`
(`a_terminal_gets_symbols_and_colour_unless_told_not_to`): a step's line is
rewritten in place, ending with a coloured mark, and a download's line says
it is connecting, then how much has come, cut to the terminal's width, as
`stty` or `COLUMNS` gives it, or to 40 columns where neither does, so it
never wraps (`a_download_line_is_cut_to_the_terminals_width`). curl's own words, a retry's
warning among them, are kept aside and shown only when the download fails,
so nothing moves the step's line and no line is left behind
(`a_download_at_a_colour_terminal_keeps_to_its_own_line`). Else each step is
one line of plain ASCII, `<step>... ok` or `failed`, and a warning starts
`warning:` (`output_off_a_terminal_is_plain`). Errors go to standard error,
starting `error:`, coloured only where standard error is a terminal too
(`errors_are_coloured_only_where_standard_error_is_a_terminal`).

**Setting up after installing.** `install.sh` then offers the setup steps:
`godel install`, then `godel install <agent>` for each agent `godel install`
takes whose program, of the agent's name, is on `PATH`
(`the_installer_offers_every_agent_godel_installs_into`), as `command -v`
finds it, so an agent reached only through a shell alias is not found; the agents not found
are named on one line with how to add them later. `GODEL_SETUP` decides, and
any value but these is refused before anything is downloaded
(`an_unknown_setup_is_refused_before_any_download`):

```
GODEL_SETUP = ask   (when unset) at a terminal, asks each step in turn, [Y/n],
                    yes by default; at no terminal, as none
            | all   runs every step, asking nothing, where no other godel is
                    in use; else as none
            | none  runs nothing and prints the steps to run
```

A person is at a terminal when the installer's output goes to one and
`/dev/tty` opens: output to a pipe asks nothing though `/dev/tty` opens
(`output_off_the_terminal_asks_nothing`), and output to a terminal asks
nothing when there is no controlling terminal for `/dev/tty` to open
(`no_terminal_to_open_asks_nothing`). The answers are read from `/dev/tty`,
never standard input, which holds the script under `curl … | sh`, and each
step gets an empty standard input, never the script's
(`the_script_on_standard_input_is_never_a_steps_input`). An end of input at
a question (Ctrl-D) is a no (`an_end_of_input_at_a_question_is_a_no`). So it
runs nothing unless a person at a terminal said yes, or `GODEL_SETUP=all`
asked for it (guards: `nothing_runs_at_no_terminal_or_with_setup_none`,
`at_a_terminal_each_step_is_asked_and_yes_runs_it`,
`no_to_the_daemon_still_asks_for_the_agents`,
`an_answer_that_is_neither_is_asked_again`,
`setup_all_runs_every_step_without_a_terminal`). Each step runs the `godel`
just installed, by its full path, never another first on `PATH`, so the service
`godel install` writes runs the new binary
(`the_installed_godel_is_the_one_run`). A step that fails leaves its own error,
then the command to run it again, its path quoted so it pastes into a shell
whole, and the next step is still asked; the installer exits 1 if any step
chosen failed, and ends with what is left
(`a_failing_step_names_its_retry_and_the_rest_still_run`).

**Another godel in use.** A daemon answers only the binary it runs, and the
agents' hooks name one, so the installer never moves them off another `godel`
unasked. Files are compared, never how their paths are written (`test -ef`),
so a link to the `godel` just installed, or a path to it through a symlink,
as `godel install` records a resolved one, is that `godel`
(`the_godel_just_installed_by_another_path_is_not_another`). Another godel
is in use when the first `godel` on `PATH` is another file, or the service
file `godel install` writes (the launchd plist, or the systemd unit, read as
text, never through the service manager) names an executable other than the
one just installed. A service file naming a path that is not an executable,
as a binary since removed, names none in use: no daemon can start from it
again, so there is nothing to keep
(`a_service_naming_no_executable_names_no_godel_in_use`).

A service file naming the one just installed is an upgrade: its daemon
answers only the build it started from until `godel install` restarts it,
so the setup is asked as above, yes by default, though another `godel`
comes first on `PATH`, which is named, with how to put the install folder
first, before the questions and again after them
(`a_service_of_the_godel_just_installed_is_an_upgrade`,
`an_upgrade_restarts_the_daemon_though_an_older_godel_comes_first`). Where
nothing is asked, at no terminal or with `GODEL_SETUP=none`, one line says
the daemon still runs the old build until `'<path>' install` is run
(`an_upgrade_set_up_later_says_the_daemon_runs_the_old_build`).

Else, before any setup question, it names each other godel, with its
`--version`, one line for one binary first on `PATH` and running the
daemon, one each for two (`two_other_godels_are_each_named`), says how to
put the install folder first on `PATH` where another comes first, and asks
`Switch your daemon and agents to the new godel? [y/N]`
(`another_godel_at_a_colour_terminal_is_named_short`). Only a yes runs the
setup, asked as above, and repeats the `PATH` advice, since a `godel` the
moved daemon does not run is refused
(`yes_to_switching_runs_the_steps_with_the_new_godel`). Enter, `n`, an end
of input, no terminal, `GODEL_SETUP=none`, and `GODEL_SETUP=all`, which says
so, run nothing, leave the service file and every hook as they were, and
print the commands that switch later, the new `godel` by its full path
(`another_godel_in_use_is_named_and_no_leaves_it_be`,
`another_godel_in_use_at_no_terminal_sets_nothing_up`,
`another_godel_in_use_with_setup_none_at_a_terminal_asks_nothing`,
`setup_all_leaves_another_godels_daemon_alone`,
`another_godel_first_on_path_is_named`). Wherever another `godel` comes
first on `PATH`, the steps left for later and the closing `run:` name the
new one by its full path, since a bare `godel` would run the other
(`a_colour_ending_names_the_new_godel_where_another_comes_first`). `all` has no value that
switches: a script that means to switch runs `<new path> install` itself,
after the installer, so moving a daemon is always a command someone wrote.

**Installing.** `godel install` writes the service file from the template the
binary carries (`godel/godel.plist` on macOS, to
`~/Library/LaunchAgents/godel.plist`; `godel/godel.service` on Linux, to
`~/.config/systemd/user/godel.service`), filled with the path the binary was
run by and its folder first in `PATH`, so the service runs that binary wherever
it lives, with `.` and `..` taken out and no link followed, or resolved whole
where taking out a `..` after a link would name another file (guards:
`templates_run_this_binary_wherever_it_lives`, `templates_keep_odd_paths_whole`,
`templates_name_no_placeholder_outside_their_values`,
`a_path_run_with_dots_is_written_without_them`,
`a_path_through_a_link_and_dots_names_the_same_file`). It then restarts the service: on macOS it
boots the agent out, waits until launchd has let it go, and boots it in again in
`gui/<uid>`, failing without booting it in if launchd keeps it
(`the_old_agent_is_gone_before_the_new_one_is_taken`,
`an_old_agent_that_never_goes_is_not_booted_in_again`); on Linux it reloads, enables
and restarts the unit and turns on lingering, or notes that it could not. It
refuses, changing nothing, while any `godel daemon` of the user's, of any
build, is not the service's own, since the service's daemon would find the
sockets taken (guards: `strays_are_daemons_of_any_build_but_the_services`,
`a_stray_daemon_is_refused_before_anything_changes`); on Linux while no user
systemd answers (`linux_without_a_user_systemd_is_refused`); and on macOS while
`XDG_RUNTIME_DIR` is set (`xdg_runtime_dir_on_macos_is_refused`). A plist that
`plutil` finds invalid stops nothing (`a_bad_plist_stops_nothing`). It is done
only when the daemon answers the `build` call with its own build, which
declares nothing, up to 20 tries half a second apart, each ended at 2 seconds
since a call has no deadline (`a_daemon_of_another_build_is_not_an_answer`,
`a_daemon_that_comes_up_late_is_waited_for`,
`a_daemon_that_never_answers_is_given_up_on`); every failure after the old
daemon is stopped says so
(`a_bootstrap_that_never_takes_says_the_daemon_is_stopped`,
`a_failed_restart_on_linux_says_the_daemon_is_stopped`,
`a_daemon_of_another_build_is_not_an_answer`,
`an_old_agent_that_never_goes_is_not_booted_in_again`). It holds an interrupt,
a hangup and a terminate until it is done, saying so, since ending part way
could leave the old daemon stopped and no new one taken. It exits 0 installed,
1 refused, 2 failed (`outcomes_have_their_exit_codes`).

**Installing into an agent.** `godel install <agent> [--remove]`, for
`claude`, `pi`, `opencode`, `codex` or `agy`, puts godel's hooks, extension or plugin
into that agent's own user config, once for every session, and `--remove`
takes them out; what each writes, and how, is the
[bridge's](../bridge/docs/design.md). The user's own entries stay, a file godel
did not write is never replaced or removed, and each write is whole or none; any
other agent exits 64 (`an_agent_godel_does_not_know_is_a_usage_error`).

**Upgrading.** The user builds the new `godel` or runs `install.sh` again,
and runs `godel install`, or says yes when `install.sh` offers it, which
restarts the daemon on the new binary; the build is the binary file's size and
time, and holders keep every process running across it
(invariant 1). Every connection starts by comparing builds, and a caller and
a daemon of different builds make no call rather than misread one (guard: `a_caller_of_another_build_makes_no_call`).
A call, `godel screen` or the view refused so exits 3, as a call that finds
no daemon does, and names this binary's path and `--version`, the binary the
service file names, read from the file as the installer reads it, or that no
service file names one, and the fix: run `<path> install` with the godel to
keep. The daemon's answer carries its build, and the served file is the one
it runs only while that file's build is still the daemon's: then it is
named with its `--version`; else the file was replaced, or removed, since
the daemon started, its version now is not the daemon's and is not given,
and the fix is that file's `install`, which restarts the daemon on it, or
this one's. Where the served file is this binary's own and the daemon runs
it as it is now, this process is the older, its file replaced while it ran,
and the fix is to run that file again. Files are compared by identity, not
by path, and a path Linux names ` (deleted)` is its file's
(guards: `a_refused_caller_is_told_which_godel_the_daemon_runs_and_how_to_switch`,
`a_view_of_another_build_says_which_godel_and_the_fix`, and the unit tests
`a_mismatch_names_both_binaries_and_the_fix`,
`a_replaced_binary_is_told_to_restart_its_daemon`,
`the_daemons_binary_is_known_by_its_build_and_its_file`,
`a_version_is_waited_for_a_second_at_most`,
`a_binary_replaced_while_it_runs_is_known_by_its_path`,
`a_service_file_names_the_binary_it_runs`,
`the_served_binary_is_read_from_the_home_it_was_written_in`). The view asks
the mux's daemon for its build only once it has failed, and waits a second
for the answer at most. The daemon's
answer carries only its build, so the call format is unchanged. A holder is the one exception: it is reached by the
version of its own calls in place of the build, so a holder started before an
upgrade stays reachable while those calls, and what a daemon finds it by, are
unchanged (workspaces tests `holder_calls_match_their_version`,
`holder_files_match_their_version`). A part reads state it kept under an older
shape it knows through the hub's versions (invariant 3); what it does with a
shape it does not know is that part's contract.

## Topologies

### Workspaces

```
/ (global)
├─ process
└─ project
   ├─ process
   ├─ session
   │  ├─ process
   │  └─ process
   └─ session
```

| level | holds | is a process |
|---|---|---|
| global `/` | projects, processes | no |
| project | sessions, processes | no |
| session | processes | yes |
| process | nothing | yes |

A project groups the sessions on one piece of work, such as a manager and an
owner for each part. It has a folder of its own, made by the first process that
starts in it.
A project is a node of the tree, never a process: it is made, renamed and
ended, and never run, attached, sent input or resized; ending it ends everything
in it. A session is an agent CLI's process, marked as one; it has a folder, its
own or its project's, and its processes run there. A process is mostly a
dashboard, showing hub data beside the agents: one directly under `/` reads
everything, one directly in a project reads that project, and one in a session
reads that session. An agent's background work stays inside the agent.
A node stays where it is made, and no call moves one. Moving a session is done
by hand, as the user: start it in the other project, publish its kept topics,
its conversation among them, again at the new path, end it where it was, then
run it, so its bridge resumes the conversation kept there.

Every process godel runs sits at one place in this tree, and that place is its
identity across all parts; a process's parent is its workspace: the topics it
publishes are its own, or its workspace's where that is not `/`, and what it
may read is scoped by its workspace. `/` runs in `~/godel`, never the user's home, since a process there would
start in everything the user owns.

A place is a `Path`, a list of segments; `/` is the root, with none. A segment is
a non-empty name with no `/` or NUL that is not `.` or `..`; nothing else is a
segment. `parent(p)` is `p` without its last segment, and `parent(/)` is `/`.
Paths compare by whole segments, so `/a/bc` is not below `/a/b`.

Every node below `/` has a path and a label:

```
Id    = 8 characters of a-z0-9            drawn by workspaces when the node is made
Label = 1 to 64 characters, trimmed,      what the user sees
        none a control or unseen one
```

An unseen character shows nothing or reorders the text, so two labels it alone
sets apart look alike; workspaces lists them (`is_unseen`).

A node's last segment is its id, drawn at random and never chosen by a caller,
and its path never changes. A rename changes only the label. Siblings' labels
differ, but for the cases [workspaces](../workspaces/docs/design.md) §4
names. Paths are what every part keys by: hub topics' owners, views, the kept tree,
`GODEL_PATH` and the bridge's kept conversation, so a rename touches none of
them. And since a node's topics stay in the hub until they are removed, a
path made from a name would let a new node given an ended one's name inherit
its topics, conversation included; a drawn id is a path no kept node has,
once workspaces has read the kept tree
([workspaces](../workspaces/docs/design.md) §4). The user reads labels,
through the frontend and through watches, while a raw hub path reads as ids.

### Mux

```
view (one per name)             workspaces tree
├─ tab: /                       the plain processes directly under /, and
│  │                            one session an older build kept there, seated
│  └─ pane ·················▶  process
└─ tab: a project               the plain processes directly in it, and one
   │                            of its sessions, seated, with its processes
   ├─ pane ·················▶  process
   └─ hidden pane ··········▶  process
                                a pane is tiled, hidden, or floating
```

Only `/` and projects are tabs, as the frontend offers them. Each tab seats one
session at a time ([mux](../mux/docs/design.md)). A process is a pane of its
home tab: its project's, or `/`'s for one directly under `/` or kept there by
an older build; a session and the processes below it are drawn while it is
seated. Tabs, panes and lists show labels.
Tabs stay in the order they were opened; panes in a tab the user has not
arranged, and the frontend's lists, are in label order, but a seated session's
own follow the tab's ([mux](../mux/docs/design.md)), so a rename can move a
pane in a tab laid out by the rule.
A tab holds how the user arranged its panes, which the mux keeps in the view; a
tab with none is laid out by a rule from the tree's shape. A hidden pane is not
drawn, and its process keeps running. A pane shows one process; a process is
shown in any number of views, or in none. A frontend draws one view, and any
number of frontends may draw the same one. A view's tabs and their arrangements
are its own and never change the workspaces tree.

## Reach

```
user ── keys ──▶ frontend ──▶ mux ─────────────▶ hub
                    ├── keys, screens, starts ─▶ workspaces
                    └── sessions' status, as / ▶ hub
user ── godel <part> <call> ──── as / ─────────▶ any part
agent ── godel <part> <call> ── as its session ▶ any part, within its reach
bridge ── moments ────── as the agent's session ▶ hub
bridge ── its name ────── as the agent's session ▶ workspaces
agent ── godel guide ──── as its session ──────▶ workspaces, hub, within its reach
command ── godel <part> <call> ── as itself ───▶ any part, within its reach
```

- **A call is made as a caller,** the path whose reach it has. A `godel`
  command finds it in this order:
  1. the session workspaces keeps an agent id it carries under: each of
     `CLAUDE_CODE_SESSION_ID`, `PI_SESSION_ID`, `OPENCODE_SESSION_ID`,
     `CODEX_SESSION_ID` and `ANTIGRAVITY_CONVERSATION_ID` that is set and not
     blank is looked up with
     workspaces' `whose`, made as `/`
     ([workspaces](../workspaces/docs/design.md)); ids that name two sessions
     are refused, whatever else is set;
  2. else `GODEL_PATH`, the path workspaces gives each process it runs, which a
     plain process carries, and so does an agent process that was launched
     with it. The launcher, `godel bridge <agent>`, which workspaces runs in a
     session in the agent's place ([bridge](../bridge/docs/design.md)), takes
     `GODEL_PATH` and every agent's id variable from the agent's environment,
     and the agent sets its own id itself. A value that is not a path is a
     usage error;
  3. else, where it carries an id no session owns, none: it is refused, and
     says which agent's id is not a godel session;
  4. else `/`.

  Where workspaces does not say within 1 s whose the ids are, the call goes as
  `GODEL_PATH`, and where that is not set it finds no daemon, as the call would;
  a call that carries an id never goes as `/` (guards:
  `a_plain_process_calls_as_godel_path`,
  `an_owned_agent_id_calls_as_its_session`,
  `an_unknown_agent_id_is_refused_not_root`,
  `an_unknown_agent_id_calls_as_godel_path_where_it_is_set`,
  `ids_of_two_sessions_are_refused`, `no_agent_id_calls_as_root`,
  `an_agent_id_with_no_daemon_finds_no_daemon`, `exit_codes_are_as_wire_says`).
  The frontend refuses to start where `GODEL_PATH` is set, so it always calls as
  `/`. A hook calls as the session its command's form names: the bare `godel
  bridge hook` reads `GODEL_PATH`, and `godel bridge hook --by-id <agent>` the
  session workspaces keeps the id in its input under, or the one that takes the
  id over at a `/clear` or `/resume` in the same folder, never `GODEL_PATH`; it
  does nothing where there is none. How each agent's id comes to be kept in
  workspaces, and how its hooks, extension or plugin are installed, is the
  [bridge's](../bridge/docs/design.md). `godel guide` finds its caller as a
  command does and refuses where that is `/`, since it describes a session
  (guard: `godel_guide_outside_a_session_says_so`). An agent that loses its id
  calls as the user (*Open assumptions*); one the launcher could not register
  for is refused (guard: `an_agent_never_inherits_godel_path`).
- **Every part checks its own access rule** on every call, whoever makes it;
  which views a caller may change is the mux's rule.
- **A project bounds its sessions,** as invariant 4 gives, since a caller reads
  at and below its parent and controls below itself, with one widening: a
  session in a project also controls the plain processes directly in it, so a
  session can start a project's board or other shared tool, which outlives it:

  | caller | reads | writes and controls |
  |---|---|---|
  | `/` | everything | everything |
  | a process directly under `/` | everything | below itself |
  | a session in project P | P | below itself, and P's topics; controls also the plain processes directly in P |
  | a process directly in P | P | below itself, and P's topics |
  | a process in session S | S | below itself, and S's topics |

  Controls here is workspaces' start, run, rename and end; it never covers
  input, which only a process itself and the user send. So only the user makes
  projects and starts sessions in them, and a session never starts, ends or
  renames a sibling session, nor itself, nor anything in another project. The
  hub's widening is its own: a caller also writes the topics its workspace
  owns, where that is not `/`, so a project's sessions share its memories and
  facts ([hub](../hub/docs/design.md)), while a session never writes a
  sibling's topics; a tool it starts publishes as the tool (*Open
  assumptions*).
- **Focus is the frontend's alone,** and only the user moves it, or a process, a
  tab or the layout leaving it. Agents may open, close and arrange a view's tabs
  within their reach, which holds no tab the frontend draws, since those are
  `/` and projects ([mux](../mux/docs/design.md)).

## Data flow

```
user ──keys──▶ frontend ──input──▶ workspaces ──▶ process
user ◀─screen─ frontend ◀─output── workspaces ◀── process

user ──action──▶ frontend ──▶ workspaces           make projects; start, end
                         │                          processes; rename
                         ├──▶ mux ──▶ hub           open, close, arrange, save the view
                         └──▶ hub                   subscribe to each session's status
user ◀─marks, nudge─ frontend                       each session's state; a bell and a
                                                    notification when one needs the user
workspaces ──▶ hub                                  keep the tree

agent ──▶ bridge ──▶ hub                            publish its state and usage
                 └─▶ workspaces                     read its label, to name it
agent ──▶ godel guide ──▶ workspaces, hub           read its place and its siblings' status

agent, command ──▶ godel ──▶ hub                    publish, subscribe
                         ├─▶ workspaces             start, end, rename, watch
                         └─▶ mux                    open, close, arrange tabs
```

1. **Work.** Keys reach the focused process, and mouse reports a process that
   asked for them; a process's output returns to every frontend showing it. The
   mux holds no screen and is never on this path.
2. **Orchestration.** The user and agents ask workspaces for processes; workspaces
   alone decides whether a process exists, runs or ends.
3. **State.** An agent's state is what its bridge last published for it, in
   the session's topic `status`; godel never infers it from the screen. The
   frontend marks each session with it and nudges the user when one needs
   them. A process that shows more reads more topics, so godel never changes
   for new data.
4. **Knowledge.** Processes publish data they own, or their project's, as a
   project's sessions share its memories; any process or pane with access
   subscribes to it.
5. **Coming back.** What runs is what the holders hold; the tree kept in the hub
   adds only the processes no holder holds. So after the machine restarts,
   workspaces shows every process it kept as kept but not running, and none runs
   until the user, or a caller within reach, asks it to. A session run again
   resumes, where it can, the conversation its
   [bridge](../bridge/docs/design.md) kept.

## Governing invariants

1. **Processes outlive godel.** Restarting or upgrading the daemon leaves every
   process running.
2. **A part meets another only through that part's seam**, and only along the
   dependency order.
3. **Nothing is edited in place, and every reader learns of a change in the shape of
   data before it receives data in that shape.**
4. **Access follows the workspaces tree**: a process reads at and below its own
   workspace, writes only what it or a node below it owns, and its
   workspace's topics where that is not `/`, and acts only within its reach; a
   session's reach also holds the plain processes directly in its project
   (*Reach*). The user reaches everything.
5. **One decision, one place.** Whether a process exists, runs or ends is decided by
   workspaces alone.
6. **Cores are pure.** A part's core makes no effect and reads no fact except
   through its ports; every effect is an adapter's.

**A part may read a topic a part above it publishes, through the hub.**
Invariant 2 binds code and calls: the mux names no bridge crate and calls no
bridge, yet its view reads the `status` topic each bridge publishes, as any
reader of a topic does. The shape is the bridge's contract; the mux reads only
its `state` and marks nothing for a state it does not know. Why: a topic is data
in the one store, not a seam, so reading it adds no dependency; the drift it
risks is caught where both parts are visible, by a godel test (the rules that
span parts, below).

| Invariant | Failure it prevents | Guard |
|---|---|---|
| 1 | an upgrade kills every running agent | workspaces tests `process_outlives_the_daemon`, `a_holder_of_another_version_keeps_its_process`; godel test `a_process_and_its_view_outlive_the_daemon` |
| 2 | a change inside one part breaks another | planned: structure check: a core's normal dependencies name no part's crate but the foundation, and an adapter's no part's crate but its own core, the cores of parts below it, the foundation and `wire-rpc-socket` |
| 3 | data rewritten; a reader misreading data in a shape it never checked | hub tests `schema_first`, `nothing_is_edited`, `a_removed_topic_starts_fresh`; `hub-datastore-sqlite` test `a_removal_deletes_nothing` |
| 4 | one process corrupting another's data or ending another's process | hub, workspaces and mux tests `access`; workspaces test `a_session_controls_its_projects_plain_processes` |
| 5 | two requests starting the same process twice | workspaces test `concurrent_runs_give_one`; frontend test `only_end_ends_a_process` (the mux's share) |
| 6 | a rule that can only be tested with a real socket, store or terminal, and an effect hidden where no test sees it | wire test `wire_core_is_pure` (wire, the foundation every core names), hub test `hub_core_is_pure` (the hub), workspaces test `workspaces_core_is_pure` (workspaces), bridge test `bridge_core_is_pure` (the bridge), inbox test `inbox_core_is_pure` (the inbox), mux tests `mux_core_is_pure`, `frontend_logic_has_no_effects` (the mux); each checks that its core's normal dependencies, and everything they pull in, name no runtime, socket, store or terminal crate, and its source names no I/O, clock, thread or process module |

The access rule is a guardrail against mistakes, not a security boundary: every
process runs as the user.

The rules that span parts, each guarded in the part that keeps it:

| rule | guard |
|---|---|
| nothing kept runs again unasked | workspaces test `a_restart_runs_nothing` (workspaces' share, with a fake tree) |
| a part's kept state is current after each operation | workspaces test `the_tree_is_kept_after_each_call` (workspaces' share, with a fake tree); mux test `the_topic_holds_the_view_after_each_call` |
| a bridge calls only as its agent | bridge tests `every_call_is_made_as_godel_path`, `the_parent_is_watched_as_the_session`, `a_backgrounded_session_still_acts_as_itself` |
| only the user moves focus | frontend tests `only_the_user_moves_focus`, `focus_follows_the_layout` |
| the mux is never on the work path | mux tests `mux_core_is_pure`, `no_mux_call_carries_bytes` |
| nothing is made outside the levels of the tree | workspaces test `levels_are_refused_elsewhere` |
| a made node never takes a kept node's path, nor one a caller chose | workspaces test `a_made_path_is_drawn` |
| a rename changes only the label, and stops nothing that runs | workspaces test `a_rename_keeps_the_path`; frontend test `a_rename_keeps_the_view` |
| the board marks a session that is gone, and works before any bridge | planned: godel test `the_board_marks_a_gone_session` |
| a process and its view outlive the daemon, while the view's shape is unchanged | godel test `a_process_and_its_view_outlive_the_daemon` |
| a kept process outlives its holder | godel test `a_process_whose_holder_died_comes_back_saved` |
| every bridge `status` reads as the mux's activity | godel test `every_bridge_status_reads_as_its_activity` |
| every item the inbox delivers reads, in the bridge, as the item it tells the agent | godel test `every_inbox_item_reads_as_the_item_the_bridge_tells` |
| the intake `godel inbox setup telegram` starts is the one the mux's screen shows as running, stopped or missing: the plain process directly under `/` labelled by the one constant both use, the inbox core's `INTAKE_LABEL` | godel tests `the_intake_is_the_plain_process_under_the_root_labelled_inbox`, `setup_refuses_while_an_intake_exists`; frontend test `a_stopped_intake_is_shown` |

## Open assumptions

- **Which godel the daemon runs is read from its service file,** by the
  installer and by a refused caller alike, as `godel install` writes it: a
  daemon started by hand, or a service file reshaped by hand, is not seen,
  and the caller then says no service file names one. Both run the other
  binary with `--version`, which every release answers at once; a caller
  waits a second for its first line at most, the installer does not bound
  it, since POSIX sh has no portable timeout.

- **One process holds every part,** so a fault in one restarts the others and
  drops every frontend's streams, which are made again; only an upgrade makes a
  frontend exit. A part that hangs is not restarted, one that starves the shared
  runtime stalls the others, and a panic while serving one connection ends only
  that connection. Nothing tests the part-stops path, `godel.service` or
  `godel.plist` itself; restarting the service leaves holders running by
  systemd's rules, since their scopes are outside its cgroup, and on macOS since
  launchd kills only the job's process group, which holds no holder
  ([launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)
  `AbandonProcessGroup`; checked by hand on 2026-11-04 with `launchctl
  kickstart -k` and `bootout`), but only a killed daemon is tested.
- **`godel install`'s round trip through launchd and systemd is checked by
  hand,** not by a test, since a test would replace the user's own service: on
  macOS on 2026-11-06, with each refusal seen; not yet on Linux. It matches a
  stray by its command line alone, so a daemon listening in another runtime
  directory, as a test's does, is refused too; the message says to let it end.
  On Linux the path written is `/proc/self/exe`'s, with symlinks resolved, so a
  binary reached through a link is written as its target. Holding the
  interrupt, hangup and terminate signals is checked by hand, by sending them
  to a running install; a kill cannot be held, and one while the old daemon is
  stopped leaves none; default: run `godel install` again. Uninstalling is by
  hand: `launchctl bootout gui/$(id -u)/godel` and removing
  `~/Library/LaunchAgents/godel.plist`, or `systemctl --user disable --now
  godel` and removing the unit.
- **`godel install claude` rewrites the whole settings file,** with its keys in
  sorted order and two-space indents, so the user's layout is not kept, only its
  values. An install over godel's hook in an entry with the user's own takes it
  out of that entry, so `--remove` gives the settings without it, not as they
  were; an event or `hooks` left empty by a remove is taken out. It has been run
  only against a test's home; Claude Code reading the result is checked by hand.
  `godel install pi`, `godel install opencode`, `godel install codex` and
  `godel install agy` have been run only against a test's home as well; pi,
  opencode and codex loading what they write is checked by hand, and agy
  loading its plugin is checked by hand against agy 1.5.25, which lists and
  validates it in a home with no sign-in. A `cli.json` edit keeps the user's values,
  not their layout, and a `plugins` list a remove empties is dropped, whether
  the user had it empty before or godel made it.
- **The plist makes the daemon an interactive job,** since launchd throttles
  the CPU and I/O of a job that does not say what it is
  ([launchd.plist(5)](https://keith.github.io/xcode-man-pages/launchd.plist.5.html)
  `ProcessType`); whether the processes godel runs escape that throttling
  too is unverified. Default: accepted.
- **A process's environment is the service's, not the shell's it was started
  from:** `godel.service` and `godel.plist` set `PATH`, and the plist `LANG`,
  since launchd gives an agent almost none; anything else a shell exports, such
  as an API key, is missing unless given to the start.
- **On macOS the build is read from the binary's path,** so a binary replaced
  between a process's start and that read reports the new file's build; Linux
  reads the running file.
- **On macOS a process godel starts may be asked for folder permissions** as
  the `godel` binary, for folders such as `~/Documents` and `~/Desktop`, and
  again after each new local build, since it is signed afresh.
  Unverified. Default: work in folders outside them, as `~/Repos`.
- **The latest release is read in two requests,** its `SHA256SUMS` and then
  its archive, so a release published between them makes the archive's
  download fail. So does re-running the release workflow over a published
  release: it replaces the files one at a time, so for those seconds an
  install can read the new `SHA256SUMS` with the old archive, or find a file
  missing. Default: run `install.sh` again.
- **The Linux builds run on GitHub's `ubuntu-22.04` runners,** which set
  their glibc 2.35 floor. Ubuntu 22.04's standard support ends in April 2027,
  and GitHub retires the runner image around then; the floor is decided again
  when it does. Default: accepted until then.
- **Between replacing `godel` and restarting the daemon, a start runs the new file
  as a holder of the old daemon,** which works while their holder versions match.
- **A runtime directory's path has a limit** the operating system sets on socket
  paths, 108 bytes on Linux and 104 on macOS: the daemon refuses at start a
  runtime directory in which a holder's socket would not fit
  (godel test `a_long_runtime_dir_is_refused`). The usual `/run/user/<id>`
  and macOS's `~/Library/Caches` are well within it. On macOS the runtime
  directory outlives a restart, which the holders' lock files make safe, and
  the scope files' start times keep a stop from signalling a stranger that
  reused a holder's pid (workspaces test
  `a_restart_that_keeps_the_runtime_dir_runs_nothing`,
  `workspaces-scope-macos` test `stop_spares_a_reused_pid`). Emptying it, as
  a cleaner may empty `~/Library/Caches`, while holders run leaves them
  running out of reach. Default: accepted.
- **Every process of the user must find the same runtime directory.** On
  macOS a shell that exports `XDG_RUNTIME_DIR` sends the command line there,
  while the launchd daemon, which has none, listens in `~/Library/Caches`,
  and the two never meet. Default: leave it unset on macOS
  (`xdg_runtime_dir_on_macos_is_refused`).
- **One daemon at a time rests on the service starting one:** two started at once
  can race for the sockets.
- **Sessions in one project read each other's topics,** as the project's board
  does. They can neither write each other's topics nor control one another,
  but they share the project's topics, which any of them may write or remove,
  and each acts through the project's tools: a tool a session starts or runs
  with any command publishes as itself, and a session may end or rename a tool
  a sibling started. Default: accepted; access is a guardrail.
- **A drawn id can match the path of an ended node,** whose topics the hub
  keeps until they are removed, and the new node then inherits them; over n
  nodes ever made the chance is about n² / 5.6 × 10¹². Default: accepted.
- **Topics an ended node left carry no label,** so a raw hub reading cannot
  say whose they were. Default: accepted.
- **An agent's own names for its session** follow the label as far as the
  [bridge](../bridge/docs/design.md#4-open-assumptions) states.
- **Sessions an older build kept directly under `/`,** and their processes,
  sit outside the levels until the user ends them
  ([workspaces](../workspaces/docs/design.md) §4).
- **A process's screen survives re-attaching end to end**, so a newly opened
  frontend sees its current state: workspaces guards its share
  (`late_attach_sees_current_screen`), and the frontend draws each pane from the
  screen its attach begins with (`mux-frontend-tui` `tests/draw.rs`
  `the_example_tab`), but no test runs a frontend against a real workspaces.
- **A process that carries neither the path workspaces gave it nor an agent
  id calls as the user,** and so can overwrite or redeclare the state a part
  keeps, such as the topic `workspaces` of owner `/`, which that part then
  reads back as it was left.
  A plain process loses its path by clearing it; an agent carries no path, and
  loses its id by clearing it or by running in a background job Claude Code
  moves a session to, whose environment is the user's terminal's
  ([bridge](../bridge/docs/design.md), *Open assumptions*). One that carries
  an agent id a session owns calls as that session, and one that carries an id
  no session owns is refused (*Reach*).
- **A process has one size,** so frontends showing it at different sizes share it:
  the one that resized it last sets it, and the others cut or pad it.
- **A kept start holds the command's environment,** and so whatever secrets it was
  given, in the hub's store, whose folder only the user can read (guard:
  `only_the_user_reads_the_store`). The store is not encrypted.
- **Only the user reaches the sockets,** whose folder in the runtime directory
  the daemon opens to the user alone, as mode 0700 (guard:
  `only_the_user_reaches_the_sockets`), whatever the directory above it
  allows, as when `XDG_RUNTIME_DIR` names a shared one. Any process of the
  user can call every part.
- **While a call to the hub fails, workspaces keeps every process running but
  cannot keep the tree,** so a start then is kept only once a call succeeds, and a
  machine restart meanwhile loses it.
- **An agent that opens, closes or arranges a tab changes a view under the user's
  eyes.**
- **A change to a holder's own calls strands the holders started before it:** their
  processes keep running, but no daemon of the new version reaches them until
  they end.
- **The footprint is unmeasured.** The idle daemon is expected to use no
  CPU, and each process a holder of a few megabytes. Planned guards: the idle daemon
  add no CPU time over ten seconds, and twenty processes stay within a memory
  budget set once it is measured.

## Deferred

- Unloading code inside a running part without a restart.
- Finding a node by its label from the command line; agents are known by their
  ids, plain processes have their path in `GODEL_PATH`, and the user reads
  labels through the frontend.
- An in-house agent that godel drives with deep control.
- Turning how godel is used into programs and tools worth keeping.
- Bridges for agents other than Claude Code, pi, opencode, Codex and agy.
- An agent's calls as its tools, rather than from a command line.
- Waking an idle agent when something it waits on changes.
- Frontends other than the terminal, such as a web page or a remote screen.
- Sharing tools across a group of users.
- Each process holding a pass to its own path that the hub can verify, signed
  with a secret `godel` gives the hub and workspaces.
