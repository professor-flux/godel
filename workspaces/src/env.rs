//! A program's environment.

use std::collections::BTreeMap;
use std::ffi::OsString;

use crate::{Command, Path};

/// The variables that mark a terminal multiplexer or an agent session as a
/// program's parent, as observed from a running agent CLI. A list, never a
/// pattern: a pattern would also take the user's own settings.
pub(crate) const NESTING: &[&str] = &[
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_PANE_ID",
    "ZELLIJ_SESSION_NAME",
    "CLAUDECODE",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_EFFORT",
    "CLAUDE_JOB_DIR",
    "CLAUDE_PID",
];

/// Marks a process as a holder, naming its files; never reaches a program.
pub(crate) const HOLDER: &str = "GODEL_WORKSPACES_HOLDER";

/// `base` without the nesting variables, then the command's, then
/// `GODEL_PATH` and `TERM`; never `HOLDER`.
pub(crate) fn program_env(
    base: impl IntoIterator<Item = (OsString, OsString)>,
    command: &Command,
    path: &Path,
) -> BTreeMap<OsString, OsString> {
    let mut env: BTreeMap<OsString, OsString> = base
        .into_iter()
        .filter(|(name, _)| !NESTING.iter().any(|n| name == n))
        .collect();
    for (name, value) in command.vars() {
        env.insert(name.into(), value.into());
    }
    env.remove(std::ffi::OsStr::new(HOLDER));
    env.insert("GODEL_PATH".into(), path.to_string().into());
    env.insert("TERM".into(), "xterm-256color".into());
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_nesting_keeps_the_rest_and_adds_place() {
        let base = [
            ("TMUX", "x"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_FOO", "kept"),
            ("TERM", "dumb"),
            ("HOME", "/h"),
            (HOLDER, "/run/x"),
        ]
        .map(|(n, v)| (OsString::from(n), OsString::from(v)));
        let command = Command::new("x")
            .env("HOME", "/other")
            .env("A", "b")
            .env(HOLDER, "/run/y");
        let env = program_env(base, &command, &Path::parse("/a/b").unwrap());
        let get = |n: &str| env.get(&OsString::from(n)).and_then(|v| v.to_str());
        assert_eq!(get("TMUX"), None);
        assert_eq!(get("CLAUDECODE"), None);
        assert_eq!(get(HOLDER), None);
        assert_eq!(get("CLAUDE_CODE_FOO"), Some("kept"));
        assert_eq!(get("HOME"), Some("/other"));
        assert_eq!(get("A"), Some("b"));
        assert_eq!(get("GODEL_PATH"), Some("/a/b"));
        assert_eq!(get("TERM"), Some("xterm-256color"));
    }
}
