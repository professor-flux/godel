//! A process knows its place.

mod support;

use support::*;

#[tokio::test]
async fn process_runs_in_its_folder() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let script = "pwd > here; printf %s \"$GODEL_PATH\" > path; echo done > done";
    ws.start(&user(), &p("/w1/w2/prog"), sh(script), None)
        .await
        .unwrap();
    fx.file("w1/w2/done", "done").await;
    let here = std::fs::read_to_string(fx.config.root.join("w1/w2/here")).unwrap();
    assert_eq!(
        here.trim_end(),
        fx.config.root.join("w1/w2").to_str().unwrap()
    );
    let path = std::fs::read_to_string(fx.config.root.join("w1/w2/path")).unwrap();
    assert_eq!(path, "/w1/w2/prog");

    ws.start(&user(), &p("/top"), sh("pwd > top"), None)
        .await
        .unwrap();
    let top = fx.file("top", "\n").await;
    assert_eq!(top.trim_end(), fx.config.root.to_str().unwrap());
}

/// The variables that mark a terminal multiplexer or an agent session as a
/// process's parent.
const NESTING: &[&str] = &[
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

#[tokio::test]
async fn no_nesting_variables_reach_a_process() {
    let fx = Fixture::new();
    let mut env: Vec<(&str, &str)> = NESTING.iter().map(|name| (*name, "set")).collect();
    env.push(("CLAUDE_CODE_FOO", "kept"));
    env.push(("TERM", "dumb"));
    let _server = fx.serve("/n", &["sh", "-c", "env > env.txt; echo end > end"], &env);
    fx.file("end", "end").await;
    let text = std::fs::read_to_string(fx.config.root.join("env.txt")).unwrap();
    let vars: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('=')).collect();
    let get = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    for name in NESTING {
        assert_eq!(get(name), None, "{name} reached the process");
    }
    assert_eq!(get("CLAUDE_CODE_FOO"), Some("kept"));
    assert_eq!(get("GODEL_PATH"), Some("/n"));
    assert_eq!(get("TERM"), Some("xterm-256color"));
    // The variable that marks a holder is the holder's own, not the process's.
    assert_eq!(get("GODEL_WORKSPACES_HOLDER"), None);
}

#[tokio::test]
async fn command_variables_reach_a_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let command = sh("printf %s \"$GREETING\" > greeting").env("GREETING", "hello");
    ws.start(&user(), &p("/v"), command, None).await.unwrap();
    assert_eq!(fx.file("greeting", "hello").await, "hello");
}
