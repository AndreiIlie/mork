//! The door's leak check (fac-1): credential values are masked before any text is kept or sent,
//! however short, escaped or cut at a bound.

use serde_json::Value;

/// What a secret becomes.
pub const MASK: &str = "‹secret›";

// A text still changing after this many decodings is withheld, never sent unchecked.
const DEPTH: usize = 16;
const WITHHELD: &str = "‹withheld: escaped too deeply to check›";

const TAIL: usize = 3;

const SECRET_KEYS: [&str; 7] = ["pass", "pwd", "secret", "token", "key", "auth", "credential"];
const PLAIN_KEYS: [&str; 4] = ["auth_database", "credentials_file", "credentials_key", "credentials_format"];

/// The values to mask, longest first.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    values: Vec<String>,
}

impl Redactor {
    /// Adds a value, and its written forms in JSON and in MySQL's batch output.
    pub fn add(&mut self, value: &str) {
        let v = value.trim();
        if v.is_empty() {
            return;
        }
        let json = serde_json::to_string(v).unwrap_or_default();
        let json = json.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v);
        let tsv = v.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n");
        for form in [v.to_owned(), json.to_owned(), tsv] {
            if !self.values.contains(&form) {
                self.values.push(form);
            }
        }
        self.values.sort_by_key(|x| std::cmp::Reverse(x.len()));
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Every value it masks, each written form included.
    pub fn values(&self) -> &[String] {
        &self.values
    }

    /// A text with every secret masked.
    pub fn mask(&self, text: &str) -> String {
        let mut t = text.to_owned();
        for v in &self.values {
            if t.contains(v.as_str()) {
                t = t.replace(v.as_str(), MASK);
            }
        }
        t
    }

    /// A text cut at a bound, masked: a tail that begins a secret goes too.
    pub fn mask_cut(&self, text: &str) -> String {
        let mut t = self.mask(text);
        for v in &self.values {
            // A byte bound inside a character leaves U+FFFD after the secret's start.
            let kept = t.trim_end_matches('\u{fffd}').len();
            let start = t[..kept].char_indices().map(|(i, _)| i).find(|i| {
                let tail = &t[*i..kept];
                tail.len() >= TAIL.min(v.len()) && tail.len() < v.len() && v.starts_with(tail)
            });
            if let Some(i) = start {
                t.truncate(i);
                t.push_str(MASK);
            }
        }
        t
    }

    /// A JSON value with every string, key and number that is a secret masked.
    pub fn mask_value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.mask_text(s, false)),
            Value::Number(n) if self.values.contains(&n.to_string()) => Value::String(MASK.into()),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.mask_value(x)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, x)| (self.mask_text(k, false), self.mask_value(x))).collect())
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => v.clone(),
        }
    }

    /// Masks a text as written and, where JSON escapes at any depth spell a secret, at every decoded
    /// depth. A text escaped deeper than can be checked is withheld.
    pub fn mask_text(&self, text: &str, cut: bool) -> String {
        let m = |t: &str| if cut { self.mask_cut(t) } else { self.mask(t) };
        let masked = m(text);
        let mut decoded = masked.clone();
        let mut hid = false;
        for _ in 0..DEPTH {
            let next = decode(&decoded, cut);
            if next == decoded {
                return if hid { decoded } else { masked };
            }
            decoded = m(&next);
            hid |= decoded != next;
        }
        WITHHELD.to_owned()
    }

    /// Masks JSON output (a document, or one per line) by its decoded values, so no escape spells a
    /// secret past it. A line that isn't JSON is masked with its escapes decoded.
    pub fn mask_json(&self, text: &str) -> String {
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            return self.mask_value(&v).to_string();
        }
        let mut out = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let body = line.trim_end_matches('\n');
            match serde_json::from_str::<Value>(body) {
                Ok(v) => out.push_str(&self.mask_value(&v).to_string()),
                Err(_) => out.push_str(&self.mask_text(body, true)),
            }
            out.push_str(&line[body.len()..]);
        }
        out
    }

    /// MySQL's batch output masked cell by cell: each cell checked with its escapes decoded, a changed
    /// one written back escaped, so no row or column boundary moves; a cut output's last cell as cut.
    pub fn mask_tsv(&self, text: &str, cut: bool) -> String {
        let rows: Vec<&str> = text.split('\n').collect();
        let last = rows.len().saturating_sub(1);
        let row = |(i, r): (usize, &&str)| {
            let cells: Vec<&str> = r.split('\t').collect();
            let end = cells.len().saturating_sub(1);
            let cell = |(j, c): (usize, &&str)| self.mask_cell(c, cut && i == last && j == end);
            cells.iter().enumerate().map(cell).collect::<Vec<_>>().join("\t")
        };
        rows.iter().enumerate().map(row).collect::<Vec<_>>().join("\n")
    }

    fn mask_cell(&self, cell: &str, cut: bool) -> String {
        // A registered secret can match the wire spelling instead of the decoded cell.
        let cell = if cut { self.mask_cut(cell) } else { self.mask(cell) };
        let decoded = unescape_tsv(&cell);
        let masked = self.mask_text(&decoded, cut);
        if masked == decoded { cell } else { escape_tsv(&masked) }
    }

    /// Both sets of secrets.
    pub fn merged(mut self, other: &Self) -> Self {
        for v in &other.values {
            if !self.values.contains(v) {
                self.values.push(v.clone());
            }
        }
        self.values.sort_by_key(|x| std::cmp::Reverse(x.len()));
        self
    }
}

