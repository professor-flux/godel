//! Processes outlive the daemon; only one daemon runs at a time; a daemon
//! that starts finds its holders again.

mod support;

use std::time::Duration;

use support::*;
use workspaces::{Command, Error, Event, Refused, Status};

const SCRIPT: &str = "printf 'before.\\n'; read x; echo \"got $x.\"; exec sleep 1000";

#[tokio::test]
async fn process_outlives_the_daemon() {
    let fx = Fixture::new();
    let daemon = fx.serve("/kept", &["sh", "-c", SCRIPT], &[]);
    daemon.stop();

    let ws = fx.open().await;
    let mut watch = Watch::open(&ws, &user(), &p("/kept")).await;
    watch.until_live().await;
    assert!(
        watch.events.iter().any(|e| matches!(e,
            Event::Changed(process) if process.path == p("/kept") && process.status == Status::Running)),
        "{:?}",
        watch.events
    );
    let view = View::attach(&ws, &user(), &p("/kept")).await;
    view.until_text("before.").await;
    ws.send(&user(), &p("/kept"), b"hi\n").await.unwrap();
    view.until_text("got hi.").await;
}

#[tokio::test]
async fn one_daemon_at_a_time() {
    let fx = Fixture::new();
    let daemon = fx.serve("/s", &["sleep", "1000"], &[]);
    let second = tokio::spawn(open(fx.config.clone(), fx.scope(), fx.holders()));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !second.is_finished(),
        "a second daemon opened beside the first"
    );
    daemon.stop();
    let ws = tokio::time::timeout(WAIT, second)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(ws.attach(&user(), &p("/s")).await.is_ok());
}

#[tokio::test]
async fn a_holder_of_another_version_keeps_its_process() {
    let fx = Fixture::new();
    let id = fx.holder_id();
    let pid = fx.launch_old_holder(&id);
    let ws = fx.open().await;
    assert!(alive(pid), "the daemon stopped a holder of another version");

    let old = p("/old");
    let start = ws.start(&user(), &old, Command::new("true"), None).await;
    assert!(
        matches!(start, Err(Error::Refused(Refused::Exists))),
        "{start:?}"
    );
    let run = ws.run(&user(), &old, None).await;
    assert!(
        matches!(run, Err(Error::Refused(Refused::Exists))),
        "{run:?}"
    );
    let attach = ws.attach(&user(), &old).await;
    assert!(matches!(attach, Err(Error::Failed(_))), "{attach:?}");
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    assert!(watch.changed().is_empty(), "{:?}", watch.events);
    assert!(alive(pid));

    ws.end(&user(), &old).await.unwrap();
    watch.until(|e| *e == Event::Ended(old.clone())).await;
    assert!(gone(pid).await, "the process outlived the end");
    assert_eq!(fx.scopes(), 0);
}

#[tokio::test]
async fn a_holder_that_does_not_say_what_it_holds_stays_out_of_reach() {
    let fx = Fixture::new();
    let id = fx.holder_id();
    let pid = fx.launch_stalled_holder(&id);
    let ws = fx.open().await;
    assert!(
        alive(pid),
        "the daemon stopped a holder that did not answer"
    );

    let old = p("/old");
    let start = ws.start(&user(), &old, Command::new("true"), None).await;
    assert!(
        matches!(start, Err(Error::Refused(Refused::Exists))),
        "{start:?}"
    );
    let attach = ws.attach(&user(), &old).await;
    assert!(matches!(attach, Err(Error::Failed(_))), "{attach:?}");
    assert!(alive(pid));

    ws.end(&user(), &old).await.unwrap();
    assert!(gone(pid).await, "the process outlived the end");
    assert_eq!(fx.scopes(), 0);
}

#[tokio::test]
async fn daemon_start_stops_holders_that_never_ran() {
    let fx = Fixture::new();
    fx.launch_idle_holder(&fx.holder_id());
    assert_eq!(fx.scopes(), 1);
    let _ws = fx.open().await;
    assert_eq!(fx.scopes(), 0, "a holder that never ran a command was kept");
}

#[tokio::test]
async fn daemon_start_finishes_told_ends() {
    let fx = Fixture::new();
    let daemon = fx.serve("/told", &["sleep", "1000"], &[]);
    daemon.stop();
    fx.tell_ending(&fx.only_holder()).await;
    let ws = fx.open().await;
    assert_eq!(
        fx.scopes(),
        0,
        "an end its holder was told of was not finished"
    );
    let attach = ws.attach(&user(), &p("/told")).await;
    assert!(
        matches!(attach, Err(Error::Refused(Refused::Unknown))),
        "{attach:?}"
    );
}

/// With no kept tree, nothing holds the command of a holder of another
/// version, so its death leaves nothing to save (design §4).
#[tokio::test]
async fn a_holder_of_another_version_with_nothing_kept_that_dies_is_ended() {
    let fx = Fixture::new();
    let id = fx.holder_id();
    let pid = fx.launch_old_holder(&id);
    let ws = fx.open().await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    kill(fx.old_holder_pid(&id));
    watch.until(|e| *e == Event::Ended(p("/old"))).await;
    let run = ws.run(&user(), &p("/old"), None).await;
    assert!(
        matches!(run, Err(Error::Refused(Refused::Unknown))),
        "{run:?}"
    );
    assert!(gone(pid).await, "the process outlived its holder");
    assert_eq!(fx.scopes(), 0);
}

/// On macOS the runtime directory outlives a restart: every holder's files
/// are still there, and none is held.
#[tokio::test]
async fn a_restart_that_keeps_the_runtime_dir_runs_nothing() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let (_, a) = session_held(&ws, &p("/a")).await;
    let (_, b) = start_held(&ws, &p("/a/b")).await;
    ws.stop().await;
    fx.restart_machine_keeping_files();
    assert!(
        gone(a).await && gone(b).await,
        "a process outlived the restart"
    );

    let ws = fx.open_with(tree.clone()).await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;
    for path in [p("/a"), p("/a/b")] {
        assert!(
            watch.events.iter().any(changed_to(&path, Status::Saved)),
            "{:?}",
            watch.events
        );
        let attach = ws.attach(&user(), &path).await;
        assert!(
            matches!(attach, Err(Error::Refused(Refused::NotRunning))),
            "{attach:?}"
        );
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fx.scopes(), 0, "a kept process ran again unasked");
}
