//! The engine's randomness (`core` has none, 1.12.1): job id salts and Claude session ids.

use std::io::{self, Read};
use std::path::Path;

use mork_types::{AgentKey, JobId};

/// Reads `N` random bytes from `/dev/urandom`, propagating any open or read error (fac-671).
pub fn bytes_exact<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut b))
        .map_err(|e| io::Error::new(e.kind(), format!("could not read /dev/urandom: {e}")))?;
    Ok(b)
}

/// Four hex digits' worth.
pub fn salt() -> io::Result<u16> {
    bytes_exact::<2>().map(u16::from_le_bytes)
}

pub(crate) fn job_id(now: i64, owner: &AgentKey, jobs: &Path) -> io::Result<JobId> {
    free_job_id(now, owner, jobs, salt)
}

// A folder already holding the id would be replayed as the new job's own, so the salt is drawn again.
fn free_job_id(
    now: i64,
    owner: &AgentKey,
    jobs: &Path,
    mut salt: impl FnMut() -> io::Result<u16>,
) -> io::Result<JobId> {
    loop {
        let id = mork_core::state::names::job_id(now, owner, salt()?);
        if !jobs.join(id.as_str()).exists() {
            return Ok(id);
        }
    }
}

/// A version-4 UUID, as Claude's `--session-id` takes it.
pub fn uuid() -> io::Result<String> {
    let mut b = bytes_exact::<16>()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fac954_a_job_id_whose_folder_exists_is_drawn_again() {
        let jobs = std::env::temp_dir().join(format!("fac954-{}", uuid().unwrap()));
        std::fs::create_dir_all(&jobs).unwrap();
        let owner = AgentKey::new("ex-1/builder");
        let mut salts = [7u16, 7, 9].into_iter();
        let mut draw = || Ok(salts.next().unwrap());
        let first = free_job_id(0, &owner, &jobs, &mut draw).unwrap();
        assert_eq!(first, mork_core::state::names::job_id(0, &owner, 7));
        std::fs::create_dir(jobs.join(first.as_str())).unwrap();
        let second = free_job_id(0, &owner, &jobs, &mut draw).unwrap();
        assert_eq!(second, mork_core::state::names::job_id(0, &owner, 9));
        std::fs::remove_dir_all(&jobs).unwrap();
    }
}
