//! The protocol between the server and its holders: JSON-RPC 2.0, one
//! object per line over the holder's Unix socket, one call per connection;
//! terminal bytes are base64 in chunks of at most 64 KiB.

use std::io;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio_util::bytes::BytesMut;
use tokio_util::codec::{Decoder, Encoder, LinesCodec};

use crate::{Code, Command, Error, Failed, Path, Process, Refused, Size};

/// How long the server waits for a holder to answer a call.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(3);

/// The longest line either side reads or writes.
pub(crate) const MAX_LINE: usize = 16 * 1024 * 1024;

/// What the server asks a holder.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub(crate) enum Call {
    /// What the holder holds: replies `Info`.
    Info,
    /// Runs a command on a fresh terminal: replies the `Process`.
    Run {
        path: Path,
        command: Command,
        size: Size,
        cwd: PathBuf,
    },
    /// Queues input.
    Send {
        #[serde(with = "chunks")]
        bytes: Vec<u8>,
    },
    /// Sets the terminal's size.
    Resize { size: Size },
    /// Replies, then sends `Note::Output` until the process exits or the
    /// viewer falls behind.
    Attach,
    /// Replies, then sends `Note::Changed` for each change, for the
    /// holder's life.
    Subscribe,
    /// Records that an end is removing the holder.
    Ending,
}

/// A holder's reply to `Info`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Info {
    /// The process, unless no command has run.
    pub(crate) process: Option<Process>,
    /// Whether an end told it it is ending.
    pub(crate) ending: bool,
}

/// What a holder sends after replying to `Attach` or `Subscribe`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub(crate) enum Note {
    Output(Out),
    Changed(Process),
}

