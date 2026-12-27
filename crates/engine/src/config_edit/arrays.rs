use toml_edit::{Array, Decor, RawString, Value};

fn keep_comments(raw: Option<&RawString>, out: &mut String) {
    for line in raw.and_then(RawString::as_str).unwrap_or_default().lines() {
        if let Some(at) = line.find('#') {
            out.push_str(&line[at..]);
            out.push('\n');
        }
    }
}

fn decorations(d: &Decor, out: &mut String) {
    keep_comments(d.prefix(), out);
    keep_comments(d.suffix(), out);
}

// Only decorations contain TOML comments. A hash inside a string, including a checks command, belongs to its value.
pub(super) fn comments(value: &Value, out: &mut String) {
    decorations(value.decor(), out);
    if let Some(a) = value.as_array() {
        for v in a {
            comments(v, out);
        }
        keep_comments(Some(a.trailing()), out);
    }
    if let Some(t) = value.as_inline_table() {
        for (key, v) in t {
            if let Some(k) = t.key(key) {
                decorations(k.leaf_decor(), out);
            }
            comments(v, out);
        }
        keep_comments(Some(t.trailing()), out);
    }
}

fn same(old: &Value, new: &Value) -> bool {
    match (old, new) {
        (Value::String(a), Value::String(b)) => a.value() == b.value(),
        (Value::Integer(a), Value::Integer(b)) => a.value() == b.value(),
        _ => false,
    }
}

fn edit(old: &Array, next: &Array) -> Array {
    let mut pool: Vec<_> = old.iter().cloned().collect();
    let mut result = old.clone();
    result.clear();
    for entry in next {
        let v = pool.iter().position(|old| same(old, entry)).map(|i| pool.remove(i)).unwrap_or_else(|| entry.clone());
        result.push_formatted(v);
    }
    let mut notes = String::new();
    for removed in pool {
        comments(&removed, &mut notes);
    }
    if !notes.is_empty() {
        result.set_trailing(format!("\n{notes}{}", old.trailing().as_str().unwrap_or_default()));
    }
    if result.is_empty() {
        result.set_trailing_comma(false);
    }
    result
}

// TOML trims one newline directly after `"""`; escaping `"` before `"` or the end prevents closing early.
fn multiline_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    out.push_str("\"\"\"\n");
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' if matches!(chars.peek(), None | Some('"')) => out.push_str("\\\""),
            '\n' | '\t' => out.push(ch),
            '\r' => out.push_str("\\r"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push_str("\"\"\"");
    out
}

// A TOML basic string: one line, its control characters escaped (for inline tables and Codex `-c` overrides).
pub(crate) fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) fn formatted(previous: &str, next: &Value, inline: bool) -> String {
    if let Some(new) = next.as_array()
        && let Ok(Value::Array(old)) = previous.parse::<Value>()
    {
        return edit(&old, new).to_string();
    }
    if let Some(text) = next.as_str()
        && text.contains('\n')
    {
        return if inline { toml_string(text) } else { multiline_basic(text) };
    }
    next.to_string()
}
