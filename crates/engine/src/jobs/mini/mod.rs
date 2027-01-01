//! A container's Mini-Mork: a detached host process, one per container, that makes every Docker call for it and
//! answers the engine on a socket no container can reach. It outlives the engine's reloads and keeps no state.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use mork_types::mini::{Ask, PROTOCOL, PROTOCOLS, Said};

use super::docker_attach::owned::SOCKET_DIR;
use super::launch;
use crate::clock;
use crate::paths::Home;

mod callers;
pub mod clean;
pub mod findings;
mod heard;
pub mod hold;
mod keep;
pub mod link;
mod login;
mod note;
mod ports;
mod preview;
pub mod preview_hold;
mod record;
pub mod serve;
mod skills;
mod turn;
pub mod vibe_home;

// The longest line the engine takes from a Mini-Mork: a request's own limit is half of it.
const LINE: u64 = 4 << 20;
// How long a Mini-Mork just started has to open its socket.
const OPENS: Duration = Duration::from_secs(5);
// In `agent/`: the socket the container's processes call, and the file that tells `mork` it runs in a container.
const CALLS: &str = "mork.sock";
const MARK: &str = "container";
const LOGIN: &str = "login";
const WORK: &str = "work";
const SKILLS: &str = "skills";
const INPUTS: &str = "inputs";
const FINDINGS: &str = "findings";
const STYLE: &str = "style";
const ATTACHMENTS: &str = "attachments";

/// Whether this process runs in a seat's container.
pub fn inside() -> bool {
    Path::new(SOCKET_DIR).join(MARK).exists()
}

/// Where a process in a container finds the login its turn was handed.
pub fn handed_login() -> PathBuf {
    Path::new(SOCKET_DIR).join(LOGIN)
}

/// Where Mork's own work in a container finds what job `job` was handed.
pub fn handed_work(job: &str) -> PathBuf {
    Path::new(SOCKET_DIR).join(WORK).join(job)
}

/// Where a turn's holder and link find what of its card's review turn `job` was handed.
pub fn handed_findings(job: &str) -> PathBuf {
    Path::new(SOCKET_DIR).join(FINDINGS).join(job)
}

/// Where a full card's seat finds its skills.
pub fn handed_skills() -> PathBuf {
    Path::new(SOCKET_DIR).join(SKILLS)
}

/// Where a turn's holder finds the operator's output style, as agy's plugin.
pub fn handed_style() -> PathBuf {
    Path::new(SOCKET_DIR).join(STYLE)
}

/// Where a seat finds the copy of its card's `work/` folder.
pub fn handed_inputs() -> PathBuf {
    Path::new(SOCKET_DIR).join(INPUTS)
}

/// Where a process in a container reaches its Mini-Mork.
pub fn call() -> io::Result<UnixStream> {
    UnixStream::connect(Path::new(SOCKET_DIR).join(CALLS))
}

/// A container's folder on the host: `host/` is the Mini-Mork's and never mounted, `agent/` and `bin/mork` are mounted
/// read-only.
#[derive(Debug, Clone)]
pub struct Folder {
    dir: PathBuf,
}

impl Folder {
    pub fn at(dir: &Path) -> Self {
        Self { dir: dir.to_owned() }
    }

