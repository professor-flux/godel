//! A client for codex's shared background server: starts a thread there and
//! names it, so that `codex resume <id>` can open it.
//!
//! The server speaks JSON-RPC in WebSocket text frames over a unix socket.
//! The client is written by hand: it needs one upgrade, masked text frames out
//! and any frame in. The socket is the user's own, so the upgrade's
//! `Sec-WebSocket-Accept` is not checked.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

/// How long the whole exchange may take.
const TIMEOUT: Duration = Duration::from_secs(5);
/// The longest frame read: a server's answers are small, so one that declares
/// more is refused before its payload is allocated.
const MAX_FRAME: u64 = 16 << 20;
const TEXT: u8 = 0x1;
const CLOSE: u8 = 0x8;
const PING: u8 = 0x9;
const PONG: u8 = 0xA;

/// The shared server's socket: `$CODEX_HOME/app-server-control/app-server-control.sock`,
/// with `CODEX_HOME` defaulting to `~/.codex`.
pub fn socket() -> Option<PathBuf> {
    Some(
        crate::agents::codex_home()?
            .join("app-server-control")
            .join("app-server-control.sock"),
    )
}

/// Starts a thread in `cwd` on the shared server, names it `name` (an unnamed
/// empty thread cannot be resumed), and returns its id.
pub async fn start_thread(socket: &Path, cwd: &Path, name: &str) -> Result<String, String> {
    // A path that is no text cannot go in JSON, and is not turned into text
    // that names another folder.
    let cwd = cwd
        .to_str()
        .ok_or_else(|| format!("the folder {} is not valid UTF-8", cwd.display()))?;
    match tokio::time::timeout(TIMEOUT, exchange(socket, cwd, name)).await {
        Ok(result) => result,
        Err(_) => Err("codex's shared server did not answer within 5 seconds".to_owned()),
    }
}

/// Renames an existing thread on codex's shared server.
#[allow(dead_code)] // Wired in Task 3.
pub async fn set_thread_name(socket: &Path, thread_id: &str, name: &str) -> Result<(), String> {
    match tokio::time::timeout(TIMEOUT, rename(socket, thread_id, name)).await {
        Ok(result) => result,
        Err(_) => Err("codex's shared server did not answer within 5 seconds".to_owned()),
    }
}

async fn connect_and_init(
    socket: &Path,
) -> Result<(BufReader<OwnedReadHalf>, OwnedWriteHalf), String> {
    let stream = UnixStream::connect(socket)
        .await
        .map_err(|e| format!("could not connect to codex's shared server: {e}"))?;
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    upgrade(&mut read, &mut write).await?;

    let client = json!({"name": "godel", "version": env!("CARGO_PKG_VERSION")});
    call(
        &mut read,
        &mut write,
        1,
        "initialize",
        json!({"clientInfo": client}),
    )
    .await?;
    let initialized = json!({"jsonrpc": "2.0", "method": "initialized"});
    send(&mut write, TEXT, initialized.to_string().as_bytes())
        .await
        .map_err(|e| format!("could not send initialized to codex's shared server: {e}"))?;
    Ok((read, write))
}

async fn rename(socket: &Path, thread_id: &str, name: &str) -> Result<(), String> {
    let (mut read, mut write) = connect_and_init(socket).await?;
    call(
        &mut read,
        &mut write,
        2,
        "thread/name/set",
        json!({"threadId": thread_id, "name": name}),
    )
    .await?;
    Ok(())
}

async fn exchange(socket: &Path, cwd: &str, name: &str) -> Result<String, String> {
    let (mut read, mut write) = connect_and_init(socket).await?;
    let started = call(
        &mut read,
        &mut write,
        2,
        "thread/start",
        json!({"cwd": cwd}),
    )
    .await?;
    let id = started
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .ok_or("codex's shared server answered thread/start without a thread id")?
        .to_owned();
    call(
        &mut read,
        &mut write,
        3,
        "thread/name/set",
        json!({"threadId": id, "name": name}),
    )
    .await?;
    Ok(id)
}

/// The WebSocket upgrade: the request, then the response head.
async fn upgrade<R, W>(read: &mut BufReader<R>, write: &mut W) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let key = STANDARD.encode(random::<16>()?);
    let request = format!(
        "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    let step = "the WebSocket upgrade with codex's shared server";
    write
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("{step} failed: {e}"))?;
    let mut line = String::new();
    read.read_line(&mut line)
        .await
        .map_err(|e| format!("{step} failed: {e}"))?;
    if line.split_whitespace().nth(1) != Some("101") {
        return Err(format!("{step} was refused: {}", line.trim_end()));
    }
    loop {
        line.clear();
        let n = read
            .read_line(&mut line)
            .await
            .map_err(|e| format!("{step} failed: {e}"))?;
        if n == 0 {
            return Err(format!("{step} failed: the connection closed"));
        }
        if line == "\r\n" {
            return Ok(());
        }
    }
}

