//! Minimal HTTP/1.1 client and `Connection: Upgrade` hijack over a local Unix domain socket.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use super::AttachError;
use super::frame::PrefixedReader;

/// Maximum bytes accepted for a single HTTP response header block.
pub const MAX_HEAD: usize = 64 * 1024;
/// Maximum response body accepted for Docker JSON control calls (16 MiB).
pub const MAX_JSON_BODY: usize = 16 * 1024 * 1024;
/// Maximum response body accepted for Docker retained `/logs` calls (64 MiB).
pub const MAX_LOG_BODY: usize = 64 * 1024 * 1024;
/// Default timeout for control requests and upgrade handshakes.
pub const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);

/// Parsed non-upgraded HTTP/1.1 response from the local Docker daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// Returns the first header value matching `name` ASCII case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

/// Upgraded hijacked Docker attach stream plus any bytes buffered past `\r\n\r\n`.
pub struct Upgraded {
    pub stream: UnixStream,
    pub headers: Vec<(String, String)>,
    pub trailing: Vec<u8>,
}

impl Upgraded {
    /// Returns the first header value matching `name` ASCII case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

/// Sends one HTTP/1.1 request over the local Unix socket and reads its framed response body.
pub fn request(
    socket: &Path,
    method: &str,
    target: &str,
    body: Option<&[u8]>,
    max_body: usize,
    timeout: Option<Duration>,
) -> Result<Response, AttachError> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_write_timeout(Some(CONTROL_TIMEOUT))?;
    stream.set_read_timeout(timeout)?;
    write_request(&mut stream, method, target, body, false)?;
    let head = read_response_head(&mut stream, timeout)?;
    let body = read_response_body(stream, head.status, &head.headers, head.extra, max_body)?;
    Ok(Response { status: head.status, headers: head.headers, body })
}

/// Sends an HTTP/1.1 `Connection: Upgrade` (`Upgrade: tcp`) request and returns the hijacked stream.
pub fn upgrade_tcp(socket: &Path, method: &str, target: &str) -> Result<Upgraded, AttachError> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_write_timeout(Some(CONTROL_TIMEOUT))?;
    stream.set_read_timeout(Some(CONTROL_TIMEOUT))?;
    write_request(&mut stream, method, target, None, true)?;
    let head = read_response_head(&mut stream, Some(CONTROL_TIMEOUT))?;
    if head.status != 101 {
        let err_body =
            read_response_body(stream, head.status, &head.headers, head.extra, 64 * 1024).unwrap_or_default();
        return Err(docker_http_error(head.status, &err_body));
    }
    if find_header(&head.headers, "content-type")
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/vnd.docker.raw-stream"))
    {
        return Err(AttachError::UnsupportedContainer(
            "Docker daemon returned raw TTY stream instead of multiplexed non-TTY stream".into(),
        ));
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(Upgraded { stream, headers: head.headers, trailing: head.extra })
}

/// Extracts a readable Docker Engine error message from an HTTP error response body.
pub fn docker_http_error(status: u16, body: &[u8]) -> AttachError {
    let parsed = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message")?.as_str().map(str::to_owned))
        .filter(|m| !m.trim().is_empty());
    let message = parsed.unwrap_or_else(|| {
        let raw = String::from_utf8_lossy(body).trim().to_owned();
        if raw.is_empty() { format!("request failed with status {status}") } else { raw }
    });
    AttachError::Http { status, message }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

fn has_chunked_encoding(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))
        .flat_map(|(_, v)| v.split(','))
        .any(|tok| tok.trim().eq_ignore_ascii_case("chunked"))
}

fn write_request(
    stream: &mut UnixStream,
    method: &str,
    target: &str,
    body: Option<&[u8]>,
    upgrade: bool,
) -> io::Result<()> {
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\n");
    if upgrade {
        head.push_str("Connection: Upgrade\r\nUpgrade: tcp\r\nContent-Length: 0\r\n\r\n");
    } else {
        head.push_str("Connection: close\r\n");
        if let Some(payload) = body {
            head.push_str("Content-Type: application/json\r\n");
            head.push_str(&format!("Content-Length: {}\r\n\r\n", payload.len()));
        } else if method != "GET" && method != "HEAD" {
            head.push_str("Content-Length: 0\r\n\r\n");
        } else {
            head.push_str("\r\n");
        }
    }
    stream.write_all(head.as_bytes())?;
    if let Some(payload) = body {
        stream.write_all(payload)?;
    }
    stream.flush()
}

struct ResponseHead {
    status: u16,
    headers: Vec<(String, String)>,
    extra: Vec<u8>,
}

fn read_response_head(stream: &mut UnixStream, timeout: Option<Duration>) -> Result<ResponseHead, AttachError> {
    let start = crate::clock::instant();
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(limit) = timeout {
            let elapsed = crate::clock::elapsed(start);
            if elapsed >= limit {
                return Err(AttachError::Io(io::Error::new(io::ErrorKind::TimedOut, "Docker HTTP response timed out")));
            }
            stream.set_read_timeout(Some(limit.saturating_sub(elapsed)))?;
        }
        let n = match stream.read(&mut chunk) {
            Ok(0) => {
                return Err(AttachError::Protocol("Docker daemon closed connection before HTTP headers".into()));
            }
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(AttachError::Io(e)),
        };
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4) {
            if end > MAX_HEAD {
                return Err(AttachError::Protocol("Docker HTTP response headers too large".into()));
            }
            break end;
        }
        if buf.len() >= MAX_HEAD {
            return Err(AttachError::Protocol("Docker HTTP response headers too large".into()));
        }
    };
    let extra = buf.split_off(head_end);
    parse_response_head(&buf, extra)
}

