//! The two sockets (1.6): `mork.sock`, the operator's, and `run/agent.sock`, the agents'. Until the
//! engine is ready, every request is answered `recovering` here, without reaching it.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};

use mork_types::protocol::{Answer, ComposerRequest, ErrorBody, ErrorCode, Frame, Hello, HelloLine, MAX_LINE, Request};
use mork_types::state::Sender;

use crate::access::Access;
use crate::lock::Lock;

/// Which socket a connection came in on: the sender's identity (1.5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Operator,
    Agent,
}

// The lines a connection may have waiting to be written; a client that lets more pile up
// isn't reading, and is dropped (1.1.3).
const QUEUE: usize = 256;

#[derive(Debug)]
struct Outgoing {
    line: String,
    written: Option<mpsc::Sender<()>>,
}

/// One open connection. Its lines are written by a thread of its own, so the engine never
/// waits on a client.
#[derive(Debug)]
pub struct Conn {
    pub id: u64,
    pub origin: Origin,
    pub peer: Option<mork_sys::PeerCred>,
    queue: Lock<Option<SyncSender<Outgoing>>>,
    stream: UnixStream,
    open: AtomicBool,
    // Lines queued and lines written, counted from its `hello`: an orchestrator's hook reads what it was
    // written (fac-119).
    queued: AtomicU64,
    written: AtomicU64,
}

impl Conn {
    /// A connection inside the engine for a container's relayed command, and the end its answer is read from.
    pub(crate) fn pair(shared: &Shared) -> io::Result<(Arc<Self>, UnixStream)> {
        let (theirs, ours) = UnixStream::pair()?;
        let id = shared.next_conn.fetch_add(1, Ordering::SeqCst);
        Ok((Self::new(id, Origin::Agent, None, theirs)?, ours))
    }