/// One request and its answer's `result`; notifications in between are skipped.
async fn call<R, W>(
    read: &mut R,
    write: &mut W,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    send(write, TEXT, request.to_string().as_bytes())
        .await
        .map_err(|e| format!("could not send {method} to codex's shared server: {e}"))?;
    loop {
        let (opcode, payload) = frame(read)
            .await
            .map_err(|e| format!("codex's shared server went away during {method}: {e}"))?;
        match opcode {
            CLOSE => {
                return Err(format!(
                    "codex's shared server closed the connection during {method}"
                ));
            }
            PING => {
                send(write, PONG, &payload).await.map_err(|e| {
                    format!("could not answer codex's shared server during {method}: {e}")
                })?;
            }
            TEXT => {
                let Ok(message) = serde_json::from_slice::<Value>(&payload) else {
                    continue;
                };
                if message.get("id").and_then(Value::as_u64) != Some(id) {
                    continue;
                }
                if let Some(error) = message.get("error") {
                    let text = error.get("message").and_then(Value::as_str);
                    let text = text.map_or_else(|| error.to_string(), str::to_owned);
                    return Err(format!(
                        "codex's shared server refused {method}: {}",
                        one_line(&text)
                    ));
                }
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
            _ => {}
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Sends one final frame, masked as a client must.
async fn send<W: AsyncWrite + Unpin>(
    write: &mut W,
    opcode: u8,
    payload: &[u8],
) -> Result<(), String> {
    let mask = random::<4>()?;
    let mut out = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => out.push(0x80 | n as u8),
        n if n <= usize::from(u16::MAX) => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    write.write_all(&out).await.map_err(|e| e.to_string())
}

/// Reads one frame: its opcode and unmasked payload.
async fn frame<R: AsyncRead + Unpin>(read: &mut R) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 2];
    read.read_exact(&mut head).await?;
    let masked = head[1] & 0x80 != 0;
    let len = match head[1] & 0x7f {
        126 => {
            let mut b = [0u8; 2];
            read.read_exact(&mut b).await?;
            u64::from(u16::from_be_bytes(b))
        }
        127 => {
            let mut b = [0u8; 8];
            read.read_exact(&mut b).await?;
            u64::from_be_bytes(b)
        }
        n => u64::from(n),
    };
    let mut mask = [0u8; 4];
    if masked {
        read.read_exact(&mut mask).await?;
    }
    if len > MAX_FRAME {
        return Err(std::io::Error::other("a frame too long"));
    }
    let len = usize::try_from(len).map_err(|_| std::io::Error::other("a frame too long"))?;
    let mut payload = vec![0u8; len];
    read.read_exact(&mut payload).await?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok((head[0] & 0x0f, payload))
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    crate::random::random().map_err(|e| format!("could not read /dev/urandom: {e}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Instant;

    use tokio::net::UnixListener;

    use super::*;

    /// What the fake server does besides the happy path.
    #[derive(Clone, Copy, PartialEq)]
    enum Mode {
        Plain,
        Notes,
        Refuse,
        CloseFirst,
    }

    /// An unmasked server frame, in the shortest length form that fits.
    async fn serve_frame<W: AsyncWrite + Unpin>(w: &mut W, opcode: u8, payload: &[u8]) {
        let mut out = vec![0x80 | opcode];
        match payload.len() {
            n if n < 126 => out.push(n as u8),
            n if n <= 65535 => {
                out.push(126);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                out.push(127);
                out.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        out.extend_from_slice(payload);
        w.write_all(&out).await.unwrap();
    }

    async fn reply<W: AsyncWrite + Unpin>(w: &mut W, id: &Value, result: Value) {
        let m = json!({"jsonrpc": "2.0", "id": id, "result": result});
        serve_frame(w, TEXT, m.to_string().as_bytes()).await;
    }

    /// Serves one connection; returns the requests it received, as `(method, params)`.
    async fn serve(listener: UnixListener, mode: Mode) -> Vec<(String, Value)> {
        let (stream, _) = listener.accept().await.unwrap();
        let (r, mut w) = stream.into_split();
        let mut r = BufReader::new(r);
        let mut line = String::new();
        let mut key = false;
        loop {
            line.clear();
            r.read_line(&mut line).await.unwrap();
            key |= line.starts_with("Sec-WebSocket-Key:");
            if line == "\r\n" {
                break;
            }
        }
        assert!(key);
        w.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
            .await
            .unwrap();
        let mut seen = Vec::new();
        loop {
            let Ok((opcode, payload)) = frame(&mut r).await else {
                return seen;
            };
            if opcode == PONG {
                seen.push(("pong".to_owned(), Value::Null));
                continue;
            }
            assert_eq!(opcode, TEXT);
            let m: Value = serde_json::from_slice(&payload).unwrap();
            let method = m["method"].as_str().unwrap().to_owned();
            seen.push((method.clone(), m["params"].clone()));
            let id = &m["id"];
            match method.as_str() {
                "initialize" => {
                    if mode == Mode::Notes {
                        let n = json!({"method": "remoteControl/status/changed", "params": {"pad": "x".repeat(200)}});
                        serve_frame(&mut w, TEXT, n.to_string().as_bytes()).await;
                        let n = json!({"method": "big", "params": {"pad": "y".repeat(70_000)}});
                        serve_frame(&mut w, TEXT, n.to_string().as_bytes()).await;
                        serve_frame(&mut w, PING, b"hi").await;
                    }
                    if mode == Mode::CloseFirst {
                        serve_frame(&mut w, CLOSE, b"").await;
                        return seen;
                    }
                    reply(&mut w, id, json!({"userAgent": "fake"})).await;
                }
                "thread/start" if mode == Mode::Refuse => {
                    let e = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32600, "message": "no such\ncwd"}});
                    serve_frame(&mut w, TEXT, e.to_string().as_bytes()).await;
                }
                "thread/start" => reply(&mut w, id, json!({"thread": {"id": "t-123"}})).await,
                "thread/name/set" => {
                    reply(&mut w, id, json!({})).await;
                    // Let the client hang up first, so every request is in `seen`.
                    let _ = frame(&mut r).await;
                    return seen;
                }
                _ => {}
            }
        }
    }

    fn fake(
        mode: Mode,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        tokio::task::JoinHandle<Vec<(String, Value)>>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        (dir, socket, tokio::spawn(serve(listener, mode)))
    }

    #[tokio::test]
    async fn start_thread_starts_and_names_and_answers_the_id() {
        let (_dir, socket, server) = fake(Mode::Plain);
        // Longer than 65535 bytes, so the client sends a 64-bit length too.
        let name = "n".repeat(70_000);
        let id = start_thread(&socket, Path::new("/work/here"), &name)
            .await
            .unwrap();
        assert_eq!(id, "t-123");
        let seen = server.await.unwrap();
        let methods: Vec<_> = seen.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "initialized",
                "thread/start",
                "thread/name/set"
            ]
        );
        assert_eq!(seen[0].1["clientInfo"]["name"], "godel");
        assert_eq!(seen[2].1, json!({"cwd": "/work/here"}));
        assert_eq!(seen[3].1, json!({"threadId": "t-123", "name": name}));
    }

    #[tokio::test]
    async fn notifications_before_the_answer_are_skipped() {
        let (_dir, socket, server) = fake(Mode::Notes);
        let id = start_thread(&socket, Path::new("/w"), "n").await.unwrap();
        assert_eq!(id, "t-123");
        let seen = server.await.unwrap();
        assert!(
            seen.iter().any(|(m, _)| m == "pong"),
            "a ping is answered with a pong"
        );
    }

    #[tokio::test]
    async fn a_server_error_is_an_err_with_its_message() {
        let (_dir, socket, _server) = fake(Mode::Refuse);
        let err = start_thread(&socket, Path::new("/w"), "n")
            .await
            .unwrap_err();
        assert_eq!(
            err,
            "codex's shared server refused thread/start: no such cwd"
        );
    }

    #[tokio::test]
    async fn a_close_before_the_answer_is_an_err() {
        let (_dir, socket, _server) = fake(Mode::CloseFirst);
        let err = start_thread(&socket, Path::new("/w"), "n")
            .await
            .unwrap_err();
        assert!(
            err.contains("closed the connection during initialize"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_folder_that_is_no_text_is_an_err_not_a_panic() {
        use std::os::unix::ffi::OsStrExt as _;
        let (_dir, socket, server) = fake(Mode::Plain);
        let cwd = Path::new(std::ffi::OsStr::from_bytes(b"/w/\xff"));
        let err = start_thread(&socket, cwd, "n").await.unwrap_err();
        assert!(err.contains("not valid UTF-8"), "{err}");
        server.abort();
    }

    #[tokio::test]
    async fn a_frame_declaring_more_than_the_cap_is_an_err() {
        let mut head = vec![0x81, 127];
        head.extend_from_slice(&(MAX_FRAME + 1).to_be_bytes());
        let err = frame(&mut head.as_slice()).await.unwrap_err();
        assert!(err.to_string().contains("too long"), "{err}");
        // One at the cap is read, here cut short by the end of the input.
        let mut head = vec![0x81, 127];
        head.extend_from_slice(&MAX_FRAME.to_be_bytes());
        let err = frame(&mut head.as_slice()).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn no_server_is_an_err_quickly() {
        let dir = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let err = start_thread(&dir.path().join("none.sock"), Path::new("/w"), "n")
            .await
            .unwrap_err();
        assert!(
            err.starts_with("could not connect to codex's shared server"),
            "{err}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn set_thread_name_sends_rpc_over_unix_socket() {
        let (_dir, socket, server) = fake(Mode::Plain);
        set_thread_name(&socket, "t-456", "godel/worker")
            .await
            .unwrap();
        let seen = server.await.unwrap();
        let methods: Vec<_> = seen.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(methods, ["initialize", "initialized", "thread/name/set"]);
        assert_eq!(seen[0].1["clientInfo"]["name"], "godel");
        assert_eq!(
            seen[2].1,
            json!({"threadId": "t-456", "name": "godel/worker"})
        );
    }
}
