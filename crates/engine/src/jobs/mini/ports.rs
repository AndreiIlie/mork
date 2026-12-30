// The host's loopback ports on a container's own: the listeners of its first process, and the host's end of each
// connection, which goes over the socket of its requests.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use mork_types::config::Ports;
use mork_types::relay::Reach;

use super::{call, write_line};
use crate::clock;
use crate::jobs::{wall_ports, wall_proxy};

/// Opens each port of `words` on the container's loopback, and carries its connections from then on.
pub(super) fn listen(words: &[String]) -> io::Result<()> {
    let ports: Vec<Ports> =
        words.iter().map(|w| Ports::parse(w)).collect::<Result<_, _>>().map_err(io::Error::other)?;
    let open = |port: u16| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port));
        listener.map(|l| (l, port)).map_err(|e| io::Error::other(format!("127.0.0.1:{port} can't be opened: {e}")))
    };
    let listeners: Vec<(TcpListener, u16)> = Ports::each(&ports).into_iter().map(open).collect::<io::Result<_>>()?;
    for (listener, port) in listeners {
        std::thread::Builder::new().spawn(move || accept(&listener, port))?;
    }
    Ok(())
}

fn accept(listener: &TcpListener, port: u16) {
    for stream in listener.incoming() {
        // Without a thread or a file left, the connection is dropped and the next one tried.
        let carried = stream.and_then(|s| {
            std::thread::Builder::new().spawn(move || {
                let _ = carry(s, port);
            })
        });
        if carried.is_err() {
            clock::sleep(Duration::from_millis(100));
        }
    }
}

fn carry(client: TcpStream, port: u16) -> io::Result<()> {
    let mut host = call()?;
    write_line(&mut host, &Reach { port })?;
    host.read_exact(&mut [0])?;
    wall_proxy::relay(client, host)
}

/// The host's end of a connection to the card's preview: `socket` is its builder's, there only while the preview is, and
/// brings the byte that accepts it.
pub(super) fn reach_preview(client: UnixStream, socket: &Path) -> io::Result<()> {
    let peer = UnixStream::connect(socket)?;
    client.set_read_timeout(None)?;
    client.set_write_timeout(None)?;
    wall_proxy::relay(client, peer)
}

/// The host's end: connects to `port` unless Mork protects it at this moment, as `reserved` says.
pub(super) fn reach(mut client: UnixStream, port: u16, reserved: &Path) -> io::Result<()> {
    let Some(peer) = wall_ports::connect(reserved, SocketAddr::from((Ipv4Addr::LOCALHOST, port)))? else {
        return Ok(());
    };
    client.write_all(b"\n")?;
    client.set_read_timeout(None)?;
    client.set_write_timeout(None)?;
    wall_proxy::relay(client, peer)
}
