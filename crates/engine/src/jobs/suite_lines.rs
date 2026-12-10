//! A suite's output read as lines in bounded memory (fac-970): a noisy run can't exhaust the engine,
//! whether its counts are read as it grows or its failures once it ended.

use std::io::Read;
use std::path::Path;

/// The most bytes of one line that are kept: the rest of a longer line is dropped.
pub const LINE: usize = 8192;
/// How many bytes one read of the output takes.
pub const READ: usize = 64 * 1024;

/// The bytes fed so far, split into lines, holding the unfinished line's first `LINE` bytes alone.
#[derive(Debug, Default)]
pub struct Lines {
    partial: Vec<u8>,
}

impl Lines {
    /// Gives `each` every line a `\n` ended in the bytes fed so far, without its line end.
    pub fn feed(&mut self, bytes: &[u8], each: &mut impl FnMut(&str)) {
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|&b| b == b'\n') {
            self.keep(&rest[..end]);
            self.give(each);
            rest = &rest[end + 1..];
        }
        self.keep(rest);
    }

    /// Gives `each` a last line that no `\n` ended.
    pub fn end(&mut self, each: &mut impl FnMut(&str)) {
        if !self.partial.is_empty() {
            self.give(each);
        }
    }

    fn keep(&mut self, bytes: &[u8]) {
        let room = LINE.saturating_sub(self.partial.len());
        self.partial.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }

    fn give(&mut self, each: &mut impl FnMut(&str)) {
        let line = self.partial.strip_suffix(b"\r").unwrap_or(&self.partial);
        each(&String::from_utf8_lossy(line));
        self.partial.clear();
    }
}

/// Gives `each` every line of `suite.out` under `io`, read to its end one piece at a time.
pub fn each_line(io: &Path, mut each: impl FnMut(&str)) -> std::io::Result<()> {
    let mut file = crate::files::regular_file_beneath(io, Path::new("suite.out"))?;
    let mut lines = Lines::default();
    let mut buf = vec![0; READ];
    loop {
        let n = read_some(&mut file, &mut buf)?;
        if n == 0 {
            lines.end(&mut each);
            return Ok(());
        }
        lines.feed(&buf[..n], &mut each);
    }
}

/// One read into `buf`, tried again when a signal interrupted it; 0 is the file's end.
pub fn read_some(file: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match file.read(buf) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            read => return read,
        }
    }
}
