//! The Mini-Mork's process: detached, alone on its container's folder by a lock, answering each connection in turn.

use std::fs::OpenOptions;
use std::io::{self, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mork_types::mini::{Ask, PROTOCOL, Said};

use super::callers::Callers;
use super::keep::Keeper;
use super::preview::Previews;
use super::turn::Turn;
use super::{Folder, ports, read_line, write_line};
use crate::clock;
use crate::jobs::supervisor;
use crate::lock::Lock;

/// What the container's own first process writes once it runs.
pub(super) const RUNS: &str = "mork container runs";

/// `mork mini <folder>`: returns the exit code of the process that called it.
pub fn main(dir: &Path) -> i32 {
    if let Some(code) = supervisor::detached() {
        return code;
    }
    let folder = Folder::at(dir);
    if let (Ok(null), Ok(log)) =
        (std::fs::File::open("/dev/null"), OpenOptions::new().create(true).append(true).open(folder.log()))
    {
        let _ = mork_sys::redirect_stdio(&null, &log);
    }
    match serve(folder) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("mini: {e}");
            1
        }
    }
}

/// `mork container-idle <port>...`: the container's own process, which stays and carries the ports.
pub fn idle(host_ports: &[String]) -> i32 {
    if let Err(e) = ports::listen(host_ports) {
        eprintln!("mork: {e}");
        return 1;
    }
    let mut out = io::stdout();
    if writeln!(out, "{RUNS}").and_then(|()| out.flush()).is_err() {
        return 1;
    }
    loop {
        std::thread::park();
    }
}

fn serve(folder: Folder) -> io::Result<()> {
    let lock = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(folder.lock())?;
    if !mork_sys::try_lock_exclusive(&lock)? {
        return Ok(()); // another Mini-Mork keeps this container
    }
    let previews = Arc::new(Previews::new(folder.reserved(), folder.peers()));
    let callers = Arc::new(Callers::new(folder.clone(), Arc::clone(&previews)));
    let calls = bound(&folder.calls())?;
    // Every user of the container calls there, each another user of the host. The folder above is the owner's alone.
    mork_sys::chmod(&folder.calls(), 0o666)?;
    callers.open(calls);
    let listener = bound(&folder.socket())?;
    let name = folder.dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let keeper = Arc::new(Keeper::new(folder, name));
    for (n, stream) in listener.incoming().enumerate() {
        let Ok(stream) = stream else {
            clock::sleep(Duration::from_millis(100));
            continue;
        };
        let (keeper, callers, previews) = (Arc::clone(&keeper), Arc::clone(&callers), Arc::clone(&previews));
        std::thread::spawn(move || {
            if let Err(e) = answer(stream, n, &keeper, &callers, &previews) {
                eprintln!("mini: a connection ended: {e}");
            }
            callers.left(n);
            previews.left(n);
        });
    }
    Ok(())
}

pub(super) fn bound(socket: &Path) -> io::Result<UnixListener> {
    match std::fs::remove_file(socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    UnixListener::bind(socket)
}

fn answer(
    stream: UnixStream,
    n: usize,
    keeper: &Arc<Keeper>,
    callers: &Callers,
    previews: &Arc<Previews>,
) -> io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?);
    let out = Arc::new(Lock::new(stream));
    let say = |said: &Said| write_line(&mut out.lock(), said);
    while let Some(ask) = read_line::<Ask>(&mut lines, u64::MAX)? {
        match ask {
            Ask::Hello { .. } => {
                // Held from before a turn's news can come here: the greeting is what the engine reads first.
                let mut to = out.lock();
                keeper.greeted(&out);
                write_line(&mut to, &Said::Hello { protocol: PROTOCOL, container: keeper.name.clone() })?;
            }
            Ask::Ready(c) => {
                // Docker may take long, and the container's requests are answered meanwhile.
                let (keeper, out) = (Arc::clone(keeper), Arc::clone(&out));
                std::thread::spawn(move || {
                    let said = keeper.ready(&c);
                    let runs = matches!(said, Said::Ready { .. });
                    let told = write_line(&mut out.lock(), &said).is_ok();
                    if let Some(id) = c.id.filter(|_| runs && told) {
                        keeper.watch(&c.docker, id);
                    }
                });
            }
            Ask::Run(run) => {
                let turn = Turn::new(keeper, *run);
                std::thread::spawn(move || turn.follow());
            }
            Ask::Serve { id, host_ports, preview } => callers.serve(n, id, &host_ports, preview, &out),
            Ask::Preview(ask) => previews.start(n, *ask, keeper, &out),
            Ask::PreviewStop { n } => previews.stop(n, &out),
            Ask::Answer { n, said } => callers.answered(n, said),
            Ask::Stop(c) => {
                let said = keeper.stop(&c);
                let parked = matches!(said, Said::Parked);
                let told = say(&said);
                if parked {
                    std::process::exit(0);
                }
                told?;
            }
            Ask::Retire(c) => {
                let said = keeper.retire(&c);
                let done = matches!(said, Said::Retired { .. });
                let told = say(&said);
                if done {
                    std::process::exit(0);
                }
                told?;
            }
            Ask::Leave => std::process::exit(0),
        }
    }
    Ok(())
}
