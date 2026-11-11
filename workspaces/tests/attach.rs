//! Late attach sees now; attach has no gap; no viewer stalls a process; a
//! saved process is not running; a flood holds no other call.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use support::*;
use wire::Path;
use workspaces::calls::fault;
use workspaces::{Error, Output, Refused, Status};

#[tokio::test]
async fn late_attach_sees_current_screen() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    // alternate screen, bracketed paste, application cursor keys, a hidden
    // cursor, and the cursor left at row 5, column 14.
    let script =
        "printf '\\033[?1049h\\033[?2004h\\033[?1h\\033[?25l\\033[5;10Hmark'; exec sleep 1000";
    let path = ws
        .start(&user(), &user(), "modes", sh(script), None)
        .await
        .unwrap()
        .path;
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

/// An attach as [`attach_has_no_gap`] checks it: the text of its screen
/// and the column of its cursor, then every byte after the screen, as text.
/// The screen is read before anything after it, so the two never overlap.
/// It parses no screen past the first: the test holds many attaches at
/// once, in the daemon's own process as no viewer is, and a screen kept
/// for each takes the turns the daemon needs to answer the next attach.
struct Tail {
    screen: String,
    col: u16,
    read: Arc<Mutex<Read>>,
    reader: tokio::task::JoinHandle<()>,
}

/// What a [`Tail`] has read past its screen.
#[derive(Default)]
struct Read {
    after: String,
    /// Why the stream gave no more bytes, if it did not.
    end: Option<String>,
}

#[allow(clippy::unwrap_used)] // test code: a failed read is a failed test
impl Tail {
    async fn attach(ws: &Ws, path: &Path) -> Tail {
        let mut stream = ws.stream(&user(), "attach", path).await.unwrap();
        let first = tokio::time::timeout(WAIT, stream.next()).await.unwrap();
        let screen = match first.map(item::<Output>) {
            Some(Ok(Output::Screen(size, bytes))) => {
                let mut screen = vt100::Parser::new(size.rows(), size.cols(), 0);
                screen.process(&bytes);
                screen
            }
            other => panic!("an attach began with {other:?}"),
        };
        let read = Arc::new(Mutex::new(Read::default()));
        let reader = tokio::spawn({
            let read = read.clone();
            async move {
                loop {
                    let output = stream.next().await.map(item::<Output>);
                    let mut read = read.lock().unwrap();
                    match output {
                        Some(Ok(Output::Bytes(bytes))) => {
                            read.after.push_str(&String::from_utf8_lossy(&bytes));
                        }
                        other => {
                            read.end = Some(format!("{other:?}"));
                            return;
                        }
                    }
                }
            }
        });
        Tail {
            screen: screen.screen().contents(),
            col: screen.screen().cursor_position().1,
            read,
            reader,
        }
    }

    /// The screen's text, then everything after it, as lines.
    fn lines(&self) -> Vec<String> {
        self.lines_with(&self.read.lock().unwrap().after)
    }