    fn new(id: u64, origin: Origin, peer: Option<mork_sys::PeerCred>, stream: UnixStream) -> io::Result<Arc<Self>> {
        let (tx, rx) = mpsc::sync_channel::<Outgoing>(QUEUE);
        let writer = stream.try_clone()?;
        let conn = Arc::new(Self {
            id,
            origin,
            peer,
            queue: Lock::new(Some(tx)),
            stream,
            open: AtomicBool::new(true),
            queued: AtomicU64::new(0),
            written: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&conn);
        std::thread::spawn(move || {
            let mut w = writer;
            for Outgoing { line, written } in rx {
                let wrote = w.write_all(line.as_bytes()).and_then(|()| w.write_all(b"\n")).and_then(|()| w.flush());
                let conn = weak.upgrade();
                if wrote.is_err() {
                    if let Some(c) = conn {
                        c.close();
                    }
                    break;
                }
                if let Some(c) = conn {
                    c.written.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(written) = written {
                    let _ = written.send(());
                }
            }
            // Its queue ended (`finish`): what was queued is written, and the client reads its end.
            let _ = w.shutdown(std::net::Shutdown::Write);
        });
        Ok(conn)
    }

    /// Queues one line, and says whether it was: a client whose queue is full is dropped.
    pub fn send_line(&self, line: &str) -> bool {
        self.enqueue(Outgoing { line: line.to_owned(), written: None })
    }

    fn enqueue(&self, outgoing: Outgoing) -> bool {
        let mut q = self.queue.lock();
        let full = match q.as_ref().map(|tx| tx.try_send(outgoing)) {
            Some(Ok(())) => false,
            Some(Err(TrySendError::Full(_) | TrySendError::Disconnected(_))) | None => true,
        };
        if full {
            *q = None;
            drop(q);
            self.close();
            return false;
        }
        self.queued.fetch_add(1, Ordering::SeqCst);
        true
    }

    /// How many lines were queued, and how many of them written.
    pub fn counts(&self) -> (u64, u64) {
        (self.queued.load(Ordering::SeqCst), self.written.load(Ordering::SeqCst))
    }

    /// Ends its queue: the lines already queued are written, then its writing side is closed.
    pub fn finish(&self) {
        *self.queue.lock() = None;
    }

    // Its reader ends, and its leases with it.
    fn close(&self) {
        self.open.store(false, Ordering::SeqCst);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    pub fn answer(&self, id: u64, result: Result<serde_json::Value, ErrorBody>) {
        if let Ok(line) = answer_line(id, result) {
            self.enqueue(Outgoing { line, written: None });
        }
    }

    /// Sends the final answer. The receiver gets `()` after the complete write or disconnects on failure.
    pub fn answer_and_finish(&self, id: u64, ok: serde_json::Value) -> mpsc::Receiver<()> {
        let (written, outcome) = mpsc::channel();
        if let Ok(line) = answer_line(id, Ok(ok)) {
            self.enqueue(Outgoing { line, written: Some(written) });
        }
        self.finish();
        outcome
    }

    /// Whether a member of the operator group is behind it: another user, who shares no private file with the engine.
    pub fn is_anothers(&self) -> bool {
        self.origin == Origin::Operator && self.peer.is_some_and(|p| p.uid != mork_sys::effective_uid())
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }
}

fn answer_line(id: u64, result: Result<serde_json::Value, ErrorBody>) -> serde_json::Result<String> {
    serde_json::to_string(&Frame::Answer(match result {
        Ok(ok) => Answer::Ok { id, ok },
        Err(err) => Answer::Err { id, err },
    }))
}

/// What the readers send the engine.
#[derive(Debug)]
pub enum Incoming {
    /// A request, with its sender: `None` for a peer of `agent.sock` in no running job; and an
    /// agent's job, whose wall it came from.
    Request {
        conn: Arc<Conn>,
        req: Request,
        sender: Option<Sender>,
        job: Option<mork_types::JobId>,
    },
    /// A line typed in the web composer, which the engine reads as a command or answers itself.
    Composer {
        conn: Arc<Conn>,
        req: ComposerRequest,
        sender: Option<Sender>,
        job: Option<mork_types::JobId>,
    },
    /// A command from a container through its Mini-Mork.
    Relayed {
        conn: Arc<Conn>,
        req: Request,
        by: crate::relay::Relayed,
    },
    /// A line refused before any command was read from it.
    Unread {
        conn: u64,
    },
    Closed {
        conn: u64,
    },
}

/// What every connection's `hello` and the readers share with the engine.
#[derive(Debug)]
pub struct Shared {
    pub build: String,
    pub dirty: bool,
    pub home: String,
    // Where the operator group reaches the engine, when it may.
    access: Option<Access>,
    /// The open state's version, or none while it is being opened (1.6.3).
    pub(crate) state_version: Lock<Option<u32>>,
    /// Commands reach the engine only once recovery has ended (2.7.2).
    pub ready: AtomicBool,
    /// The home's `jobs/`, where a peer of `agent.sock` is looked up (1.5.4).
    pub jobs_dir: std::path::PathBuf,
    next_conn: AtomicU64,
}

impl Shared {
    pub fn new(build: String, dirty: bool, home: String, access: Option<Access>) -> Arc<Self> {
        let jobs_dir = std::path::PathBuf::from(&home).join("jobs");
        Arc::new(Self {
            build,
            dirty,
            home,
            access,
            jobs_dir,
            state_version: Lock::new(None),
            ready: AtomicBool::new(false),
            next_conn: AtomicU64::new(1),
        })
    }

    /// Whether this engine serves an operator access folder.
    pub(crate) fn has_access(&self) -> bool {
        self.access.is_some()
    }

    // A client finds the running build beneath the home its hello names: the operator group can't enter the
    // private one, and a wall doesn't show the access folder.
    fn home_of(&self, origin: Origin) -> String {
        match &self.access {
            Some(access) if origin == Origin::Operator => access.home().root().display().to_string(),
            _ => self.home.clone(),
        }
    }

    fn hello(&self, origin: Origin) -> String {
        let state_version = *self.state_version.lock();
        let h = HelloLine {
            hello: Hello {
                build: self.build.clone(),
                dirty: self.dirty,
                protocol: mork_types::protocol::PROTOCOL,
                state_version,
                home: self.home_of(origin),
            },
        };
        serde_json::to_string(&Frame::Hello(h)).unwrap_or_default()
    }
}

/// Binds a socket at `path`, its owner's alone or `group`'s too from the moment it appears there, replacing a stale
/// one (the app lock is held). It is first bound in a `.b` folder beside `path`, removed again however it ends.
pub fn bind(path: &Path, group: Option<u32>) -> io::Result<UnixListener> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = path.with_file_name(".b");
    remove_stale(&dir)?;
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let bound = bind_in(&dir, path, group);
    let _ = std::fs::remove_dir_all(&dir);
    bound
}

// Bound where only the owner can reach it and given its group and mode before it is moved into place whole:
// another user never catches it at `path` with the umask's mode.
fn bind_in(dir: &Path, path: &Path, group: Option<u32>) -> io::Result<UnixListener> {
    use std::os::unix::fs::MetadataExt;
    let at = dir.join("s");
    let listener = UnixListener::bind(&at)?;
    // A setgid folder has given the socket its group already, which the owner need not belong to.
    if let Some(gid) = group.filter(|gid| std::fs::metadata(&at).is_ok_and(|m| m.gid() != *gid)) {
        std::os::unix::fs::chown(&at, None, Some(gid)).map_err(|e| {
            io::Error::new(e.kind(), format!("its group can't be set to {gid} ({e}); make its folder setgid"))
        })?;
    }
    mork_sys::chmod(&at, if group.is_some() { 0o660 } else { 0o600 })?;
    std::fs::rename(&at, path)?;
    Ok(listener)
}

// A crash can leave the folder, or anything else by its name; a link is removed itself, never followed.
fn remove_stale(dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(dir),
        Ok(_) => std::fs::remove_file(dir),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether a peer of `mork.sock` may speak there: one the kernel says runs as the app's own user, or belongs to
/// the operator `group` when there is one, by its primary group or its other `groups`.
pub fn operator_peer_allowed(
    peer: Option<mork_sys::PeerCred>,
    groups: &[u32],
    owner_uid: u32,
    group: Option<u32>,
) -> bool {
    peer.is_some_and(|c| c.uid == owner_uid || group.is_some_and(|gid| c.gid == gid || groups.contains(&gid)))
}

/// Accepts connections on a thread of its own.
pub fn serve(listener: UnixListener, origin: Origin, shared: Arc<Shared>, tx: mpsc::Sender<Incoming>) {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let shared = Arc::clone(&shared);
            let tx = tx.clone();
            std::thread::spawn(move || connection(stream, origin, &shared, &tx));
        }
    });
}

