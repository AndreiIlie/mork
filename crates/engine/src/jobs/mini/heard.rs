// What a link says, as the host reads it.

use std::sync::mpsc::{Receiver, channel};

use super::record::{CHUNK, Told};
use crate::jobs::docker_attach::frame::{FrameReader, PrefixedReader, StreamKind};
use crate::jobs::docker_attach::http::Upgraded;

// The longest line a link writes: one chunk in base64, with room for its words.
const LINE: usize = CHUNK * 2;

// Words from the container, where the seat's own processes can write them too.
pub(super) fn brief(words: &str) -> String {
    words.chars().filter(|c| !c.is_control() || *c == '\n').take(400).collect()
}

// Reads a link's words on a thread of its own, until the link ends or says what no link does.
pub(super) fn heard(up: Upgraded) -> Receiver<Result<Told, String>> {
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let mut frames = FrameReader::new(PrefixedReader::new(up.trailing, up.stream));
        let (mut line, mut words) = (Vec::new(), String::new());
        let why = loop {
            let frame = match frames.next_frame() {
                Ok(Some(f)) => f,
                Ok(None) => break format!("the link to the turn ended: {}", words.trim()),
                Err(e) => break format!("the link to the turn broke: {e}"),
            };
            if frame.stream == StreamKind::Stderr {
                words = brief(&String::from_utf8_lossy(&frame.payload));
                continue;
            }
            line.extend_from_slice(&frame.payload);
            while let Some(end) = line.iter().position(|b| *b == b'\n') {
                let one: Vec<u8> = line.drain(..=end).collect();
                let said = serde_json::from_slice(&one).map_err(|e| format!("the link's words can't be read: {e}"));
                let over = said.is_err();
                if tell.send(said).is_err() || over {
                    return;
                }
            }
            if line.len() > LINE {
                break "the link sent a line that is too long".to_owned();
            }
        };
        let _ = tell.send(Err(why));
    });
    told
}
