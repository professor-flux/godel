//! The one client: calls any part as one caller, after `build` matched.

use std::io;

use serde_json::{Map, Value};
use tokio::net::UnixStream;
use wire::{Build, BuildAnswer, Fault, Id, Kind, Message, Note, Path, Reply, Request};

use crate::conn::{Conn, Read};

/// Why a call has no value.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No daemon listens on the socket.
    #[error("no daemon to reach: {0}")]
    NoDaemon(io::Error),
    /// The daemon runs another build; nothing is called.
    #[error("the daemon runs build {}", .0.0)]
    Mismatch(Build),
    /// The call's fault.
    #[error(transparent)]
    Fault(Fault),
    /// The connection broke, or the daemon sent what is not the call format.
    #[error("the connection was lost: {0}")]
    Lost(String),
}

fn lost(why: impl std::fmt::Display) -> Error {
    Error::Lost(why.to_string())
}

/// A connection to one daemon, calling as one caller. Once it is lost it
/// stays lost: every later call answers `Lost` without reading what is left.
pub struct Client {
    conn: Conn,
    caller: Path,
    next: i64,
    lost: bool,
}

impl Client {
    /// Connects to the daemon at `socket` and calls `build`; checks the answer
    /// is `build` too.
    pub async fn connect(
        socket: &std::path::Path,
        build: &Build,
        caller: Path,
    ) -> Result<Client, Error> {
        let io = UnixStream::connect(socket).await.map_err(Error::NoDaemon)?;
        let mut client = Client {
            conn: Conn::new(io),
            caller,
            next: 0,
            lost: false,
        };
        let request = build.request(client.id(), &client.caller);
        let answer = client.ask(request).await?;
        match serde_json::from_value::<BuildAnswer>(answer) {
            Ok(BuildAnswer::Matched(theirs)) if &theirs == build => Ok(client),
            Ok(BuildAnswer::Matched(theirs) | BuildAnswer::Mismatch(theirs)) => {
                Err(Error::Mismatch(theirs))
            }
            Err(e) => Err(lost(format!("build answered {e}"))),
        }
    }

    fn id(&mut self) -> Id {
        self.next += 1;
        Id::Number(self.next)
    }

    fn request(&mut self, method: &str, mut params: Map<String, Value>) -> Request {
        params.insert("caller".into(), Value::String(self.caller.to_string()));
        Request {
            id: self.id(),
            method: method.into(),
            params,
        }
    }

    async fn ask(&mut self, request: Request) -> Result<Value, Error> {
        if self.lost {
            return Err(lost("an earlier call lost the connection"));
        }
        let line = request.to_line();
        if line.len() > wire::MAX_LINE {
            let why = "a line is at most 16 MiB".into();
            return Err(Error::Fault(Fault::Malformed(Kind::Invalid, why)));
        }
        let answer = self.answer(&request.id, &line).await;
        self.lost = matches!(answer, Err(Error::Lost(_)));
        answer
    }

    async fn answer(&mut self, asked: &Id, line: &str) -> Result<Value, Error> {
        self.conn.write(line).await.map_err(lost)?;
        match read(&mut self.conn).await? {
            Message::Reply(Reply::Result(id, value)) if id == *asked => Ok(value),
            Message::Reply(Reply::Error(Some(id), fault)) if id == *asked => {
                Err(Error::Fault(fault))
            }
            Message::Reply(Reply::Error(None, fault)) => Err(Error::Fault(fault)),
            other => Err(lost(format!("an answer to another call: {other:?}"))),
        }
    }

    /// Calls `method` with `params`, `caller` added.
    pub async fn call(&mut self, method: &str, params: Map<String, Value>) -> Result<Value, Error> {
        let request = self.request(method, params);
        self.ask(request).await
    }

    /// Calls the stream `method`; the stream holds the connection until it ends.
    pub async fn stream(
        mut self,
        method: &str,
        params: Map<String, Value>,
    ) -> Result<Stream, Error> {
        let request = self.request(method, params);
        self.ask(request).await?;
        Ok(Stream {
            conn: Some(self.conn),
        })
    }
}

async fn read(conn: &mut Conn) -> Result<Message, Error> {
    match conn.read().await.map_err(lost)? {
        Read::Line(line) => Message::read(&line).map_err(|f| lost(f.to_string())),
        Read::TooLong => Err(lost("a line past the limit")),
        Read::Closed => Err(lost("the daemon closed the connection")),
    }
}

/// A stream's items; dropping it closes the connection, which stops the stream.
pub struct Stream {
    conn: Option<Conn>,
}

impl Stream {
    /// The next item; `None` once the stream ended without a fault. A fault
    /// that ended it, or the connection closing first, is the last item.
    pub async fn next(&mut self) -> Option<Result<Value, Error>> {
        let conn = self.conn.as_mut()?;
        let next = match read(conn).await {
            Ok(Message::Note(Note::Item(value))) => return Some(Ok(value)),
            Ok(Message::Note(Note::End(None))) => None,
            Ok(Message::Note(Note::End(Some(fault)))) => Some(Err(Error::Fault(fault))),
            Ok(other) => Some(Err(lost(format!("a reply inside a stream: {other:?}")))),
            Err(e) => Some(Err(e)),
        };
        self.conn = None;
        next
    }
}
