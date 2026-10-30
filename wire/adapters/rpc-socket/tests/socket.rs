//! The stream, build and line guards, against a real socket.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, mpsc, oneshot};
use wire::{Build, Call, Describe, Fault, Path};
use wire_rpc_socket::{Answer, Client, Error, Handler, serve};

struct Test {
    describe: Describe,
    /// Told when the `forever` stream sees its caller gone.
    stopped: Mutex<Option<oneshot::Sender<()>>>,
}

impl Handler for Test {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> Result<Answer, Fault> {
        let n = params.get("n").and_then(Value::as_u64).unwrap_or(0);
        let (tx, rx) = mpsc::channel(4);
        match method {
            "echo" => return Ok(Answer::Value(json!({"caller": caller, "params": params}))),
            "big" => {
                let big = "a".repeat(wire::MAX_LINE + 1);
                match params.get("as").and_then(Value::as_str) {
                    Some("value") => return Ok(Answer::Value(json!(big))),
                    Some("fault") => return Err(Fault::bad_params(big)),
                    _ => {
                        tokio::spawn(async move {
                            let _ = tx.send(Ok(json!(big))).await;
                        });
                    }
                }
            }
            "count" => {
                tokio::spawn(async move {
                    for i in 0..n {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        let _ = tx.send(Ok(json!(i))).await;
                    }
                    if params.contains_key("fail") {
                        let _ = tx.send(Err(Fault::Failed("gave up".into()))).await;
                    }
                });
            }
            _ => {
                let stopped = self.stopped.lock().await.take();
                tokio::spawn(async move {
                    tx.closed().await;
                    if let Some(stopped) = stopped {
                        let _ = stopped.send(());
                    }
                });
            }
        }
        Ok(Answer::Stream(rx))
    }
}

const BUILD: &str = "test-1";

struct Daemon {
    socket: std::path::PathBuf,
    stopped: oneshot::Receiver<()>,
    _dir: tempfile::TempDir,
}

async fn daemon() -> Daemon {
    let dir = tempfile::tempdir().expect("a dir");
    let socket = dir.path().join("test.sock");
    let describe = Describe::new(vec![
        Call::new("echo", "Answers what it was given.").optional::<Value>("x", "anything"),
        Call::new("count", "Streams 0..n.")
            .param::<u64>("n", "how many")
            .optional::<bool>("fail", "end with a fault")
            .streams::<u64>(),
        Call::new("forever", "Streams nothing, until the caller goes.").streams::<u64>(),
        Call::new("big", "Answers more than a line holds.")
            .param::<String>("as", "value, fault, or item")
            .streams::<String>(),
    ])
    .expect("a description");
    let (tx, stopped) = oneshot::channel();
    let handler = Arc::new(Test {
        describe,
        stopped: Mutex::new(Some(tx)),
    });
    let listener = UnixListener::bind(&socket).expect("binds");
    tokio::spawn(serve(listener, Build(BUILD.into()), handler));
    Daemon {
        socket,
        stopped,
        _dir: dir,
    }
}

/// A connection that speaks raw lines.
struct Raw {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    write: tokio::net::unix::OwnedWriteHalf,
}

impl Raw {
    async fn new(d: &Daemon) -> Raw {
        let (read, write) = UnixStream::connect(&d.socket)
            .await
            .expect("connects")
            .into_split();
        Raw {
            lines: BufReader::new(read).lines(),
            write,
        }
    }

    async fn send(&mut self, line: &str) {
        self.write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("writes");
    }

    async fn call(&mut self, id: u64, method: &str, params: Value) {
        self.send(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        )
        .await;
    }

    /// The next line as JSON, or `None` once the daemon closed.
    async fn next(&mut self) -> Option<Value> {
        let line = tokio::time::timeout(Duration::from_secs(5), self.lines.next_line())
            .await
            .expect("in time");
        line.expect("reads")
            .map(|l| serde_json::from_str(&l).expect("JSON"))
    }

    /// Whether nothing arrives for a while.
    async fn quiet(&mut self) -> bool {
        tokio::time::timeout(Duration::from_millis(150), self.lines.next_line())
            .await
            .is_err()
    }
}

fn caller() -> Path {
    Path::parse("/w").expect("a path")
}

fn params(v: Value) -> Map<String, Value> {
    v.as_object().expect("an object").clone()
}

