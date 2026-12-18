//! Docker Engine 8-byte non-TTY multiplexed stream framing (`stdout` = 1, `stderr` = 2).

use std::io::{self, Cursor, Read};

use serde::Serialize;

use super::AttachError;

/// Byte length of every Docker non-TTY multiplexed stream frame header.
pub const HEADER_LEN: usize = 8;
/// Safety ceiling on a single decoded frame payload (16 MiB).
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

/// Output stream channel carried by a Docker non-TTY multiplexed frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    Stdout,
    Stderr,
}

impl StreamKind {
    /// Returns the wire tag (`"stdout"` or `"stderr"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

/// One decoded non-TTY Docker multiplexed frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub stream: StreamKind,
    pub payload: Vec<u8>,
}

/// Prepends already-buffered trailing bytes (e.g. past HTTP 101 headers) ahead of a reader.
pub struct PrefixedReader<R> {
    prefix: Vec<u8>,
    offset: usize,
    inner: R,
}

impl<R> PrefixedReader<R> {
    /// Wraps `inner` so `prefix` is drained before reading from `inner`.
    pub fn new(prefix: Vec<u8>, inner: R) -> Self {
        Self { prefix, offset: 0, inner }
    }

    /// Borrows the underlying reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }
}

impl<R: Read> Read for PrefixedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.offset < self.prefix.len() {
            let avail = &self.prefix[self.offset..];
            let n = avail.len().min(buf.len());
            buf[..n].copy_from_slice(&avail[..n]);
            self.offset += n;
            if self.offset == self.prefix.len() {
                self.prefix.clear();
                self.offset = 0;
            }
            return Ok(n);
        }
        self.inner.read(buf)
    }
}

/// Incremental decoder for Docker's 8-byte non-TTY multiplexed stream that preserves progress across timeouts.
pub struct FrameReader<R> {
    reader: R,
    header: [u8; HEADER_LEN],
    header_filled: usize,
    pending_stream: Option<StreamKind>,
    payload_expected: usize,
    payload: Vec<u8>,
}

impl<R: Read> FrameReader<R> {
    /// Creates a new frame reader over `reader`.
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            header: [0u8; HEADER_LEN],
            header_filled: 0,
            pending_stream: None,
            payload_expected: 0,
            payload: Vec::new(),
        }
    }

    /// Borrows the underlying reader.
    pub fn get_ref(&self) -> &R {
        &self.reader
    }

    /// Reads the next non-empty frame; returns `Ok(None)` only at a clean frame boundary EOF.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, AttachError> {
        loop {
            if self.pending_stream.is_none() && !self.read_header()? {
                return Ok(None);
            }
            if let Some(frame) = self.read_payload()? {
                return Ok(Some(frame));
            }
        }
    }

    fn read_header(&mut self) -> Result<bool, AttachError> {
        while self.header_filled < HEADER_LEN {
            match self.reader.read(&mut self.header[self.header_filled..]) {
                Ok(0) => {
                    return if self.header_filled == 0 { Ok(false) } else { Err(AttachError::TruncatedFrame) };
                }
                Ok(n) => self.header_filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(AttachError::Io(e)),
            }
        }
        let stream = parse_stream_kind(self.header[0])?;
        if self.header[1..4] != [0, 0, 0] {
            return Err(AttachError::Protocol("non-zero reserved bytes in Docker frame header".into()));
        }
        let len = u32::from_be_bytes([self.header[4], self.header[5], self.header[6], self.header[7]]) as usize;
        if len > MAX_FRAME_LEN {
            return Err(AttachError::Protocol(format!("Docker frame payload length {len} exceeds {MAX_FRAME_LEN}")));
        }
        self.header_filled = 0;
        if len == 0 {
            return Ok(true);
        }
        self.pending_stream = Some(stream);
        self.payload_expected = len;
        self.payload.clear();
        self.payload.reserve(len.min(64 * 1024));
        Ok(true)
    }

    fn read_payload(&mut self) -> Result<Option<Frame>, AttachError> {
        let Some(stream) = self.pending_stream else {
            return Ok(None);
        };
        let mut chunk = [0u8; 8192];
        while self.payload.len() < self.payload_expected {
            let want = (self.payload_expected - self.payload.len()).min(chunk.len());
            match self.reader.read(&mut chunk[..want]) {
                Ok(0) => return Err(AttachError::TruncatedFrame),
                Ok(n) => self.payload.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(AttachError::Io(e)),
            }
        }
        self.pending_stream = None;
        self.payload_expected = 0;
        let payload = std::mem::take(&mut self.payload);
        Ok(Some(Frame { stream, payload }))
    }
}

