//! An exit keeps the screen; children outlive an exit.

mod support;

use support::*;
use workspaces::{Code, Command, Event, Status};

fn exited(path: &workspaces::Path, code: Code) -> impl Fn(&Event) -> bool {
    let path = path.clone();
    move |e| {
        matches!(e, Event::Changed(process)
        if process.path == path && process.status == Status::Exited(code))
    }
}

#[tokio::test]
async fn exited_process_keeps_its_screen() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/x");
    let mut watch = Watch::open(&ws, &user(), &path).await;
    ws.start(&user(), &path, sh("echo goodbye.; exit 3"), None)
        .await
        .unwrap();
    watch.until(exited(&path, Code::Exit(3))).await;

    for _ in 0..2 {
        let view = View::attach(&ws, &user(), &path).await;
        assert!(view.contents().contains("goodbye."), "{}", view.contents());
        view.to_end().await;
        assert_eq!(view.seen().exited, Some(Code::Exit(3)));
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    // A start at an exited process's path runs the new command on a fresh screen.
    ws.start(&user(), &path, sh("echo second.; exec sleep 1000"), None)
        .await
        .unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text("second.").await;
    assert!(!view.contents().contains("goodbye."), "{}", view.contents());
}

#[tokio::test]
async fn command_that_cannot_run_exits_127() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/missing");
    let process = ws
        .start(&user(), &path, Command::new("/no/such/program"), None)
        .await
        .unwrap();
    assert_eq!(process.status, Status::Exited(Code::Exit(127)));
    let view = View::attach(&ws, &user(), &path).await;
    assert!(
        view.contents().contains("/no/such/program"),
        "{}",
        view.contents()
    );
}

#[tokio::test]
async fn last_output_survives_exit() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let flood = p("/flood");
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    let script =
        "i=0; while [ $i -lt 3000 ]; do echo line$i; i=$((i+1)); done; printf LAST.; exit 0";
    ws.start(&user(), &flood, sh(script), None).await.unwrap();
    let late = p("/late");
    // HUP is ignored before the fork, so the leader's exit cannot hang up
    // the writer before it ignores it.
    let script = "trap '' HUP; (sleep 0.3; echo late.) & exit 0";
    ws.start(&user(), &late, sh(script), None).await.unwrap();
    watch.until(exited(&flood, Code::Exit(0))).await;
    watch.until(exited(&late, Code::Exit(0))).await;

    let view = View::attach(&ws, &user(), &flood).await;
    assert!(
        view.contents().contains("line2999\nLAST."),
        "{}",
        view.contents()
    );
    let view = View::attach(&ws, &user(), &late).await;
    assert!(view.contents().contains("late."), "{}", view.contents());
}

#[tokio::test]
async fn processes_below_outlive_an_exit() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (parent, child) = (p("/pa"), p("/pa/c"));
    ws.start(&user(), &parent, sh("read x; exit 0"), None)
        .await
        .unwrap();
    ws.start(
        &parent,
        &child,
        sh("echo \"pid=$$.\"; exec sleep 1000"),
        None,
    )
    .await
    .unwrap();
    let view = View::attach(&ws, &user(), &child).await;
    view.until_text(".").await;
    let pid = number(&view.contents(), "pid=");

    let mut watch = Watch::open(&ws, &user(), &parent).await;
    ws.send(&parent, &parent, b"\n").await.unwrap();
    watch.until(exited(&parent, Code::Exit(0))).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert!(alive(pid), "the process below died with its parent");
    let mut now = Watch::open(&ws, &user(), &child).await;
    now.until_live().await;
    assert!(
        now.events
            .iter()
            .any(|e| matches!(e, Event::Changed(process)
        if process.path == child && process.status == Status::Running))
    );
}