fn connection(stream: UnixStream, origin: Origin, shared: &Shared, tx: &mpsc::Sender<Incoming>) {
    let peer = mork_sys::peer_cred(&stream).ok();
    // A connection from outside the operator group, or one whose user is unknown, is closed before its hello.
    if origin == Origin::Operator {
        let groups = mork_sys::peer_groups(&stream).unwrap_or_default();
        let group = shared.access.as_ref().map(Access::gid);
        if !operator_peer_allowed(peer, &groups, mork_sys::effective_uid(), group) {
            return;
        }
    }
    let Ok(reader) = stream.try_clone() else { return };
    let Ok(conn) = Conn::new(shared.next_conn.fetch_add(1, Ordering::SeqCst), origin, peer, stream) else { return };
    conn.send_line(&shared.hello(origin));
    let mut reader = BufReader::new(reader);
    let mut sender: Option<Option<(Sender, Option<mork_types::JobId>)>> = None;
    loop {
        match read_line(&mut reader) {
            Ok(None) => break,
            Ok(Some(Line::TooLarge)) => unread(&conn, tx, 0, ErrorCode::TooLarge, "the line is over 1 MiB"),
            Ok(Some(Line::NotUtf8)) => unread(&conn, tx, 0, ErrorCode::Invalid, "the line isn't UTF-8"),
            Ok(Some(Line::Text(text))) => handle_line(&conn, shared, tx, &text, &mut sender),
            Err(_) => break,
        }
    }
    conn.open.store(false, Ordering::SeqCst);
    let _ = tx.send(Incoming::Closed { conn: conn.id });
}

