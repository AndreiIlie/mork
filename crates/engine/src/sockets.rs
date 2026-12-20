//! The two sockets (1.6): `mork.sock`, the operator's, and `run/agent.sock`, the agents'. Until the
//! engine is ready, every request is answered `recovering` here, without reaching it.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};

use mork_types::protocol::{Answer, ErrorBody, ErrorCode, Frame, Hello, HelloLine, MAX_LINE, Request};
use mork_types::state::Sender;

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
    /// The open state's version, or none while it is being opened (1.6.3).
    pub(crate) state_version: Lock<Option<u32>>,
    /// Commands reach the engine only once recovery has ended (2.7.2).
    pub ready: AtomicBool,
    /// The home's `jobs/`, where a peer of `agent.sock` is looked up (1.5.4).
    pub jobs_dir: std::path::PathBuf,
    next_conn: AtomicU64,
}

impl Shared {
    pub fn new(build: String, dirty: bool, home: String) -> Arc<Self> {
        let jobs_dir = std::path::PathBuf::from(&home).join("jobs");
        Arc::new(Self {
            build,
            dirty,
            home,
            jobs_dir,
            state_version: Lock::new(None),
            ready: AtomicBool::new(false),
            next_conn: AtomicU64::new(1),
        })
    }

    fn hello(&self) -> String {
        let state_version = *self.state_version.lock();
        let h = HelloLine {
            hello: Hello {
                build: self.build.clone(),
                dirty: self.dirty,
                protocol: mork_types::protocol::PROTOCOL,
                state_version,
                home: self.home.clone(),
            },
        };
        serde_json::to_string(&Frame::Hello(h)).unwrap_or_default()
    }
}

/// Binds a socket at `path`, mode 0600 from the moment it appears there, replacing a stale one (the
/// app lock is held). It is first bound in a `.b` folder beside `path`, removed again however it ends.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = path.with_file_name(".b");
    remove_stale(&dir)?;
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let bound = bind_in(&dir, path);
    let _ = std::fs::remove_dir_all(&dir);
    bound
}

