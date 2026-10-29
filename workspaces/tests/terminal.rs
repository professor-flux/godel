//! A terminal answers with no viewer; one size; a viewer knows the size.

mod support;

use support::*;
use workspaces::{Error, Refused};

/// Waits for a newline, then asks the terminal for its primary and
/// secondary device attributes, the cursor position and its version, and
/// writes what comes back to `<name>.replies`.
fn asker(name: &str) -> String {
    format!(
        "read go; stty raw -echo min 0 time 10; \
         printf '\\033[c\\033[>c\\033[6n\\033[>q'; \
         head -c 4096 > {name}.replies; echo replied.; exec sleep 1000"
    )
}

const EXPECTED: &str = "\x1b[?62;22c\x1b[>1;10;0c\x1b[2;1R\x1bP>|godel\x1b\\";

#[tokio::test]
async fn queries_answered_once_with_no_viewer() {
    let fx = Fixture::new();
    let ws = fx.open().await;

    ws.start(&user(), &p("/alone"), sh(&asker("alone")), None)
        .await
        .unwrap();
    ws.send(&user(), &p("/alone"), b"\n").await.unwrap();
    let replies = fx.file("alone.replies", "\\").await;
    assert_eq!(replies, EXPECTED);

    ws.start(&user(), &p("/seen"), sh(&asker("seen")), None)
        .await
        .unwrap();
    let view = View::attach(&ws, &user(), &p("/seen")).await;
    ws.send(&user(), &p("/seen"), b"\n").await.unwrap();
    view.until_text("replied.").await;
    let replies = fx.file("seen.replies", "\\").await;
    assert_eq!(replies, EXPECTED);
}

#[tokio::test]
async fn latest_resize_sets_the_size() {
    let fx = Fixture::new();
    let ws = fx.open().await;

    ws.start(
        &user(),
        &p("/plain"),
        sh("stty size; exec sleep 1000"),
        None,
    )
    .await
    .unwrap();
    View::attach(&ws, &user(), &p("/plain"))
        .await
        .until_text("24 80")
        .await;

    let path = p("/sized");
    let script = "stty size; read x; stty size; printf '\\033[40;115Hcorner'; exec sleep 1000";
    ws.start(&user(), &path, sh(script), Some(size(30, 100)))
        .await
        .unwrap();
    View::attach(&ws, &user(), &path)
        .await
        .until_text("30 100")
        .await;
    ws.resize(&user(), &path, size(40, 120)).await.unwrap();
    ws.send(&user(), &path, b"\n").await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text("corner").await;
    assert!(view.contents().contains("40 120"), "{}", view.contents());
    let fresh = View::attach(&ws, &user(), &path).await;
    let (rows, cols) = fresh.seen().screen.screen().size();
    assert_eq!((rows.get(), cols.get()), (40, 120));
    let cell = fresh
        .seen()
        .screen
        .screen()
        .cell(39, 114)
        .map(|c| c.contents().to_owned());
    assert_eq!(cell.as_deref(), Some("c"), "{}", fresh.contents());

    let path = p("/gone");
    ws.start(&user(), &path, sh("exit 0"), None).await.unwrap();
    View::attach(&ws, &user(), &path).await.to_end().await;
    assert_eq!(
        ws.resize(&user(), &path, size(10, 10)).await.unwrap_err(),
        Error::Refused(Refused::NotRunning)
    );
    assert_eq!(
        ws.send(&user(), &path, b"x").await.unwrap_err(),
        Error::Refused(Refused::NotRunning)
    );
}

#[tokio::test]
async fn viewer_sees_every_resize() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/resized");
    // After a newline, redraws at its new size, with a mark in its last cell.
    let script = "printf ready.; read x; set -- $(stty size); \
                  printf '\\033[2J\\033[1;1Hsize %s %s.\\033[%s;%sHZ' $1 $2 $1 $2; \
                  exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let first = View::attach(&ws, &user(), &path).await;
    let second = View::attach(&ws, &user(), &path).await;
    first.until_text("ready.").await;

    ws.resize(&user(), &path, size(40, 120)).await.unwrap();
    ws.send(&user(), &path, b"\n").await.unwrap();
    let late = View::attach(&ws, &user(), &path).await;
    late.until_text("size 40 120.").await;
    for view in [&first, &second] {
        view.until_text("size 40 120.").await;
        let seen = view.seen();
        let (rows, cols) = seen.screen.screen().size();
        assert_eq!((rows.get(), cols.get()), (40, 120), "{}", seen.contents());
        let mark = seen
            .screen
            .screen()
            .cell(39, 119)
            .map(|c| c.contents().to_owned());
        assert_eq!(mark.as_deref(), Some("Z"), "{}", seen.contents());
        assert_eq!(seen.contents(), late.contents());
    }
}
