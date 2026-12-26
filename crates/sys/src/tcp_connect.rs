use std::io;
use std::net::{SocketAddr, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd};
use std::time::Duration;

/// Starts a TCP connect without waiting for it, on a non-blocking stream: [`is_connected`] waits for its result, and
/// closing the stream gives it up.
pub fn start_connect(addr: &SocketAddr) -> io::Result<TcpStream> {
    let family = if addr.is_ipv4() { libc::AF_INET } else { libc::AF_INET6 };
    // SAFETY: socket takes integers only.
    let fd = unsafe { libc::socket(family, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
    if fd == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor socket just returned, owned by nothing else.
    let stream = unsafe { TcpStream::from_raw_fd(fd) };
    match addr {
        SocketAddr::V4(a) => {
            let to = libc::sockaddr_in {
                sin_family: libc::AF_INET as libc::sa_family_t,
                sin_port: a.port().to_be(),
                sin_addr: libc::in_addr { s_addr: u32::from_ne_bytes(a.ip().octets()) },
                sin_zero: [0; 8],
            };
            connect(&stream, &to)?;
        }
        SocketAddr::V6(a) => {
            let to = libc::sockaddr_in6 {
                sin6_family: libc::AF_INET6 as libc::sa_family_t,
                sin6_port: a.port().to_be(),
                sin6_flowinfo: a.flowinfo(),
                sin6_addr: libc::in6_addr { s6_addr: a.ip().octets() },
                sin6_scope_id: a.scope_id(),
            };
            connect(&stream, &to)?;
        }
    }
    Ok(stream)
}

fn connect<T>(stream: &TcpStream, to: &T) -> io::Result<()> {
    // SAFETY: connect reads `to`, a live socket address of the size we pass, and keeps no pointer.
    let r =
        unsafe { libc::connect(stream.as_raw_fd(), std::ptr::from_ref(to).cast(), size_of::<T>() as libc::socklen_t) };
    if r == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EINPROGRESS) { Ok(()) } else { Err(err) }
}

/// Waits up to `limit` for the result of a [`start_connect`]: `Ok(false)` while it is pending, its error once it failed.
pub fn is_connected(stream: &TcpStream, limit: Duration) -> io::Result<bool> {
    let mut wait = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
    let ms = i32::try_from(limit.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: poll reads and writes the one live pollfd, and keeps no pointer.
    match unsafe { libc::poll(&raw mut wait, 1, ms) } {
        0 => Ok(false),
        -1 => {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(err) }
        }
        _ => stream.take_error()?.map_or(Ok(true), Err),
    }
}
