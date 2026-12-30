// Files between the engine and a caller of another user, who can't read each other's: their bytes go over the
// caller's connection in pieces, a `say`'s images one way and an orchestrator's `file.get` copy the other.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use mork_types::protocol::{ErrorBody, ErrorCode, MAX_PIECE};
use mork_types::state::Sender;
use mork_types::{Command, JobId};
use serde_json::{Value, json};

use super::Engine;
use crate::encoding::{base64, unbase64};
use crate::jobs::published;
use crate::paths::Home;
use crate::sockets::Conn;
use crate::{door, files, random};

/// The images each open connection has sent for its next `say`, by the path it names them with.
pub type Uploads = BTreeMap<u64, Images>;
type Images = BTreeMap<String, Vec<u8>>;

const NAME_BYTES: usize = 100;

fn refused(words: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::Refused, words)
}

impl Engine {
    /// As [`Engine::decided`], with the files a caller of another user sends or asks for beside its commands.
    pub(super) fn carried(
        &mut self,
        conn: &Arc<Conn>,
        cmd: Command,
        from: Sender,
        job: Option<&JobId>,
    ) -> Result<Value, ErrorBody> {
        match cmd {
            Command::SayImage { .. } | Command::DoorFile { .. } if !conn.is_anothers() => {
                let words = "is only for a caller of another user than Mork's own: this one names and reads the paths";
                Err(refused(format!("`{}` {words}", cmd.name())))
            }
            Command::SayImage { image, data } => self.hold_image(conn.id, image, &data),
            Command::DoorFile { action, offset } => {
                let copy = door::call::copy_for(&self.opts.home, self.state.actions.get(action.as_str()), &from);
                let piece = copy.and_then(|f| piece_of(f, offset).map_err(|e| format!("its copy can't be read: {e}")));
                piece.map_err(|why| refused(format!("{action}: {why}")))
            }
            Command::Say { images: Some(_), .. } if conn.is_anothers() => self.say_held(conn.id, cmd, from, job),
            cmd @ (Command::CardAttach { .. }
            | Command::CardAttachFile { .. }
            | Command::CardDetach { .. }
            | Command::CardFiles { .. }) => self.attachment_command(conn.id, cmd, &from),
            other => self.decided(other, from, job),
        }
    }

    fn hold_image(&mut self, conn: u64, image: String, data: &str) -> Result<Value, ErrorBody> {
        let invalid = || ErrorBody::new(ErrorCode::Invalid, "`data` isn't padded base64");
        let bytes = unbase64(data).ok_or_else(invalid)?;
        let images = self.uploads.entry(conn).or_default();
        let others: usize = images.iter().filter(|(name, _)| **name != image).map(|(_, held)| held.len()).sum();
        let size = images.get(&image).map_or(0, Vec::len) + bytes.len();
        published::check_length(size as u64, published::MAX_TOTAL_BYTES.saturating_sub(others as u64))
            .map_err(|e| refused(format!("the image {image} can't be sent: {e}")))?;
        images.entry(image).or_default().extend(bytes);
        Ok(json!({"say.image": {"size": size}}))
    }

    // Its images are written before it is decided: a delivery hours later reads them from the home.
    fn say_held(&mut self, conn: u64, mut cmd: Command, from: Sender, job: Option<&JobId>) -> Result<Value, ErrorBody> {
        let held = self.uploads.remove(&conn).unwrap_or_default();
        let Command::Say { images: Some(images), .. } = &mut cmd else { return self.decided(cmd, from, job) };
        let mut kept = HashMap::new();
        let stored = images.iter_mut().try_for_each(|image| store(&self.opts.home, &held, &mut kept, image));
        let answer = stored.map_err(refused).and_then(|()| self.decided(cmd, from, job));
        if answer.is_err() {
            published::remove_copies(kept.into_values());
        }
        answer
    }
}

// Under a name of its own, so removing a refused message's copy never takes another message's.
fn store(home: &Home, held: &Images, kept: &mut HashMap<String, String>, image: &mut String) -> Result<(), String> {
    if !kept.contains_key(image) {
        let bytes = held.get(image).ok_or_else(|| {
            format!("the image {image} can't be sent: Mork runs as another user, and its bytes didn't come first")
        })?;
        let path = keep(home, image, bytes).map_err(|e| format!("the image {image} can't be kept: {e}"))?;
        kept.insert(image.clone(), path);
    }
    image.clone_from(&kept[image.as_str()]);
    Ok(())
}

fn keep(home: &Home, image: &str, bytes: &[u8]) -> io::Result<String> {
    let name = Path::new(image).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // The end of a long name, with its extension: a turn's copy puts its job before it.
    let from = (name.len().saturating_sub(NAME_BYTES)..name.len()).find(|i| name.is_char_boundary(*i)).unwrap_or(0);
    let path = home.pasted().join(format!("{}-{}", random::uuid()?, &name[from..]));
    std::fs::create_dir_all(home.pasted())?;
    files::write_whole_mode(&path, bytes, 0o600)?;
    Ok(path.display().to_string())
}

fn piece_of(mut file: File, offset: u64) -> io::Result<Value> {
    let size = file.metadata()?.len();
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(offset))?;
    file.take(MAX_PIECE as u64).read_to_end(&mut bytes)?;
    Ok(json!({"door.file": {"data": base64(&bytes), "size": size}}))
}