fn parse_response_head(bytes: &[u8], extra: Vec<u8>) -> Result<ResponseHead, AttachError> {
    let mut raw = [httparse::EMPTY_HEADER; 64];
    let mut res = httparse::Response::new(&mut raw);
    match res.parse(bytes) {
        Ok(httparse::Status::Complete(_)) => {}
        _ => return Err(AttachError::Protocol("malformed HTTP response from Docker daemon".into())),
    }
    let status = res.code.ok_or_else(|| AttachError::Protocol("missing HTTP status code".into()))?;
    let mut headers = Vec::with_capacity(res.headers.len());
    for h in res.headers {
        let value = std::str::from_utf8(h.value)
            .map_err(|_| AttachError::Protocol("non-UTF-8 HTTP header from Docker daemon".into()))?
            .trim()
            .to_owned();
        headers.push((h.name.to_owned(), value));
    }
    Ok(ResponseHead { status, headers, extra })
}

fn read_response_body<R: Read>(
    stream: R,
    status: u16,
    headers: &[(String, String)],
    extra: Vec<u8>,
    max_body: usize,
) -> Result<Vec<u8>, AttachError> {
    if matches!(status, 100..=199 | 204 | 304) {
        return Ok(Vec::new());
    }
    let prefixed = PrefixedReader::new(extra, stream);
    if has_chunked_encoding(headers) {
        return read_chunked(BufReader::new(prefixed), max_body);
    }
    if let Some(cl) = find_header(headers, "content-length") {
        let len: usize =
            cl.parse().map_err(|_| AttachError::Protocol(format!("invalid Content-Length header `{cl}`")))?;
        if len > max_body {
            return Err(AttachError::Protocol(format!("Docker HTTP response body {len} exceeds {max_body}")));
        }
        let mut body = vec![0u8; len];
        let mut reader = prefixed;
        reader.read_exact(&mut body)?;
        return Ok(body);
    }
    read_to_end_bounded(prefixed, max_body)
}

fn read_to_end_bounded<R: Read>(mut reader: R, max_body: usize) -> Result<Vec<u8>, AttachError> {
    let mut body = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return Ok(body),
            Ok(n) => {
                if body.len() + n > max_body {
                    return Err(AttachError::Protocol(format!("Docker HTTP response body exceeds {max_body}")));
                }
                body.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(AttachError::Io(e)),
        }
    }
}

fn read_chunked<R: BufRead>(mut reader: R, max_body: usize) -> Result<Vec<u8>, AttachError> {
    let mut out = Vec::new();
    loop {
        let line = read_crlf_line(&mut reader)?;
        let size_hex = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| AttachError::Protocol(format!("invalid HTTP chunk size `{line}`")))?;
        if size == 0 {
            while !read_crlf_line(&mut reader)?.is_empty() {}
            return Ok(out);
        }
        if out.len().saturating_add(size) > max_body {
            return Err(AttachError::Protocol(format!("chunked HTTP body exceeds {max_body}")));
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader.read_exact(&mut out[start..])?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf)?;
        if crlf != *b"\r\n" {
            return Err(AttachError::Protocol("missing CRLF after HTTP chunk payload".into()));
        }
    }
}

fn read_crlf_line<R: BufRead>(reader: &mut R) -> Result<String, AttachError> {
    const MAX_LINE: u64 = 8 * 1024;
    let mut raw = Vec::new();
    let n = reader.take(MAX_LINE).read_until(b'\n', &mut raw)?;
    if n == 0 || !raw.ends_with(b"\r\n") {
        return Err(AttachError::Protocol("truncated or oversized CRLF line in chunked HTTP body".into()));
    }
    raw.truncate(raw.len() - 2);
    String::from_utf8(raw).map_err(|_| AttachError::Protocol("non-UTF-8 chunk header line".into()))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn decodes_chunked_body_with_extensions_and_trailers() {
        let raw = b"4;ext=1\r\nhell\r\n7\r\no world\r\n0\r\nX-Trailer: ok\r\n\r\n";
        let got = read_chunked(BufReader::new(Cursor::new(raw.as_slice())), 1024).unwrap();
        assert_eq!(got, b"hello world");
    }

    #[test]
    fn parses_content_length_and_no_content_bodies() {
        let headers = vec![("Content-Length".into(), "5".into())];
        let got = read_response_body(Cursor::new(b"lo".as_slice()), 200, &headers, b"hel".to_vec(), 1024).unwrap();
        assert_eq!(got, b"hello");

        let empty = read_response_body(Cursor::new(b"ignored".as_slice()), 204, &[], Vec::new(), 1024).unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn extracts_docker_json_error_message() {
        let err = docker_http_error(404, br#"{"message":"No such container: abc"}"#);
        assert!(matches!(err, AttachError::Http { status: 404, message } if message == "No such container: abc"));
    }
}
