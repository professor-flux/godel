//! Processes outlive the server; only one server runs at a time; a server
//! that starts finds its holders again.

mod support;

use std::time::Duration;

use support::*;
use workspaces::{Command, Error, Event, Refused, Status, Workspaces};

const SCRIPT: &str = "printf 'before.\\n'; read x; echo \"got $x.\"; exec sleep 1000";

#[tokio::test]
async fn process_outlives_the_server() {
    let fx = Fixture::new();
    let server = fx.serve("/kept", &["sh", "-c", SCRIPT], &[]);
    server.stop();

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
    assert!(view.contents().contains("before."), "{}", view.contents());
    ws.send(&user(), &p("/kept"), b"hi\n").await.unwrap();
    view.until_text("got hi.").await;
}

#[tokio::test]
async fn one_server_at_a_time() {
    let fx = Fixture::new();
    let server = fx.serve("/s", &["sleep", "1000"], &[]);
    let second = tokio::spawn(Workspaces::open(fx.config.clone()));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !second.is_finished(),
        "a second server opened beside the first"
    );
    server.stop();
    let ws = tokio::time::timeout(WAIT, second)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(ws.attach(&user(), &p("/s")).await.is_ok());
}

#[tokio::test]
async fn an_unreadable_holder_keeps_its_process() {
    let fx = Fixture::new();
    let id = fx.holder_id();
    let pid = fx.launch_old_holder(&id);
    let ws = fx.open().await;
    assert!(alive(pid), "the server stopped a holder it could not read");

    let old = p("/old");
    let start = ws.start(&user(), &old, Command::new("true"), None).await;
    assert!(
        matches!(start, Err(Error::Refused(Refused::Exists))),
        "{start:?}"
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
async fn server_start_stops_holders_that_never_ran() {
    let fx = Fixture::new();
    fx.launch_idle_holder(&fx.holder_id());
    assert_eq!(fx.scopes(), 1);
    let _ws = fx.open().await;
    assert_eq!(fx.scopes(), 0, "a holder that never ran a command was kept");
}

#[tokio::test]
async fn server_start_finishes_told_ends() {
    let fx = Fixture::new();
    let server = fx.serve("/told", &["sleep", "1000"], &[]);
    server.stop();
    fx.tell_ending(&fx.only_holder());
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

#[tokio::test]
async fn an_unreadable_holder_that_dies_is_ended() {
    let fx = Fixture::new();
    let id = fx.holder_id();
    let pid = fx.launch_old_holder(&id);
    let ws = fx.open().await;
    let mut watch = Watch::open(&ws, &user(), &p("/")).await;
    watch.until_live().await;

    let holder = fx.old_holder_pid(&id);
    let killed = std::process::Command::new("kill")
        .args(["-KILL", &holder.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    watch.until(|e| *e == Event::Ended(p("/old"))).await;
    assert!(gone(pid).await, "the process outlived its holder");
    assert_eq!(fx.scopes(), 0);
}
