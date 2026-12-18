//! Reusable concurrent bidirectional Docker attach session with explicit retained/live/gap events.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;

use super::AttachError;
use super::client::DockerClient;
use super::frame::{FrameReader, PrefixedReader, StreamKind};

/// Options controlling retained log catch-up when opening a live attach session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttachOptions {
    pub fetch_retained: bool,
    pub since: Option<String>,
}

/// Explains why a disconnect/reconnect gap notice is emitted ahead of live frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    LiveOnly,
    RetainedCatchUp,
    RetainedUnavailable,
}

impl GapReason {
    /// Returns the wire tag for human and JSONL output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LiveOnly => "live_only",
            Self::RetainedCatchUp => "retained_catch_up",
            Self::RetainedUnavailable => "retained_unavailable",
        }
    }
}

/// Events produced by an attach session, keeping retained logs distinct from live frames and surfacing gaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachEvent {
    Retained { stream: StreamKind, data: Vec<u8> },
    Gap { reason: GapReason, detail: String },
    Live { stream: StreamKind, data: Vec<u8> },
}

/// Why an attach reader finished returning events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachEnd {
    StreamEof,
    Detached,
}

/// Full-duplex non-TTY attach session over a cloned local Unix socket.
pub struct AttachSession {
    writer: AttachWriter,
    reader: AttachReader,
}

/// Write half of a live attach session; sends raw stdin bytes and detaches without closing container stdin.
pub struct AttachWriter {
    stream: UnixStream,
    detached: Arc<AtomicBool>,
}

/// Read half of a live attach session; yields retained catch-up, explicit gap notices and live frames.
pub struct AttachReader {
    pending: VecDeque<AttachEvent>,
    frames: FrameReader<PrefixedReader<UnixStream>>,
    detached: Arc<AtomicBool>,
}

impl AttachSession {
    /// Inspects the container, opens live `/attach` first, then fetches optional `/logs` catch-up.
    pub fn open(client: &DockerClient, container_id: &str, opts: &AttachOptions) -> Result<Self, AttachError> {
        let inspect = client.inspect_container(container_id)?;
        inspect.validate_attachable()?;
        // Open live `/attach` before `/logs` so no blind spot opens between catch-up and live streaming.
        let upgraded = client.attach_raw(container_id)?;
        let writer_stream = upgraded.stream.try_clone()?;
        let pending = build_catch_up_events(client, container_id, &inspect.state.status, opts);
        let detached = Arc::new(AtomicBool::new(false));
        let frames = FrameReader::new(PrefixedReader::new(upgraded.trailing, upgraded.stream));
        Ok(Self {
            writer: AttachWriter { stream: writer_stream, detached: Arc::clone(&detached) },
            reader: AttachReader { pending, frames, detached },
        })
    }

    /// Splits the session into independent concurrent reader and writer handles.
    pub fn split(self) -> (AttachWriter, AttachReader) {
        (self.writer, self.reader)
    }

    /// Borrows the stdin writer half.
    pub fn writer(&mut self) -> &mut AttachWriter {
        &mut self.writer
    }

    /// Borrows the output reader half.
    pub fn reader(&mut self) -> &mut AttachReader {
        &mut self.reader
    }

    /// Detaches the client socket without stopping the container or closing container stdin.
    pub fn detach(&self) {
        self.writer.detach();
    }
}

impl AttachWriter {
    /// Clones this writer handle so another thread can write or trigger `detach()`.
    pub fn try_clone(&self) -> Result<Self, AttachError> {
        Ok(Self { stream: self.stream.try_clone()?, detached: Arc::clone(&self.detached) })
    }

