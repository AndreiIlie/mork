//! A failed suite's failing tests by file (fac-164): one built-in reader per runner, picked by
//! recognising its output, xtask's runs of libtest binaries and Jest's default reporter.

use std::collections::BTreeMap;

use mork_types::work::Failing;

/// What a Rust binary that failed without naming a failing test, killed or crashed, is listed as.
pub const NO_TEST: &str = "(the binary failed, naming no failing test)";

pub const XTASK: &str = "xtask: ";

/// The name and verdict from an xtask per-test update, before the binary repeats its output.
pub fn live_result(said: &str) -> Option<(&str, &str)> {
    said.split_once(": test ")?.1.rsplit_once(" ... ")
}

pub enum JestMarker<'a> {
    Pass(&'a str),
    Fail(&'a str),
    Summary,
    Totals,
}

/// Recognizes Jest's file headers and the two markers around its repeated failure list.
pub fn jest_marker(line: &str) -> Option<JestMarker<'_>> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("PASS ") {
        Some(JestMarker::Pass(rest))
    } else if let Some(rest) = line.strip_prefix("FAIL ") {
        Some(JestMarker::Fail(rest))
    } else if line == "Summary of all failing tests" {
        Some(JestMarker::Summary)
    } else {
        line.starts_with("Test Suites: ").then_some(JestMarker::Totals)
    }
}

/// A failed run's output read one line at a time for the failing tests it names (fac-970).
/// `packages` gives each Rust package's folder in the repository, for its binaries' files.
pub struct Reader<'a> {
    packages: &'a BTreeMap<String, String>,
    jest: Jest,
    xtask: Xtask,
}

impl<'a> Reader<'a> {
    pub fn new(packages: &'a BTreeMap<String, String>) -> Self {
        Self { packages, jest: Jest::default(), xtask: Xtask::default() }
    }

    /// Reads one line of the output, in the order it was printed.
    pub fn line(&mut self, line: &str) {
        let plain = unstyled(line);
        self.jest.line(&plain);
        self.xtask.line(&plain, self.packages);
    }

    /// The failing tests the lines named, each once, by file; none when no reader recognised them.
    pub fn finish(self) -> Option<Vec<Failing>> {
        let mut found = self.jest.finish().or_else(|| self.xtask.finish())?;
        let mut seen = std::collections::BTreeSet::new();
        found.retain(|f| seen.insert(f.clone()));
        Some(found)
    }
}

/// The list as the failure news gives it, each file once with its tests under it.
pub fn listed(failing: &[Failing]) -> String {
    let mut by: BTreeMap<&str, Vec<&Failing>> = BTreeMap::new();
    for f in failing {
        by.entry(f.file.as_str()).or_default().push(f);
    }
    let mut out = vec![format!("Failing tests, by file ({}):", failing.len())];
    for (file, tests) in by {
        out.push(file.to_owned());
        out.extend(tests.into_iter().map(|t| format!("  {}", t.test)));
    }
    out.join("\n")
}

/// `s` without its terminal colours: a runner that colours its output when it thinks a terminal
/// reads it still says the same words.
pub fn unstyled(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.next() == Some('[') {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    out
}

// xtask names a binary `<package> <its source, from the package's folder>`, its verdict printed
// before its output; a failed step that is no binary names no test, but rustdoc names its own.
#[derive(Default)]
struct Xtask {
    seen: bool,
    out: Vec<Failing>,
    file: Option<String>,
    named: bool,
}

impl Xtask {
    fn line(&mut self, l: &str, packages: &BTreeMap<String, String>) {
        if let Some(said) = l.strip_prefix(XTASK) {
            self.seen = true;
            if live_result(said).is_some() {
                return;
            }
            self.unnamed();
            self.named = false;
            self.file = said.split_once(": FAILED").and_then(|(what, _)| binary(what, packages));
        } else if let Some(d) = l.strip_prefix("test ").and_then(|t| t.strip_suffix(" ... FAILED")).and_then(doctest) {
            self.out.push(d);
        } else if let Some(f) = &self.file
            && let Some(test) = l.strip_prefix("test ").and_then(|t| t.strip_suffix(" ... FAILED"))
        {
            self.out.push(Failing { file: f.clone(), test: test.to_owned() });
            self.named = true;
        }
    }

    // A failed binary that named no failing test is listed as itself.
    fn unnamed(&mut self) {
        if let Some(f) = self.file.take().filter(|_| !self.named) {
            self.out.push(Failing { file: f, test: NO_TEST.to_owned() });
        }
    }

    fn finish(mut self) -> Option<Vec<Failing>> {
        self.unnamed();
        self.seen.then_some(self.out)
    }
}

// rustdoc's `<path>.rs - <item> (line N)`, or `- (line N)` for a crate's own docs, under its path
// whatever binary was named last.
fn doctest(t: &str) -> Option<Failing> {
    let (path, item) = t.split_once(".rs - ")?;
    (item.starts_with("(line ") || item.contains(" (line "))
        .then(|| Failing { file: format!("{path}.rs"), test: item.to_owned() })
}

// A package the repository doesn't name keeps the package beside its file.
fn binary(what: &str, packages: &BTreeMap<String, String>) -> Option<String> {
    let (package, src) = what.split_once(' ')?;
    if !src.ends_with(".rs") || src.contains(' ') {
        return None;
    }
    Some(match packages.get(package).map(String::as_str) {
        Some("") => src.to_owned(),
        Some(dir) => format!("{dir}/{src}"),
        None => format!("{package} {src}"),
    })
}

// Jest's default reporter heads each file `FAIL <path>`, maybe after a project's name and before
// its time, then each failed test `● Suite › test`; its summary repeats them.
#[derive(Default)]
struct Jest {
    seen: bool,
    out: Vec<Failing>,
    file: Option<String>,
}

impl Jest {
    fn line(&mut self, l: &str) {
        match jest_marker(l) {
            Some(JestMarker::Totals) => {
                self.seen = true;
                self.file = None;
            }
            Some(JestMarker::Fail(rest)) => {
                self.seen = true;
                self.file = path(rest);
            }
            Some(JestMarker::Pass(_) | JestMarker::Summary) => self.file = None,
            None => {
                if let (Some(f), Some(test)) = (&self.file, l.strip_prefix("  ● "))
                    && test != "Console"
                {
                    self.out.push(Failing { file: f.clone(), test: test.trim_end().to_owned() });
                }
            }
        }
    }

    fn finish(self) -> Option<Vec<Failing>> {
        self.seen.then_some(self.out)
    }
}

/// The test file a Jest `PASS` or `FAIL` line names after its word, without its project's name
/// before it or its time after it.
pub fn path(rest: &str) -> Option<String> {
    let rest = rest.trim();
    let rest = match rest.rfind(" (") {
        Some(i) if rest.ends_with(')') => rest.get(..i).unwrap_or(rest),
        _ => rest,
    };
    rest.split_whitespace().last().map(str::to_owned)
}