// Bound where only the owner can reach it and made 0600 before it is moved into place whole: another
// user never catches it at `path` with the umask's mode.
fn bind_in(dir: &Path, path: &Path) -> io::Result<UnixListener> {
    let at = dir.join("s");
    let listener = UnixListener::bind(&at)?;
    mork_sys::chmod(&at, 0o600)?;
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

/// Whether a peer of `mork.sock` may speak there: only one the kernel says runs as the app's own user.
pub fn operator_peer_allowed(peer: Option<mork_sys::PeerCred>, owner_uid: u32) -> bool {
    peer.is_some_and(|c| c.uid == owner_uid)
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
    // Another user's connection, or one whose user is unknown, is closed before its hello.
    if origin == Origin::Operator && !operator_peer_allowed(peer, mork_sys::effective_uid()) {
        return;
    }
    let Ok(reader) = stream.try_clone() else { return };
    let Ok(conn) = Conn::new(shared.next_conn.fetch_add(1, Ordering::SeqCst), origin, peer, stream) else { return };
    conn.send_line(&shared.hello());
    let mut reader = BufReader::new(reader);
    let mut sender: Option<Option<(Sender, Option<mork_types::JobId>)>> = None;
    loop {
        match read_line(&mut reader) {
            Ok(None) => break,
            Ok(Some(Line::TooLarge)) => {
                conn.answer(0, Err(ErrorBody::new(ErrorCode::TooLarge, "the line is over 1 MiB")))
            }
            Ok(Some(Line::NotUtf8)) => conn.answer(0, Err(ErrorBody::new(ErrorCode::Invalid, "the line isn't UTF-8"))),
            Ok(Some(Line::Text(text))) => handle_line(&conn, shared, tx, &text, &mut sender),
            Err(_) => break,
        }
    }
    conn.open.store(false, Ordering::SeqCst);
    let _ = tx.send(Incoming::Closed { conn: conn.id });
}

fn handle_line(
    conn: &Arc<Conn>,
    shared: &Shared,
    tx: &mpsc::Sender<Incoming>,
    text: &str,
    sender: &mut Option<Option<(Sender, Option<mork_types::JobId>)>>,
) {
    let req: Request = match serde_json::from_str(text) {
        Ok(r) => r,
        Err(e) => {
            let id =
                serde_json::from_str::<serde_json::Value>(text).ok().and_then(|v| v.get("id")?.as_u64()).unwrap_or(0);
            conn.answer(id, Err(ErrorBody::new(ErrorCode::Invalid, format!("request: {e}"))));
            return;
        }
    };
    if !shared.ready.load(Ordering::SeqCst) {
        conn.answer(req.id, Err(ErrorBody::new(ErrorCode::Recovering, "Mork is recovering")));
        return;
    }
    let who = sender.get_or_insert_with(|| identify(conn, &shared.jobs_dir)).clone();
    let (sender, job) = who.map_or((None, None), |(s, j)| (Some(s), j));
    let _ = tx.send(Incoming::Request { conn: Arc::clone(conn), req, sender, job });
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn bind_makes_an_owner_only_socket_that_accepts_and_leaves_no_folder() {
        let dir = scratch("bind");
        let path = dir.join("mork.sock");
        let listener = bind(&path).unwrap();
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert!(meta.file_type().is_socket());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert!(std::fs::symlink_metadata(dir.join(".b")).is_err());
        let _client = UnixStream::connect(&path).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let peer = mork_sys::peer_cred(&accepted).unwrap();
        assert_eq!(peer, mork_sys::PeerCred { pid: mork_sys::getpid(), uid: mork_sys::effective_uid() });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bind_replaces_a_stale_socket_and_anything_named_like_its_folder() {
        let dir = scratch("stale");
        let path = dir.join("agent.sock");
        let kept = dir.join("kept");
        std::fs::create_dir(&kept).unwrap();
        std::fs::write(kept.join("f"), "x").unwrap();
        drop(UnixListener::bind(&path).unwrap());
        let plants: [&dyn Fn(&Path); 3] = [
            &|b| {
                std::fs::create_dir(b).unwrap();
                std::fs::write(b.join("s"), "x").unwrap();
            },
            &|b| std::fs::write(b, "x").unwrap(),
            &|b| std::os::unix::fs::symlink(&kept, b).unwrap(),
        ];
        for plant in plants {
            plant(&dir.join(".b"));
            let listener = bind(&path).unwrap();
            assert!(std::fs::symlink_metadata(dir.join(".b")).is_err());
            let _client = UnixStream::connect(&path).unwrap();
            listener.accept().unwrap();
        }
        assert_eq!(std::fs::read_to_string(kept.join("f")).unwrap(), "x");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_peer_running_as_the_owner_may_be_the_operator() {
        let peer = |uid| Some(mork_sys::PeerCred { pid: 7, uid });
        assert!(operator_peer_allowed(peer(1000), 1000));
        assert!(!operator_peer_allowed(peer(1001), 1000));
        assert!(!operator_peer_allowed(None, 1000));
    }

    fn conn_for(origin: Origin, peer: Option<mork_sys::PeerCred>) -> (Arc<Conn>, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        let conn = Conn::new(1, origin, peer, a).unwrap();
        (conn, b)
    }

    fn write_job(
        jobs_dir: &Path,
        id: &str,
        owner: &str,
        wall: mork_types::job::WallMode,
    ) -> crate::jobs::folder::JobDir {
        let dir = crate::jobs::folder::JobDir::new(jobs_dir.join(id));
        std::fs::create_dir_all(&dir.dir).unwrap();
        let spec = mork_types::job::JobSpec {
            format: mork_types::job::JOB_FORMAT,
            id: mork_types::JobId::new(id),
            kind: mork_types::job::JobKind::Turn,
            owner: mork_types::AgentKey::new(owner),
            argv: vec!["agent".into()],
            cwd: "/work/demo".into(),
            host_cwd: None,
            mounts: Vec::new(),
            env: std::collections::BTreeMap::new(),
            ports: None,
            net: None,
            wall,
            mork_bin: "/usr/bin/mork".into(),
            bwrap: "/usr/bin/bwrap".into(),
            created_ms: 1,
            launch: mork_types::job::Launch::Plain,
            live: None,
        };
        crate::files::write_json(&dir.spec_path(), &spec).unwrap();
        dir
    }

    #[test]
    fn identify_preserves_operator_fallback_unwalled_attribution_and_agent_denial() {
        let jobs = scratch("identify");
        let me = mork_sys::PeerCred { pid: mork_sys::getpid(), uid: mork_sys::effective_uid() };

        let (op_conn, _op_peer) = conn_for(Origin::Operator, Some(me));
        let (ag_conn, _ag_peer) = conn_for(Origin::Agent, Some(me));
        assert_eq!(identify(&op_conn, &jobs), Some((Sender::Operator, None)));
        assert_eq!(identify(&ag_conn, &jobs), None);

        // A stale previous-boot walled record never authenticates an agent peer or falls back to operator.
        let stale = write_job(&jobs, "job-stale", "alpha/builder", mork_types::job::WallMode::Full);
        let stale_claim = mork_types::job::Claim { pid: me.pid, start_time: 1, boot_id: "boot-previous".into() };
        crate::files::write_json(&stale.claim_path(), &stale_claim).unwrap();
        let stale_run = mork_types::job::RunInfo {
            bwrap_pid: me.pid,
            bwrap_start: 1,
            init_pid: me.pid,
            init_start: 1,
            pidns: crate::jobs::procs::pidns(me.pid).unwrap_or_default(),
            pgid: None,
        };
        crate::files::write_json(&stale.run_path(), &stale_run).unwrap();
        assert_eq!(identify(&ag_conn, &jobs), None);
        assert_eq!(identify(&op_conn, &jobs), Some((Sender::Operator, None)));

        // An unwalled job claiming this process attributes both sockets to that agent.
        let unwalled = write_job(&jobs, "job-unwalled", "beta/builder", mork_types::job::WallMode::None);
        let claim = mork_types::job::Claim {
            pid: me.pid,
            start_time: crate::jobs::procs::start_time(me.pid).unwrap(),
            boot_id: crate::jobs::procs::boot_id(),
        };
        crate::files::write_json(&unwalled.claim_path(), &claim).unwrap();
        let expected = Some((
            Sender::Agent(mork_types::AgentKey::new("beta/builder")),
            Some(mork_types::JobId::new("job-unwalled")),
        ));
        assert_eq!(identify(&op_conn, &jobs), expected);
        assert_eq!(identify(&ag_conn, &jobs), expected);

        // Missing peer credentials deny on either socket.
        let (op_none, _p1) = conn_for(Origin::Operator, None);
        let (ag_none, _p2) = conn_for(Origin::Agent, None);
        assert_eq!(identify(&op_none, &jobs), None);
        assert_eq!(identify(&ag_none, &jobs), None);

        let _ = std::fs::remove_dir_all(&jobs);
    }
}
