// What a finding's folder says, and what the seats are told of these folders.

use std::fmt::Write as _;

use mork_types::card::Card;
use mork_types::reply::Finding;
use mork_types::review::Review;
use mork_types::review::registry::Entry;
use mork_types::state::Agent;

use super::{FOREMAN, shows, writer};
use crate::agents::reply::scrub;
use crate::reviews::findings::at;

/// How a finding's folder is written, told to every seat that writes one.
pub const WRITE: &str = "A finding is a folder. Its `finding.md`, text of at most 64 KiB, starts with three lines, `file: <path>`, `line: <a whole number from 1>` and `summary: <the problem>`, and what follows them is its proof. One that running something shows has that as `index.sh` beside it, always by that name: it checks the correct behaviour, so it fails on the buggy commit and passes once the finding is fixed. It is run from the clone's root, `sh .git/mork/findings/existing/<n>/index.sh`, also in other seats' clones: it reaches the code through its working folder, its own files beside itself (`$(dirname \"$0\")`), and writes to a temporary folder alone. One that reading the source settles has no script: its proof ends with the observable correct behaviour or fact that a fix must establish, never with how to fix it. A folder holds plain files and folders, no links; a turn brings out at most 64 MiB, 1000 entries and 8 levels of them.";

/// How the foreman's verdict names what it accepts.
pub const ACCEPT: &str = "Your `review-fail` names the findings it accepts in `accepted`, each by its number (`3`), or as `new/<name>` for a folder of your own that has no number yet. Leave `findings` empty: Mork fills it from the folders. Only a finding's author changes it: ask that reviewer to complete or correct its folder, and it does so under the same number. Mork takes no copy that you changed.";

/// What the builder is told of the folders of the findings it fixes.
pub const TO_FIX: &str = "Each finding's folder, as its reviewer has it too, is in your clone from this turn on: `.git/mork/findings/existing/<n>/`, <n> its number. Its `finding.md` holds the text above. Where it has an `index.sh`, read that first, as it is another seat's program and would run as you, then run it from your clone's root against your fix, `sh .git/mork/findings/existing/<n>/index.sh`: it was written to fail on the bug and pass once fixed. A finding without one ends its proof with the behaviour or fact that your fix must establish. Mork puts these folders back as they were before each turn: keep work of your own elsewhere.";

/// Reads a finding's `finding.md`: three labelled lines, then its proof. An error names everything it lacks.
pub fn finding(text: &str) -> Result<Finding, String> {
    let mut lines = text.lines();
    let mut value = |label: &str| scrub(lines.next().and_then(|l| l.strip_prefix(label)).unwrap_or_default());
    let (file, said, summary) = (value("file:"), value("line:"), value("summary:"));
    let line = said.parse::<u32>().unwrap_or_default();
    let proof = scrub(&lines.collect::<Vec<_>>().join("\n"));
    let lacks: Vec<&str> = [
        (file.is_empty(), "the first line must be `file: <path>`"),
        (line == 0, "the second line must be `line: <a whole number from 1>`"),
        (summary.is_empty(), "the third line must be `summary: <the problem>`"),
        (proof.is_empty(), "the proof must follow the first three lines"),
    ]
    .into_iter()
    .filter_map(|(lacks, words)| lacks.then_some(words))
    .collect();
    if lacks.is_empty() { Ok(Finding { file, line: i64::from(line), summary, proof }) } else { Err(lacks.join("; ")) }
}

/// The findings a review seat has in its clone, as its prompt lists them at every turn.
pub(crate) fn section(rc: &Card, a: &Agent) -> String {
    let Some((review, name)) = writer(Some(rc), &a.key).and_then(|(rc, name)| Some((rc.review.as_deref()?, name)))
    else {
        return String::new();
    };
    let shown: Vec<&Entry> = review.registry.entries.iter().filter(|e| shows(review, name, e)).collect();
    if shown.is_empty() {
        return String::new();
    }
    let whose = if name == FOREMAN {
        "Every finding of this review not settled yet"
    } else {
        "Your own findings not settled yet"
    };
    let mut out = format!(
        "\n## The findings in your clone\n\n{whose}, each in `.git/mork/findings/existing/<n>/`, <n> its number, as its author's last verdict had it:\n"
    );
    for e in shown {
        let Some(f) = e.finding() else { continue };
        let by = if name == FOREMAN { format!("{}, ", e.by) } else { String::new() };
        let _ = writeln!(out, "- #{} ({by}{}) {}: {}", e.n, stands(review, e), at(&f.file, f.line), f.summary);
    }
    out
}

fn stands(review: &Review, e: &Entry) -> String {
    let round = review.raised.iter().find(|x| x.n == e.n).map(|x| x.round);
    match (round, &e.accepted) {
        (Some(round), Some(hash)) if *hash == e.current => format!("accepted in round {round}"),
        (Some(round), Some(_)) => format!("accepted in round {round}, revised since"),
        _ => "not accepted".to_owned(),
    }
}