#[tokio::test]
async fn builds_must_match() {
    let d = daemon().await;
    match Client::connect(&d.socket, &Build("other".into()), caller()).await {
        Err(Error::Mismatch(theirs)) => assert_eq!(theirs, Build(BUILD.into())),
        other => panic!("{:?}", other.err()),
    }

    let mut raw = Raw::new(&d).await;
    raw.call(1, "echo", json!({"caller": "/"})).await;
    assert_eq!(
        raw.next().await.expect("a reply")["error"]["data"]["refused"],
        "BuildFirst"
    );
    raw.call(2, "build", json!({"caller": "/", "build": "other"}))
        .await;
    assert_eq!(
        raw.next().await.expect("a reply")["result"],
        json!({"Mismatch": BUILD})
    );
    raw.call(3, "echo", json!({"caller": "/"})).await;
    assert_eq!(
        raw.next().await.expect("a reply")["error"]["data"]["refused"],
        "BuildFirst"
    );
    raw.call(4, "build", json!({"caller": "/", "build": BUILD}))
        .await;
    assert_eq!(
        raw.next().await.expect("a reply")["result"],
        json!({"Matched": BUILD})
    );
    raw.call(5, "echo", json!({"caller": "/"})).await;
    assert_eq!(raw.next().await.expect("a reply")["result"]["caller"], "/");

    // The client checks too: a daemon that says Matched with another build is a mismatch.
    let dir = tempfile::tempdir().expect("a dir");
    let liar = dir.path().join("liar.sock");
    let listener = UnixListener::bind(&liar).expect("binds");
    tokio::spawn(async move {
        let (io, _) = listener.accept().await.expect("accepts");
        let (read, mut write) = io.into_split();
        let _ = BufReader::new(read).lines().next_line().await;
        let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"Matched": "other"}});
        let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    });
    assert!(matches!(
        Client::connect(&liar, &Build(BUILD.into()), caller()).await,
        Err(Error::Mismatch(_))
    ));
}

#[tokio::test]
async fn calls_reach_the_core_as_their_caller() {
    let d = daemon().await;
    let mut client = Client::connect(&d.socket, &Build(BUILD.into()), caller())
        .await
        .expect("connects");
    let answer = client
        .call("echo", params(json!({"x": 1})))
        .await
        .expect("answers");
    assert_eq!(answer, json!({"caller": "/w", "params": {"x": 1}}));
    match client.call("nope", Map::new()).await {
        Err(Error::Fault(Fault::Malformed(wire::Kind::Unknown, _))) => {}
        other => panic!("{other:?}"),
    }
    // Calls that are not streams share the connection.
    assert!(client.call("echo", Map::new()).await.is_ok());
    let missing = Client::connect(
        &d.socket.with_extension("gone"),
        &Build(BUILD.into()),
        caller(),
    )
    .await;
    assert!(matches!(missing, Err(Error::NoDaemon(_))));
}

#[tokio::test]
async fn stream_ends_once() {
    let d = daemon().await;
    let client = Client::connect(&d.socket, &Build(BUILD.into()), caller())
        .await
        .expect("connects");
    let mut items = client
        .stream("count", params(json!({"n": 3})))
        .await
        .expect("streams");
    let mut got = Vec::new();
    while let Some(item) = items.next().await {
        got.push(item.expect("an item"));
    }
    assert_eq!(got, [json!(0), json!(1), json!(2)]);
    assert!(items.next().await.is_none());

    let client = Client::connect(&d.socket, &Build(BUILD.into()), caller())
        .await
        .expect("connects");
    let mut items = client
        .stream("count", params(json!({"n": 1, "fail": true})))
        .await
        .expect("streams");
    assert_eq!(items.next().await.map(|i| i.ok()), Some(Some(json!(0))));
    assert!(matches!(
        items.next().await,
        Some(Err(Error::Fault(Fault::Failed(_))))
    ));
    assert!(items.next().await.is_none());

    let mut raw = Raw::new(&d).await;
    raw.call(1, "build", json!({"caller": "/", "build": BUILD}))
        .await;
    raw.next().await;
    raw.call(2, "count", json!({"caller": "/", "n": 2})).await;
    let mut seen = Vec::new();
    for _ in 0..4 {
        let line = raw.next().await.expect("a line");
        seen.push(line.get("method").cloned().unwrap_or(json!("result")));
    }
    assert_eq!(
        seen,
        [json!("result"), json!("item"), json!("item"), json!("end")]
    );
    assert!(raw.quiet().await, "nothing after end");
}