/// Whether a field's name says its value is a secret.
pub(crate) fn secret_key(k: &str) -> bool {
    let key = k.trim().trim_matches('"').to_lowercase();
    !PLAIN_KEYS.contains(&key.as_str()) && SECRET_KEYS.iter().any(|s| key.contains(s))
}

/// A URI's password, as written in it.
pub(crate) fn uri_password(v: &str) -> Option<String> {
    let rest = v.split_once("://")?.1;
    let auth = rest.split(['/', '?', '#']).next()?.rsplit_once('@')?.0;
    auth.split_once(':').map(|(_, p)| p.to_owned()).filter(|p| !p.is_empty())
}

/// A MySQL batch output cell's escapes decoded: `\0`, `\t`, `\n` and `\\`; any other backslash kept.
pub(crate) fn unescape_tsv(f: &str) -> String {
    let mut out = String::with_capacity(f.len());
    let mut chars = f.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

// As MySQL's batch mode writes a cell, so a rewritten cell splits where the server's did.
fn escape_tsv(v: &str) -> String {
    v.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\0', "\\0")
}

// A text cut at a bound drops an escape it ends inside, which spells nothing yet, so its tail
// still shows the start of a secret.
fn decode(s: &str, cut: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        if cut && cut_inside(chars.as_str()) {
            break;
        }
        match chars.next() {
            // A malformed `\u` keeps what follows, which may be an escape of its own.
            Some('u') => match hex4(chars.as_str()) {
                Some(hi) => {
                    chars.nth(3);
                    out.push(surrogate(hi, &mut chars).unwrap_or('\u{fffd}'));
                }
                None => out.push_str("\\u"),
            },
            Some(e @ ('"' | '\\' | '/')) => out.push(e),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

// Exactly four hex digits, as JSON writes them: no sign, no fewer.
fn hex4(s: &str) -> Option<u32> {
    let h = s.get(..4).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    u32::from_str_radix(h, 16).ok()
}

// Whether the text ends inside the escape after this backslash: a lone `\`, a `\u` short of four
// digits, or a high surrogate short of its low half.
fn cut_inside(rest: &str) -> bool {
    let short = |r: &str| r.len() < 5 && r.strip_prefix('u').is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    if rest.is_empty() || short(rest) {
        return true;
    }
    let Some(hi) = rest.strip_prefix('u').and_then(hex4) else { return false };
    let low = rest.get(5..).unwrap_or_default();
    (0xD800..0xDC00).contains(&hi)
        && (low.is_empty() || low.strip_prefix('\\').is_some_and(|l| l.is_empty() || short(l)))
}

fn surrogate(hi: u32, chars: &mut std::str::Chars<'_>) -> Option<char> {
    if !(0xD800..0xDC00).contains(&hi) {
        return char::from_u32(hi);
    }
    let lo = chars.as_str().strip_prefix("\\u").and_then(hex4)?;
    if !(0xDC00..=0xDFFF).contains(&lo) {
        return None;
    }
    chars.nth(5);
    char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))
}
