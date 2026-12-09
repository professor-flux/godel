//! A session has an identity: the agent's name and the id of its
//! conversation, which names it to that agent alone, is kept with the tree,
//! and passes to the session that takes over a conversation.

mod support;

use support::*;
use workspaces::{Code, Command, Error, Folder, Identity, Kind, Refused, Status};

fn id(agent: &str, id: &str) -> Identity {
    Identity::new(agent, id).expect("an identity")
}

fn sleeper() -> Command {
    Command::new("sleep").arg("1000")
}

/// Two sessions, `a` and `b`, in one project.
async fn two(ws: &Ws<impl workspaces::ports::Tree>) -> (wire::Path, wire::Path) {
    let project = ws.project("godel").await;
    let a = ws.session(&project, "a", sleeper()).await.path;
    let b = ws.session(&project, "b", sleeper()).await.path;
    (a, b)
}

#[tokio::test]
async fn own_then_whose_names_the_session() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, b) = two(&ws).await;

    ws.own(&a, id("claude", "one")).await.unwrap();
    ws.own(&b, id("claude", "two")).await.unwrap();
    assert_eq!(ws.whose(&id("claude", "one")), Some(a));
    assert_eq!(ws.whose(&id("claude", "two")), Some(b));
    // The agent is part of what names it.
    assert_eq!(ws.whose(&id("pi", "one")), None);
}

#[tokio::test]
async fn a_second_own_replaces_the_first() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, _) = two(&ws).await;

    ws.own(&a, id("claude", "one")).await.unwrap();
    ws.own(&a, id("codex", "two")).await.unwrap();
    assert_eq!(ws.whose(&id("claude", "one")), None);
    assert_eq!(ws.whose(&id("codex", "two")), Some(a.clone()));
    // Owning what it already owns is no refusal.
    ws.own(&a, id("codex", "two")).await.unwrap();
}

#[tokio::test]
async fn a_pair_owned_elsewhere_is_taken() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, b) = two(&ws).await;
    ws.own(&a, id("claude", "one")).await.unwrap();
    ws.own(&b, id("claude", "two")).await.unwrap();

    let taken = ws.own(&b, id("claude", "one")).await;
    assert_eq!(taken, Err(Error::Refused(Refused::Taken)));
    // A refused call changes nothing.
    assert_eq!(ws.whose(&id("claude", "one")), Some(a));
    assert_eq!(ws.whose(&id("claude", "two")), Some(b));
}

#[tokio::test]
async fn own_from_root_or_a_plain_process_is_not_here() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, _) = two(&ws).await;
    let tool = ws
        .start(&user(), &a.parent(), "tool", sleeper(), None)
        .await
        .unwrap()
        .path;
    let loose = ws
        .start(&user(), &user(), "loose", sleeper(), None)
        .await
        .unwrap()
        .path;

    for caller in [user(), tool, loose, p("/nothing")] {
        let owned = ws.own(&caller, id("claude", "one")).await;
        assert_eq!(owned, Err(Error::Refused(Refused::NotHere)), "{caller}");
        let handed = ws.hand(&caller).await;
        assert_eq!(handed, Err(Error::Refused(Refused::NotHere)), "{caller}");
    }
    assert_eq!(ws.whose(&id("claude", "one")), None);
}

#[tokio::test]
async fn an_ended_session_owns_nothing() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, b) = two(&ws).await;
    ws.own(&a, id("claude", "one")).await.unwrap();

    ws.end(&user(), &a).await.unwrap();
    assert_eq!(ws.whose(&id("claude", "one")), None);
    // The pair is free again.
    ws.own(&b, id("claude", "one")).await.unwrap();
    assert_eq!(ws.whose(&id("claude", "one")), Some(b));
}

#[tokio::test]
async fn identity_is_kept_across_a_restart() {
    let fx = Fixture::new();
    let tree = FakeTree::new();
    let ws = fx.open_with(tree.clone()).await;
    let (a, b) = two(&ws).await;
    ws.own(&a, id("claude", "one")).await.unwrap();
    ws.own(&b, id("pi", "two")).await.unwrap();
    ws.hand(&b).await.unwrap();
    ws.stop().await;

    // A daemon that finds the holders still running reads it back, and a
    // handing session is still handing.
    let ws = fx.open_with(tree.clone()).await;
    assert_eq!(ws.whose(&id("claude", "one")), Some(a));
    assert_eq!(ws.whose(&id("pi", "two")), Some(b.clone()));
    let folder = fx.config.root.clone();
    assert_eq!(ws.take(id("pi", "three"), &folder).await, Ok(Some(b)));
    ws.stop().await;

    // So is a machine that restarted: the saved sessions keep theirs.
    fx.restart_machine_keeping_files();
    let ws = fx.open_with(tree).await;
    assert!(ws.whose(&id("claude", "one")).is_some());
    assert!(ws.whose(&id("pi", "three")).is_some());
    assert_eq!(ws.whose(&id("pi", "two")), None);
}

#[tokio::test]
async fn a_rerun_session_keeps_its_identity() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    let a = ws.session(&project, "a", Command::new("true")).await.path;
    ws.own(&a, id("claude", "one")).await.unwrap();
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch
        .until(changed_to(&a, Status::Exited(Code::Exit(0))))
        .await;
    ws.rerun(&user(), &a).await.unwrap();
    ws.rename(&user(), &a, label("renamed")).await.unwrap();
    assert_eq!(ws.whose(&id("claude", "one")), Some(a));
}

