// `mork` in a container: sends the words with `--<name>-file`
// attachments (not bare `--file` citations), without reading command meaning so it can outlive the host's build.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::time::Duration;

use mork_engine::jobs::mini;
use mork_engine::{clock, random};
use mork_types::protocol::MAX_LINE;
use mork_types::relay::{self, File, Line, Request, Said, Sent};

const FIRST_WAIT: Duration = Duration::from_millis(100);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
const WARN_AFTER: Duration = Duration::from_secs(10);

/// Sends `words`, typed in a seat's container, over the container's socket; returns the command's exit code.
pub fn from_container(words: &[String]) -> i32 {
    let prepared = random::uuid().map_err(|e| e.to_string()).and_then(|id| {
        let mut line = sendable(&Sent { id: id.clone(), request: request(words) })?;
        line.push(b'\n');
        Ok((line, id))
    });
    match prepared {
        Ok((line, id)) => insist(|| call(&line, &id)),
        Err(e) => wrong(&format!("mork: {e}")),
    }
}

fn sendable(what: &impl serde::Serialize) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(what).map_err(|e| e.to_string())?;
    if body.len() > relay::MAX_BODY {
        return Err(format!("the command and its files are {} bytes, over {}", body.len(), relay::MAX_BODY));
    }
    Ok(body)
}

fn wrong(line: &str) -> i32 {
    let _ = writeln!(io::stderr().lock(), "{line}");
    2
}

fn request(words: &[String]) -> Request {
    // A bare `--file` names a path to cite, which travels as a word alone.
    let names_file = |w: &String| w.strip_prefix("--").is_some_and(|w| w.len() > "-file".len() && w.ends_with("-file"));
    let named = words.windows(2).filter(|w| names_file(&w[0])).map(|w| w[1].clone());
    let files: BTreeMap<String, File> = named.map(|path| (path.clone(), read_file(&path))).collect();
    let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default();
    Request { words: words.to_vec(), cwd, files }
}

fn read_file(path: &str) -> File {
    let mut text = String::new();
    let limit = MAX_LINE as u64 + 1;
    let read = if path == "-" {
        io::stdin().take(limit).read_to_string(&mut text)
    } else {
        std::fs::File::open(path).and_then(|f| f.take(limit).read_to_string(&mut text))
    };
    match read {
        Ok(n) if n > MAX_LINE => File::Unread("it is over 1 MiB".into()),
        Ok(_) => File::Text(text),
        Err(e) => File::Unread(e.to_string()),
    }
}

// The same request, by the same ID, until Mork answers it: the host gives a repeat the first one's outcome.
fn insist(ask: impl Fn() -> io::Result<Said>) -> i32 {
    let started = clock::instant();
    let (mut wait, mut warned) = (FIRST_WAIT, false);
    loop {
        let why = match ask() {
            Ok(Said::Done { out, err, code }) => return print(&out, &err, code),
            Ok(Said::Again(why) | Said::Waiting(why)) => why,
            Err(e) => e.to_string(),
        };
        if !warned && clock::elapsed(started) >= WARN_AFTER {
            warned = true;
            let _ = writeln!(io::stderr().lock(), "mork: no answer from the host yet ({why}); still trying");
        }
        clock::sleep(random::jittered(wait));
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

fn print(out: &str, err: &str, code: i32) -> i32 {
    let _ = io::stderr().lock().write_all(err.as_bytes());
    match io::stdout().lock().write_all(out.as_bytes()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => 0,
        Err(e) => wrong(&e.to_string()),
        Ok(()) => code,
    }
}

fn call(line: &[u8], id: &str) -> io::Result<Said> {
    let mut stream = mini::call()?;
    stream.write_all(line)?;
    answered(BufReader::new(stream), id)
}

fn answered(mut reader: impl BufRead, id: &str) -> io::Result<Said> {
    let mut line = Vec::new();
    let mut first = None;
    while reader.read_until(b'\n', &mut line)? > 0 {
        match serde_json::from_slice::<Line>(&line) {
            Ok(Line { id: of, said: Said::Waiting(why) }) if of == id => {
                let _ = writeln!(io::stderr().lock(), "mork ctl: {why}");
            }
            Ok(Line { id: of, said }) if of == id => return Ok(said),
            _ => {}
        }
        first.get_or_insert_with(|| String::from_utf8_lossy(&line).trim().to_owned());
        line.clear();
    }
    let status = first.unwrap_or_default();
    Err(io::Error::other(format!("the connection ended without Mork's answer: {status}")))
}
