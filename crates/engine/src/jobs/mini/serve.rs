//! The Mini-Mork's process: detached, alone on its container's folder by a lock, answering each connection in turn.

use std::fs::OpenOptions;
use std::io::{self, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;

use mork_types::mini::{Ask, PROTOCOL, Said};

use super::keep::Keeper;
use super::{Folder, read_line, write_line};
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

/// `mork container-idle`: the container's own process, which only stays.
pub fn idle() -> i32 {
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
    let socket = folder.socket();
    match std::fs::remove_file(&socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(&socket)?;
    let name = folder.dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let keeper = Arc::new(Keeper::new(folder, name));
    for stream in listener.incoming() {
        let (stream, keeper) = (stream?, Arc::clone(&keeper));
        std::thread::spawn(move || {
            if let Err(e) = answer(stream, &keeper) {
                eprintln!("mini: a connection ended: {e}");
            }
        });
    }
    Ok(())
}

fn answer(stream: UnixStream, keeper: &Arc<Keeper>) -> io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?);
    let out = Arc::new(Lock::new(stream));
    let say = |said: &Said| write_line(&mut out.lock(), said);
    while let Some(ask) = read_line::<Ask>(&mut lines)? {
        match ask {
            Ask::Hello { .. } => say(&Said::Hello { protocol: PROTOCOL, container: keeper.name.clone() })?,
            Ask::Ready(c) => {
                let said = keeper.ready(&c);
                let runs = matches!(said, Said::Ready { .. });
                say(&said)?;
                if let Some(id) = c.id.filter(|_| runs) {
                    keeper.watch(&c.docker, id, Arc::clone(&out));
                }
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
