use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::thread;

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
