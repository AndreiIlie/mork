//! The internals check (3.10.6), shared by the push and the branch names it accepts (fac-394).

use mork_types::config::Internals;

/// The internals check (3.10.6): the first thing `all` finds.
pub fn internals(cfg: &Internals, home_root: &str, text: &str) -> Option<String> {
    all(cfg, home_root, text).into_iter().next()
}

/// Everything the internals check refuses in `text`, each once: a path in Mork's home always, the hide
/// list's markers, `mork`, seat names and words when `[internals] hide` is on.
pub fn all(cfg: &Internals, home_root: &str, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    if cfg.hide {
        let lower = text.to_lowercase();
        for marker in ["Co-Authored-By:", "Generated with", "🤖"] {
            if lower.contains(&marker.to_lowercase()) {
                found.push(format!("`{marker}`"));
            }
        }
    }
    if !home_root.is_empty() && text.contains(home_root) {
        found.push("a path inside Mork's home".into());
    }
    if !cfg.hide {
        return found;
    }
    if whole(text, "mork") {
        found.push("`mork`".into());
    }
    for name in agent_names(text) {
        found.push(format!("the agent name `{name}`"));
    }
    for w in cfg.words.iter().filter(|w| whole(text, w)) {
        let word = format!("`{w}`");
        if !found.contains(&word) {
            found.push(word);
        }
    }
    found
}

/// Commits as `git log --format=%x00%h%n%B` prints them: each one's abbreviated hash and message.
pub fn split_log(log: &str) -> Vec<(String, String)> {
    log.split('\0')
        .filter_map(|chunk| {
            let (hash, message) = chunk.split_once('\n').unwrap_or((chunk, ""));
            (!hash.trim().is_empty()).then(|| (hash.trim().to_owned(), message.to_owned()))
        })
        .collect()
}

/// What `all` finds in each commit message, grouped by what it found, as one text naming every commit holding
/// it (fac-852): `` `mork` in abc1234, def5678; the agent name `reviewer-1` in abc1234``.
pub fn in_commits(cfg: &Internals, home_root: &str, commits: &[(String, String)]) -> Option<String> {
    let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
    for (hash, message) in commits {
        for hit in all(cfg, home_root, message) {
            match groups.iter_mut().find(|(h, _)| *h == hit) {
                Some((_, hashes)) => hashes.push(hash),
                None => groups.push((hit, vec![hash])),
            }
        }
    }
    let parts: Vec<String> = groups.iter().map(|(hit, hashes)| format!("{hit} in {}", hashes.join(", "))).collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

// Seat-name patterns (fac-95, fac-722): `reviewer-1`, `researcher-3`
// (a key's `web-1/foreman` is a configured word's).
fn agent_names(text: &str) -> Vec<&str> {
    let named = |w: &&str| {
        ["reviewer-", "researcher-"].iter().any(|role| {
            w.to_lowercase().strip_prefix(role).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    let mut names: Vec<&str> = text.split(|c: char| !(c.is_alphanumeric() || c == '-')).filter(named).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Whether the word occurs in any letter case, touching no alphanumeric character.
pub(crate) fn whole(text: &str, word: &str) -> bool {
    let (t, w) = (text.to_lowercase(), word.to_lowercase());
    if w.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(i) = t[from..].find(&w) {
        let at = from + i;
        let before = t[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = t[at + w.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        // A later candidate may start inside a rejected one.
        from = at + t[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}
