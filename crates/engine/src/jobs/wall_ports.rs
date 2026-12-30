use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mork_types::config::Config;

use crate::clock;
use crate::paths::Home;

pub(super) const FILE: &str = "wall-service-ports.json";
const TUNNELS: &str = "wall-tunnel-ports.lock";
// An edit holds this byte of the list from before it waits for the lock.
const EDIT: u16 = 0;
// How long a connect may take in all, and how often a pending one looks for a waiting edit.
const LIMIT: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(20);

pub(crate) fn service_ports(config: &Config, web: Option<u16>) -> BTreeSet<u16> {
    config.tunnels.values().map(|t| t.port).chain(web).collect()
}

// Also resolves the pages the bridge serves, returned with the bound port so the dashboard checks the same ones.
pub(crate) fn start(
    home: &Home,
    config: &Config,
    bin: &Path,
) -> io::Result<(BTreeSet<u16>, Option<u16>, Option<PathBuf>)> {
    // Surviving proxies lock this same inode through connect, including while an ephemeral port is assigned.
    let mut file =
        OpenOptions::new().create(true).truncate(false).read(true).write(true).open(home.root().join(FILE))?;
    lock_for_edit(&file)?;
    OpenOptions::new().create(true).append(true).open(home.root().join(TUNNELS))?;
    // A living sandbox is known only once the state loads: until then the last run's ports stay reserved, or every
    // port when its list can't be read.
    let last: BTreeSet<u16> = serde_json::from_reader(&file).unwrap_or_else(|_| (1..=u16::MAX).collect());
    let assets = crate::web::resolve_assets(bin, config.mork.web_assets.as_deref());
    let web =
        config.mork.web_port.and_then(|port| crate::web::start(home, port, assets.clone())).map(|addr| addr.port());
    let mut ports = service_ports(config, web);
    ports.extend(last);
    file.rewind()?;
    file.set_len(0)?;
    serde_json::to_writer(&file, &ports)?;
    Ok((ports, web, assets))
}

// The byte comes first: a pending connect shares the lock for up to `LIMIT`, and gives way once it sees the byte held.
fn lock_for_edit(file: &File) -> io::Result<()> {
    mork_sys::hold_byte(file, EDIT)?;
    file.lock()
}

pub(crate) struct PortEdit {
    file: File,
    previous: BTreeSet<u16>,
}

impl PortEdit {
    pub(crate) fn prepare(home: &Home, previous: &BTreeSet<u16>, next: &BTreeSet<u16>) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(home.root().join(FILE))?;
        lock_for_edit(&file)?;
        let edit = Self { file, previous: previous.clone() };
        if let Err(e) = edit.write(next) {
            edit.rollback()?;
            return Err(e);
        }
        Ok(edit)
    }

    fn write(&self, ports: &BTreeSet<u16>) -> io::Result<()> {
        use std::io::{Seek, SeekFrom};
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))?;
        file.set_len(0)?;
        serde_json::to_writer(file, ports)?;
        Ok(())
    }

    pub(crate) fn rollback(self) -> io::Result<()> {
        self.write(&self.previous)
    }
}

/// A listener on the host's loopback that nothing of a seat reaches by its port, as long as the port's byte is held.
// INVARIANT: the fields are dropped in this order, so the byte is let go only once the listener is closed.
pub(super) struct Guarded {
    pub listener: TcpListener,
    _byte: File,
}

/// Opens `port` as one that no wall's or container's `host_ports` leads to. A port already in use is an error, and what
/// serves it loses no connection.
pub(super) fn listen(file: &Path, port: u16) -> io::Result<Guarded> {
    let list = OpenOptions::new().read(true).write(true).open(file)?;
    // Under an edit no connect is under way or begins, so none reaches the listener before the byte refuses it.
    lock_for_edit(&list)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let byte = File::open(file.with_file_name(TUNNELS))?;
    mork_sys::hold_byte(&byte, port)?;
    Ok(Guarded { listener, _byte: byte })
}

pub(super) fn connect(file: &Path, addr: SocketAddr) -> io::Result<Option<TcpStream>> {
    let start = clock::instant();
    while clock::elapsed(start) < LIMIT {
        // A shared lock taken while an edit waits would keep it waiting.
        if mork_sys::byte_is_free(&File::open(file)?, EDIT)? {
            let Some(list) = permit(file, addr.port())? else { return Ok(None) };
            if let Some(stream) = attempt(&list, &addr, start)? {
                return Ok(Some(stream));
            }
        }
        clock::sleep(STEP);
    }
    Err(io::ErrorKind::TimedOut.into())
}

// None once an edit waits or the time is over. The socket is closed before the caller lets the lock on `list` go, so a
// listener that the edit brings to the port never gets this attempt.
fn attempt(list: &File, addr: &SocketAddr, start: Instant) -> io::Result<Option<TcpStream>> {
    let stream = mork_sys::start_connect(addr)?;
    loop {
        if mork_sys::is_connected(&stream, STEP)? {
            stream.set_nonblocking(false)?;
            return Ok(Some(stream));
        }
        if clock::elapsed(start) >= LIMIT || !mork_sys::byte_is_free(list, EDIT)? {
            return Ok(None);
        }
    }
}

fn permit(file: &Path, port: u16) -> io::Result<Option<File>> {
    let (guard, ports) = locked_ports(file)?;
    // A card's preview in a container owns its port, and a removed tunnel may still own one. New tunnels can only open on a currently reserved port.
    let free = !ports.contains(&port) && mork_sys::byte_is_free(&File::open(file.with_file_name(TUNNELS))?, port)?;
    Ok(free.then_some(guard))
}

pub(super) fn tunnel_input(home: &Home, port: u16) -> io::Result<File> {
    let (_guard, ports) = locked_ports(&home.root().join(FILE))?;
    if !ports.contains(&port) {
        return Err(io::Error::other(format!("local port {port} is not reserved for the tunnel")));
    }
    // SSH and its guard inherit only this port's lock, so neither can hold up publication during reload.
    let input = File::open(home.root().join(TUNNELS))?;
    mork_sys::hold_byte(&input, port)?;
    Ok(input)
}

fn locked_ports(path: &Path) -> io::Result<(File, BTreeSet<u16>)> {
    let file = File::open(path)?;
    file.lock_shared()?;
    let ports = serde_json::from_reader(&file)?;
    Ok((file, ports))
}