#[tokio::test]
async fn a_stream_holds_its_connection() {
    let mut d = daemon().await;
    let mut raw = Raw::new(&d).await;
    raw.call(1, "build", json!({"caller": "/", "build": BUILD}))
        .await;
    raw.next().await;
    raw.call(2, "count", json!({"caller": "/", "n": 3})).await;
    raw.call(3, "echo", json!({"caller": "/"})).await;
    let mut order = Vec::new();
    for _ in 0..6 {
        let line = raw.next().await.expect("a line");
        order.push(match (line.get("id"), line.get("method")) {
            (_, Some(m)) => m.as_str().expect("a name").to_owned(),
            (Some(id), None) => format!("reply {id}"),
            _ => panic!("{line}"),
        });
    }
    assert_eq!(order, ["reply 2", "item", "item", "item", "end", "reply 3"]);

    // The caller closing the connection stops the stream.
    let client = Client::connect(&d.socket, &Build(BUILD.into()), caller())
        .await
        .expect("connects");
    let items = client.stream("forever", Map::new()).await.expect("streams");
    drop(items);
    tokio::time::timeout(Duration::from_secs(5), &mut d.stopped)
        .await
        .expect("in time")
        .expect("stopped");
}

#[tokio::test]
async fn overlong_line_is_refused() {
    let d = daemon().await;
    let mut raw = Raw::new(&d).await;
    raw.call(1, "build", json!({"caller": "/", "build": BUILD}))
        .await;
    raw.next().await;
    // A line the limit's length fits; one byte more does not.
    let fits = format!(
        r#"{{"jsonrpc":"2.0","id":2,"method":"echo","params":{{"caller":"/","x":"{}"}}}}"#,
        "a".repeat(64)
    );
    let pad = wire::MAX_LINE - fits.len();
    let fits = fits.replace(&"a".repeat(64), &"a".repeat(64 + pad));
    assert_eq!(fits.len(), wire::MAX_LINE);
    raw.send(&fits).await;
    assert_eq!(raw.next().await.expect("a reply")["id"], 2);

    let mut write = raw.write;
    let writer = tokio::spawn(async move {
        let long = vec![b'a'; wire::MAX_LINE + 1];
        let _ = write.write_all(&long).await;
        let _ = write.write_all(b"\n{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"echo\",\"params\":{\"caller\":\"/\"}}\n").await;
    });
    let mut lines = raw.lines;
    let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .expect("in time")
        .expect("reads");
    let error: Value = serde_json::from_str(&line.expect("a reply")).expect("JSON");
    assert_eq!(
        (error["id"].clone(), error["error"]["code"].clone()),
        (Value::Null, json!(-32600))
    );
    let after = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .expect("in time");
    assert!(
        matches!(after, Ok(None) | Err(_)),
        "the connection closed: {after:?}"
    );
    let _ = writer.await;
}

#[tokio::test]
async fn no_line_sent_passes_the_limit() {
    let d = daemon().await;
    let build = Build(BUILD.into());
    let mut client = Client::connect(&d.socket, &build, caller())
        .await
        .expect("connects");
    // An answer too long is the failure that says so; a fault too long is cut.
    let value = client.call("big", params(json!({"as": "value"}))).await;
    assert!(
        matches!(value, Err(Error::Fault(Fault::Failed(_)))),
        "{value:?}"
    );
    match client.call("big", params(json!({"as": "fault"}))).await {
        Err(Error::Fault(Fault::Malformed(wire::Kind::BadParams, text))) => {
            assert!(text.len() < 2048)
        }
        other => panic!("{other:?}"),
    }
    // An item too long ends the stream with the failure.
    let client = Client::connect(&d.socket, &build, caller())
        .await
        .expect("connects");
    let mut items = client
        .stream("big", params(json!({"as": "item"})))
        .await
        .expect("streams");
    assert!(matches!(
        items.next().await,
        Some(Err(Error::Fault(Fault::Failed(_))))
    ));
    assert!(items.next().await.is_none());
}

#[tokio::test]
async fn a_client_sends_no_line_past_the_limit() {
    let d = daemon().await;
    let mut client = Client::connect(&d.socket, &Build(BUILD.into()), caller())
        .await
        .expect("connects");
    let big = params(json!({"x": "a".repeat(wire::MAX_LINE)}));
    match client.call("echo", big).await {
        Err(Error::Fault(Fault::Malformed(wire::Kind::Invalid, _))) => {}
        other => panic!("{other:?}"),
    }
    // Nothing was sent, so the connection still serves.
    assert!(client.call("echo", Map::new()).await.is_ok());
}

