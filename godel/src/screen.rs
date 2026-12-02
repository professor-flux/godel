//! `godel screen <path>`: a process's screen as plain text, the way the
//! view would draw it, for a reader that cannot look at a pane.

use std::io::Write as _;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Map, Value};
use wire::{Build, Path};
use wire_rpc_socket::{Client, Error, Stream, socket_path};
use workspaces::ports::Screen as _;
use workspaces::{Code, Output};
use workspaces_screen_vt100::Vt100;

use crate::command::{self, FAILED, USAGE};

/// What `godel screen --help` (or `-h`) prints.
const HELP: &str = "usage: godel screen <path>

The screen of the process at <path> as plain text, as attach sees it: a first
line ROWSxCOLS for a running process, or ROWSxCOLS exited CODE, or
ROWSxCOLS exited signal N, for one that has exited; then each row, with no
escape codes and its trailing spaces trimmed. Its reach is attach's. Exits 0,
1 refused, 2 failed or no screen given, 3 no daemon, 64 usage.
";

/// How long, after the screen, a look reads on for the `Exited` that an
/// exited process's attach sends. Workspaces queues it with the screen, or
/// just after the last output and resize, so it comes at once; a running
/// process sends nothing it has not written.
const SETTLE: Duration = Duration::from_millis(200);

