//! One side of a connection: whole lines in, whole lines out.

use std::io;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio_util::bytes::BytesMut;
use tokio_util::codec::{Decoder, LinesCodec, LinesCodecError};

/// What reading a line found.
pub(crate) enum Read {
    /// A whole line, without its newline.
    Line(String),
    /// A line past the limit; nothing more is read.
    TooLong,
    /// The other side closed.
    Closed,
}

pub(crate) struct Conn {
    io: UnixStream,
    buf: BytesMut,
    codec: LinesCodec,
}

impl Conn {
    pub(crate) fn new(io: UnixStream) -> Conn {
        Conn {
            io,
            buf: BytesMut::new(),
            codec: LinesCodec::new_with_max_length(wire::MAX_LINE),
        }
    }

    /// The next line.
    pub(crate) async fn read(&mut self) -> io::Result<Read> {
        loop {
            match self.codec.decode(&mut self.buf) {
                Ok(Some(line)) => return Ok(Read::Line(line)),
                Ok(None) => {}
                Err(LinesCodecError::MaxLineLengthExceeded) => return Ok(Read::TooLong),
                Err(LinesCodecError::Io(e)) => return Err(e),
            }
            if self.fill().await? == 0 {
                // The last line may lack its newline.
                return match self.codec.decode_eof(&mut self.buf) {
                    Ok(Some(line)) => Ok(Read::Line(line)),
                    Ok(None) => Ok(Read::Closed),
                    Err(LinesCodecError::MaxLineLengthExceeded) => Ok(Read::TooLong),
                    Err(LinesCodecError::Io(e)) => Err(e),
                };
            }
        }
    }

    /// Reads what has arrived into the buffer, to be decoded later; `0` when
    /// the other side closed. Cancel-safe, so it can wait beside other work.
    pub(crate) async fn fill(&mut self) -> io::Result<usize> {
        self.io.read_buf(&mut self.buf).await
    }

    /// Whether the buffer already holds more than any line may.
    pub(crate) fn is_full(&self) -> bool {
        self.buf.len() > wire::MAX_LINE
    }

    /// Writes one line and its newline.
    pub(crate) async fn write(&mut self, line: &str) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        self.io.write_all(&bytes).await
    }
}
