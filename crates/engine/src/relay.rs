//! The host's end of a relay: a command typed in a sandbox or a container, run by the engine as the seat there. A
//! sandbox's arrive on one loopback port, kept for it alone, its key checked first; a container's by its Mini-Mork.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use mork_core::ctl::{Asked, Typed};
use mork_types::CardId;
use mork_types::mini::Ask;
use mork_types::protocol::{self, ErrorBody, ErrorCode};
use mork_types::relay::{self, File, Line, Request, Said};
use mork_types::sandbox::{Key, Sandbox};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::jobs::mini::Asking;
use crate::sockets::{Conn, Incoming, Shared};
use crate::web::http::{self, Head};
use crate::web::key::constant_time_eq;

const BODY: Duration = Duration::from_secs(30);
// A comment this often shows each end that the other is still there.
const BEAT: Duration = Duration::from_secs(10);

/// Where a request was typed, which alone says whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Sandbox { name: String, card: CardId },
    Container { name: String },
}

impl Place {
    fn name(&self) -> &str {
        let (Self::Sandbox { name, .. } | Self::Container { name }) = self;
        name
    }

    fn noun(&self) -> &'static str {
        if matches!(self, Self::Container { .. }) { "container" } else { "sandbox" }
    }

    fn no_slot(&self) -> &'static str {
        if matches!(self, Self::Container { .. }) { mork_core::container::NO_SLOT } else { mork_core::sandbox::NO_SLOT }
    }
}

/// Whose request it is, and what a repeat of it is known by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relayed {
    pub from: Place,
    /// The ID every try of the request shares.
    pub request: String,
    /// The SHA-256 of its body.
    pub hash: String,
}

impl Relayed {
    /// What its outcome is saved under.
    pub fn key(&self) -> String {
        format!("{}/{}", self.from.name(), self.request)
    }
}

/// The way to the engine for a relay's commands.
#[derive(Debug, Clone)]
pub struct Way {
    pub shared: Arc<Shared>,
    pub tx: mpsc::Sender<Incoming>,
}

// Who typed a command, told what to print.
trait Caller {
    fn say(&mut self, said: Said) -> io::Result<()>;
    // Fails once nobody waits for the answer.
    fn beat(&mut self) -> io::Result<()>;
}

/// Whether `id` can be a request's: a relay sends a random one.
pub(crate) fn is_request_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Debug)]
struct Gate {
    from: Place,
    key: Key,
    way: Way,
}

/// The open port of one sandbox.
#[derive(Debug)]
pub struct Serving {
    pub sandbox: String,
    port: u16,
    /// Kept across a reload's exec, so no other program can take the port meanwhile.
    pub fd: RawFd,
    stop: Arc<AtomicBool>,
}