/// `Output` on the wire, kept apart so the public type carries no wire
/// format: its bytes go in base64 chunks.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Out {
    Screen(Size, #[serde(with = "chunks")] Vec<u8>),
    Bytes(#[serde(with = "chunks")] Vec<u8>),
    Resized(Size),
    Exited(Code),
}

impl From<Out> for crate::Output {
    fn from(out: Out) -> crate::Output {
        match out {
            Out::Screen(size, bytes) => crate::Output::Screen(size, bytes),
            Out::Bytes(bytes) => crate::Output::Bytes(bytes),
            Out::Resized(size) => crate::Output::Resized(size),
            Out::Exited(code) => crate::Output::Exited(code),
        }
    }
}

impl From<crate::Output> for Out {
    fn from(output: crate::Output) -> Out {
        match output {
            crate::Output::Screen(size, bytes) => Out::Screen(size, bytes),
            crate::Output::Bytes(bytes) => Out::Bytes(bytes),
            crate::Output::Resized(size) => Out::Resized(size),
            crate::Output::Exited(code) => Out::Exited(code),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Request {
    jsonrpc: Version,
    id: u64,
    #[serde(flatten)]
    call: Call,
}

#[derive(Debug, Serialize, Deserialize)]
struct Response {
    jsonrpc: Version,
    id: u64,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Result(serde_json::Value),
    Error(RpcError),
}

#[derive(Debug, Serialize, Deserialize)]
struct Notification {
    jsonrpc: Version,
    #[serde(flatten)]
    note: Note,
}

#[derive(Debug, Serialize, Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

/// Not a refusal: the holder could not complete the call.
const FAILED: i64 = -32000;

/// A refusal's code on the wire.
fn code(why: Refused) -> i64 {
    match why {
        Refused::BadPath => 1,
        Refused::OutOfReach => 2,
        Refused::Exists => 3,
        Refused::Ending => 4,
        Refused::Unknown => 5,
        Refused::NotRunning => 6,
        Refused::NotReading => 7,
    }
}

/// The refusal a code on the wire names, if any.
fn refusal(code: i64) -> Option<Refused> {
    match code {
        1 => Some(Refused::BadPath),
        2 => Some(Refused::OutOfReach),
        3 => Some(Refused::Exists),
        4 => Some(Refused::Ending),
        5 => Some(Refused::Unknown),
        6 => Some(Refused::NotRunning),
        7 => Some(Refused::NotReading),
        _ => None,
    }
}

impl From<&Error> for RpcError {
    fn from(error: &Error) -> RpcError {
        let code = match error {
            Error::Refused(why) => code(*why),
            Error::Failed(_) => FAILED,
        };
        let message = match error {
            Error::Refused(why) => why.to_string(),
            Error::Failed(failed) => failed.0.clone(),
        };
        RpcError { code, message }
    }
}

impl From<RpcError> for Error {
    fn from(error: RpcError) -> Error {
        match refusal(error.code) {
            Some(why) => Error::Refused(why),
            None => Error::Failed(Failed(error.message)),
        }
    }
}

/// The JSON-RPC version, which is always "2.0".
#[derive(Debug, Clone, Copy)]
struct Version;

impl Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("2.0")
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Version, D::Error> {
        let version = String::deserialize(d)?;
        if version == "2.0" {
            Ok(Version)
        } else {
            Err(serde::de::Error::custom("not JSON-RPC 2.0"))
        }
    }
}

/// Bytes as a list of base64 strings, each of at most 64 KiB of bytes.
mod chunks {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    const CHUNK: usize = 64 * 1024;

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(bytes.chunks(CHUNK).map(|chunk| STANDARD.encode(chunk)))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let mut bytes = Vec::new();
        for chunk in Vec::<String>::deserialize(d)? {
            let decoded = STANDARD.decode(chunk).map_err(serde::de::Error::custom)?;
            if decoded.len() > CHUNK {
                return Err(serde::de::Error::custom("a chunk over 64 KiB"));
            }
            bytes.extend(decoded);
        }
        Ok(bytes)
    }
}

/// One side of a connection: whole lines in, whole lines out.
pub(crate) struct Conn {
    io: UnixStream,
    buf: BytesMut,
    codec: LinesCodec,
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

impl Conn {
    pub(crate) fn new(io: UnixStream) -> Conn {
        Conn {
            io,
            buf: BytesMut::new(),
            codec: LinesCodec::new_with_max_length(MAX_LINE),
        }
    }

    async fn write<T: Serialize>(&mut self, message: &T) -> io::Result<()> {
        let line = serde_json::to_string(message).map_err(invalid)?;
        if line.len() > MAX_LINE {
            return Err(invalid("a line over the maximum length"));
        }
        let mut out = BytesMut::new();
        self.codec.encode(line, &mut out).map_err(invalid)?;
        self.io.write_all(&out).await
    }

    async fn read<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        loop {
            if let Some(line) = self.codec.decode(&mut self.buf).map_err(invalid)? {
                return serde_json::from_str(&line).map(Some).map_err(invalid);
            }
            if self.io.read_buf(&mut self.buf).await? == 0 {
                return match self.codec.decode_eof(&mut self.buf).map_err(invalid)? {
                    Some(line) => serde_json::from_str(&line).map(Some).map_err(invalid),
                    None => Ok(None),
                };
            }
        }
    }

    /// The holder's side: the call this connection makes, if any.
    pub(crate) async fn read_call(&mut self) -> io::Result<Option<(u64, Call)>> {
        Ok(self.read::<Request>().await?.map(|r| (r.id, r.call)))
    }

    /// The holder's side: replies to call `id`.
    pub(crate) async fn reply(
        &mut self,
        id: u64,
        result: Result<serde_json::Value, Error>,
    ) -> io::Result<()> {
        let outcome = match result {
            Ok(value) => Outcome::Result(value),
            Err(error) => Outcome::Error(RpcError::from(&error)),
        };
        self.write(&Response {
            jsonrpc: Version,
            id,
            outcome,
        })
        .await
    }

    /// The holder's side: sends a notification after the reply.
    pub(crate) async fn notify(&mut self, note: Note) -> io::Result<()> {
        self.write(&Notification {
            jsonrpc: Version,
            note,
        })
        .await
    }

    /// Returns once the other side has closed the connection; anything it
    /// sends meanwhile is dropped.
    pub(crate) async fn closed(&self) {
        let mut byte = [0];
        loop {
            if self.io.readable().await.is_err() {
                return;
            }
            match self.io.try_read(&mut byte) {
                Ok(0) => return,
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return,
            }
        }
    }

    /// The server's side: the next notification, or none once the holder
    /// has closed the connection or died.
    pub(crate) async fn next_note(&mut self) -> io::Result<Option<Note>> {
        Ok(self.read::<Notification>().await?.map(|n| n.note))
    }
}

/// The server's side: connects to a holder, makes one call and reads its
/// reply, failing if the holder does not answer in time; the connection
/// stays open for what follows an `Attach` or a `Subscribe`.
pub(crate) async fn call<T: DeserializeOwned>(
    socket: &std::path::Path,
    call: Call,
) -> Result<(T, Conn), Error> {
    tokio::time::timeout(ANSWER, answer(socket, call))
        .await
        .unwrap_or_else(|_| Err(Failed("a holder did not answer in time".to_owned()).into()))
}

async fn answer<T: DeserializeOwned>(
    socket: &std::path::Path,
    call: Call,
) -> Result<(T, Conn), Error> {
    let failed = |e: io::Error| Error::Failed(Failed::because("a holder did not answer", e));
    let io = UnixStream::connect(socket).await.map_err(failed)?;
    let mut conn = Conn::new(io);
    conn.write(&Request {
        jsonrpc: Version,
        id: 1,
        call,
    })
    .await
    .map_err(failed)?;
    let response: Response = conn
        .read()
        .await
        .map_err(failed)?
        .ok_or_else(|| failed(io::ErrorKind::UnexpectedEof.into()))?;
    match response.outcome {
        Outcome::Result(value) => {
            let value = serde_json::from_value(value).map_err(|e| failed(invalid(e)))?;
            Ok((value, conn))
        }
        Outcome::Error(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round<T: Serialize + DeserializeOwned>(value: &T) -> (String, T) {
        let line = serde_json::to_string(value).unwrap();
        let back = serde_json::from_str(&line).unwrap();
        (line, back)
    }

    #[test]
    fn calls_are_json_rpc() {
        let request = Request {
            jsonrpc: Version,
            id: 7,
            call: Call::Info,
        };
        let (line, back) = round(&request);
        assert_eq!(line, r#"{"jsonrpc":"2.0","id":7,"method":"info"}"#);
        assert!(matches!(back.call, Call::Info));
        let send = Request {
            jsonrpc: Version,
            id: 1,
            call: Call::Send {
                bytes: vec![b'x'; 64 * 1024 + 1],
            },
        };
        let (line, back) = round(&send);
        assert!(line.contains(r#""method":"send","params":{"bytes":[""#));
        let Call::Send { bytes } = back.call else {
            panic!("{back:?}")
        };
        assert_eq!(bytes.len(), 64 * 1024 + 1);
    }

    #[test]
    fn notifications_and_errors_round_trip() {
        let note = Notification {
            jsonrpc: Version,
            note: Note::Output(Out::Exited(Code::Signal(9))),
        };
        let (line, back) = round(&note);
        assert_eq!(
            line,
            r#"{"jsonrpc":"2.0","method":"output","params":{"exited":{"signal":9}}}"#
        );
        assert!(matches!(
            back.note,
            Note::Output(Out::Exited(Code::Signal(9)))
        ));
        let mut codes = std::collections::BTreeSet::new();
        for n in [i64::MIN, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, FAILED, i64::MAX] {
            if let Some(why) = refusal(n) {
                assert_eq!(code(why), n);
                codes.insert(n);
            }
        }
        assert_eq!(codes.len(), 7, "each refusal has its own code");
        let failed = Error::Failed(Failed("x".into()));
        assert!(matches!(
            Error::from(RpcError::from(&failed)),
            Error::Failed(_)
        ));
    }
}