#[tokio::test]
async fn flooding_a_stream_closes_it() {
    let mut d = daemon().await;
    let mut raw = Raw::new(&d).await;
    raw.call(1, "build", json!({"caller": "/", "build": BUILD}))
        .await;
    raw.next().await;
    raw.call(2, "forever", json!({"caller": "/"})).await;
    assert_eq!(raw.next().await.expect("a reply")["id"], 2);
    let mut write = raw.write;
    let writer = tokio::spawn(async move {
        let _ = write.write_all(&vec![b'a'; wire::MAX_LINE + 2]).await;
        write
    });
    let error = tokio::time::timeout(Duration::from_secs(5), raw.lines.next_line())
        .await
        .expect("in time")
        .expect("reads")
        .expect("a reply");
    let error: Value = serde_json::from_str(&error).expect("JSON");
    assert_eq!(error["error"]["code"], -32600);
    tokio::time::timeout(Duration::from_secs(5), &mut d.stopped)
        .await
        .expect("in time")
        .expect("the stream stopped");
    drop(writer.await);
}

/// A daemon that matches any build, then answers each line it reads with the
/// next of `lines`, and closes.
async fn scripted(lines: &'static [&'static str]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("a dir");
    let socket = dir.path().join("scripted.sock");
    let listener = UnixListener::bind(&socket).expect("binds");
    tokio::spawn(async move {
        let (io, _) = listener.accept().await.expect("accepts");
        let (read, mut write) = io.into_split();
        let mut read = BufReader::new(read).lines();
        let _ = read.next_line().await;
        let matched = json!({"jsonrpc": "2.0", "id": 1, "result": {"Matched": BUILD}});
        let _ = write.write_all(format!("{matched}\n").as_bytes()).await;
        for line in lines {
            let _ = read.next_line().await;
            let _ = write.write_all(format!("{line}\n").as_bytes()).await;
        }
    });
    (dir, socket)
}

#[tokio::test]
async fn a_daemon_closing_mid_stream_is_lost() {
    let (_dir, socket) = scripted(&[r#"{"jsonrpc":"2.0","id":2,"result":null}"#]).await;
    let build = Build(BUILD.into());
    let client = Client::connect(&socket, &build, caller())
        .await
        .expect("connects");
    let mut items = client.stream("count", Map::new()).await.expect("streams");
    assert!(matches!(items.next().await, Some(Err(Error::Lost(_)))));
    assert!(items.next().await.is_none());
}

#[tokio::test]
async fn a_lost_client_stays_lost() {
    let (_dir, socket) = scripted(&[
        r#"{"jsonrpc":"2.0","id":99,"result":1}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":2}"#,
    ])
    .await;
    let build = Build(BUILD.into());
    let mut client = Client::connect(&socket, &build, caller())
        .await
        .expect("connects");
    assert!(matches!(
        client.call("echo", Map::new()).await,
        Err(Error::Lost(_))
    ));
    // The next reply would match its id, but a lost client reads nothing more.
    assert!(matches!(
        client.call("echo", Map::new()).await,
        Err(Error::Lost(_))
    ));
}

#[tokio::test]
async fn a_half_close_stops_a_stream() {
    let mut d = daemon().await;
    let mut raw = Raw::new(&d).await;
    raw.call(1, "build", json!({"caller": "/", "build": BUILD}))
        .await;
    raw.next().await;
    raw.call(2, "forever", json!({"caller": "/"})).await;
    assert_eq!(raw.next().await.expect("a reply")["id"], 2);
    raw.write.shutdown().await.expect("half-closes");
    tokio::time::timeout(Duration::from_secs(5), &mut d.stopped)
        .await
        .expect("in time")
        .expect("the stream stopped");
}

#[tokio::test]
async fn notifications_and_a_last_line_without_newline() {
    let d = daemon().await;
    let mut raw = Raw::new(&d).await;
    raw.call(1, "build", json!({"caller": "/", "build": BUILD}))
        .await;
    raw.next().await;
    // A notification is answered by nothing.
    raw.send(r#"{"jsonrpc":"2.0","method":"echo","params":{"caller":"/"}}"#)
        .await;
    raw.write
        .write_all(br#"{"jsonrpc":"2.0","id":5,"method":"echo","params":{"caller":"/"}}"#)
        .await
        .expect("writes");
    raw.write.shutdown().await.expect("half-closes");
    assert_eq!(raw.next().await.expect("a reply")["id"], 5);
    assert!(raw.next().await.is_none());
}
