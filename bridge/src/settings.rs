//! The commands of godel's hooks and status line where they are the same in
//! every session, and how a command is recognised as godel's.

/// How long a hook may run, in seconds; the bridge's own deadline is shorter.
pub const HOOK_TIMEOUT: u64 = 5;
/// The words after the program in a hook's command, and in a status line's.
const HOOK: [&str; 2] = ["bridge", "hook"];
const LINE: [&str; 2] = ["bridge", "line"];
/// What a hook's or a line's verb is followed by where it finds its session
/// by the id of the agent named next.
pub const BY_ID: &str = "--by-id";
/// What follows the agent in a status line, before the command whose line it
/// shows outside godel.
pub const THEN: &str = "--then";

/// The variable and value that turn the harness's own memory off.
pub const AUTO_MEMORY_OFF: (&str, &str) = ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");

/// The hook command, the same in every session, by which `program` finds its
/// session from the id of `agent` in the hook's input.
pub fn hook_by_id(program: &str, agent: &str) -> String {
    format!(
        "{} {} {BY_ID} {}",
        shell_words::quote(program),
        HOOK.join(" "),
        shell_words::quote(agent)
    )
}

/// The status line, the same in every session, by which `program` finds its
/// session from the id of `agent` in its input; outside godel it shows what
/// `then`, a shell command, prints, or nothing.
pub fn line_by_id(program: &str, agent: &str, then: Option<&str>) -> String {
    let line = format!(
        "{} {} {BY_ID} {}",
        shell_words::quote(program),
        LINE.join(" "),
        shell_words::quote(agent)
    );
    match then {
        Some(then) => format!("{line} {THEN} {}", shell_words::quote(then)),
        None => line,
    }
}

/// Whether `command` is godel's hook for `agent`, run by a program at any
/// absolute path: [`hook_by_id`]'s, or the bare form, which finds its session
/// by `GODEL_PATH`.
pub fn is_hook(command: &str, agent: &str) -> bool {
    match program_words(command).as_deref() {
        Some([a, b]) => [a, b] == HOOK,
        Some([a, b, flag, named]) => [a, b] == HOOK && flag == BY_ID && named == agent,
        _ => false,
    }
}

/// Whether `command` is [`line_by_id`]'s for `agent`, run by a program at any
/// absolute path.
pub fn is_line(command: &str, agent: &str) -> bool {
    match program_words(command).as_deref() {
        Some([a, b, flag, named, rest @ ..]) => {
            let then = match rest {
                [] => true,
                [flag, _] => flag == THEN,
                _ => false,
            };
            [a, b] == LINE && flag == BY_ID && named == agent && then
        }
        _ => false,
    }
}

/// The words of `command` after its program, where the program is named by
/// an absolute path, as godel installs itself.
fn program_words(command: &str) -> Option<Vec<String>> {
    let mut words = shell_words::split(command).ok()?;
    if !words.first()?.starts_with('/') {
        return None;
    }
    words.remove(0);
    Some(words)
}