    /// Writes raw stdin bytes across arbitrary boundaries without adding framing or newline delimiters.
    pub fn write_stdin(&mut self, mut bytes: &[u8]) -> Result<(), AttachError> {
        while !bytes.is_empty() {
            if self.detached.load(Ordering::SeqCst) {
                return Err(AttachError::Io(io::Error::new(io::ErrorKind::BrokenPipe, "attach session detached")));
            }
            match self.stream.write(bytes) {
                Ok(0) => {
                    return Err(AttachError::Io(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "Docker attach stdin write returned 0 bytes",
                    )));
                }
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(AttachError::Io(e)),
            }
        }
        Ok(())
    }

    /// Flushes the underlying socket stream.
    pub fn flush(&mut self) -> Result<(), AttachError> {
        self.stream.flush().map_err(AttachError::Io)
    }

    /// Closes only the local attach socket, unblocking any reader without touching container stdin or state.
    pub fn detach(&self) {
        self.detached.store(true, Ordering::SeqCst);
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Reports whether `detach()` has been called on this session.
    pub fn is_detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }
}

impl AttachReader {
    /// Reads the next retained, gap or live event; returns `Ok(None)` on stream EOF or clean detach.
    pub fn next_event(&mut self) -> Result<Option<AttachEvent>, AttachError> {
        if let Some(ev) = self.pending.pop_front() {
            return Ok(Some(ev));
        }
        if self.is_detached() {
            return Ok(None);
        }
        match self.frames.next_frame() {
            Ok(Some(frame)) => Ok(Some(AttachEvent::Live { stream: frame.stream, data: frame.payload })),
            Ok(None) => Ok(None),
            Err(_) if self.is_detached() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Reads the next event while polling `should_stop` every `poll` interval so signals detach cleanly.
    pub fn next_event_polling(
        &mut self,
        poll: Duration,
        should_stop: impl Fn() -> bool,
    ) -> Result<Option<AttachEvent>, AttachError> {
        if let Some(ev) = self.pending.pop_front() {
            return Ok(Some(ev));
        }
        self.frames.get_ref().get_ref().set_read_timeout(Some(poll))?;
        loop {
            if self.is_detached() {
                return Ok(None);
            }
            if should_stop() {
                self.detached.store(true, Ordering::SeqCst);
                let _ = self.frames.get_ref().get_ref().shutdown(Shutdown::Both);
                return Ok(None);
            }
            match self.frames.next_frame() {
                Ok(Some(frame)) => return Ok(Some(AttachEvent::Live { stream: frame.stream, data: frame.payload })),
                Ok(None) => return Ok(None),
                Err(AttachError::Io(e)) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                Err(_) if self.is_detached() => return Ok(None),
                Err(err) => return Err(err),
            }
        }
    }

    /// Reports whether the session ended because of an explicit local detach.
    pub fn is_detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    /// Classifies the end of the reader stream once `next_event*` returns `Ok(None)`.
    pub fn end(&self) -> AttachEnd {
        if self.is_detached() { AttachEnd::Detached } else { AttachEnd::StreamEof }
    }
}

fn build_catch_up_events(
    client: &DockerClient,
    container_id: &str,
    status: &str,
    opts: &AttachOptions,
) -> VecDeque<AttachEvent> {
    let mut pending = VecDeque::new();
    if opts.fetch_retained {
        match client.container_logs(container_id, opts.since.as_deref()) {
            Ok(frames) => {
                for frame in frames {
                    pending.push_back(AttachEvent::Retained { stream: frame.stream, data: frame.payload });
                }
                pending.push_back(AttachEvent::Gap {
                    reason: GapReason::RetainedCatchUp,
                    detail: "retained logs fetched after opening live attach; output may overlap live frames or be \
                             truncated by the container log driver, and no input was replayed"
                        .into(),
                });
            }
            Err(err) => {
                pending.push_back(AttachEvent::Gap {
                    reason: GapReason::RetainedUnavailable,
                    detail: format!(
                        "retained logs unavailable ({err}); live attach continues without catch-up or input replay"
                    ),
                });
            }
        }
    } else if status != "created" {
        pending.push_back(AttachEvent::Gap {
            reason: GapReason::LiveOnly,
            detail: "live-only attach; output emitted while disconnected is not delivered by /attach and no input was \
                     replayed"
                .into(),
        });
    }
    pending
}