// The engine hears of it first: the line may have been a piece of what the connection was sending.
fn unread(conn: &Conn, tx: &mpsc::Sender<Incoming>, id: u64, code: ErrorCode, why: &str) {
    let _ = tx.send(Incoming::Unread { conn: conn.id });
    conn.answer(id, Err(ErrorBody::new(code, why)));
}

fn handle_line(
    conn: &Arc<Conn>,
    shared: &Shared,
    tx: &mpsc::Sender<Incoming>,
    text: &str,
    sender: &mut Option<Option<(Sender, Option<mork_types::JobId>)>>,
) {
    let asked = match asked(text, conn.origin) {
        Ok(a) => a,
        Err(e) => {
            let id =
                serde_json::from_str::<serde_json::Value>(text).ok().and_then(|v| v.get("id")?.as_u64()).unwrap_or(0);
            return unread(conn, tx, id, ErrorCode::Invalid, &format!("request: {e}"));
        }
    };
    if !shared.ready.load(Ordering::SeqCst) {
        let (Asked::Command(Request { id, .. }) | Asked::Composer(ComposerRequest { id, .. })) = asked;
        conn.answer(id, Err(ErrorBody::new(ErrorCode::Recovering, "Mork is recovering")));
        return;
    }
    let who = sender.get_or_insert_with(|| identify(conn, &shared.jobs_dir)).clone();
    let (sender, job) = who.map_or((None, None), |(s, j)| (Some(s), j));
    let conn = Arc::clone(conn);
    let _ = tx.send(match asked {
        Asked::Command(req) => Incoming::Request { conn, req, sender, job },
        Asked::Composer(req) => Incoming::Composer { conn, req, sender, job },
    });
}

enum Asked {
    Command(Request),
    Composer(ComposerRequest),
}

// The web bridge comes in on the operator's socket: only there is a composer's line read.
fn asked(text: &str, origin: Origin) -> serde_json::Result<Asked> {
    serde_json::from_str(text).map(Asked::Command).or_else(|e| match origin {
        Origin::Operator => serde_json::from_str(text).map(Asked::Composer).map_err(|_| e),
        Origin::Agent => Err(e),
    })
}

// The sender, known once per connection: the socket says the operator unless the peer runs in an
// unwalled job, or the wall says which agent (looked up here, never on the engine's thread).
fn identify(conn: &Conn, jobs_dir: &Path) -> Option<(Sender, Option<mork_types::JobId>)> {
    let pid = conn.peer?.pid;
    match conn.origin {
        Origin::Operator => Some(
            crate::jobs::identity::of_unwalled_peer(jobs_dir, pid)
                .map_or((Sender::Operator, None), |(agent, job)| (Sender::Agent(agent), Some(job))),
        ),
        Origin::Agent => {
            crate::jobs::identity::of_peer(jobs_dir, pid).map(|(agent, job)| (Sender::Agent(agent), Some(job)))
        }
    }
}

enum Line {
    Text(String),
    TooLarge,
    NotUtf8,
}

fn read_line<R: BufRead>(r: &mut R) -> io::Result<Option<Line>> {
    let mut buf = Vec::new();
    let n = io::Read::take(&mut *r, MAX_LINE as u64 + 1).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() != Some(&b'\n') && buf.len() > MAX_LINE {
        // The rest of the line is skipped through the reader's own buffer, never kept.
        loop {
            let chunk = r.fill_buf()?;
            if chunk.is_empty() {
                return Ok(Some(Line::TooLarge));
            }
            match chunk.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    r.consume(i + 1);
                    return Ok(Some(Line::TooLarge));
                }
                None => {
                    let n = chunk.len();
                    r.consume(n);
                }
            }
        }
    }
    match String::from_utf8(buf) {
        Ok(text) => Ok(Some(Line::Text(text.trim_end_matches(['\n', '\r']).to_owned()))),
        Err(_) => Ok(Some(Line::NotUtf8)),
    }
}
