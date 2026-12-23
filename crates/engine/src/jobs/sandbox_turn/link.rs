// One attached session with a process in the VM: its frames read on a thread, its input written here. A session
// ends at any time; what it carried is asked for again by the last chunk's number.

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::api::{Api, Trouble};
use crate::web::frames::{self, Message, MessageReader};
use crate::{clock, encoding, random};

const MAX_FRAME: usize = 24 * 1024 * 1024;
const PING: Duration = Duration::from_secs(20);
const WRITE: Duration = Duration::from_secs(30);
const SILENT: Duration = Duration::from_secs(60);

/// What the process or Docker said.
#[derive(Debug)]
pub enum Said {
    Chunk {
        stdout: bool,
        bytes: Vec<u8>,
        sequence: u64,
    },
    Exited(i32),
    /// Docker no longer has the output asked for; from which chunk on it does, when it said so.
    Behind(Option<u64>),
    /// The session is over, the process maybe not.
    Dropped(String),
    Nothing,
}

pub struct Link {
    stream: UnixStream,
    messages: Receiver<Result<Message, String>>,
    heard: Instant,
    pinged: Instant,
    from: u64,
}

fn mask() -> io::Result<[u8; 4]> {
    random::bytes_exact::<4>()
}

impl Link {
    /// Attaches to `process`, its output wanted after chunk `from`.
    pub fn open(api: &Api, process: &str, from: u64) -> Result<Self, Trouble> {
        let lost = |e: io::Error| Trouble::Uncertain(format!("the session with Docker didn't start: {e}"));
        let key = encoding::base64(&random::bytes_exact::<16>().map_err(lost)?);
        let up = api.interact(process, &key)?;
        up.stream.set_read_timeout(None).map_err(lost)?;
        up.stream.set_write_timeout(Some(WRITE)).map_err(lost)?;
        let reader = up.stream.try_clone().map_err(lost)?;
        let (tell, messages) = channel();
        std::thread::spawn(move || {
            let mut from = io::Cursor::new(up.trailing).chain(reader);
            let mut read = MessageReader::of_server(MAX_FRAME);
            loop {
                let next = match read.read(&mut from) {
                    Ok(Some(m)) => Ok(m),
                    Ok(None) => Err("Docker closed the session".to_owned()),
                    Err(e) => Err(format!("the session with Docker broke: {e:?}")),
                };
                let over = next.is_err();
                if tell.send(next).is_err() || over {
                    return;
                }
            }
        });
        let now = clock::instant();
        let mut link = Self { stream: up.stream, messages, heard: now, pinged: now, from };
        let mut attach = json!({"process_id": process});
        if from > 0 {
            attach["resume_from"] = json!(from.to_string());
        }
        link.send(&json!({"attach": attach})).map_err(lost)?;
        Ok(link)
    }

    fn send(&mut self, frame: &Value) -> io::Result<()> {
        frames::write_masked_text(&mut self.stream, &frame.to_string(), mask()?)
    }

    /// One whole line of input in one frame, so a session that breaks never leaves half of it.
    pub fn line(&mut self, line: &str) -> io::Result<()> {
        self.send(&json!({"stdin": encoding::base64(format!("{line}\n").as_bytes())}))
    }

    pub fn close_input(&mut self) -> io::Result<()> {
        self.send(&json!({"close_stdin": true}))
    }

    /// Waits up to `wait` for the next thing said.
    pub fn next(&mut self, wait: Duration) -> Said {
        if clock::elapsed(self.heard) > SILENT {
            return Said::Dropped("Docker said nothing for a minute".into());
        }
        if clock::elapsed(self.pinged) > PING {
            self.pinged = clock::instant();
            if let Err(e) = mask().and_then(|m| frames::write_masked_ping(&mut self.stream, m)) {
                return Said::Dropped(format!("the session with Docker broke: {e}"));
            }
        }
        let message = match self.messages.recv_timeout(wait) {
            Ok(Ok(m)) => m,
            Ok(Err(words)) => return Said::Dropped(words),
            Err(RecvTimeoutError::Timeout) => return Said::Nothing,
            Err(RecvTimeoutError::Disconnected) => return Said::Dropped("the session with Docker ended".into()),
        };
        self.heard = clock::instant();
        match message {
            Message::Text(text) => self.frame(&text),
            Message::Ping(data) => {
                let _ = mask().and_then(|m| frames::write_masked_pong(&mut self.stream, &data, m));
                Said::Nothing
            }
            Message::Pong(_) => Said::Nothing,
            Message::Close => Said::Dropped("Docker closed the session".into()),
        }
    }

    fn frame(&self, text: &str) -> Said {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return Said::Dropped("Docker sent a frame that isn't JSON".into());
        };
        let oldest = v["retention"]["oldest_available_cursor"].as_str().and_then(|n| n.parse::<u64>().ok());
        if let Some(chunk) = v.get("chunk") {
            chunk_of(chunk).unwrap_or_else(|| Said::Dropped("Docker sent a chunk Mork can't read".into()))
        } else if let Some(code) = v["exited"]["exit_code"].as_i64() {
            Said::Exited(i32::try_from(code).unwrap_or(1))
        } else if oldest.is_some_and(|o| o > self.from) || v["code"] == "failed_precondition" {
            Said::Behind(oldest)
        } else if let Some(code) = v["code"].as_str() {
            Said::Dropped(format!("Docker ended the session: {code} {}", v["message"].as_str().unwrap_or_default()))
        } else {
            Said::Nothing
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// An output chunk, from a session's frame or a page of output.
pub fn chunk_of(v: &Value) -> Option<Said> {
    let bytes = encoding::unbase64(v["data"].as_str()?)?;
    let sequence = v["stream_sequence"].as_str()?.parse().ok()?;
    Some(Said::Chunk { stdout: v["stream"] == "stdout", bytes, sequence })
}