fn parse_stream_kind(tag: u8) -> Result<StreamKind, AttachError> {
    match tag {
        1 => Ok(StreamKind::Stdout),
        2 => Ok(StreamKind::Stderr),
        other => Err(AttachError::Protocol(format!("unexpected Docker stream type {other}"))),
    }
}

/// Decodes all multiplexed frames from a complete buffer (such as a `/logs` response body).
pub fn decode_frames(bytes: &[u8]) -> Result<Vec<Frame>, AttachError> {
    let mut reader = FrameReader::new(Cursor::new(bytes));
    let mut frames = Vec::new();
    while let Some(frame) = reader.next_frame()? {
        frames.push(frame);
    }
    Ok(frames)
}

/// Encodes one 8-byte Docker multiplexed frame into `out`.
pub fn encode_frame(stream: StreamKind, payload: &[u8], out: &mut Vec<u8>) -> Result<(), AttachError> {
    let len = u32::try_from(payload.len())
        .map_err(|_| AttachError::InvalidInput("Docker frame payload exceeds u32".into()))?;
    let tag = match stream {
        StreamKind::Stdout => 1u8,
        StreamKind::Stderr => 2u8,
    };
    out.push(tag);
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DripReader<'a> {
        data: &'a [u8],
        pos: usize,
        step: usize,
        timeout_every: usize,
        reads: usize,
    }

    impl Read for DripReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.reads += 1;
            if self.timeout_every > 0 && self.reads.is_multiple_of(self.timeout_every) {
                return Err(io::Error::from(io::ErrorKind::WouldBlock));
            }
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let n = self.step.min(buf.len()).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[test]
    fn decodes_across_one_byte_reads_and_mid_frame_timeouts() {
        let mut wire = Vec::new();
        encode_frame(StreamKind::Stdout, b"", &mut wire).unwrap();
        encode_frame(StreamKind::Stdout, b"hello stdout\n", &mut wire).unwrap();
        encode_frame(StreamKind::Stderr, b"hello stderr\n", &mut wire).unwrap();
        encode_frame(StreamKind::Stdout, &[0xff, 0x00, 0xfe], &mut wire).unwrap();

        let drip = DripReader { data: &wire, pos: 0, step: 1, timeout_every: 3, reads: 0 };
        let mut reader = FrameReader::new(drip);
        let mut got = Vec::new();
        loop {
            match reader.next_frame() {
                Ok(Some(frame)) => got.push(frame),
                Ok(None) => break,
                Err(AttachError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => panic!("unexpected error: {e}"),
            }
        }
        assert_eq!(
            got,
            vec![
                Frame { stream: StreamKind::Stdout, payload: b"hello stdout\n".to_vec() },
                Frame { stream: StreamKind::Stderr, payload: b"hello stderr\n".to_vec() },
                Frame { stream: StreamKind::Stdout, payload: vec![0xff, 0x00, 0xfe] },
            ]
        );
    }

    #[test]
    fn rejects_truncated_corrupt_and_oversized_headers() {
        let mut wire = Vec::new();
        encode_frame(StreamKind::Stdout, b"abcdef", &mut wire).unwrap();
        assert!(matches!(decode_frames(&wire[..5]), Err(AttachError::TruncatedFrame)));
        assert!(matches!(decode_frames(&wire[..10]), Err(AttachError::TruncatedFrame)));

        let bad_type = [3, 0, 0, 0, 0, 0, 0, 1, b'x'];
        assert!(matches!(decode_frames(&bad_type), Err(AttachError::Protocol(_))));

        let bad_reserved = [1, 0, 1, 0, 0, 0, 0, 1, b'x'];
        assert!(matches!(decode_frames(&bad_reserved), Err(AttachError::Protocol(_))));

        let oversized = [1, 0, 0, 0, 0x02, 0x00, 0x00, 0x00];
        assert!(matches!(decode_frames(&oversized), Err(AttachError::Protocol(_))));
    }
}
