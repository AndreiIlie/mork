// Whether this machine's glibc has every version that a program built elsewhere must find, read from the files alone:
// the program never runs. Missing other libraries and processor features aren't seen here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const LOAD: u64 = 1;
const DYNAMIC: u64 = 2;
const INTERPRETER: u64 = 3;

const STRINGS: u64 = 5;
const DEFINED: u64 = 0x6fff_fffc;
const DEFINED_COUNT: u64 = 0x6fff_fffd;
const NEEDED: u64 = 0x6fff_fffe;
const NEEDED_COUNT: u64 = 0x6fff_ffff;

// The loader only warns about a missing version with this flag.
const WEAK: u64 = 2;

// Far above what any program or glibc lists.
const MOST_ENTRIES: u64 = 4096;

/// Refuses a program that can't start here because this machine's glibc lacks a version it strictly needs.
pub(super) fn check(program: &Path) -> Result<(), String> {
    let bytes = std::fs::read(program).map_err(|e| format!("{}: {e}", program.display()))?;
    let elf = Elf::read(&bytes).ok_or("the binary built isn't a readable 64-bit little-endian ELF program")?;
    // Linked statically, it needs no library of the host's.
    let Some(interpreter) = &elf.interpreter else { return Ok(()) };
    let needed = elf.needed().ok_or("the versions that the binary built needs can't be read")?;
    // Glibc's libraries stand beside its loader.
    let loader = std::fs::canonicalize(interpreter)
        .map_err(|e| format!("the binary built starts with {interpreter}, which this machine lacks: {e}"))?;
    let beside = loader.parent().unwrap_or(Path::new("/"));
    for (library, versions) in needed {
        let at = beside.join(&library);
        let has =
            std::fs::read(&at).map_err(|e| format!("the binary built needs {library}, and {}: {e}", at.display()))?;
        let has = Elf::read(&has).and_then(|e| e.defined());
        let has = has.ok_or_else(|| format!("the versions that {} has can't be read", at.display()))?;
        if let Some(lacks) = versions.iter().find(|v| !has.contains(*v)) {
            return Err(format!(
                "the binary built needs {lacks} of {library}, which this machine's {} doesn't have: build in an image \
                 whose glibc is no newer than this machine's",
                at.display()
            ));
        }
    }
    Ok(())
}

struct Elf<'b> {
    bytes: &'b [u8],
    // Where each loaded part is in memory and in the file, and its length there.
    loads: Vec<(u64, u64, u64)>,
    dynamic: BTreeMap<u64, u64>,
    interpreter: Option<String>,
}

impl<'b> Elf<'b> {
    fn read(bytes: &'b [u8]) -> Option<Self> {
        if !bytes.starts_with(b"\x7fELF\x02\x01") {
            return None;
        }
        let mut elf = Self { bytes, loads: Vec::new(), dynamic: BTreeMap::new(), interpreter: None };
        let (table, size, count) = (elf.number(32, 8)?, elf.number(54, 2)?, elf.number(56, 2)?);
        for n in 0..count {
            let at = table.checked_add(n * size)?;
            let (from, memory, len) = (elf.number(at + 8, 8)?, elf.number(at + 16, 8)?, elf.number(at + 32, 8)?);
            match elf.number(at, 4)? {
                LOAD => elf.loads.push((memory, from, len)),
                DYNAMIC => elf.read_dynamic(from, len)?,
                INTERPRETER => elf.interpreter = Some(elf.text(from)?),
                _ => {}
            }
        }
        Some(elf)
    }

    fn read_dynamic(&mut self, from: u64, len: u64) -> Option<()> {
        for n in 0..len / 16 {
            let at = from.checked_add(n * 16)?;
            let tag = self.number(at, 8)?;
            if tag == 0 {
                break;
            }
            self.dynamic.insert(tag, self.number(at + 8, 8)?);
        }
        Some(())
    }

    // The little-endian number of `len` bytes at `at` in the file.
    fn number(&self, at: u64, len: usize) -> Option<u64> {
        let at = usize::try_from(at).ok()?;
        let bytes = self.bytes.get(at..at.checked_add(len)?)?;
        Some(bytes.iter().rev().fold(0, |sum, b| (sum << 8) | u64::from(*b)))
    }

    fn text(&self, at: u64) -> Option<String> {
        let rest = self.bytes.get(usize::try_from(at).ok()?..)?;
        let end = rest.iter().position(|&b| b == 0)?;
        String::from_utf8(rest[..end].to_vec()).ok()
    }

    // Where the table of a dynamic entry is in the file.
    fn table(&self, tag: u64) -> Option<u64> {
        let memory = *self.dynamic.get(&tag)?;
        let part = self.loads.iter().find(|(at, _, len)| memory.checked_sub(*at).is_some_and(|d| d < *len))?;
        part.1.checked_add(memory - part.0)
    }

    fn name(&self, offset: u64) -> Option<String> {
        self.text(self.table(STRINGS)?.checked_add(offset)?)
    }

    // The glibc versions it can't start without, by library: one library's may be weak where another's isn't.
    fn needed(&self) -> Option<BTreeMap<String, BTreeSet<String>>> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let Some(count) = self.dynamic.get(&NEEDED_COUNT) else { return Some(out) };
        let mut at = self.table(NEEDED)?;
        for _ in 0..limited(*count)? {
            let library = self.name(self.number(at + 4, 4)?)?;
            let mut version = at.checked_add(self.number(at + 8, 4)?)?;
            for _ in 0..limited(self.number(at + 2, 2)?)? {
                let name = self.name(self.number(version + 8, 4)?)?;
                if self.number(version + 4, 2)? & WEAK == 0 && name.starts_with("GLIBC_") {
                    out.entry(library.clone()).or_default().insert(name);
                }
                version = version.checked_add(self.number(version + 12, 4)?)?;
            }
            at = at.checked_add(self.number(at + 12, 4)?)?;
        }
        Some(out)
    }

    fn defined(&self) -> Option<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        let mut at = self.table(DEFINED)?;
        for _ in 0..limited(*self.dynamic.get(&DEFINED_COUNT)?)? {
            // The first name is the version's own, the rest are what it builds on.
            let name = at.checked_add(self.number(at + 12, 4)?)?;
            out.insert(self.name(self.number(name, 4)?)?);
            at = at.checked_add(self.number(at + 16, 4)?)?;
        }
        Some(out)
    }
}

fn limited(count: u64) -> Option<u64> {
    (count <= MOST_ENTRIES).then_some(count)
}
