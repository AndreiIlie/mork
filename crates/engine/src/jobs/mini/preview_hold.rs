//! `mork container-preview <start> <port> <command>`: in the builder's container, the one process that runs the card's
//! preview command, and carries each connection the Mini-Mork names to its port. It ends with the Mini-Mork's connection.

use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use mork_core::lifecycle::preview::LOG;
use mork_types::relay::Held;
use serde::{Deserialize, Serialize};

use super::{call, read_line, write_line};
use crate::jobs::preview::{self, Worker};
use crate::jobs::wall_proxy;

const STEP: Duration = Duration::from_millis(100);
const CONNECTS: Duration = Duration::from_secs(10);
const LONGEST: u64 = 64;

/// What it tells the Mini-Mork, one JSON value per line.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Told {
    Up,
    Ended(String),
}

pub fn main(args: &[String]) -> i32 {
    let [n, port, command] = args else { return usage() };
    let (Ok(n), Ok(port)) = (n.parse(), port.parse()) else { return usage() };
    match held(n, port, command) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("container-preview: {e}");
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!("usage: mork container-preview <start> <port> <command>");
    2
}

// INVARIANT: the command is started by this thread, which lasts as long as the process: it is ended with the thread.
fn held(n: u64, port: u16, command: &str) -> io::Result<()> {
    let mut mini = call()?;
    write_line(&mut mini, &Held { preview: n, carries: None })?;
    mini.read_exact(&mut [0])?;
    let mut worker = match Worker::run(&preview::logged("preview", LOG, command)) {
        Ok(w) => w,
        Err(e) => return write_line(&mut mini, &Told::Ended(format!("it couldn't start: {e}"))),
    };
    let mut asks = BufReader::new(mini.try_clone()?);
    let (tx, gone) = channel::<()>();
    std::thread::spawn(move || {
        while let Ok(Some(id)) = read_line::<u64>(&mut asks, LONGEST) {
            std::thread::spawn(move || carry(n, id, port));
        }
        drop(tx);
    });
    write_line(&mut mini, &Told::Up)?;
    while matches!(gone.recv_timeout(STEP), Err(RecvTimeoutError::Timeout)) {
        if let Some(status) = worker.exited() {
            let words = status.map_or_else(|e| format!("it couldn't be checked: {e}"), |s| s.to_string());
            return write_line(&mut mini, &Told::Ended(words));
        }
    }
    drop(worker);
    Ok(())
}

// The preview's server is asked first, so the Mini-Mork is never told of a connection that leads nowhere.
fn carry(n: u64, id: u64, port: u16) -> io::Result<()> {
    let near = |ip| TcpStream::connect_timeout(&SocketAddr::new(ip, port), CONNECTS);
    let server = near(Ipv4Addr::LOCALHOST.into()).or_else(|_| near(Ipv6Addr::LOCALHOST.into()));
    let mut mini: UnixStream = call()?;
    write_line(&mut mini, &Held { preview: n, carries: Some(id) })?;
    let server = server?;
    mini.read_exact(&mut [0])?;
    mini.write_all(b"\n")?;
    wall_proxy::relay(server, mini)
}
