//! Late attach sees now; attach has no gap; no viewer stalls a process.

mod support;

use std::time::Duration;

use support::*;
use workspaces::Output;

#[tokio::test]
async fn late_attach_sees_current_screen() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/modes");
    // alternate screen, bracketed paste, application cursor keys, a hidden
    // cursor, and the cursor left at row 5, column 14.
    let script =
        "printf '\\033[?1049h\\033[?2004h\\033[?1h\\033[?25l\\033[5;10Hmark'; exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    let check = |view: &View| {
        let seen = view.seen();
        let screen = seen.screen.screen();
        assert!(screen.contents().contains("mark"), "{}", screen.contents());
        assert!(screen.alternate_screen());
        assert!(screen.bracketed_paste());
        assert!(screen.application_cursor());
        assert!(screen.hide_cursor());
        assert_eq!(screen.cursor_position(), (4, 13));
    };
    let first = View::attach(&ws, &user(), &path).await;
    check(&first);
    let second = View::attach(&ws, &user(), &path).await;
    check(&second);
    drop((first, second));
    check(&View::attach(&ws, &user(), &path).await);
}

/// The screen's text, then everything after it, as lines.
fn lines(seen: &Seen, screen: &str, cursor_col: u16) -> Vec<String> {
    let after = seen.after.replace('\r', "");
    let mut text = screen.to_owned();
    if cursor_col == 0 && !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&after);
    text.lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn attach_has_no_gap() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/count");
    let last = 20000;
    // Bursts of 500 lines with a pause after each, so attaches land mid-run.
    let script = format!(
        "i=0; while [ $i -le {last} ]; do echo $i; i=$((i+1)); \
         [ $((i % 500)) = 0 ] && sleep 0.05; done; exec sleep 1000"
    );
    ws.start(&user(), &path, sh(&script), None).await.unwrap();

    let mut views = Vec::new();
    for _ in 0..30 {
        let view = View::attach(&ws, &user(), &path).await;
        let screen = view.contents();
        let col = view.seen().screen.screen().cursor_position().1;
        views.push((view, screen, col));
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let mut mid_run = 0;
    for (view, screen, col) in &views {
        let done = |seen: &Seen| lines(seen, screen, *col).last() == Some(&last.to_string());
        view.until(done).await;
        let numbers: Vec<u32> = lines(&view.seen(), screen, *col)
            .iter()
            .map(|l| l.parse().unwrap_or_else(|_| panic!("not a number: {l:?}")))
            .collect();
        for pair in numbers.windows(2) {
            assert_eq!(pair[1], pair[0] + 1, "a gap or a repeat at {pair:?}");
        }
        if !view.seen().after.is_empty() && !screen.trim().is_empty() {
            mid_run += 1;
        }
    }
    assert!(mid_run > 0, "no attach landed mid-run");
}

#[tokio::test]
async fn slow_viewer_never_stalls_a_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/flood");
    let script =
        "printf start.; head -c 30000000 /dev/zero | tr '\\0' x; echo; echo DONE.; exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let mut slow = ws.attach(&user(), &path).await.unwrap();

    // A late attach at a time, so no reader has to keep up with the flood.
    let deadline = tokio::time::Instant::now() + WAIT;
    while !View::attach(&ws, &user(), &path)
        .await
        .contents()
        .contains("DONE.")
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the process stalled"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let mut received = 0;
    let drained = tokio::time::timeout(WAIT, async {
        while let Some(output) = slow.next().await {
            if let Output::Bytes(bytes) = output {
                received += bytes.len();
            }
        }
    })
    .await;
    assert!(drained.is_ok(), "the slow viewer's stream never ended");
    assert!(received < 30_000_000, "the slow viewer got everything");
}

/// The holder's open descriptors.
#[allow(clippy::unwrap_used)] // test code: a failed read is a failed test
fn descriptors(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .count()
}

#[tokio::test]
async fn dropped_attach_lets_go() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = p("/quiet");
    let script = "echo \"holder=$PPID.\"; exec sleep 1000";
    ws.start(&user(), &path, sh(script), None).await.unwrap();
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text("holder=").await;
    let holder = number(&view.contents(), "holder=");
    drop(view);

    let before = descriptors(holder);
    for _ in 0..50 {
        drop(ws.attach(&user(), &path).await.unwrap());
    }
    let deadline = tokio::time::Instant::now() + WAIT;
    while descriptors(holder) > before + 5 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a quiet process's holder kept {} descriptors, from {before}",
            descriptors(holder)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