#[tokio::test]
async fn take_adopts_only_a_session_handing_over_in_that_folder() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    let elsewhere = Folder::parse(fx.dir.path().join("elsewhere").to_str().unwrap()).unwrap();
    let a = ws.session(&project, "a", sleeper()).await.path;
    let there = ws
        .start_as(
            &project,
            "there",
            sleeper(),
            Kind::Session,
            Some(elsewhere.clone()),
        )
        .await
        .unwrap()
        .path;
    let codex = ws.session(&project, "codex", sleeper()).await.path;
    ws.own(&a, id("claude", "one")).await.unwrap();
    ws.own(&there, id("claude", "two")).await.unwrap();
    ws.own(&codex, id("codex", "three")).await.unwrap();
    let here = ws.root.clone();

    // None is handing over yet.
    assert_eq!(ws.take(id("claude", "new"), &here).await, Ok(None));
    ws.hand(&a).await.unwrap();
    // Another agent, another folder: none.
    assert_eq!(ws.take(id("pi", "new"), &here).await, Ok(None));
    assert_eq!(ws.take(id("claude", "new"), &elsewhere).await, Ok(None));
    assert_eq!(ws.whose(&id("claude", "one")), Some(a.clone()));

    // The old pair resolves while the handover is pending.
    assert_eq!(ws.whose(&id("claude", "one")), Some(a.clone()));
    assert_eq!(
        ws.take(id("claude", "new"), &here).await,
        Ok(Some(a.clone()))
    );
    assert_eq!(ws.whose(&id("claude", "new")), Some(a.clone()));
    assert_eq!(ws.whose(&id("claude", "one")), None);
    // It hands over no more.
    assert_eq!(ws.take(id("claude", "newer"), &here).await, Ok(None));
    assert_eq!(ws.whose(&id("claude", "newer")), None);

    // What is taken must be free.
    ws.hand(&a).await.unwrap();
    let taken = ws.take(id("claude", "two"), &here).await;
    assert_eq!(taken, Err(Error::Refused(Refused::Taken)));
    assert_eq!(ws.whose(&id("claude", "new")), Some(a));
}

#[tokio::test]
async fn take_with_two_sessions_handing_over_adopts_neither() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, b) = two(&ws).await;
    ws.own(&a, id("claude", "one")).await.unwrap();
    ws.own(&b, id("claude", "two")).await.unwrap();
    ws.hand(&a).await.unwrap();
    ws.hand(&b).await.unwrap();

    let here = ws.root.clone();
    assert_eq!(ws.take(id("claude", "new"), &here).await, Ok(None));
    assert_eq!(ws.whose(&id("claude", "new")), None);
    assert_eq!(ws.whose(&id("claude", "one")), Some(a));
    assert_eq!(ws.whose(&id("claude", "two")), Some(b));
}

#[tokio::test]
async fn whose_of_an_unknown_pair_is_none() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    two(&ws).await;
    assert_eq!(ws.whose(&id("claude", "nobody")), None);
}

#[tokio::test]
async fn swap_passes_a_running_sessions_identity_on_once() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, b) = two(&ws).await;
    ws.own(&a, id("agy", "token")).await.unwrap();
    ws.own(&b, id("agy", "other")).await.unwrap();

    // Two swaps from one identity at once: exactly one names the session.
    let (one, two) = tokio::join!(
        ws.swap(id("agy", "token"), id("agy", "c1")),
        ws.swap(id("agy", "token"), id("agy", "c2")),
    );
    let won: Vec<_> = [one, two]
        .into_iter()
        .filter(|s| *s == Ok(Some(a.clone())))
        .collect();
    assert_eq!(won.len(), 1);
    assert_eq!(ws.whose(&id("agy", "token")), None);
    let c1 = ws.whose(&id("agy", "c1"));
    let c2 = ws.whose(&id("agy", "c2"));
    assert!(
        (c1 == Some(a.clone())) != (c2 == Some(a.clone())),
        "{c1:?} {c2:?}"
    );
    // The loser is told none, and names no one.
    assert!(c1.is_none() || c2.is_none());

    // An identity no session has swaps nothing.
    assert_eq!(ws.swap(id("agy", "token"), id("agy", "c3")).await, Ok(None));
    assert_eq!(ws.whose(&id("agy", "c3")), None);
    // What a swap gives must be free.
    assert_eq!(
        ws.swap(
            id("agy", "other"),
            id("agy", if c1.is_some() { "c1" } else { "c2" })
        )
        .await,
        Err(Error::Refused(Refused::Taken))
    );
    assert_eq!(ws.whose(&id("agy", "other")), Some(b));
}

#[tokio::test]
async fn swap_passes_nothing_from_a_session_whose_process_has_ended() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let project = ws.project("godel").await;
    let a = ws.session(&project, "a", Command::new("true")).await.path;
    ws.own(&a, id("agy", "token")).await.unwrap();
    let mut watch = Watch::open(&ws, &user(), &user()).await;
    watch
        .until(changed_to(&a, Status::Exited(Code::Exit(0))))
        .await;
    assert_eq!(ws.swap(id("agy", "token"), id("agy", "c1")).await, Ok(None));
    assert_eq!(ws.whose(&id("agy", "c1")), None);
}

#[tokio::test]
async fn hand_needs_an_identity() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (a, _) = two(&ws).await;
    assert_eq!(ws.hand(&a).await, Err(Error::Refused(Refused::NotHere)));
}

#[test]
fn an_identity_is_two_words() {
    assert!(Identity::new("claude", "3f2a-9c").is_some());
    assert!(Identity::new("claude", "").is_none());
    assert!(Identity::new("claude", "a b").is_none());
    assert!(Identity::new("claude", &"x".repeat(129)).is_none());
}
