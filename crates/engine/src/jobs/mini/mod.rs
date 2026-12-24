//! A container's Mini-Mork: a detached host process, one per container, that makes every Docker call for it and
//! answers the engine on a socket no container can reach. It outlives the engine's reloads and keeps no state.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mork_types::mini::{Ask, PROTOCOL, PROTOCOLS, Said};

use super::launch;
use crate::clock;
use crate::paths::Home;

mod keep;
pub mod serve;

// The longest line either side takes.
const LINE: u64 = 4 << 20;
// How long a Mini-Mork just started has to open its socket.
const OPENS: Duration = Duration::from_secs(5);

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
    fn agent(&self) -> PathBuf {
        self.dir.join("agent")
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
        if self.binary().exists() {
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
            return Err(io::Error::other("the container's Mini-Mork gave no greeting"));
        };
        if !PROTOCOLS.contains(&protocol) {
            return Err(io::Error::other(format!("its Mini-Mork speaks protocol {protocol}, unknown to this build")));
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
    pub fn asking(&self) -> io::Result<UnixStream> {
        self.stream.try_clone()
    }

    pub fn ask(&mut self, ask: &Ask) -> io::Result<()> {
        write_line(&mut self.stream, ask)
    }

    /// What it says next, or none once it has ended.
    pub fn said(&mut self) -> io::Result<Option<Said>> {
        read_line(&mut self.lines)
    }
}

/// Writes one message as one line.
pub fn write_line<T: serde::Serialize>(to: &mut UnixStream, what: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(what)?;
    line.push(b'\n');
    to.write_all(&line)
}

fn read_line<T: serde::de::DeserializeOwned>(from: &mut BufReader<UnixStream>) -> io::Result<Option<T>> {
    let mut line = String::new();
    if from.by_ref().take(LINE).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&line)?))
}
