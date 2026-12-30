// A card's preview on the host's side: its port on the host's loopback, the socket the card's other seats reach it by, and
// each connection of either, carried to the process that holds the preview's command in the container.

use std::collections::BTreeMap;
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mork_types::mini::{Preview, Said};
use mork_types::relay::Held;

use super::callers::Place;
use super::keep::Keeper;
use super::preview_hold::Told;
use super::{read_line, serve, write_line};
use crate::clock;
use crate::jobs::docker_attach::DockerClient;
use crate::jobs::docker_attach::exec::Started;
use crate::jobs::docker_attach::owned::BINARY;
use crate::jobs::wall_ports::{self, Guarded};
use crate::jobs::wall_proxy::{self, Duplex};
use crate::lock::Lock;

// How many connections it carries at once: each holds two of the 1024 files that this process may have open.
pub(super) const MOST: usize = 128;
// How long the holder has to call, and to answer for one connection.
const CALLS: Duration = Duration::from_secs(20);
// How long the holder has to end the command, which it kills after 3 s, and itself.
const ENDS: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(200);
const LONGEST: u64 = 64 << 10;

// A start, and the browser's connection that is carried, if any.
type Call = (u64, Option<u64>);

// The start asked for last, by the engine's connection that asked: it ends with that connection.
struct Wanted {
    conn: usize,
    n: u64,
    runs: Arc<Runs>,
}

pub(super) struct Previews {
    reserved: PathBuf,
    socket: PathBuf,
    wanted: Lock<Option<Wanted>>,
    // Held by a start until all of it has ended; a holder that didn't end in time leaves its connection here.
    step: Lock<Option<UnixStream>>,
    // Who waits for the holder's connection of a start, or for the one that carries a browser's.
    calls: Lock<BTreeMap<Call, mpsc::Sender<UnixStream>>>,
    carried: Arc<AtomicUsize>,
}

// One start, from when it is asked for.
struct Runs {
    n: u64,
    port: u16,
    socket: PathBuf,
    stopped: AtomicBool,
    accepting: AtomicBool,
    holder: Lock<Option<UnixStream>>,
    last: AtomicU64,
    carried: Lock<BTreeMap<u64, [Arc<dyn Duplex + Send>; 2]>>,
}

impl Runs {
    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    // The ports and their connections close first; the end of the holder's connection then has it end the command.
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        // An accept returns only for a connection.
        if self.accepting.load(Ordering::SeqCst) {
            let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), STEP);
            let _ = UnixStream::connect(&self.socket);
        }
        for end in std::mem::take(&mut *self.carried.lock()).into_values().flatten() {
            let _ = end.end(Shutdown::Both);
        }
        if let Some(holder) = self.holder.lock().as_ref() {
            let _ = holder.shutdown(Shutdown::Write);
        }
    }
}

impl Previews {
    /// `reserved` is the file of the ports Mork protects, `socket` where the card's other seats are taken.
    pub fn new(reserved: PathBuf, socket: PathBuf) -> Self {
        Self {
            reserved,
            socket,
            wanted: Lock::default(),
            step: Lock::default(),
            calls: Lock::default(),
            carried: Arc::default(),
        }
    }

    /// Starts `ask` for connection `conn`, in place of the one before it.
    pub fn start(self: &Arc<Self>, conn: usize, ask: Preview, keeper: &Arc<Keeper>, out: &Arc<Lock<UnixStream>>) {
        let runs = Arc::new(Runs {
            n: ask.n,
            port: ask.port,
            socket: self.socket.clone(),
            stopped: AtomicBool::default(),
            accepting: AtomicBool::default(),
            holder: Lock::default(),
            last: AtomicU64::default(),
            carried: Lock::default(),
        });
        let before = self.wanted.lock().replace(Wanted { conn, n: ask.n, runs: Arc::clone(&runs) });
        let (previews, keeper, out) = (Arc::clone(self), Arc::clone(keeper), Arc::clone(out));
        std::thread::spawn(move || {
            if let Some(before) = before {
                before.runs.stop();
            }
            let words = previews.run(&runs, &ask, &keeper, &out).unwrap_or_else(|e| e.to_string());
            previews.wanted.lock().take_if(|w| w.n == runs.n);
            let _ = write_line(&mut out.lock(), &Said::PreviewDown { n: runs.n, words });
        });
    }

