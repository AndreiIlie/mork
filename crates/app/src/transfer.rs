// `mork ctl` on an engine of another user: a `say`'s images are sent ahead of it, and a `file.get`'s copy is brought
// into a private file of the caller's.

use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use mork_core::ctl::request_line;
use mork_core::maintenance::upkeep::KEEP_JOBS;
use mork_engine::encoding::{base64, unbase64};
use mork_engine::jobs::published::{MAX_TOTAL_BYTES, read_bounded};
use mork_engine::{clock, door, files};
use mork_types::protocol::MAX_PIECE;
use serde_json::{Value, json};

use crate::ctl::{Link, exchange, print_answer, usage};

/// Sends the images a `say` names, all of them read first. A failure is printed, its exit code returned, and the
/// message must not be sent.
pub fn send_images(link: &mut Link, cmd: &Value, sent_as: Option<&str>) -> Result<(), i32> {
    let named: BTreeSet<&str> =
        cmd["say"]["images"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut remaining = MAX_TOTAL_BYTES;
    let mut images = Vec::new();
    for path in named {
        let bytes = File::open(path)
            .and_then(|f| read_bounded(f, remaining))
            .map_err(|e| usage(&format!("couldn't read the image {path}: {e}; no message was sent")))?;
        remaining -= bytes.len() as u64;
        images.push((path, bytes));
    }
    for (path, bytes) in images {
        // An empty file still goes, as one empty piece.
        let first = bytes.len().min(MAX_PIECE);
        for piece in std::iter::once(&bytes[..first]).chain(bytes[first..].chunks(MAX_PIECE)) {
            let cmd = json!({"say.image": {"image": path, "data": base64(piece)}});
            ask(link, &cmd, sent_as).map_err(|e| {
                let why = format!("the image {path} couldn't be sent, so no message was: {}", e.message);
                print_answer(Some(json!({"err": {"code": e.code, "message": why}})))
            })?;
        }
    }
    Ok(())
}

/// Brings the file a `file.get` copied for the caller here, and names it in `answer`, which becomes an error when
/// it can't be brought whole.
pub fn bring_file(link: &mut Link, cmd: &Value, sent_as: Option<&str>, answer: &mut Value) {
    if cmd["door"]["op"] != "file.get" {
        return;
    }
    let got = &answer["ok"]["door"];
    let name = got["file"].as_str().and_then(|f| Path::new(f).file_name());
    let (Some(action), Some(name), Some(size)) = (got["action"].as_str(), name, got["size"].as_u64()) else { return };
    let brought = fetch(link, action, size, sent_as).and_then(|bytes| {
        let kept = copies().and_then(|dir| keep(&dir.join(name), &bytes));
        kept.map_err(|e| format!("its copy can't be written: {e}"))
    });
    match brought {
        Ok(path) => answer["ok"]["door"]["file"] = json!(path),
        Err(why) => {
            let words = format!("{action} fetched the file, but it couldn't be brought to this account: {why}");
            *answer = json!({"err": {"code": "refused", "message": format!("{words}; ask for it again")}});
        }
    }
}

fn fetch(link: &mut Link, action: &str, size: u64, sent_as: Option<&str>) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < size {
        let cmd = json!({"door.file": {"action": action, "offset": bytes.len()}});
        let ok = ask(link, &cmd, sent_as).map_err(|e| e.message)?;
        let piece = &ok["door.file"];
        let data = piece["data"].as_str().and_then(unbase64).filter(|data| !data.is_empty());
        let data = data.filter(|_| piece["size"] == size).ok_or("Mork sent an incomplete piece of it")?;
        bytes.extend(data);
    }
    if bytes.len() as u64 != size {
        return Err("Mork sent more of it than its size".to_owned());
    }
    Ok(bytes)
}

fn copies() -> io::Result<PathBuf> {
    let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let cache = absolute("XDG_CACHE_HOME").or_else(|| absolute("HOME").map(|home| home.join(".cache")));
    Ok(cache.ok_or_else(|| io::Error::other("no HOME"))?.join("mork").join("door"))
}

// Kept as long as the engine's own copies are.
fn keep(path: &Path, bytes: &[u8]) -> io::Result<String> {
    let dir = path.parent().ok_or_else(|| io::Error::other("no parent folder"))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    for old in door::call::old_entries(dir, clock::now_ms() - KEEP_JOBS) {
        if old.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    files::write_whole_mode(path, bytes, 0o600)?;
    Ok(path.display().to_string())
}

pub(crate) struct Failed {
    pub code: String,
    pub message: String,
}

pub(crate) fn ask(link: &mut Link, cmd: &Value, sent_as: Option<&str>) -> Result<Value, Failed> {
    let failed = |code: &str, message: &str| Failed { code: code.to_owned(), message: message.to_owned() };
    let answer =
        exchange(link, &request_line(cmd, sent_as)).ok_or_else(|| failed("refused", "the connection to Mork ended"))?;
    if let Some(ok) = answer.get("ok") {
        return Ok(ok.clone());
    }
    let word = |field: &str| answer["err"][field].as_str().unwrap_or("refused");
    Err(failed(word("code"), word("message")))
}
