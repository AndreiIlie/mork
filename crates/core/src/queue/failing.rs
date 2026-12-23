//! A failed suite's failing tests by file (fac-164), read from Jest's default reporter.

use std::collections::BTreeMap;

use mork_types::work::Failing;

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
#[derive(Default)]
pub struct Reader {
    jest: Jest,
}

impl Reader {
    /// Reads one line of the output, in the order it was printed.
    pub fn line(&mut self, line: &str) {
        self.jest.line(&unstyled(line));
    }

    /// The failing tests the lines named, each once, by file; none when the output isn't Jest's.
    pub fn finish(self) -> Option<Vec<Failing>> {
        let mut found = self.jest.finish()?;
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