    /// Ends start `n`, or says at once that it has ended.
    pub fn stop(&self, n: u64, out: &Lock<UnixStream>) {
        let wanted = self.wanted.lock().take_if(|w| w.n == n);
        if let Some(w) = wanted {
            w.runs.stop();
        } else {
            let _ = write_line(&mut out.lock(), &Said::PreviewDown { n, words: "it had ended".into() });
        }
    }

    /// Connection `conn` ended, and the preview it asked for with it.
    pub fn left(&self, conn: usize) {
        if let Some(w) = self.wanted.lock().take_if(|w| w.conn == conn) {
            w.runs.stop();
        }
    }

    /// The holder called, on a connection already checked to be of this container.
    pub fn held(&self, held: Held, stream: UnixStream) {
        if let Some(waits) = self.calls.lock().remove(&(held.preview, held.carries)) {
            let _ = waits.send(stream);
        }
    }

    // One start to its end, and why it ended.
    fn run(
        self: &Arc<Self>,
        runs: &Arc<Runs>,
        ask: &Preview,
        keeper: &Arc<Keeper>,
        out: &Lock<UnixStream>,
    ) -> io::Result<String> {
        let mut left = self.step.lock();
        if left.take_if(has_ended).is_none() && left.is_some() {
            return Err(io::Error::other("the preview before it hasn't ended in the container yet"));
        }
        let docker = usable(keeper, ask)?;
        if runs.is_stopped() {
            return Ok("it was stopped before it began".into());
        }
        let guarded = wall_ports::listen(&self.reserved, ask.port)
            .map_err(|e| io::Error::other(format!("127.0.0.1:{} can't be opened on the host: {e}", ask.port)))?;
        let peers = serve::bound(&self.socket)?;
        let mut holder = self.begin(ask, &docker)?;
        let told = read_line::<Told>(&mut holder, LONGEST);
        *runs.holder.lock() = Some(holder.get_ref().try_clone()?);
        let mut accepting = Vec::new();
        match told {
            Ok(Some(Told::Ended(words))) => return Ok(words),
            Ok(Some(Told::Up)) if !runs.is_stopped() => {
                accepting = self.accept(runs, guarded, peers);
                let _ = write_line(&mut out.lock(), &Said::PreviewUp { n: runs.n });
            }
            _ => runs.stop(),
        }
        // A stop that came before the holder or the listeners were known couldn't end them.
        if runs.is_stopped() {
            runs.stop();
        }
        let words = ended(runs, &mut holder);
        runs.stop();
        for thread in accepting {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.socket);
        words.map_or_else(
            || {
                *left = Some(holder.into_inner());
                Ok("its command didn't end in time in the container".into())
            },
            Ok,
        )
    }

    // Has Docker start the holder, and waits for its call.
    fn begin(&self, ask: &Preview, docker: &DockerClient) -> io::Result<BufReader<UnixStream>> {
        let (tx, rx) = mpsc::channel();
        self.calls.lock().insert((ask.n, None), tx);
        let started = begun(ask, docker);
        let called = started.and_then(|()| {
            rx.recv_timeout(CALLS).map_err(|_| io::Error::other("its process didn't call from the container"))
        });
        self.calls.lock().remove(&(ask.n, None));
        let mut holder = called?;
        holder.set_read_timeout(Some(CALLS))?;
        holder.write_all(b"\n")?;
        Ok(BufReader::new(holder))
    }

    fn accept(self: &Arc<Self>, runs: &Arc<Runs>, guarded: Guarded, peers: UnixListener) -> Vec<JoinHandle<()>> {
        runs.accepting.store(true, Ordering::SeqCst);
        let (one, other) = ((Arc::clone(self), Arc::clone(runs)), (Arc::clone(self), Arc::clone(runs)));
        vec![
            std::thread::spawn(move || {
                one.0.taken(&one.1, || guarded.listener.accept().map(|(s, _)| s), |_| Ok(()));
                drop(guarded);
            }),
            std::thread::spawn(move || {
                // The other seat's process waits for a byte that says it is connected.
                other.0.taken(&other.1, || peers.accept().map(|(s, _)| s), |mut s| s.write_all(b"\n"));
            }),
        ]
    }

    fn taken<S>(self: &Arc<Self>, runs: &Arc<Runs>, next: impl Fn() -> io::Result<S>, greet: fn(&S) -> io::Result<()>)
    where
        S: Duplex + Send + 'static,
        for<'a> &'a S: Read + Write,
    {
        loop {
            let stream = next();
            if runs.is_stopped() {
                return;
            }
            let Ok(stream) = stream else {
                clock::sleep(Duration::from_millis(100));
                continue;
            };
            // One too many is closed unanswered.
            let Some(place) = Place::take(&self.carried, MOST) else { continue };
            let (previews, runs) = (Arc::clone(self), Arc::clone(runs));
            let _ = std::thread::Builder::new().spawn(move || {
                let _place = place;
                let _ = previews.carry(&runs, stream, greet);
            });
        }
    }

