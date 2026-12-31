//! `mork container-build <folder>`: one build of Mork in a new Docker container, by the order in its folder. The commit's
//! archive goes in on the container's input, and what the build made comes back as plain files on its output.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::docker_attach::client::DockerClient;
use super::docker_attach::frame::{FrameReader, PrefixedReader, StreamKind};
use super::docker_attach::http::Upgraded;
use super::docker_attach::owned::{BUILD_LABEL, Build};
use super::docker_attach::{AttachError, rootless};
use crate::{clock, files};

/// The files of a build's folder: its order, the commit's archive, and a mark made before Docker is asked for anything.
pub const ORDER: &str = "order.json";
pub const SOURCE: &str = "source.tar";
const ASKED: &str = "asked";

// The most that a build may bring back: a release holds one program and a few hundred web files.
const MOST_BYTES: u64 = 512 << 20;
const MOST_FILES: usize = 10_000;
const MOST_LINE: usize = 4096;

// How a container ends by a kill, `docker kill` or the kernel's.
const KILLED: i64 = 137;

// Removing a build's many files can take Docker longer than one request may.
const REMOVALS: u32 = 4;
const REMOVAL_PAUSE: Duration = Duration::from_secs(10);

// Only the results go to the first output, each file after a line with its length and name; all else is the build's log.
const SCRIPT: &str = r#"set -eu
exec 3>&1 1>&2
at=$(mktemp -d)
mkdir "$at/src" "$at/out"
cd "$at/src"
tar -xmf -
exec 0</dev/null
cargo build --release --locked --target-dir "$at/target"
cp "$at/target/release/mork" "$at/out/mork"
"$at/out/mork" version --json >"$at/out/manifest.json"
if [ "$MORK_BUILD_WEB" = 1 ]; then
    npm --prefix web ci --prefer-offline --no-audit --no-fund
    npm --prefix web run build
    if [ -n "$(find web/dist ! -type f ! -type d)" ]; then
        echo "web/dist holds an entry that is neither a file nor a folder"
        exit 1
    fi
    cp -R web/dist "$at/out/web-dist"
fi
cd "$at/out"
find * -type f >"$at/list"
while IFS= read -r name; do
    printf 'file %s %s\n' "$(($(wc -c <"$name")))" "$name" >&3
    cat "$name" >&3
done <"$at/list"
printf 'end\n' >&3
"#;

/// What one build is made of, fixed when it is recorded: no later setting changes it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Order {
    pub commit: String,
    pub web: bool,
    /// The project's image, by name or ID, and the socket of the Docker that has it.
    pub image: String,
    pub docker: PathBuf,
    /// The name of the container and of its network.
    pub container: String,
    /// The job's `io/`, where the results go.
    pub io: PathBuf,
}

impl Order {
    pub fn read(folder: &Path) -> io::Result<Option<Self>> {
        files::read_json(&folder.join(ORDER))
    }
}

