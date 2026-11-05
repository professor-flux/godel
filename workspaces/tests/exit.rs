//! An exit keeps the screen; children outlive an exit; a run starts the
//! kept command again.

mod support;

use support::*;
use workspaces::{Code, Command, Event, Status};

fn exited(path: &wire::Path, code: Code) -> impl Fn(&Event) -> bool {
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
async fn run_starts_the_kept_command() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/r");
    let mut watch = Watch::open(&ws, &user(), &path).await;
    // It reads a line before it exits, so a run is seen running.
    let script = "echo run=$$.; read x";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text(".").await;
    let first = number(&view.contents(), "run=");
    ws.send(&user(), &path, b"\n").await.unwrap();
    watch.until(exited(&path, Code::Exit(0))).await;
    view.to_end().await;

    let run = ws.run(&user(), &path, None).await.unwrap();
    assert_eq!(run.command, sh(script));
    assert_eq!(run.status, Status::Running);
    watch.until(changed_to(&path, Status::Running)).await;
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text(".").await;
    let contents = view.contents();
    assert_eq!(contents.matches("run=").count(), 1, "{contents}");
    assert_ne!(number(&contents, "run="), first, "{contents}");
}

#[tokio::test]
async fn run_reuses_an_exited_holder() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/again");
    let mut watch = Watch::open(&ws, &user(), &path).await;
    let script = "echo holder=$PPID.; read x";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text(".").await;
    let holder = number(&view.contents(), "holder=");
    ws.send(&user(), &path, b"\n").await.unwrap();
    watch.until(exited(&path, Code::Exit(0))).await;
    assert_eq!(fx.scopes(), 1);

    ws.run(&user(), &path, Some(size(30, 100))).await.unwrap();
    assert_eq!(
        fx.scopes(),
        1,
        "a run of an exited process started a holder"
    );
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text(".").await;
    assert_eq!(number(&view.contents(), "holder="), holder);
    let want = size(30, 100);
    assert_eq!(
        view.seen().screen.screen().size(),
        (want.rows(), want.cols())
    );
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
    // Either may exit first: the flood takes longer than the late writer's
    // pause on a slower terminal.
    for path in [&flood, &late] {
        if !watch.events.iter().any(exited(path, Code::Exit(0))) {
            watch.until(exited(path, Code::Exit(0))).await;
        }
    }

    let view = View::attach(&ws, &user(), &flood).await;
    assert!(
        view.contents().contains("line2999\nLAST."),
        "{}",
        view.contents()
    );
    // On macOS a controlling process's exit revokes its terminal, so the
    // writer it leaves cannot write ([_exit(2)](https://keith.github.io/xcode-man-pages/_exit.2.html)).
    #[cfg(target_os = "linux")]
    {
        let view = View::attach(&ws, &user(), &late).await;
        assert!(view.contents().contains("late."), "{}", view.contents());
    }
}

#[tokio::test]
async fn processes_below_outlive_an_exit() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (parent, child) = (p("/pa"), p("/pa/c"));
    ws.session(&parent, sh("read x; exit 0")).await;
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
