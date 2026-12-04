// A rewrite under an existing memory file's name is likelier meant than a new file (fac-201).

use std::collections::BTreeSet;

pub(super) fn close(query: &BTreeSet<String>, name: &str, description: &str) -> bool {
    let existing = words(name, description);
    let overlap = query.intersection(&existing).count();
    // Three shared words and a third of the smaller set catch renamed lessons while
    // tolerating incidental vocabulary (fac-201).
    overlap >= 3 && overlap * 3 >= query.len().min(existing.len())
}

pub(super) fn words(name: &str, description: &str) -> BTreeSet<String> {
    let text = format!("{name} {description}").to_lowercase();
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| {
            word.chars().count() > 3
                && !matches!(*word, "that" | "this" | "with" | "from" | "when" | "then" | "have" | "only" | "into")
        })
        .map(str::to_owned)
        .collect()
}
