//! Which card or place a word typed in the console names: by its form, then by the cards there are.

/// The known card IDs equal to a word when case is ignored.
pub type Cards<'a> = &'a dyn Fn(&str) -> Vec<String>;

pub(crate) enum Reading {
    /// `main`, a card or a place under one, its card spelled as the known card is.
    Target(String),
    /// Meant as a card ID, but in no form Mork gives one.
    Malformed,
    Text,
}

/// Reads a word where a card or a place may stand; the error names the cards it could be.
pub(crate) fn read(word: &str, cards: Cards<'_>) -> Result<Reading, String> {
    let card = word.split('/').next().unwrap_or(word);
    if word != "main" && !is_id(card) {
        if malformed(card) {
            return Ok(Reading::Malformed);
        }
        if !older_form(card) && cards(card).is_empty() {
            return Ok(Reading::Text);
        }
    }
    resolved(word, cards).map(Reading::Target)
}

/// The word with its card spelled as the known card is: exactly as typed, else the one match ignoring case.
pub(crate) fn resolved(word: &str, cards: Cards<'_>) -> Result<String, String> {
    let (card, rest) = word.split_at(word.find('/').unwrap_or(word.len()));
    let known = cards(card);
    if known.iter().any(|id| id == card) {
        return Ok(word.to_owned());
    }
    match known.as_slice() {
        [] => Ok(word.to_owned()),
        [only] => Ok(format!("{only}{rest}")),
        _ => Err(format!("`{card}` could be {}: type one exactly", known.join(" or "))),
    }
}

/// Whether a word has the form of a card's ID, one of an older build's included.
pub(crate) fn names_a_card(word: &str) -> bool {
    is_id(word) || (!malformed(word) && older_form(word))
}

// The forms Mork creates, in any case: a board card's, a PR review's, a look-back's and a branch review's.
fn is_id(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let numbered = |body: &str| body.rsplit_once('-').is_some_and(|(project, n)| project_name(project) && digits(n));
    word.split_once('-').is_some_and(|(prefix, n)| letters(prefix) && n.split('.').all(digits))
        || word.strip_prefix("pr-").is_some_and(numbered)
        || word.strip_prefix("lookback-").is_some_and(numbered)
        || word.strip_prefix("branch-").is_some_and(branch_review)
}

// A project's name can hold hyphens too, so any hyphen may be the one before the branch's slug.
fn branch_review(body: &str) -> bool {
    let slug = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    body.match_indices('-').any(|(i, _)| project_name(&body[..i]) && slug(&body[i + 1..]))
}

// The names `mork init` accepts.
fn project_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn malformed(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    ["pr-", "branch-", "lookback-"].iter().any(|prefix| word.starts_with(prefix))
        || word
            .split_once('-')
            .is_some_and(|(prefix, rest)| letters(prefix) && rest.starts_with(|c: char| c.is_ascii_digit()))
}

// Older builds gave IDs such as `review-ex-550`: as text, `/close review-ex-550` would close the room's card.
fn older_form(word: &str) -> bool {
    word.rsplit_once('-').is_some_and(|(prefix, n)| {
        !prefix.is_empty()
            && prefix.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && n.split('.').all(digits)
    })
}

fn letters(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic())
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
