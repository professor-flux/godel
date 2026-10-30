//! The one server: any core, through its `Describe` and a handler.

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use wire::{BUILD, Build, BuildAnswer, Describe, Fault, Kind, Message, Note, Path, Reply, Request};

use crate::conn::{Conn, Read};

/// What a call answers: a value, or, for a stream, its items. The stream
/// ends when the sender is dropped, or with the first fault it sends; it
/// stops, and the sender sees it closed, when the caller closes the
/// connection.
pub enum Answer {
    /// The call's value.
    Value(Value),
    /// A stream's items.
    Stream(mpsc::Receiver<Result<Value, Fault>>),
}

/// A core, as the server serves it.
pub trait Handler: Send + Sync + 'static {
    /// Every call the core offers.
    fn describe(&self) -> &Describe;

    /// Answers a call its description accepted: `params` are as the call's
    /// schemas say, without `caller`.
    fn call(
        &self,
        method: &str,
        caller: Path,
        params: Map<String, Value>,
    ) -> impl Future<Output = Result<Answer, Fault>> + Send;
}

/// Serves `handler` on every connection `listener` accepts, as `build`, for
/// as long as it runs. A connection that fails to be accepted, as when the
/// process has no file descriptors left, is skipped after a pause.
pub async fn serve<H: Handler>(listener: UnixListener, build: Build, handler: Arc<H>) {
    loop {
        match listener.accept().await {
            Ok((io, _)) => {
                tokio::spawn(connection(io, build.clone(), Arc::clone(&handler)));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// The most of a fault's text sent when the whole would not fit a line.
const SHORT: usize = 1024;

/// The fault with its text cut to [`SHORT`] bytes.
fn shortened(fault: Fault) -> Fault {
    let cut = |mut text: String| {
        let mut at = SHORT.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        text.truncate(at);
        text + "…"
    };
    match fault {
        Fault::Refused { name, text } => Fault::Refused {
            name,
            text: cut(text),
        },
        Fault::Failed(text) => Fault::Failed(cut(text)),
        Fault::Malformed(kind, text) => Fault::Malformed(kind, cut(text)),
    }
}

/// Sends the message as a line no longer than any side reads: an answer too
/// long becomes the failure that says so, and a fault too long is cut.
/// `true` when the line sent ends a stream.
async fn send(conn: &mut Conn, message: Message) -> io::Result<bool> {
    let line = message.to_line();
    let ends = matches!(message, Message::Note(Note::End(_)));
    if line.len() <= wire::MAX_LINE {
        conn.write(&line).await?;
        return Ok(ends);
    }
    let too_long = Fault::Failed("the answer is longer than a line may be".into());
    let short = match message {
        Message::Reply(Reply::Result(id, _)) => Message::Reply(Reply::Error(Some(id), too_long)),
        Message::Reply(Reply::Error(id, fault)) => {
            Message::Reply(Reply::Error(id, shortened(fault)))
        }
        Message::Note(_) => Message::Note(Note::End(Some(too_long))),
    };
    conn.write(&short.to_line()).await?;
    Ok(matches!(short, Message::Note(_)))
}

/// Answers a line past the limit; the connection then closes.
async fn too_long(conn: &mut Conn) -> io::Result<()> {
    let fault = Fault::Malformed(Kind::Invalid, "a line is at most 16 MiB".into());
    send(conn, Message::Reply(Reply::Error(None, fault)))
        .await
        .map(drop)
}

async fn connection<H: Handler>(io: UnixStream, build: Build, handler: Arc<H>) -> io::Result<()> {
    let mut conn = Conn::new(io);
    let mut matched = false;
    loop {
        let line = match conn.read().await? {
            Read::Line(line) => line,
            Read::TooLong => return too_long(&mut conn).await,
            Read::Closed => return Ok(()),
        };
        let request = match Request::read(&line) {
            Ok(Some(request)) => request,
            Ok(None) => continue,
            Err(reply) => {
                send(&mut conn, Message::Reply(reply)).await?;
                continue;
            }
        };
        let id = request.id.clone();
        if request.method == BUILD {
            let reply = match request
                .params
                .get("build")
                .cloned()
                .map(serde_json::from_value::<Build>)
            {
                Some(Ok(theirs)) => {
                    let answer = build.answer(&theirs);
                    matched = matches!(answer, BuildAnswer::Matched(_));
                    Reply::Result(id, serde_json::to_value(answer).unwrap_or(Value::Null))
                }
                _ => Reply::Error(Some(id), Fault::bad_params("build: a build is required")),
            };
            send(&mut conn, Message::Reply(reply)).await?;
            continue;
        }
        if !matched {
            let fault = Fault::refused("BuildFirst", "no call is served before build matched");
            send(&mut conn, Message::Reply(Reply::Error(Some(id), fault))).await?;
            continue;
        }
        let answer = match handler.describe().check(request) {
            Ok(checked) => {
                let method = checked.call.name.clone();
                handler.call(&method, checked.caller, checked.params).await
            }
            Err(fault) => Err(fault),
        };
        match answer {
            Err(fault) => {
                send(&mut conn, Message::Reply(Reply::Error(Some(id), fault))).await?;
            }
            Ok(Answer::Value(value)) => {
                send(&mut conn, Message::Reply(Reply::Result(id, value))).await?;
            }
            Ok(Answer::Stream(items)) => {
                send(&mut conn, Message::Reply(Reply::Result(id, Value::Null))).await?;
                if !stream(&mut conn, items).await? {
                    return Ok(());
                }
            }
        }
    }
}

/// Sends a stream's items, then `end`; while it runs the connection is the
/// stream's alone, and what the caller sends waits until it ends. `false`
/// when the caller closed its side first, or sent more than a line's limit
/// while it waited, which is refused and closes the connection.
async fn stream(
    conn: &mut Conn,
    mut items: mpsc::Receiver<Result<Value, Fault>>,
) -> io::Result<bool> {
    loop {
        tokio::select! {
            item = items.recv() => {
                let note = match item {
                    Some(Ok(value)) => Note::Item(value),
                    Some(Err(fault)) => Note::End(Some(fault)),
                    None => Note::End(None),
                };
                if send(conn, Message::Note(note)).await? {
                    return Ok(true);
                }
            }
            read = conn.fill() => {
                if read? == 0 {
                    return Ok(false);
                }
                if conn.is_full() {
                    too_long(conn).await?;
                    return Ok(false);
                }
            }
        }
    }
}