    /// The folder of container `name`, by the path Docker gives back: one through no link.
    pub fn of(home: &Home, name: &str) -> io::Result<Self> {
        let all = home.containers();
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&all)?;
        Ok(Self { dir: all.canonicalize()?.join(name) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
    fn socket(&self) -> PathBuf {
        self.dir.join("host/mini.sock")
    }
    fn lock(&self) -> PathBuf {
        self.dir.join("host/lock")
    }
    fn log(&self) -> PathBuf {
        self.dir.join("host/mini.log")
    }
    // Made before Docker is first asked for the container: without it there is nothing to remove.
    fn asked(&self) -> PathBuf {
        self.dir.join("host/asked")
    }
    // Which turn may have left a copy of Vibe's login in the container.
    fn vibe_copy(&self) -> PathBuf {
        self.dir.join("host/vibe-copy")
    }
    fn agent(&self) -> PathBuf {
        self.dir.join("agent")
    }
    /// Where its running turn's login is: `/run/mork/login` in the container.
    pub fn login(&self) -> PathBuf {
        self.agent().join(LOGIN)
    }
    /// What each piece of Mork's own work is handed: `/run/mork/work` in the container.
    pub fn work(&self) -> PathBuf {
        self.agent().join(WORK)
    }
    /// The link to the skills its seat has now.
    pub fn skills(&self) -> PathBuf {
        self.agent().join(SKILLS)
    }
    /// The operator's output style for its running turn's agy: `/run/mork/style` in the container.
    pub fn style(&self) -> PathBuf {
        self.agent().join(STYLE)
    }
    /// The copy of its card's `work/` folder.
    pub fn inputs(&self) -> PathBuf {
        self.agent().join(INPUTS)
    }
    /// The seat's copy of its card's attachments: `/run/mork/attachments` in the container.
    pub fn attachments(&self) -> PathBuf {
        self.agent().join(ATTACHMENTS)
    }
    /// What each turn is handed of its card's review: `/run/mork/findings` in the container.
    pub fn findings(&self) -> PathBuf {
        self.agent().join(FINDINGS)
    }
    /// Where the host keeps the job of saving what the container still holds, before its removal.
    pub fn keeping(&self) -> PathBuf {
        self.dir.join("host/keep")
    }
    // Where the Mini-Morks of the card's other seats reach the preview of this container.
    fn peers(&self) -> PathBuf {
        self.dir.join("host/peer.sock")
    }
    // That socket of container `name`, whose folder is beside this one.
    fn peers_of(&self, name: &str) -> PathBuf {
        self.dir.with_file_name(name).join("host/peer.sock")
    }
    fn calls(&self) -> PathBuf {
        self.agent().join(CALLS)
    }
    // Mork home's list of the ports nothing of a seat may reach. The folder is `containers/<name>` of that home.
    fn reserved(&self) -> PathBuf {
        self.dir.join("../..").join(super::service_ports::FILE)
    }
    fn binary(&self) -> PathBuf {
        self.dir.join("bin/mork")
    }

    /// Makes what is missing of it, with its own copy of the build `bin`.
    pub fn make(&self, bin: &Path) -> io::Result<()> {
        for (dir, mode) in [("", 0o700), ("host", 0o700), ("agent", 0o755), ("bin", 0o755)] {
            let dir = self.dir.join(dir);
            std::fs::DirBuilder::new().recursive(true).mode(mode).create(&dir)?;
            // Another user of the container reads its two mounts, whatever the engine's umask.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode))?;
        }
        std::fs::write(self.agent().join(MARK), b"")?;
        if self.binary().exists() {
            // Never replaced: a fix to what a Mini-Mork runs reaches only the containers made after it.
            return Ok(());
        }
        let part = self.dir.join("bin/.mork");
        std::fs::copy(bin, &part)?;
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755))?;
        std::fs::File::open(&part)?.sync_all()?;
        std::fs::rename(&part, self.binary())
    }