    fn carry<S>(&self, runs: &Runs, client: S, greet: fn(&S) -> io::Result<()>) -> io::Result<()>
    where
        S: Duplex + Send + 'static,
        for<'a> &'a S: Read + Write,
    {
        let id = runs.last.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = mpsc::channel();
        self.calls.lock().insert((runs.n, Some(id)), tx);
        let asked = match runs.holder.lock().as_mut() {
            Some(holder) => write_line(holder, &id),
            None => Err(io::ErrorKind::NotConnected.into()),
        };
        let called = asked.and_then(|()| rx.recv_timeout(CALLS).map_err(|_| io::ErrorKind::TimedOut.into()));
        self.calls.lock().remove(&(runs.n, Some(id)));
        let mut far = called?;
        far.set_read_timeout(Some(CALLS))?;
        far.write_all(b"\n")?;
        // It closes instead when nothing answers on the preview's port in the container.
        far.read_exact(&mut [0])?;
        greet(&client)?;
        far.set_read_timeout(None)?;
        far.set_write_timeout(None)?;
        let (client, far) = (Arc::new(client), Arc::new(far));
        let ends: [Arc<dyn Duplex + Send>; 2] = [Arc::clone(&client) as _, Arc::clone(&far) as _];
        runs.carried.lock().insert(id, ends);
        // A stop that missed it in the list came before it was there.
        let carried =
            if runs.is_stopped() { Ok(()) } else { wall_proxy::relay_between::<S, UnixStream>(&client, &far) };
        runs.carried.lock().remove(&id);
        carried
    }
}

fn usable(keeper: &Arc<Keeper>, ask: &Preview) -> io::Result<DockerClient> {
    match keeper.ready(&ask.container) {
        Said::Failed { words, .. } => return Err(io::Error::other(words)),
        // As for a turn that has it started: its seat is told that its scripts ended.
        said @ Said::Ready { started: true, .. } => {
            keeper.say(&said);
            keeper.watch(&ask.container.docker, ask.container.id.clone().unwrap_or_default());
        }
        Said::Ready { .. } => {}
        _ => return Err(io::Error::other("its container was never started")),
    }
    DockerClient::from_socket(PathBuf::from(&ask.container.docker)).map_err(io::Error::other)
}

fn begun(ask: &Preview, docker: &DockerClient) -> io::Result<()> {
    let id = ask.container.id.as_deref().unwrap_or_default();
    let words = [BINARY, "container-preview", &ask.n.to_string(), &ask.port.to_string(), &ask.command];
    let exec = docker
        .create_exec(id, &words.map(str::to_owned), &ask.env, Some(&ask.cwd), false)
        .map_err(|e| io::Error::other(e.to_string()))?;
    match docker.start_exec(&exec).map_err(|e| io::Error::other(e.to_string()))? {
        Started::Now | Started::Before => Ok(()),
        Started::Refused(why) => Err(io::Error::other(why)),
    }
}

// Why the command ended, once its holder has too; none when the holder lasts too long after a stop.
fn ended(runs: &Runs, holder: &mut BufReader<UnixStream>) -> Option<String> {
    let _ = holder.get_ref().set_read_timeout(Some(STEP));
    let mut words = None;
    let mut asked: Option<Instant> = None;
    let mut line = Vec::new();
    loop {
        match io::BufRead::read_until(holder, b'\n', &mut line) {
            Ok(0) => return Some(words.unwrap_or_else(|| "its process in the container ended".to_owned())),
            Ok(_) if line.last() == Some(&b'\n') => {
                if let Ok(Told::Ended(why)) = serde_json::from_slice(&line) {
                    words = Some(why);
                }
                line.clear();
            }
            Err(e) if !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                return Some(format!("its process in the container was lost: {e}"));
            }
            _ => {}
        }
        if runs.is_stopped() {
            words.get_or_insert_with(|| "it was stopped".into());
            if clock::elapsed(*asked.get_or_insert_with(clock::instant)) > ENDS {
                return None;
            }
        }
    }
}

fn has_ended(holder: &mut UnixStream) -> bool {
    let _ = holder.set_read_timeout(Some(STEP));
    loop {
        match holder.read(&mut [0; 256]) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) => return !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut),
        }
    }
}
