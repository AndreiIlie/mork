// A turn's folder in its container, kept by its holder and read by each link: the CLI's input, its two output streams
// in pieces that are deleted once the host has them, and its end. The seat's own processes can write here too.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{clock, files};

/// The size of one piece of a stream, and how many of them wait for the host before the CLI does.
pub(super) const PIECE: u64 = 1 << 20;
const MOST: usize = 16;
/// The bytes one message carries at most.
pub(super) const CHUNK: usize = 48 << 10;
pub(super) const STEP: Duration = Duration::from_millis(25);
/// How often a link with nothing new says so.
pub(super) const BEAT: Duration = Duration::from_secs(5);

/// What the Mini-Mork tells a link, one JSON object per line.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Tell {
    /// The CLI's input from byte `at` on, in base64: what the holder already has of it is passed over.
    Input { at: u64, data: String },
    /// The input ends with what was sent.
    Close,
    /// End the CLI: its turn has reported, or it is stopped.
    End { reported: bool },
    /// The host has both streams on its disk up to here.
    Saved { out: u64, err: u64 },
}

/// What a link brings out, one JSON object per line.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Told {
    Out {
        at: u64,
        data: String,
    },
    Err {
        at: u64,
        data: String,
    },
    /// Nothing new, and the link lives.
    Here,
    /// Output that wasn't brought out yet is gone while the CLI runs: only the Mini-Mork knows whether another link has it.
    Gap,
    /// What the ended turn wrote of its card's review, as one pack from byte 0 on.
    Found {
        at: u64,
        data: String,
    },
    /// All of its output was brought out.
    Ended(Ended),
    /// Nobody recorded its end, and nobody will. `left` as [`Ended`] has it.
    Lost {
        what: String,
        left: Option<String>,
    },
}

/// How the CLI ended, with the length of both streams.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Ended {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub error: Option<String>,
    pub out: u64,
    pub err: u64,
    /// Why a copy of Vibe's login may still be there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
}

pub(super) struct TurnDir(pub PathBuf);

impl TurnDir {
    pub fn of(job: &str) -> io::Result<Self> {
        let home = std::env::var_os("HOME").filter(|h| Path::new(h).is_absolute());
        let home = home.ok_or_else(|| io::Error::other("the image's user has no absolute HOME"))?;
        Ok(Self(Path::new(&home).join(".mork/turns").join(job)))
    }
    /// Whether any turn's holder lives.
    pub fn any_held() -> io::Result<bool> {
        let turns = Self::of("")?.0;
        match std::fs::read_dir(turns) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
            Ok(mut all) => all.try_fold(false, |held, e| Ok(held || Self(e?.path()).held())),
        }
    }
    pub fn lock(&self) -> PathBuf {
        self.0.join("lock")
    }
    pub fn input(&self) -> PathBuf {
        self.0.join("in")
    }
    pub fn closed(&self) -> PathBuf {
        self.0.join("closed")
    }
    /// Asks the holder to end the CLI, by the words of the host's own such file.
    pub fn end(&self) -> PathBuf {
        self.0.join("end")
    }
    pub fn exit(&self) -> PathBuf {
        self.0.join("exit.json")
    }

    /// Whether its holder lives.
    pub fn held(&self) -> bool {
        File::open(self.lock()).is_ok_and(|f| matches!(mork_sys::lock_is_free(&f), Ok(false)))
    }

    pub fn ended(&self) -> Option<Ended> {
        files::read_json(&self.exit()).ok().flatten()
    }

    fn piece(&self, stream: &str, n: u64) -> PathBuf {
        self.0.join(format!("{stream}.{n}"))
    }

    fn pieces(&self, stream: &str) -> io::Result<Vec<u64>> {
        let names = std::fs::read_dir(&self.0)?.filter_map(|e| e.ok()?.file_name().into_string().ok());
        Ok(names.filter_map(|n| n.strip_prefix(stream)?.strip_prefix('.')?.parse().ok()).collect())
    }

    /// Deletes the pieces of `stream` that lie wholly before byte `at`.
    pub fn saved(&self, stream: &str, at: u64) {
        for n in self.pieces(stream).unwrap_or_default().into_iter().filter(|n| *n < at / PIECE) {
            let _ = std::fs::remove_file(self.piece(stream, n));
        }
    }
}

/// One stream as the holder writes it.
pub(super) struct Recorder<'a> {
    pub dir: &'a TurnDir,
    pub stream: &'static str,
    pub at: u64,
    pub file: Option<File>,
}

impl Recorder<'_> {
    /// Keeps `bytes`, waiting while the host is too far behind.
    pub fn keep(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            if self.at.is_multiple_of(PIECE) {
                while self.dir.pieces(self.stream)?.len() >= MOST {
                    clock::sleep(STEP);
                }
                let path = self.dir.piece(self.stream, self.at / PIECE);
                self.file = Some(OpenOptions::new().append(true).create_new(true).open(path)?);
            }
            let room = usize::try_from(PIECE - self.at % PIECE).unwrap_or(usize::MAX).min(bytes.len());
            let file = self.file.as_mut().ok_or_else(|| io::Error::other("no piece to write to"))?;
            file.write_all(&bytes[..room])?;
            self.at += room as u64;
            bytes = &bytes[room..];
        }
        Ok(())
    }
}

/// The next bytes of `stream` from byte `at` on: none when nothing more is there now.
pub(super) fn read_at(dir: &TurnDir, stream: &str, at: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut file = match File::open(dir.piece(stream, at / PIECE)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(bytes),
        Err(e) => return Err(e),
    };
    file.seek(SeekFrom::Start(at % PIECE))?;
    let left = (PIECE - at % PIECE).min(CHUNK as u64);
    file.take(left).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether the piece holding byte `at` is gone while a later one is there.
pub(super) fn is_gap(dir: &TurnDir, stream: &str, at: u64) -> bool {
    let all = dir.pieces(stream).unwrap_or_default();
    !all.contains(&(at / PIECE)) && all.iter().any(|n| *n > at / PIECE)
}
