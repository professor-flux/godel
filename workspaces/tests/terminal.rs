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

    let alone = ws
        .start(&user(), &user(), "alone", sh(&asker("alone")), None)
        .await
        .unwrap()
        .path;
    ws.send(&user(), &alone, b"\n").await.unwrap();
    let replies = fx.file("alone.replies", "\\").await;
    assert_eq!(replies, EXPECTED);

    let seen = ws
        .start(&user(), &user(), "seen", sh(&asker("seen")), None)
        .await
        .unwrap()
        .path;
    let view = View::attach(&ws, &user(), &seen).await;
    ws.send(&user(), &seen, b"\n").await.unwrap();
    view.until_text("replied.").await;
    let replies = fx.file("seen.replies", "\\").await;
    assert_eq!(replies, EXPECTED);
}

/// Pushes keyboard flags on both screens, then says so.
const KEYS: &str = "printf '\\033[>1u\\033[>5u\\033[?1049h\\033[>2u\\033[?1049l'; \
     echo pushed.; exec sleep 1000";

/// Asks for the keyboard flags, then the device attributes, and writes what
/// comes back to `keys.replies`.
const ASKS_KEYS: &str = "read go; stty raw -echo min 0 time 10; printf '\\033[?u\\033[c'; \
     head -c 4096 > keys.replies; exec sleep 1000";

#[tokio::test]
async fn keyboard_flags_go_unanswered() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let keys = ws
        .start(&user(), &user(), "keys", sh(ASKS_KEYS), None)
        .await
        .unwrap()
        .path;
    ws.send(&user(), &keys, b"\n").await.unwrap();
    // The device attributes' answer shows the question before it was seen.
    let replies = fx.file("keys.replies", "c").await;
    assert_eq!(replies, "\x1b[?62;22c");
}

#[tokio::test]
async fn late_attach_sees_keyboard_flags() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let keys = ws
        .start(&user(), &user(), "keys", sh(KEYS), None)
        .await
        .unwrap()
        .path;
    View::attach(&ws, &user(), &keys)
        .await
        .until_text("pushed.")
        .await;

    let view = View::attach(&ws, &user(), &keys).await;
    let first = view.seen().first.clone();
    let replay = b"\x1b[=0u\x1b[>1u\x1b[>5u\x1b[?1049h\x1b[=0u\x1b[>2u\x1b[?1049l";
    assert!(
        first.starts_with(replay),
        "{:?}",
        String::from_utf8_lossy(&first)
    );
    // The replay leaves the screen as it is.
    assert!(view.seen().contents().contains("pushed."));
    assert!(!view.seen().screen.screen().alternate_screen());
}

#[tokio::test]
async fn a_process_that_sets_no_flags_gets_no_replay() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let plain = ws
        .start(
            &user(),
            &user(),
            "plain",
            sh("echo plain; exec sleep 1000"),
            None,
        )
        .await
        .unwrap()
        .path;
    let view = View::attach(&ws, &user(), &plain).await;
    view.until_text("plain").await;
    let first = view.seen().first.clone();
    let text = String::from_utf8_lossy(&first);
    assert!(
        !text.contains("u\x1b[?1049") && !text.starts_with("\x1b[="),
        "{text:?}"
    );
}

#[tokio::test]
async fn latest_resize_sets_the_size() {
    let fx = Fixture::new();
    let ws = fx.open().await;

    let plain = ws
        .start(
            &user(),
            &user(),
            "plain",
            sh("stty size; exec sleep 1000"),
            None,
        )
        .await
        .unwrap()
        .path;
    View::attach(&ws, &user(), &plain)
        .await
        .until_text("24 80")
        .await;

    let script = "stty size; read x; stty size; printf '\\033[40;115Hcorner'; exec sleep 1000";
    let path = ws
        .start(&user(), &user(), "sized", sh(script), Some(size(30, 100)))
        .await
        .unwrap()
        .path;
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

    let path = ws
        .start(&user(), &user(), "gone", sh("exit 0"), None)
        .await
        .unwrap()
        .path;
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
    // After a newline, redraws at its new size, with a mark in its last cell.
    let script = "printf ready.; read x; set -- $(stty size); \
                  printf '\\033[2J\\033[1;1Hsize %s %s.\\033[%s;%sHZ' $1 $2 $1 $2; \
                  exec sleep 1000";
    let path = ws
        .start(&user(), &user(), "resized", sh(script), None)
        .await
        .unwrap()
        .path;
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
