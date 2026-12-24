// The requests of a container's own processes: each caller is checked, its one line passed to the engine, and the
// engine's words passed back. Nothing is kept: with the engine away, a caller is told to ask again.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use mork_types::mini;
use mork_types::relay::{Line, MAX_BODY, Said, Sent};
use sha2::{Digest, Sha256};

use super::write_line;
use crate::clock;
use crate::jobs::docker_attach::rootless;
use crate::lock::Lock;
use crate::relay::is_request_id;

// How many requests of one container are open at once.
const MOST: usize = 64;
// How long a caller has to send its line, and to take each answer.
const PATIENCE: Duration = Duration::from_secs(30);
const AWAY: &str = "Mork is away";

// The engine's connection that takes the requests, the latest that asked for them.
struct Served {
    conn: usize,
    id: String,
    out: Arc<Lock<UnixStream>>,
}

#[derive(Default)]
struct Calls {
    served: Option<Served>,
    last: u64,
    open: BTreeMap<u64, mpsc::Sender<Said>>,
}

impl Calls {
    fn end(&mut self) {
        self.served = None;
        for caller in std::mem::take(&mut self.open).into_values() {
            let _ = caller.send(Said::Again(AWAY.into()));
        }
    }
}

#[derive(Default)]
pub(super) struct Callers {
    calls: Lock<Calls>,
    count: AtomicUsize,
}

impl Callers {
    pub fn open(self: &Arc<Self>, listener: UnixListener) {
        let callers = Arc::clone(self);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    clock::sleep(Duration::from_millis(100));
                    continue;
                };
                // One too many is closed unanswered: its caller tries again.
                if callers.count.load(Ordering::SeqCst) >= MOST {
                    continue;
                }
                callers.count.fetch_add(1, Ordering::SeqCst);
                let callers = Arc::clone(&callers);
                std::thread::spawn(move || {
                    let _ = callers.call(stream);
                    callers.count.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
    }

    /// Connection `conn` takes the requests of container `id` from now on.
    pub fn serve(&self, conn: usize, id: String, out: &Arc<Lock<UnixStream>>) {
        let mut calls = self.calls.lock();
        if calls.served.as_ref().is_some_and(|s| s.conn != conn) {
            calls.end();
        }
        calls.served = Some(Served { conn, id, out: Arc::clone(out) });
    }

    /// Connection `conn` ended.
    pub fn left(&self, conn: usize) {
        let mut calls = self.calls.lock();
        if calls.served.as_ref().is_some_and(|s| s.conn == conn) {
            calls.end();
        }
    }

    pub fn answered(&self, n: u64, said: Said) {
        let mut calls = self.calls.lock();
        if matches!(said, Said::Waiting(_)) {
            if let Some(caller) = calls.open.get(&n) {
                let _ = caller.send(said);
            }
        } else if let Some(caller) = calls.open.remove(&n) {
            let _ = caller.send(said);
        }
    }

    fn call(&self, mut stream: UnixStream) -> io::Result<()> {
        // Checked while the caller surely still waits: a PID outlives its process only by chance.
        let ours = self.is_ours(&stream)?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let line = read_whole(&mut stream)?;
        let sent = match line.as_deref().map(serde_json::from_slice::<Sent>) {
            Some(Ok(sent)) if is_request_id(&sent.id) => sent,
            Some(Ok(_)) => return tell(&mut stream, "", wrong("a request's ID is 1 to 64 letters, digits and dashes")),
            Some(Err(e)) => return tell(&mut stream, "", wrong(&format!("the request can't be read: {e}"))),
            None => return tell(&mut stream, "", wrong(&format!("the request is over {MAX_BODY} bytes"))),
        };
        let id = sent.id.clone();
        match ours {
            None => return tell(&mut stream, &id, Said::Again(AWAY.into())),
            Some(false) => return tell(&mut stream, &id, wrong("this socket answers its own container alone")),
            Some(true) => {}
        }
        let hash = Sha256::digest(line.unwrap_or_default()).iter().map(|b| format!("{b:02x}")).collect();
        let answers = self.pass_on(sent, hash);
        let mut told = Ok(());
        // A caller that left keeps its place until the engine has answered: the engine still works for it.
        for said in answers {
            let last = !matches!(said, Said::Waiting(_));
            if told.is_ok() {
                told = tell(&mut stream, &id, said);
            }
            if last {
                break;
            }
        }
        told
    }

    // None while no engine has said which container is served.
    fn is_ours(&self, stream: &UnixStream) -> io::Result<Option<bool>> {
        let id = self.calls.lock().served.as_ref().map(|s| s.id.clone());
        id.map(|id| rootless::within(mork_sys::peer_cred(stream)?.pid, &id)).transpose()
    }

    fn pass_on(&self, sent: Sent, hash: String) -> mpsc::Receiver<Said> {
        let (caller, answers) = mpsc::channel();
        let mut calls = self.calls.lock();
        let Some(out) = calls.served.as_ref().map(|s| Arc::clone(&s.out)) else {
            let _ = caller.send(Said::Again(AWAY.into()));
            return answers;
        };
        calls.last += 1;
        let n = calls.last;
        calls.open.insert(n, caller);
        drop(calls);
        let asked = mini::Said::Asked { n, request: sent.id, hash, typed: sent.request };
        if write_line(&mut out.lock(), &asked).is_err() {
            self.answered(n, Said::Again(AWAY.into()));
        }
        answers
    }
}

fn wrong(why: &str) -> Said {
    Said::Done { out: String::new(), err: format!("mork: {why}\n"), code: 2 }
}

fn tell(stream: &mut UnixStream, id: &str, said: Said) -> io::Result<()> {
    write_line(stream, &Line { id: id.to_owned(), said })
}

// One line, or none when it is too long: the rest of it is then read away, so that the refusal arrives.
fn read_whole(stream: &mut UnixStream) -> io::Result<Option<Vec<u8>>> {
    let start = clock::instant();
    let (mut line, mut part) = (Vec::new(), vec![0; 64 << 10]);
    let mut long = false;
    loop {
        let left = PATIENCE.checked_sub(clock::elapsed(start)).filter(|d| !d.is_zero());
        stream.set_read_timeout(Some(left.ok_or(io::ErrorKind::TimedOut)?))?;
        let n = stream.read(&mut part)?;
        let end = part[..n].iter().position(|b| *b == b'\n');
        long |= line.len() + end.unwrap_or(n) > MAX_BODY;
        if !long {
            line.extend_from_slice(&part[..end.unwrap_or(n)]);
        }
        if end.is_some() {
            return Ok((!long).then_some(line));
        }
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}
