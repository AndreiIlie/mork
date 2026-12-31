//! The host's end of a relay: a command typed in a container runs as its seat.

use std::io::{self, BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use mork_core::ctl::{Asked, Typed};
use mork_types::mini::Ask;
use mork_types::protocol::{self, ErrorBody, ErrorCode};
use mork_types::relay::{File, Request, Said};
use serde_json::{Value, json};

use crate::jobs::mini::Asking;
use crate::sockets::{Conn, Incoming, Shared};

const BEAT: Duration = Duration::from_secs(10);

/// Whose request it is, and what a repeat of it is known by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relayed {
    pub from: String,
    /// The ID every try of the request shares.
    pub request: String,
    /// The SHA-256 of its body.
    pub hash: String,
}

impl Relayed {
    /// What its outcome is saved under.
    pub fn key(&self) -> String {
        format!("{}/{}", self.from, self.request)
    }
}

/// The way to the engine for a relay's commands.
#[derive(Debug, Clone)]
pub struct Way {
    pub shared: Arc<Shared>,
    pub tx: mpsc::Sender<Incoming>,
}

/// Whether `id` can be a request's: a relay sends a random one.
pub(crate) fn is_request_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn wrong(line: impl std::fmt::Display) -> Said {
    Said::Done { out: String::new(), err: format!("{line}\n"), code: 2 }
}

fn refusal(e: &ErrorBody) -> Said {
    Said::Done { out: format!("{}\n", json!({"err": e})), err: String::new(), code: 1 }
}

// A container's caller, on the other side of its Mini-Mork.
struct Far {
    n: u64,
    asking: Asking,
    answered: bool,
}

impl Far {
    fn say(&mut self, said: Said) -> io::Result<()> {
        self.answered |= !matches!(said, Said::Waiting(_));
        if self.asking.ask(Ask::Answer { n: self.n, said }) { Ok(()) } else { Err(io::ErrorKind::BrokenPipe.into()) }
    }

    fn beat(&mut self) -> io::Result<()> {
        if self.asking.is_open() { Ok(()) } else { Err(io::ErrorKind::BrokenPipe.into()) }
    }
}

/// Runs a container's request, its `n`th, and tells its Mini-Mork the answer: always one that ends it.
pub fn contained(n: u64, request: &Request, by: Relayed, asking: Asking, way: &Way) {
    let mut far = Far { n, asking, answered: false };
    let ran = answer(&mut far, request, by, way);
    if !far.answered {
        let why = ran.err().map_or_else(|| "Mork gave no answer".to_owned(), |e| e.to_string());
        let _ = far.say(Said::Again(why));
    }
}

fn answer(out: &mut Far, request: &Request, by: Relayed, way: &Way) -> io::Result<()> {
    let typed = match request.words.split_first() {
        Some((first, rest)) if first == "ctl" => mork_core::ctl::read(rest),
        Some((first, rest)) if first == "manual" => mork_core::ctl::manual(rest),
        _ => Typed::Wrong("in a container, mork takes `mork ctl <command>` and `mork manual <name>`".into()),
    };
    let asked = match typed {
        Typed::Print(text) => return out.say(Said::Done { out: text, err: String::new(), code: 0 }),
        Typed::Wrong(line) => return out.say(wrong(line)),
        Typed::Send(asked) => *asked,
    };
    let sent_as = asked.sent_as.clone();
    let cmd = match command(asked, request) {
        Ok(cmd) => cmd,
        Err(line) => return out.say(wrong(line)),
    };
    // What the operator's socket takes at most.
    if cmd.to_string().len() > protocol::MAX_LINE {
        return out.say(refusal(&ErrorBody::new(ErrorCode::TooLarge, "the command is over 1 MiB")));
    }
    if !way.shared.ready.load(Ordering::SeqCst) {
        return out.say(Said::Again("Mork is recovering".into()));
    }
    let (conn, ours) = Conn::pair(&way.shared)?;
    let id = conn.id;
    let sent = way.tx.send(Incoming::Relayed { conn, req: protocol::Request { id: 1, cmd, sent_as }, by });
    let passed = if sent.is_ok() { pass(out, ours) } else { Ok(()) };
    let _ = way.tx.send(Incoming::Closed { conn: id });
    passed
}

fn command(asked: Asked, request: &Request) -> Result<Value, String> {
    let Some(file) = asked.file else { return Ok(asked.cmd) };
    match request.files.get(file.path()) {
        Some(File::Text(text)) => {
            let text = text.clone();
            file.filled(&text, asked.sent_as.as_deref())
        }
        Some(File::Unread(why)) => Err(file.unread(why)),
        None => Err(file.unread("the container's relay didn't send it".to_owned())),
    }
}

// The engine's lines, as its sockets write them, until the command's answer. One that ends without it, the engine
// gone, leaves the relay to ask again.
fn pass(out: &mut Far, ours: UnixStream) -> io::Result<()> {
    ours.set_read_timeout(Some(BEAT))?;
    let mut reader = BufReader::new(ours);
    let mut line = Vec::new();
    loop {
        match reader.read_until(b'\n', &mut line) {
            Ok(_) if line.last() != Some(&b'\n') => return Ok(()),
            Ok(_) => {
                let v: Value = serde_json::from_slice(&line).unwrap_or_default();
                line.clear();
                if let Some(why) = v.pointer("/waiting/why").and_then(Value::as_str) {
                    out.say(Said::Waiting(why.to_owned()))?;
                } else if v["id"] == 1 {
                    return out.say(said(&v));
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => out.beat()?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn said(v: &Value) -> Said {
    if let Some(ok) = v.get("ok") {
        return Said::Done { out: format!("{ok}\n"), err: String::new(), code: 0 };
    }
    let words = v.pointer("/err/message").and_then(Value::as_str).unwrap_or_default();
    if v["err"]["code"] == "recovering" || v["err"]["code"] == "reloading" {
        return Said::Again(words.to_owned());
    }
    Said::Done { out: format!("{}\n", json!({"err": v["err"]})), err: String::new(), code: 1 }
}
