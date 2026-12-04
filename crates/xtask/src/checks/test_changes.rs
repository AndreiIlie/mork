// Only existing syntax needs justification. Whitespace, comments and line shifts have no tokens.
use std::collections::BTreeMap;
use std::path::Path;

use proc_macro2::{Ident, TokenStream, TokenTree};
use quote::ToTokens;
use sha2::{Digest, Sha256};
use syn::visit::{self, Visit};
use xtask::{rust, walk};

use super::git;

struct Item {
    syntax: String,
    line: usize,
    moved: bool,
}

pub(super) struct Flag {
    pub(super) text: String,
    pub(super) key: String,
}

fn edit_key(file: &str, kind: &str, scope: &str, before: &str, after: Option<&str>) -> String {
    let mut hash = Sha256::new();
    // Length prefixes distinguish field boundaries, and a deletion has no final field.
    for field in [file, kind, scope, before].into_iter().chain(after) {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field);
    }
    format!("{:x}", hash.finalize())
}

#[derive(Default)]
struct Items {
    scope: Vec<String>,
    tests: bool,
    by_name: BTreeMap<(String, String), Vec<Item>>,
}

impl Items {
    fn insert(&mut self, kind: &str, syntax: &impl ToTokens, line: usize) {
        let name = (kind.to_owned(), self.scope.join("::"));
        self.by_name.entry(name).or_default().push(Item {
            syntax: syntax.to_token_stream().to_string(),
            line,
            moved: false,
        });
    }

    fn assertion(&mut self, name: &Ident, syntax: &impl ToTokens) {
        let ident = name.to_string();
        if matches!(ident.as_str(), "assert" | "debug_assert" | "debug_assert_eq" | "debug_assert_ne")
            || ident.starts_with("assert_")
        {
            self.insert(&format!("{name}!"), syntax, name.span().start().line);
        }
    }

    // syn leaves macro arguments opaque, even when they contain ordinary test code.
    fn nested_assertions(&mut self, stream: TokenStream) {
        let tokens: Vec<_> = stream.into_iter().collect();
        for (i, token) in tokens.iter().enumerate() {
            if let TokenTree::Group(group) = token {
                if let [TokenTree::Ident(name), TokenTree::Punct(bang)] = &tokens[i.saturating_sub(2)..i]
                    && bang.as_char() == '!'
                {
                    self.assertion(name, group);
                }
                self.nested_assertions(group.stream());
            }
        }
    }

    fn read(file: &str, source: &str) -> Result<Self, String> {
        let mut items = Self { tests: walk::is_test_file(Path::new(file)), ..Self::default() };
        let syntax = syn::parse_file(source).map_err(|e| format!("{file}: {e}"))?;
        items.tests |= rust::is_test(&syntax.attrs);
        items.visit_file(&syntax);
        Ok(items)
    }
}

impl<'ast> Visit<'ast> for Items {
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let outer = self.tests;
        self.tests |= rust::is_test(&module.attrs);
        self.scope.push(module.ident.to_string());
        visit::visit_item_mod(self, module);
        self.scope.pop();
        self.tests = outer;
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        let outer = self.tests;
        self.scope.push(function.sig.ident.to_string());
        let test = function.attrs.iter().any(|a| a.path().segments.last().is_some_and(|s| s.ident == "test"));
        if test {
            self.insert("test", function, function.sig.ident.span().start().line);
        }
        self.tests |= test || rust::is_test(&function.attrs);
        visit::visit_item_fn(self, function);
        self.tests = outer;
        self.scope.pop();
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        self.scope.push(item.self_ty.to_token_stream().to_string());
        visit::visit_item_impl(self, item);
        self.scope.pop();
    }

    fn visit_impl_item_fn(&mut self, method: &'ast syn::ImplItemFn) {
        self.scope.push(method.sig.ident.to_string());
        visit::visit_impl_item_fn(self, method);
        self.scope.pop();
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let Some(last) = mac.path.segments.last().filter(|_| self.tests) else { return };
        self.assertion(&last.ident, mac);
        self.nested_assertions(mac.tokens.clone());
    }
}

fn match_moves(before: &mut Items, after: &mut Items) {
    let mut by_kind = BTreeMap::<_, BTreeMap<_, Vec<_>>>::new();
    // Popping in source order within each scope leaves later occurrences for edit reporting.
    for ((kind, _), items) in after.by_name.iter_mut().rev().filter(|((kind, _), _)| kind != "test") {
        let destinations = by_kind.entry(kind.as_str()).or_default();
        for item in items.iter_mut().rev() {
            destinations.entry(item.syntax.as_str()).or_default().push(&mut item.moved);
        }
    }
    for ((kind, _), items) in &mut before.by_name {
        let Some(destinations) = by_kind.get_mut(kind.as_str()) else { continue };
        items.retain(|item| {
            if let Some(moved) = destinations.get_mut(item.syntax.as_str()).and_then(Vec::pop) {
                *moved = true;
                false
            } else {
                true
            }
        });
    }
}

fn compare(old: &str, mut before: Items, file: &str, mut after: Items, flags: &mut Vec<Flag>) {
    for (name, items) in &mut before.by_name {
        let Some(remaining) = after.by_name.get_mut(name) else { continue };
        items.retain(|item| {
            if let Some(i) = remaining.iter().position(|new| new.syntax == item.syntax) {
                remaining.remove(i);
                false
            } else {
                true
            }
        });
    }
    match_moves(&mut before, &mut after);
    for (name, items) in before.by_name {
        let remaining = after.by_name.remove(&name).unwrap_or_default();
        let (kind, scope) = name;
        let mut replacements = remaining.into_iter().filter(|item| !item.moved);
        for item in items {
            let (path, text, replacement) = match replacements.next() {
                Some(new) => (file, format!("{file}:{}: modified {kind} in {scope}", new.line), Some(new.syntax)),
                None => (old, format!("{old}:{} (base): deleted {kind} in {scope}", item.line), None),
            };
            let key = edit_key(path, &kind, &scope, &item.syntax, replacement.as_deref());
            flags.push(Flag { text, key });
        }
    }
}

