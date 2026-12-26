//! A bundle that came out of a seat's container, checked before the bare mirror holds anything of it under a card's name.
//! Whoever writes in that container made it.

use std::path::Path;

use super::mirror::{FETCH, is_ancestor, rev};
use super::{GitError, git};
use crate::paths::Home;

/// The largest bundle taken.
pub const MOST: u64 = 512 << 20;

/// What a bundle must hold: `head` alone, under `name`, on top of `base`.
#[derive(Debug, Clone, Copy)]
pub struct Expected<'a> {
    pub name: &'a str,
    pub head: &'a str,
    pub base: &'a str,
}

/// Points `refs/cards/<card>` at the bundle's one commit, or refuses the bundle and moves nothing.
pub fn checked(home: &Home, mirror: &Path, bundle: &Path, card: &str, e: Expected<'_>) -> Result<String, GitError> {
    let refused = |why: String| GitError::Refused(format!("the bundle from the container isn't taken: {why}"));
    let io = |source| GitError::Io { path: bundle.to_path_buf(), source };
    let kind = std::fs::symlink_metadata(bundle).map_err(io)?;
    if !kind.is_file() || kind.len() > MOST {
        return Err(refused(format!("it is no file of at most {} MiB", MOST >> 20)));
    }
    let file = bundle.display().to_string();
    git(home, mirror, &["bundle", "verify", "-q", &file], FETCH)?;
    let heads = git(home, mirror, &["bundle", "list-heads", &file], FETCH)?;
    if heads.trim() != format!("{} {}", e.head, e.name) {
        return Err(refused(format!("it holds other refs than {} at the head its status named, {}", e.name, e.head)));
    }
    let into = format!("refs/mork/in/{card}");
    let spec = format!("+{}:{into}", e.name);
    let fetch = ["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", &file, &spec];
    let taken = git(home, mirror, &fetch, FETCH).and_then(|_| {
        let got = rev(home, mirror, &into).filter(|got| got == e.head);
        let got = got.ok_or_else(|| refused(format!("its commit isn't {}", e.head)))?;
        if !is_ancestor(home, mirror, e.base, &got) {
            return Err(refused(format!("{got} doesn't descend from the card's base {}", e.base)));
        }
        git(home, mirror, &["update-ref", &format!("refs/cards/{card}"), &got], FETCH)?;
        Ok(got)
    });
    let _ = git(home, mirror, &["update-ref", "-d", &into], FETCH);
    taken
}