    /// Connects to its Mini-Mork, started first when none answers, and reads which protocol it speaks.
    pub fn open(&self, home: &Home, bin: &Path) -> io::Result<(Line, u32)> {
        let stream = match UnixStream::connect(self.socket()) {
            Ok(s) => s,
            Err(_) => {
                self.make(bin)?;
                launch::start_mini(&self.binary(), &self.dir, home.root())?;
                self.opened()?
            }
        };
        let mut line = Line::new(stream)?;
        line.stream.set_read_timeout(Some(OPENS))?;
        line.ask(&Ask::Hello { protocol: PROTOCOL })?;
        let said = line.said()?;
        line.stream.set_read_timeout(None)?;
        let Some(Said::Hello { protocol, .. }) = said else {
            let kind = if said.is_none() { io::ErrorKind::UnexpectedEof } else { io::ErrorKind::Other };
            return Err(io::Error::new(kind, "the container's Mini-Mork gave no greeting"));
        };
        if !PROTOCOLS.contains(&protocol) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("its Mini-Mork speaks protocol {protocol}, unknown to this build"),
            ));
        }
        Ok((line, protocol))
    }

    /// Ends its Mini-Mork, when one runs, and leaves the container.
    pub fn leave(&self) {
        if let Ok(mut stream) = UnixStream::connect(self.socket()) {
            let _ = write_line(&mut stream, &Ask::Leave);
        }
    }

    fn opened(&self) -> io::Result<UnixStream> {
        let start = clock::instant();
        loop {
            match UnixStream::connect(self.socket()) {
                Ok(s) => return Ok(s),
                Err(_) if clock::elapsed(start) < OPENS => clock::sleep(Duration::from_millis(20)),
                Err(e) => {
                    return Err(io::Error::other(format!(
                        "its Mini-Mork didn't start ({e}): see {}",
                        self.log().display()
                    )));
                }
            }
        }
    }
}

/// The engine's end of a connection to a Mini-Mork.
#[derive(Debug)]
pub struct Line {
    stream: UnixStream,
    lines: BufReader<UnixStream>,
}

impl Line {
    fn new(stream: UnixStream) -> io::Result<Self> {
        Ok(Self { lines: BufReader::new(stream.try_clone()?), stream })
    }

    /// The end to ask on, while this one is read.
    pub fn asking(&self) -> io::Result<Asking> {
        Asking::on(self.stream.try_clone()?)
    }

    pub fn ask(&mut self, ask: &Ask) -> io::Result<()> {
        write_line(&mut self.stream, ask)
    }

    /// What it says next, or none once it has ended.
    pub fn said(&mut self) -> io::Result<Option<Said>> {
        read_line(&mut self.lines, LINE)
    }
}

/// Asks over a connection from a thread of its own, so no asker waits for the Mini-Mork to read.
#[derive(Debug, Clone)]
pub struct Asking {
    queue: mpsc::Sender<Ask>,
    stream: Arc<UnixStream>,
    closed: Arc<AtomicBool>,
}

impl Asking {
    fn on(stream: UnixStream) -> io::Result<Self> {
        let (queue, asks) = mpsc::channel::<Ask>();
        let mut to = stream.try_clone()?;
        std::thread::spawn(move || {
            if asks.iter().any(|ask| write_line(&mut to, &ask).is_err()) {
                let _ = to.shutdown(Shutdown::Both);
            }
        });
        Ok(Self { queue, stream: Arc::new(stream), closed: Arc::default() })
    }

    /// False once the connection has ended.
    pub fn ask(&self, ask: Ask) -> bool {
        self.is_open() && self.queue.send(ask).is_ok()
    }

    pub fn is_open(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Removes an owned container directly through Docker without opening its Mini-Mork: used for stopped containers of
/// completed PR reviews whose Mini-Mork protocol this build doesn't speak.
pub fn retire_direct(folder: &Folder, name: &str, recorded: &mork_types::mini::Recorded) -> Said {
    keep::Keeper::new(folder.clone(), name.to_owned()).retire(recorded)
}

/// Writes one message as one line.
pub fn write_line<T: serde::Serialize>(to: &mut UnixStream, what: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(what)?;
    line.push(b'\n');
    to.write_all(&line)
}

fn read_line<T: serde::de::DeserializeOwned>(from: &mut BufReader<UnixStream>, longest: u64) -> io::Result<Option<T>> {
    let mut line = String::new();
    if from.by_ref().take(longest).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&line)?))
}