    fn lines_with(&self, after: &str) -> Vec<String> {
        let mut text = self.screen.clone();
        if self.col == 0 && !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&after.replace('\r', ""));
        text.lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Waits until the last line read is `last`.
    async fn until_last(&self, last: &str) {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            {
                let read = self.read.lock().unwrap();
                let lines = self.lines_with(&read.after);
                let (count, at) = (lines.len(), lines.last());
                if at.map(String::as_str) == Some(last) {
                    return;
                }
                if let Some(end) = &read.end {
                    panic!(
                        "the stream gave no more bytes after {count} lines, the last {at:?}: {end}"
                    );
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out after {count} lines, the last {at:?}"
                );
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Drop for Tail {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// On threads, as the daemon runs in use, so the attaches it holds do not
/// keep it waiting for its turn on one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attach_has_no_gap() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let last = 40000;
    // Bursts of 2000 lines with a pause after each, so attaches land mid-run,
    // most while lines are written; enough attaches to span the run.
    let script = format!(
        "i=0; while [ $i -le {last} ]; do echo $i; i=$((i+1)); \
         [ $((i % 2000)) = 0 ] && sleep 0.02; done; exec sleep 1000"
    );
    let path = ws
        .start(&user(), &user(), "count", sh(&script), None)
        .await
        .unwrap()
        .path;

    let mut tails = Vec::new();
    for _ in 0..80 {
        let tail = Tail::attach(&ws, &path).await;
        tails.push(tail);
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let mut mid_run = 0;
    for tail in &tails {
        tail.until_last(&last.to_string()).await;
        let numbers: Vec<u32> = tail
            .lines()
            .iter()
            .map(|l| l.parse().unwrap_or_else(|_| panic!("not a number: {l:?}")))
            .collect();
        for pair in numbers.windows(2) {
            assert_eq!(pair[1], pair[0] + 1, "a gap or a repeat at {pair:?}");
        }
        if !tail.read.lock().unwrap().after.is_empty() && !tail.screen.trim().is_empty() {
            mid_run += 1;
        }
    }
    assert!(mid_run > 0, "no attach landed mid-run");
}

#[tokio::test]
async fn slow_viewer_never_stalls_a_process() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    // 30 MB of text, which keeps the holder drawing for seconds, its
    // output always ready; after each megabyte the process notes how many
    // it has written.
    let script = "printf start.; i=0; while [ $i -lt 30 ]; do \
                  head -c 1000000 /dev/zero | tr '\\0' x; i=$((i+1)); echo $i > flood.mb; \
                  done; echo; echo DONE.; exec sleep 1000";
    let path = ws
        .start(&user(), &user(), "flood", sh(script), None)
        .await
        .unwrap()
        .path;
    let mut slow = ws.attach(&user(), &path).await.unwrap();

    // A late attach at a time, so no reader has to keep up with the flood;
    // each is a call the holder answers mid-flood. Each megabyte has half
    // the wait, some sixty times what an idle machine takes to draw one,
    // and the whole flood three waits: load only slows the drawing, while a
    // viewer that holds the process back past either fails the test.
    let written = || std::fs::read_to_string(fx.config.root.as_path().join("flood.mb"));
    let began = tokio::time::Instant::now();
    let mut mb = "0".to_owned();
    let mut deadline = began + WAIT / 2;
    while !View::attach(&ws, &user(), &path)
        .await
        .contents()
        .contains("DONE.")
    {
        let now = tokio::time::Instant::now();
        if let Ok(written) = written()
            && !written.trim().is_empty()
            && written.trim() != mb
        {
            mb = written.trim().to_owned();
            deadline = now + WAIT / 2;
        }
        assert!(
            now < deadline && now < began + 3 * WAIT,
            "the process stalled after {mb} MB"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let mut received = 0;
    let mut failed = None;
    let drained = tokio::time::timeout(WAIT, async {
        while let Some(output) = slow.next().await {
            match output {
                Ok(Output::Bytes(bytes)) => received += bytes.len(),
                Ok(_) => {}
                Err(e) => failed = Some(e),
            }
        }
    })
    .await;
    assert!(drained.is_ok(), "the slow viewer's stream never ended");
    assert!(received < 30_000_000, "the slow viewer got everything");
    assert!(
        failed.is_some(),
        "the slow viewer's stream ended with no failure"
    );
}

/// The holder's open descriptors.
#[allow(clippy::unwrap_used)] // test code: a failed read is a failed test
#[cfg(target_os = "linux")]
fn descriptors(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .count()
}

/// The holder's open descriptors.
#[allow(clippy::unwrap_used)] // test code: a failed read is a failed test
#[cfg(target_os = "macos")]
fn descriptors(pid: u32) -> usize {
    let out = std::process::Command::new("/usr/sbin/lsof")
        .args(["-a", "-p", &pid.to_string(), "-d", "0-9999", "-F", "f"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| line.starts_with('f'))
        .count()
}

#[tokio::test]
async fn dropped_attach_lets_go() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let script = "echo \"holder=$PPID.\"; exec sleep 1000";
    let path = ws
        .start(&user(), &user(), "quiet", sh(script), None)
        .await
        .unwrap()
        .path;
    let view = View::attach(&ws, &user(), &path).await;
    view.until_text("holder=").await;
    let holder = number(&view.contents(), "holder=");
    drop(view);

    let before = descriptors(holder);
    // Each dropped once its screen is read, so nothing more comes to show
    // the daemon it has gone.
    for _ in 0..50 {
        let mut attach = ws.attach(&user(), &path).await.unwrap();
        let screen = tokio::time::timeout(WAIT, attach.next()).await.unwrap();
        assert!(matches!(screen, Some(Ok(Output::Screen(..)))), "{screen:?}");
        drop(attach);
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

#[tokio::test]
async fn attach_to_saved_is_not_running() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let (path, holder, _) = start_held(&ws, &user(), "saved").await;
    let mut watch = Watch::open(&ws, &user(), &path).await;
    watch.until_live().await;
    kill(holder);
    watch.until(changed_to(&path, Status::Saved)).await;

    let not_running = Some(Error::Refused(Refused::NotRunning));
    assert_eq!(ws.attach(&user(), &path).await.err(), not_running);
    match ws.stream(&user(), "attach", &path).await {
        Err(wire_rpc_socket::Error::Fault(f)) => assert_eq!(f, fault(Refused::NotRunning.into())),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("an attach to a saved process was served"),
    }
    assert_eq!(ws.send(&user(), &path, b"x").await.err(), not_running);
    let resize = ws.resize(&user(), &path, size(5, 5)).await.err();
    assert_eq!(resize, not_running);
}

/// A daemon with fake ports, holding one holder that floods every attach.
mod flood {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::task::Poll;
    use std::time::Duration;

    use futures::future::BoxFuture;
    use futures::stream::BoxStream;
    use futures::{FutureExt, StreamExt};
    use serde_json::{Map, Value, json};
    use wire::{Fault, Path};
    use workspaces::ports::{Found, HolderConn, Holders, Scope};
    use workspaces::{Failed, Slot};

    /// How far the flood runs ahead of its viewer: less than a viewer's
    /// queue, so the daemon never waits to pass an output on.
    const AHEAD: usize = 4;

    /// How far the viewer has read, and whether the test is over.
    #[derive(Default)]
    pub struct Pace {
        pub read: AtomicUsize,
        pub over: AtomicBool,
    }

    /// Ends the flood when it drops, even by a panic, so no task spins on.
    pub struct Over(pub Arc<Pace>);

    impl Drop for Over {
        fn drop(&mut self) {
            self.0.over.store(true, Ordering::SeqCst);
        }
    }

    struct Conn {
        path: Path,
        pace: Arc<Pace>,
    }

    impl HolderConn for Conn {
        fn call(
            &self,
            method: &str,
            _params: Map<String, Value>,
            _within: Duration,
        ) -> BoxFuture<'_, Result<Value, Fault>> {
            let answer = match method {
                "info" => Ok(json!({
                    "process": {
                        "path": self.path.to_string(),
                        "command": { "argv": ["flood"], "env": [] },
                        "status": "Running",
                    },
                    "ending": false,
                })),
                _ => Err(Fault::Failed(format!("no {method} here"))),
            };
            async move { answer }.boxed()
        }

        fn stream(
            &self,
            method: &str,
            _params: Map<String, Value>,
            _within: Duration,
        ) -> BoxFuture<'_, Result<BoxStream<'static, Result<Value, Failed>>, Fault>> {
            let items = match method {
                // Always ready, as a process that writes without pause, yet
                // never further ahead of its viewer than `AHEAD`.
                "attach" => {
                    let pace = self.pace.clone();
                    let bytes = json!({ "Bytes": wire::Bytes(vec![b'x'; 64]) });
                    let mut sent = 0;
                    futures::stream::poll_fn(move |_| {
                        while sent >= pace.read.load(Ordering::SeqCst) + AHEAD {
                            if pace.over.load(Ordering::SeqCst) {
                                return Poll::Ready(None);
                            }
                            std::hint::spin_loop();
                        }
                        sent += 1;
                        Poll::Ready(Some(Ok(bytes.clone())))
                    })
                    .boxed()
                }
                _ => futures::stream::pending().boxed(),
            };
            async move { Ok(items) }.boxed()
        }

        fn died(&self) -> BoxFuture<'static, ()> {
            futures::future::pending().boxed()
        }

        fn recorded(&self) -> Option<Path> {
            Some(self.path.clone())
        }
    }

    /// The one holder, found as the daemon opens.
    pub struct One {
        pub slot: Slot,
        pub path: Path,
        pub pace: Arc<Pace>,
    }

    impl Holders for One {
        async fn lock_daemon(&self) -> Result<(), Failed> {
            Ok(())
        }

        async fn slots(&self) -> Result<Vec<Slot>, Failed> {
            Ok(vec![self.slot.clone()])
        }

        async fn find(&self, _slot: &Slot, _within: Duration) -> Found {
            Found::Holding(Box::new(Conn {
                path: self.path.clone(),
                pace: self.pace.clone(),
            }))
        }

        async fn started(&self, _slot: &Slot, _within: Duration, _each: Duration) -> Found {
            Found::Dead
        }

        async fn forget(&self, _slot: &Slot) -> Result<(), Failed> {
            Ok(())
        }

        fn follow_other(
            &self,
            _slot: &Slot,
            _after: Duration,
        ) -> impl Future<Output = ()> + Send + 'static {
            futures::future::pending()
        }
    }

    pub struct NoScope;

    impl Scope for NoScope {
        async fn launch(&self, _slot: &Slot) -> Result<(), Failed> {
            Ok(())
        }

        async fn stop(&self, _slot: &Slot) -> Result<(), Failed> {
            Ok(())
        }
    }
}

/// A process that writes without pause, read by a viewer that keeps up,
/// holds none of the daemon's other calls, though they share its one
/// background future. Fake ports, so no runtime's budget hides a task that
/// never waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_holds_no_daemon_call() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    let root = tempfile::tempdir().unwrap();
    let config = workspaces::DaemonConfig {
        root: workspaces::Folder::parse(root.path().join("godel").to_str().unwrap()).unwrap(),
        runtime_dir: root.path().join("run"),
    };
    let path = p("/flood");
    let pace = Arc::new(flood::Pace::default());
    let over = flood::Over(pace.clone());
    let holders = flood::One {
        slot: workspaces::Slot::of(&config.runtime_dir, &path),
        path: path.clone(),
        pace: pace.clone(),
    };
    let tree = workspaces::ports::NoTree;
    let ids = Ids::default();
    let opened = workspaces::Daemon::open(config, flood::NoScope, holders, tree, ids);
    let (ws, background) = opened.await.unwrap();
    tokio::spawn(background);

    // A viewer that keeps up, on a thread of its own.
    let mut attach = ws.attach(&user(), &path).await.unwrap();
    let viewer = std::thread::spawn({
        let pace = pace.clone();
        move || {
            let runtime = tokio::runtime::Builder::new_current_thread().build();
            runtime.unwrap().block_on(async {
                while attach.next().await.is_some() {
                    pace.read.fetch_add(1, Ordering::SeqCst);
                }
            })
        }
    });
    while pace.read.load(Ordering::SeqCst) < 1000 {
        tokio::task::yield_now().await;
    }

    let none = p("/none");
    let user = user();
    let run = tokio::time::timeout(Duration::from_secs(3), ws.run(&user, &none, None, None));
    let run = run.await.expect("a run waited on a flood");
    assert_eq!(run.err(), Some(Error::Refused(Refused::Unknown)));
    drop(over);
    viewer.join().unwrap();
}

/// A send past the limit of unread input is refused before it reaches the
/// process.
#[tokio::test]
async fn a_send_past_the_limit_is_refused() {
    let fx = Fixture::new();
    let ws = fx.open().await;
    let path = ws
        .start(&user(), &user(), "a", sh("exec sleep 1000"), None)
        .await
        .unwrap()
        .path;
    let past = vec![b'x'; 1024 * 1024 + 1];
    let send = ws.send(&user(), &path, &past).await;
    assert_eq!(send.err(), Some(Error::Refused(Refused::NotReading)));
}