pub fn main(folder: &Path) -> i32 {
    let built = built(folder);
    // What stays now is removed once the job has settled.
    let _ = removed(folder);
    match built {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

// False when the build itself failed: its own last words are the reason.
fn built(folder: &Path) -> Result<bool, String> {
    let order = Order::read(folder).map_err(|e| format!("the build's order: {e}"))?.ok_or("the build has no order")?;
    let source = File::open(folder.join(SOURCE)).map_err(|e| format!("the commit's archive: {e}"))?;
    let docker = DockerClient::from_socket(order.docker.clone())?;
    rootless::check(&docker)??;
    let image_id = image_id(&docker, &order.image)?;
    File::create(folder.join(ASKED)).and_then(|f| f.sync_all()).map_err(|e| format!("the build's folder: {e}"))?;
    let name = &order.container;
    docker.ensure_network(name, BUILD_LABEL)?;
    let env = [format!("MORK_BUILD_COMMIT={}", order.commit), format!("MORK_BUILD_WEB={}", u8::from(order.web))];
    docker.create_build(Build { name, image_id: &image_id, script: SCRIPT, env: &env })?;
    let attached = docker.attach_raw(name)?;
    docker.start_container(name)?;
    let started = docker.inspect_container(name)?;
    if started.state.running {
        // Nothing of the commit has gone in yet.
        let pid = i32::try_from(started.state.pid).map_err(|_| format!("invalid pid {}", started.state.pid))?;
        rootless::limited(pid, &started.id)??;
    }
    followed(&docker, &order, attached, source)
}

pub(super) fn image_id(docker: &DockerClient, image: &str) -> Result<String, String> {
    let missing = || format!("Docker has no image `{image}`: build or load it there, since Mork never pulls one");
    docker.image_id(image)?.ok_or_else(missing)
}

fn followed(docker: &DockerClient, order: &Order, attached: Upgraded, mut source: File) -> Result<bool, String> {
    let mut to = attached.stream.try_clone().map_err(|e| e.to_string())?;
    let sender = std::thread::spawn(move || {
        io::copy(&mut source, &mut to)?;
        to.shutdown(Shutdown::Write)
    });
    let mut frames = FrameReader::new(PrefixedReader::new(attached.trailing, attached.stream));
    let mut results = Results::new(order);
    let mut wrong = None;
    while let Some(frame) = frames.next_frame()? {
        match frame.stream {
            StreamKind::Stderr => {
                io::stderr().write_all(&frame.payload).map_err(|e| format!("the build's log: {e}"))?
            }
            // Read to its end, so that the build's own failure is told rather than what it cut short.
            StreamKind::Stdout if wrong.is_none() => wrong = results.take(&frame.payload).err(),
            StreamKind::Stdout => {}
        }
    }
    if !succeeded(docker, &order.container, "build")? {
        return Ok(false);
    }
    if let Some(why) = wrong {
        return Err(why);
    }
    sender.join().map_err(|_| "the commit's archive wasn't sent")?.map_err(|e| format!("the commit's archive: {e}"))?;
    if results.next != Next::Nothing {
        return Err("the build's results ended early".into());
    }
    Ok(true)
}

/// Waits for the container of a `what` to end: false when its program failed, with its own last words as the reason.
pub(super) fn succeeded(docker: &DockerClient, name: &str, what: &str) -> Result<bool, String> {
    let exit = docker.wait_exit(name)?;
    if exit.oom_killed {
        return Err(format!("the {what}'s container ran out of memory"));
    }
    if let Some(e) = exit.error {
        return Err(format!("the {what}'s container failed: {e}"));
    }
    match exit.status_code {
        0 => Ok(true),
        // Its log doesn't say so.
        KILLED => Err(format!("the {what}'s container was killed")),
        _ => Ok(false),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Line,
    Bytes(u64),
    Nothing,
}

// Writes the files that the container names, and nothing it could name leads out of the job's `io/`.
struct Results<'a> {
    order: &'a Order,
    line: Vec<u8>,
    file: Option<File>,
    next: Next,
    files: usize,
    bytes: u64,
}

impl<'a> Results<'a> {
    fn new(order: &'a Order) -> Self {
        Self { order, line: Vec::new(), file: None, next: Next::Line, files: 0, bytes: 0 }
    }

    fn take(&mut self, mut bytes: &[u8]) -> Result<(), String> {
        while !bytes.is_empty() {
            match self.next {
                Next::Nothing => return Err("the build wrote more than its results".into()),
                Next::Line => {
                    let end = bytes.iter().position(|&b| b == b'\n');
                    self.line.extend_from_slice(&bytes[..end.unwrap_or(bytes.len())]);
                    if self.line.len() > MOST_LINE {
                        return Err("the build's results can't be read".into());
                    }
                    let Some(end) = end else { return Ok(()) };
                    bytes = &bytes[end + 1..];
                    let line = std::mem::take(&mut self.line);
                    self.started(&line)?;
                }
                Next::Bytes(left) => {
                    let now = usize::try_from(left).unwrap_or(usize::MAX).min(bytes.len());
                    if let Some(f) = self.file.as_mut() {
                        f.write_all(&bytes[..now]).map_err(|e| format!("the build's results: {e}"))?;
                    }
                    bytes = &bytes[now..];
                    let left = left - now as u64;
                    self.next = if left == 0 { Next::Line } else { Next::Bytes(left) };
                }
            }
        }
        Ok(())
    }

    fn started(&mut self, line: &[u8]) -> Result<(), String> {
        let line = std::str::from_utf8(line).map_err(|_| "the build's results can't be read")?;
        if line == "end" {
            self.next = Next::Nothing;
            return Ok(());
        }
        let told = line.strip_prefix("file ").and_then(|l| l.split_once(' '));
        let told = told.and_then(|(len, name)| Some((len.parse::<u64>().ok()?, name)));
        let (len, name) = told.ok_or("the build's results can't be read")?;
        if !is_result(name, self.order.web) {
            return Err(format!("the build brought back `{}`, which is no part of a release", name.escape_debug()));
        }
        (self.files, self.bytes) = (self.files + 1, self.bytes.saturating_add(len));
        if self.files > MOST_FILES || self.bytes > MOST_BYTES {
            return Err("the build brought back more than a release holds".into());
        }
        let to = self.order.io.join(name);
        let made = to.parent().map_or(Ok(()), std::fs::create_dir_all);
        let file = made.and_then(|()| OpenOptions::new().write(true).create_new(true).open(&to));
        self.file = Some(file.map_err(|e| format!("{}: {e}", to.display()))?);
        self.next = if len == 0 { Next::Line } else { Next::Bytes(len) };
        Ok(())
    }
}

fn is_result(name: &str, web: bool) -> bool {
    let plain = |part: &str| !matches!(part, "" | "." | "..") && !part.chars().any(char::is_control);
    match name.strip_prefix("web-dist/") {
        Some(rest) => web && rest.split('/').all(plain),
        None => matches!(name, "mork" | "manifest.json"),
    }
}

/// Removes what a build left: its container, their network, then its folder. The folder stays while Docker doesn't
/// answer for the other two.
pub fn removed(folder: &Path) -> Result<(), String> {
    if folder.join(ASKED).exists()
        && let Some(order) = Order::read(folder).map_err(|e| format!("{}: {e}", folder.display()))?
    {
        let docker = DockerClient::from_socket(order.docker)?;
        let name = &order.container;
        patiently(|| {
            container_gone(&docker, name, BUILD_LABEL)?;
            docker.remove_network(name, BUILD_LABEL)
        })?;
    }
    std::fs::remove_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))
}

pub(super) fn patiently(remove: impl Fn() -> Result<(), AttachError>) -> Result<(), String> {
    let mut tries = 1;
    while let Err(e) = remove() {
        if tries == REMOVALS {
            return Err(e.into());
        }
        tries += 1;
        clock::sleep(REMOVAL_PAUSE);
    }
    Ok(())
}

/// Removes the container that Mork made as `name` and marked with `label`, when Docker has it.
pub(super) fn container_gone(docker: &DockerClient, name: &str, label: &str) -> Result<(), AttachError> {
    // Another's container of that name is left alone.
    let ours = |docker: &DockerClient| -> Result<Option<String>, AttachError> {
        Ok(docker.find(name)?.filter(|c| c.labels.get(label).is_some_and(|l| l == name)).map(|c| c.id))
    };
    if let Some(id) = ours(docker)? {
        docker.remove_container(&id)?;
        if ours(docker)?.is_some() {
            return Err(AttachError::Protocol(format!("Docker still has the container {name}")));
        }
    }
    Ok(())
}