impl Serving {
    /// Answers `s`'s relay on its port: on `kept`, a reload's still open listener, when it is that port's.
    pub fn open(
        s: &Sandbox,
        kept: Option<TcpListener>,
        shared: Arc<Shared>,
        tx: mpsc::Sender<Incoming>,
    ) -> io::Result<Self> {
        let vm = s.vm.as_ref().ok_or_else(|| io::Error::other("the sandbox has no key yet"))?;
        let kept = kept.filter(|l| l.local_addr().is_ok_and(|a| a.port() == s.port));
        let listener = kept.map_or_else(|| TcpListener::bind((Ipv4Addr::LOCALHOST, s.port)), Ok)?;
        let from = Place::Sandbox { name: vm.name.clone(), card: s.card.clone() };
        let gate = Gate { from, key: vm.key.clone(), way: Way { shared, tx } };
        let stop = Arc::new(AtomicBool::new(false));
        let serving =
            Self { sandbox: vm.name.clone(), port: s.port, fd: listener.as_raw_fd(), stop: Arc::clone(&stop) };
        let gate = Arc::new(gate);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let (Ok(stream), gate) = (stream, Arc::clone(&gate)) else { continue };
                std::thread::spawn(move || {
                    let _ = handle(stream, &gate);
                });
            }
        });
        Ok(serving)
    }

    /// Closes the port: its key opens nothing any more.
    pub fn close(self) {
        self.stop.store(true, Ordering::SeqCst);
        // The accept it waits in returns only for a connection.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}

fn handle(mut stream: TcpStream, gate: &Gate) -> io::Result<()> {
    stream.set_write_timeout(Some(BODY))?;
    let Some((head, extra)) = http::read_head(&mut stream)? else { return Ok(()) };
    // Read whole before any answer: closing with unread bytes could reset the connection before it arrives.
    let body = read_body(&head, &mut stream, extra)?;
    let id = head.header(relay::REQUEST_HEADER).unwrap_or_default().to_owned();
    if !is_request_id(&id) {
        return http::write_status(&mut stream, 400, "Bad Request");
    }
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")?;
    let mut out = Out { stream, id };
    match admitted(&head, &body, gate) {
        Ok(request) => {
            let hash = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
            let by = Relayed { from: gate.from.clone(), request: out.id.clone(), hash };
            answer(&mut out, &request, by, &gate.way)?;
        }
        Err(e) => out.say(refusal(&e))?,
    }
    out.stream.shutdown(Shutdown::Write)
}

fn read_body(head: &Head, stream: &mut TcpStream, mut bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    let length = head.header("content-length").and_then(|l| l.parse::<usize>().ok()).unwrap_or(0);
    if length > relay::MAX_BODY || bytes.len() > length {
        http::write_status(stream, 413, "Content Too Large")?;
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    stream.set_read_timeout(Some(BODY))?;
    let at = bytes.len();
    bytes.resize(length, 0);
    stream.read_exact(&mut bytes[at..])?;
    Ok(bytes)
}

fn admitted(head: &Head, body: &[u8], gate: &Gate) -> Result<Request, ErrorBody> {
    let refused = |words: String| ErrorBody::new(ErrorCode::Refused, words);
    let key = head.header(relay::KEY_HEADER).unwrap_or_default();
    if !constant_time_eq(key.as_bytes(), gate.key.0.as_bytes()) {
        return Err(refused("this port answers one sandbox alone, and the request lacks its key".into()));
    }
    let spoken = head.header(relay::PROTOCOL_HEADER).and_then(|p| p.parse::<u32>().ok());
    if !spoken.is_some_and(|p| relay::PROTOCOLS.contains(&p)) {
        return Err(refused(format!("this build of Mork takes relay protocols {:?} alone", relay::PROTOCOLS)));
    }
    serde_json::from_slice(body).map_err(|e| ErrorBody::new(ErrorCode::Invalid, format!("relay request: {e}")))
}

struct Out {
    stream: TcpStream,
    id: String,
}

impl Caller for Out {
    fn say(&mut self, said: Said) -> io::Result<()> {
        let line = serde_json::to_string(&Line { id: self.id.clone(), said })?;
        self.stream.write_all(format!("{}{line}\n\n", relay::EVENT).as_bytes())?;
        self.stream.flush()
    }

    fn beat(&mut self) -> io::Result<()> {
        self.stream.write_all(b":\n\n")?;
        self.stream.flush()
    }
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

impl Caller for Far {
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

fn answer(out: &mut impl Caller, request: &Request, by: Relayed, way: &Way) -> io::Result<()> {
    let typed = match request.words.split_first() {
        Some((first, rest)) if first == "ctl" => mork_core::ctl::read(rest),
        Some((first, rest)) if first == "manual" => mork_core::ctl::manual(rest),
        Some((first, _)) if first == "test" => Typed::Wrong(format!("mork test: {}", by.from.no_slot())),
        _ => Typed::Wrong(format!("in a {}, mork takes `mork ctl <command>` and `mork manual <name>`", by.from.noun())),
    };
    let asked = match typed {
        Typed::Print(text) => return out.say(Said::Done { out: text, err: String::new(), code: 0 }),
        Typed::Wrong(line) => return out.say(wrong(line)),
        Typed::Send(asked) => *asked,
    };
    let sent_as = asked.sent_as.clone();
    let cmd = match command(asked, request, by.from.noun()) {
        Ok(cmd) => cmd,
        Err(line) => return out.say(wrong(line)),
    };
    // What the agents' socket takes at most.
    if matches!(by.from, Place::Container { .. }) && cmd.to_string().len() > protocol::MAX_LINE {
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

fn command(asked: Asked, request: &Request, noun: &str) -> Result<Value, String> {
    let Some(file) = asked.file else { return Ok(asked.cmd) };
    match request.files.get(file.path()) {
        Some(File::Text(text)) => {
            let text = text.clone();
            file.filled(&text, asked.sent_as.as_deref())
        }
        Some(File::Unread(why)) => Err(file.unread(why)),
        None => Err(file.unread(format!("the {noun}'s relay didn't send it"))),
    }
}

// The engine's lines, as its sockets write them, until the command's answer. One that ends without it, the engine
// gone, leaves the relay to ask again.
fn pass(out: &mut impl Caller, ours: UnixStream) -> io::Result<()> {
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