/// Attaches to the process at `path` as the caller a call would go as, takes
/// the first screen and whether the process has exited, prints them, and
/// detaches.
pub async fn run(path: &str, build: Build) -> ExitCode {
    if path == "--help" || path == "-h" {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let Ok(path) = Path::parse(path) else {
        eprintln!("screen: {path:?} is not a path");
        return ExitCode::from(USAGE);
    };
    let caller = match command::caller(&build).await {
        Ok(caller) => caller,
        Err(unmade) => {
            eprintln!("{}", unmade.why());
            return ExitCode::from(unmade.code());
        }
    };
    let (code, out, err) = told(&path, taken(&path, caller, &build).await);
    // A reader that left has what it wanted.
    let _ = std::io::stdout().write_all(out.as_bytes());
    if !err.is_empty() {
        eprintln!("{err}");
    }
    ExitCode::from(code)
}

/// The exit code, the text for stdout and the text for stderr of a look.
fn told(path: &Path, taken: Result<Option<String>, Error>) -> (u8, String, String) {
    match taken {
        Ok(Some(text)) => (0, text, String::new()),
        Ok(None) => (
            FAILED,
            String::new(),
            format!("screen: {path} gave no screen"),
        ),
        Err(error) => (command::code(&error), String::new(), command::said(&error)),
    }
}

/// The items of an attach, one at a time.
trait Items {
    async fn next(&mut self) -> Option<Result<Value, Error>>;
}

impl Items for Stream {
    async fn next(&mut self) -> Option<Result<Value, Error>> {
        Stream::next(self).await
    }
}

/// The first screen of `path`'s attach, as text; none where the attach ends
/// or does not begin with a screen.
async fn taken(path: &Path, caller: Path, build: &Build) -> Result<Option<String>, Error> {
    let socket = socket_path("workspaces").map_err(Error::NoDaemon)?;
    let client = Client::connect(&socket, build, caller).await?;
    let params = Map::from_iter([("path".to_owned(), Value::String(path.to_string()))]);
    read(client.stream("attach", params).await?).await
}

/// Reads the screen, then for up to `SETTLE` the output, resizes and
/// `Exited` that follow it, and drops the attach, which detaches.
async fn read(mut items: impl Items) -> Result<Option<String>, Error> {
    let Some(first) = items.next().await else {
        return Ok(None);
    };
    let Ok(Output::Screen(mut size, bytes)) = serde_json::from_value(first?) else {
        return Ok(None);
    };
    let mut screen = Vt100::new(size);
    screen.process(&bytes);
    let deadline = tokio::time::Instant::now() + SETTLE;
    let mut exited = None;
    while let Ok(Some(Ok(next))) = tokio::time::timeout_at(deadline, items.next()).await {
        match serde_json::from_value(next) {
            Ok(Output::Bytes(bytes)) => {
                screen.process(&bytes);
            }
            Ok(Output::Resized(new)) => {
                size = new;
                screen.resize(size);
            }
            Ok(Output::Exited(code)) => {
                exited = Some(code);
                break;
            }
            _ => break,
        }
    }
    drop(items);
    let head = format!("{}x{}", size.rows().get(), size.cols().get());
    Ok(Some(shown(&head, exited, &screen.text())))
}

/// The size line, with how the process exited if it has, then each row.
fn shown(size: &str, exited: Option<Code>, text: &[String]) -> String {
    let mut out = match exited {
        None => format!("{size}\n"),
        Some(Code::Exit(code)) => format!("{size} exited {code}\n"),
        Some(Code::Signal(signal)) => format!("{size} exited signal {signal}\n"),
    };
    for row in text {
        out.push_str(row);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::json;
    use workspaces::Size;

    use super::*;

    /// An attach that gives `items`, then nothing more until dropped, and
    /// marks `dropped` when it is.
    struct Attach {
        items: Vec<Value>,
        dropped: Arc<AtomicBool>,
    }

    impl Items for Attach {
        async fn next(&mut self) -> Option<Result<Value, Error>> {
            if self.items.is_empty() {
                return std::future::pending().await;
            }
            Some(Ok(self.items.remove(0)))
        }
    }

    impl Drop for Attach {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    fn screen(text: &str) -> Value {
        let size = Size::new(2, 10).expect("a size");
        serde_json::to_value(Output::Screen(size, text.as_bytes().to_vec())).expect("a screen")
    }

    fn bytes(text: &str) -> Value {
        serde_json::to_value(Output::Bytes(text.as_bytes().to_vec())).expect("bytes")
    }

    fn attached(items: Vec<Value>) -> (Attach, Arc<AtomicBool>) {
        let dropped = Arc::new(AtomicBool::new(false));
        let attach = Attach {
            items,
            dropped: dropped.clone(),
        };
        (attach, dropped)
    }

    #[tokio::test]
    async fn a_running_process_is_read_and_let_go() {
        let (attach, dropped) = attached(vec![screen("hi")]);
        let text = read(attach).await.expect("read");
        assert_eq!(text.as_deref(), Some("2x10\nhi\n\n"));
        assert!(dropped.load(Ordering::SeqCst), "the attach was not dropped");
    }

    #[tokio::test]
    async fn an_exited_process_says_how() {
        let exited = |code: Code| serde_json::to_value(Output::Exited(code)).expect("an exit");
        let (attach, _) = attached(vec![screen("bye"), exited(Code::Exit(3))]);
        let text = read(attach).await.expect("read");
        assert_eq!(text.as_deref(), Some("2x10 exited 3\nbye\n\n"));
        let (attach, _) = attached(vec![screen(""), exited(Code::Signal(9))]);
        let text = read(attach).await.expect("read");
        assert_eq!(text.as_deref(), Some("2x10 exited signal 9\n\n\n"));
    }

    #[tokio::test]
    async fn an_exit_after_the_last_output_is_still_seen() {
        let exited = serde_json::to_value(Output::Exited(Code::Exit(1))).expect("an exit");
        let wider = serde_json::to_value(Output::Resized(Size::new(2, 12).expect("a size")))
            .expect("a resize");
        let (attach, _) = attached(vec![
            screen("a"),
            bytes("b"),
            wider,
            bytes("\r\nlast"),
            exited,
        ]);
        let text = read(attach).await.expect("read");
        assert_eq!(text.as_deref(), Some("2x12 exited 1\nab\nlast\n"));
    }

    #[tokio::test]
    async fn no_screen_fails_with_2() {
        let (attach, dropped) = attached(vec![json!({"Bytes": []})]);
        assert_eq!(read(attach).await.expect("read"), None);
        assert!(dropped.load(Ordering::SeqCst));
        let path = Path::parse("/p").expect("a path");
        let (code, out, err) = told(&path, Ok(None));
        assert_eq!((code, out.as_str()), (2, ""));
        assert!(err.contains("gave no screen"), "{err}");
    }
}
