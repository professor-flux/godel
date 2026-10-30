//! A process's environment.

use wire::Path;

use crate::Command;
use crate::ports::EnvPlan;

/// The variables that mark a terminal multiplexer or an agent session as a
/// process's parent, as observed from a running agent CLI. A list, never a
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

/// Marks a process as a holder, naming its files; never reaches a process.
pub(crate) const HOLDER: &str = "GODEL_WORKSPACES_HOLDER";

/// What a process's environment is made of: the names removed from the
/// environment the holder started with, then the variables added. The
/// command's come before `GODEL_PATH` and `TERM`; none is `HOLDER`.
pub(crate) fn plan(command: &Command, path: &Path) -> EnvPlan {
    let mut remove: Vec<String> = NESTING.iter().map(|n| (*n).to_owned()).collect();
    remove.push(HOLDER.to_owned());
    let mut add: Vec<(String, String)> = command
        .vars()
        .iter()
        .filter(|(name, _)| name != HOLDER)
        .cloned()
        .collect();
    add.push(("GODEL_PATH".to_owned(), path.to_string()));
    add.push(("TERM".to_owned(), "xterm-256color".to_owned()));
    EnvPlan { remove, add }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_strips_and_adds() {
        let command = Command::new("x")
            .env("HOME", "/other")
            .env("A", "b")
            .env(HOLDER, "/run/y");
        let plan = plan(&command, &Path::parse("/a/b").unwrap());
        let mut removed: Vec<&str> = NESTING.to_vec();
        removed.push(HOLDER);
        assert_eq!(plan.remove, removed);
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        assert_eq!(
            plan.add,
            vec![
                pair("HOME", "/other"),
                pair("A", "b"),
                pair("GODEL_PATH", "/a/b"),
                pair("TERM", "xterm-256color"),
            ]
        );
    }
}