pub(super) fn against(root: &Path, base: &str) -> Result<Vec<Flag>, String> {
    let raw = git(root, &["diff", "--raw", "--no-abbrev", "-z", "-M", "--diff-filter=DMRT", base, "--", "*.rs"])?;
    let mut fields = raw.split_terminator('\0');
    let mut flags = Vec::new();
    while let Some(header) = fields.next() {
        let words: Vec<_> = header.split_ascii_whitespace().collect();
        let [old_mode, new_mode, blob, _, status] = words[..] else { return Err("invalid git diff header".into()) };
        let old = fields.next().ok_or("missing git diff path")?;
        let file = if status.starts_with('R') { fields.next().ok_or("missing rename destination")? } else { old };
        if !old_mode.starts_with(":100") {
            continue;
        }
        let before = Items::read(old, &git(root, &["cat-file", "blob", blob])?)?;
        if before.by_name.is_empty() {
            continue;
        }
        let after = if new_mode.starts_with("100") {
            let source = std::fs::read_to_string(root.join(file)).map_err(|e| format!("{file}: {e}"))?;
            Items::read(file, &source)?
        } else {
            Items::default()
        };
        compare(old, before, file, after, &mut flags);
    }
    Ok(flags)
}

#[cfg(test)]
mod tests {
    // why: invalid fixture syntax is a test failure.
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn flags_existing_test_and_assertion_syntax() {
        let before = "#[cfg(test)] mod tests { #[test] fn example() { assert_eq!(1,\n2); assert!(true); } }";
        let after = "#[cfg(test)] mod tests { #[test] fn example() { assert_eq!(1, 3); } #[test] fn new() {} }";
        let flags = |new: &str| {
            let mut flags = Vec::new();
            compare(
                "lib.rs",
                Items::read("lib.rs", before).unwrap(),
                "lib.rs",
                Items::read("lib.rs", new).unwrap(),
                &mut flags,
            );
            flags.into_iter().map(|flag| flag.text).collect::<Vec<_>>()
        };
        assert_eq!(
            flags(after),
            [
                "lib.rs:2 (base): deleted assert! in tests::example",
                "lib.rs:1: modified assert_eq! in tests::example",
                "lib.rs:1: modified test in tests::example",
            ]
        );
        assert!(flags("").contains(&"lib.rs:1 (base): deleted test in tests::example".into()));
        assert!(flags(&before.replace("1,\n2", "1, 2")).is_empty());
        let helper = "#![cfg(test)] fn helper() { wrap!({ assert_eq!(1, 2); }); }";
        let mut flags = Vec::new();
        compare("lib.rs", Items::read("lib.rs", helper).unwrap(), "lib.rs", Items::default(), &mut flags);
        assert_eq!(
            flags.iter().map(|flag| flag.text.as_str()).collect::<Vec<_>>(),
            ["lib.rs:1 (base): deleted assert_eq! in helper"]
        );
    }

    #[test]
    fn keys_follow_normalized_edits_when_lines_shift() {
        let before = "#![cfg(test)] fn check() { assert!(true); assert!(true); assert_eq!(1, 2); }";
        let after = "#![cfg(test)] fn check() { assert!(false); assert!(false); }";
        let flags = |old: &str, new: &str| {
            let mut flags = Vec::new();
            compare(
                "lib.rs",
                Items::read("lib.rs", old).unwrap(),
                "lib.rs",
                Items::read("lib.rs", new).unwrap(),
                &mut flags,
            );
            flags
        };
        let original = flags(before, after);
        let shifted = flags(&format!("\n{before}"), &format!("\n// Shift the lines.\n{after}"));
        assert_eq!(original.len(), 3);
        assert_eq!(shifted.len(), original.len());
        for (old, new) in original.iter().zip(&shifted) {
            assert_ne!(old.text, new.text);
            assert_eq!(old.key, new.key);
        }
        assert_eq!(original[0].key, original[1].key);
        assert_ne!(original[0].key, original[2].key);
        let changed = flags(before, &after.replace("false", "ready"));
        assert_ne!(original[0].key, changed[0].key);
        assert_eq!(original[2].key, changed[2].key);
        let changed_base = flags(&before.replace("true", "ready"), after);
        assert_ne!(original[0].key, changed_base[0].key);
    }

    #[test]
    fn matches_unchanged_assertion_moves_one_for_one() {
        let before = "#![cfg(test)]
#[test] fn original() { assert!(true); assert!(false); assert!(false); }
fn helper() { assert!(true); assert!(false); assert!(1 == 2); }";
        let after = "#![cfg(test)]
#[test] fn renamed() { assert!(true); helper(); }
fn helper() { assert!(true); assert!(false); assert!(false); }";
        let mut flags = Vec::new();
        compare(
            "lib.rs",
            Items::read("lib.rs", before).unwrap(),
            "lib.rs",
            Items::read("lib.rs", after).unwrap(),
            &mut flags,
        );
        assert_eq!(
            flags.into_iter().map(|flag| flag.text).collect::<Vec<_>>(),
            [
                "lib.rs:3 (base): deleted assert! in helper",
                "lib.rs:2 (base): deleted assert! in original",
                "lib.rs:2 (base): deleted test in original",
            ]
        );
    }
}
