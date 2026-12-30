use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use mork_types::job::Net;

use super::folder::JobDir;
use crate::config_checks::destination;

/// Runs the host side of one walled turn's proxy until its supervisor ends the job.
pub fn main(folder: &Path) -> i32 {
    match run(folder) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("wall-proxy: {e}");
            1
        }
    }
}

fn run(folder: &Path) -> io::Result<()> {
    let net = JobDir::new(folder).spec()?.and_then(|s| s.net).ok_or_else(|| io::Error::other("no network policy"))?;
    let home = folder.parent().and_then(Path::parent).ok_or_else(|| io::Error::other("no job home"))?;
    let policy = Arc::new(Policy { net, reserved: home.join(super::wall_ports::FILE) });
    let mut pair = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut threads = Vec::new();
    while let Some((label, listener)) = mork_sys::wall_bridge::recv_listener(pair.as_fd())? {
        let port = listener.local_addr()?.port();
        let forward = match label {
            0 => None,
            1 if policy.net.host_ports.contains(&port) => Some(port),
            _ => return Err(io::Error::other("unexpected wall listener")),
        };
        let policy = Arc::clone(&policy);
        threads.push(thread::Builder::new().spawn(move || serve(listener, forward, &policy))?);
    }
    pair.write_all(&[1])?;
    drop(pair);
    for handle in threads {
        handle.join().map_err(|_| io::Error::other("wall listener stopped"))??;
    }
    Ok(())
}

struct Policy {
    net: Net,
    reserved: PathBuf,
}

fn serve(listener: TcpListener, forward: Option<u16>, policy: &Arc<Policy>) -> io::Result<()> {
    for stream in listener.incoming() {
        let stream = stream?;
        let policy = Arc::clone(policy);
        thread::Builder::new().spawn(move || match forward {
            Some(port) => {
                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                if let Ok(Some(peer)) = super::wall_ports::connect(&policy.reserved, addr) {
                    let _ = relay(stream, peer);
                }
            }
            None => {
                let _ = tunnel(stream, &policy);
            }
        })?;
    }
    Ok(())
}

fn allowed<'a>(head: &'a [u8], entries: &[String]) -> Result<(&'a str, u16), String> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut headers);
    if !matches!(req.parse(head), Ok(httparse::Status::Complete(_))) || req.method != Some("CONNECT") {
        return Err("Only CONNECT to destinations listed in mork.toml domains is allowed".into());
    }
    let target = req.path.unwrap_or_default();
    let denied = || format!("Destination {target} is refused by mork.toml domains");
    let (host, port) = destination(target, None).ok_or_else(denied)?;
    let listed = entries
        .iter()
        .filter_map(|entry| destination(entry, Some(443)))
        .any(|(name, p)| p == port && name.eq_ignore_ascii_case(host));
    if listed { Ok((host, port)) } else { Err(denied()) }
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Local(SocketAddr),
    Remote(SocketAddr),
}

fn route(mut addr: SocketAddr, own: &[IpAddr], ports: &[u16]) -> Option<Route> {
    let ip = addr.ip().to_canonical();
    addr.set_ip(ip);
    if ip.is_loopback() || ip.is_unspecified() || own.contains(&ip) {
        return ports.contains(&addr.port()).then_some(Route::Local(addr));
    }
    Some(Route::Remote(addr))
}

enum Refused {
    Policy(String),
    Unavailable(io::Error),
}

fn connect(
    head: &[u8],
    policy: &Policy,
    resolve: impl FnOnce(&str, u16) -> io::Result<Vec<SocketAddr>>,
) -> Result<TcpStream, Refused> {
    let (host, port) = allowed(head, &policy.net.domains).map_err(Refused::Policy)?;
    let addresses = resolve(host, port).map_err(|_| Refused::Policy(format!("No usable address for {host}:{port}")))?;
    let own = mork_sys::interface_addresses().map_err(Refused::Unavailable)?;
    let mut failed = None;
    for route in addresses.into_iter().filter_map(|addr| route(addr, &own, &policy.net.host_ports)) {
        let result = match route {
            Route::Local(addr) => super::wall_ports::connect(&policy.reserved, addr),
            Route::Remote(addr) => TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map(Some),
        };
        match result {
            Ok(Some(s)) => return Ok(s),
            Ok(None) => continue,
            Err(e) => failed = Some(e),
        }
    }
    Err(failed.map_or_else(
        || Refused::Policy(format!("No usable address for {host}:{port} under mork.toml host_ports")),
        Refused::Unavailable,
    ))
}

fn tunnel(mut client: TcpStream, policy: &Policy) -> io::Result<()> {
    let Some((head, extra)) = crate::web::http::read_head_bytes(&mut client)? else { return Ok(()) };
    client.set_read_timeout(None)?;
    let mut peer = match connect(&head, policy, |host, port| Ok((host, port).to_socket_addrs()?.collect())) {
        Ok(s) => s,
        Err(e) => {
            let (status, reason) = match e {
                Refused::Policy(text) => ("403 Forbidden", text),
                Refused::Unavailable(e) => ("502 Bad Gateway", e.to_string()),
            };
            return write!(
                client,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reason}",
                reason.len()
            );
        }
    };
    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    peer.write_all(&extra)?;
    relay(client, peer)
}

/// A connection of either kind that [`relay`] copies.
pub(super) trait Duplex: Sync {
    fn end(&self, how: Shutdown) -> io::Result<()>;
}

impl Duplex for TcpStream {
    fn end(&self, how: Shutdown) -> io::Result<()> {
        self.shutdown(how)
    }
}

impl Duplex for UnixStream {
    fn end(&self, how: Shutdown) -> io::Result<()> {
        self.shutdown(how)
    }
}

/// Copies both ways until both sides have ended, passing on the end of either.
pub(super) fn relay<A: Duplex, B: Duplex>(a: A, b: B) -> io::Result<()>
where
    for<'a> &'a A: Read + Write,
    for<'a> &'a B: Read + Write,
{
    // Borrow both streams instead of cloning them so each relayed connection holds two descriptors, not four.
    relay_between(&a, &b)
}

/// As [`relay`], between streams that others may end too.
pub(super) fn relay_between<A: Duplex, B: Duplex>(a: &A, b: &B) -> io::Result<()>
where
    for<'a> &'a A: Read + Write,
    for<'a> &'a B: Read + Write,
{
    thread::scope(|scope| {
        let worker = thread::Builder::new().spawn_scoped(scope, || copy(a, b))?;
        copy(b, a);
        worker.join().map_err(|_| io::Error::other("relay stopped"))
    })
}

fn copy<A: Duplex, B: Duplex>(mut from: &A, mut to: &B)
where
    for<'a> &'a A: Read,
    for<'a> &'a B: Write,
{
    let how = if io::copy(&mut from, &mut to).is_ok() { Shutdown::Write } else { Shutdown::Both };
    let _ = to.end(how);
    if how == Shutdown::Both {
        let _ = from.end(how);
    }
}
