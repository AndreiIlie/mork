use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};

fn invalid() -> io::Error {
    io::Error::other("invalid Git reference")
}

fn sha(value: &str) -> io::Result<mork_types::Sha> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(mork_types::Sha::new(value))
    } else {
        Err(invalid())
    }
}

fn line(input: &mut impl BufRead, buf: &mut String) -> io::Result<usize> {
    buf.clear();
    let n = input.take(8192).read_line(buf)?;
    if n == 8192 { Err(invalid()) } else { Ok(n) }
}

pub(super) fn head(open: impl Fn(&str) -> io::Result<File>) -> io::Result<mork_types::Sha> {
    let mut name = "HEAD".to_owned();
    let mut buf = String::new();
    for _ in 0..6 {
        let file = match open(&name) {
            Ok(f) => f,
            Err(e) if name != "HEAD" && e.kind() == io::ErrorKind::NotFound => {
                return packed(open("packed-refs")?, &name);
            }
            Err(e) => return Err(e),
        };
        line(&mut BufReader::new(file), &mut buf)?;
        let value = buf.trim_end();
        let Some(reference) = value.strip_prefix("ref: ") else { return sha(value) };
        if !reference.starts_with("refs/") || reference.split('/').any(|p| p.is_empty() || p.starts_with('.')) {
            return Err(invalid());
        }
        name = reference.to_owned();
    }
    Err(invalid())
}

fn packed(file: File, name: &str) -> io::Result<mork_types::Sha> {
    let mut buf = String::new();
    let mut packed = BufReader::new(file);
    while line(&mut packed, &mut buf)? != 0 {
        if let Some((id, reference)) = buf.trim_end().split_once(' ')
            && reference == name
        {
            return sha(id);
        }
    }
    Err(invalid())
}
