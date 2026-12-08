//! Static audit of `turu_bot`'s Flash boundary (docs/PROTOCOL_HOST_PROPOSAL.md, M0).
//!
//! Keeps `bot/src/`, `host/as3/turu/host/*.as`, and the future `turu_protocol` host in step:
//!
//! 1. Every literal callback name `bot/src/` passes to `Flash::call` / `call_str` / `call_bool` /
//!    `call_json` must be exposed by `host/as3/turu/host/*.as`.
//! 2. Every literal object path or game function `bot/src/` passes to `Flash`'s path-taking
//!    methods (`get`, `get_opt`, `get_or`, `get_static`, `get_key`, `set`, `set_key`,
//!    `delete_key`, `is_null`, `call_game_function`, `call_game_function_raw`,
//!    `call_game_function_json`, `select`, `select_where`, `get_array_item`, `get_many`) must
//!    start with a root in [`KNOWN_ROOTS`], so a new Flash root cannot slip past `turu_protocol`'s
//!    path router silently.
//! 3. `bot/src/` never hardcodes `host_info().name` comparisons against `"turu"` or
//!    `"turu-protocol"`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Debug-only callback listed in `bot/src/flash.rs` (`UNLISTED_DEBUG_CALLBACKS`).
const UNLISTED_DEBUG_CALLBACKS: &[&str] = &["throwForTest"];

/// Root segments (before the first `.`) that `bot/src/` reads, writes, or invokes through Flash.
/// Keep this list in sync with `turu_protocol`'s path router and `callGameFunction` dispatcher.
const KNOWN_ROOTS: &[&str] = &[
    // Game object trees & display objects
    "world",
    "sfc",
    "ui",
    "stage",
    "mcLogin",
    "mcConnDetail",
    "litePreference",
    "userPreference",
    "uoPref",
    "serialCmd",
    // Static class properties (`getGameObjectS`)
    "loginInfo",
    "objLogin",
    "objServerInfo",
    "serverIP",
    // Top-level game functions (`callGameFunction`)
    "login",
    "logout",
    "connectTo",
    "gotoAndPlay",
    "toggleItemEquip",
    "showCharPage",
    "loaderInfo",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("bot/ sits inside the workspace root")
        .to_path_buf()
}

fn collect_files(dir: &Path, ext: &str, skip_dirs: &[&str], out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !skip_dirs.contains(&name) {
                collect_files(&path, ext, skip_dirs, out);
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(path);
        }
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// If `src[i..]` starts a Rust raw string (`r"..."`, `r#"..."#`, `br"..."`, `br#"..."#`), returns
/// `(inner_content, end_byte_index)`.
fn parse_rust_raw_string(src: &str, i: usize) -> Option<(&str, usize)> {
    let bytes = src.as_bytes();
    if i > 0 && is_ident_byte(bytes[i - 1]) {
        return None;
    }
    let mut pos = i;
    if bytes.get(pos) == Some(&b'b') && bytes.get(pos + 1) == Some(&b'r') {
        pos += 2;
    } else if bytes.get(pos) == Some(&b'r') {
        pos += 1;
    } else {
        return None;
    }
    let mut hashes = 0usize;
    while bytes.get(pos) == Some(&b'#') {
        hashes += 1;
        pos += 1;
    }
    if bytes.get(pos) != Some(&b'"') {
        return None;
    }
    let content_start = pos + 1;
    pos = content_start;
    while pos < bytes.len() {
        if bytes[pos] == b'"' {
            let mut h = 0usize;
            while h < hashes && bytes.get(pos + 1 + h) == Some(&b'#') {
                h += 1;
            }
            if h == hashes {
                return Some((&src[content_start..pos], pos + 1 + hashes));
            }
        }
        pos += 1;
    }
    None
}

/// If `src[i..]` starts a Rust char/byte-char literal (`'x'`, `'\''`, `'"'`, `b'"'`, `'\u{...}'`),
/// returns the byte index immediately after the closing `'`. Lifetimes like `'a` return `None`.
fn skip_rust_char_literal(src: &str, i: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let quote = if bytes.get(i) == Some(&b'b')
        && bytes.get(i + 1) == Some(&b'\'')
        && (i == 0 || !is_ident_byte(bytes[i - 1]))
    {
        i + 1
    } else if bytes.get(i) == Some(&b'\'') {
        i
    } else {
        return None;
    };
    let mut pos = quote + 1;
    let ch = src.get(pos..)?.chars().next()?;
    if ch == '\'' {
        return None;
    }
    if ch == '\\' {
        pos += 1;
        let esc = src.get(pos..)?.chars().next()?;
        pos += esc.len_utf8();
        // Multi-char escapes: `\xHH`, `\u{...}`
        while pos < bytes.len() && bytes[pos] != b'\'' && bytes[pos] != b'\n' {
            pos += 1;
        }
    } else {
        pos += ch.len_utf8();
    }
    if bytes.get(pos) == Some(&b'\'') {
        Some(pos + 1)
    } else {
        None
    }
}

/// Parses a quoted string (`"..."` or `'...'` when `quote == b'\''`) starting at `bytes[start] == quote`.
fn parse_quoted_string(src: &str, start: usize, quote: u8) -> Option<(String, usize)> {
    let bytes = src.as_bytes();
    if bytes.get(start) != Some(&quote) {
        return None;
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let ch = src[i..].chars().next()?;
        i += ch.len_utf8();
        if ch == '\\' {
            let esc = src[i..].chars().next()?;
            i += esc.len_utf8();
            match esc {
                '"' | '\'' | '\\' => out.push(esc),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else if ch == quote as char {
            return Some((out, i));
        } else {
            out.push(ch);
        }
    }
    None
}

/// Parses a Rust string literal (`"..."` or `r#"..."#`) at `start`.
fn parse_rust_string_literal(src: &str, start: usize) -> Option<(String, usize)> {
    if let Some((raw, end)) = parse_rust_raw_string(src, start) {
        return Some((raw.to_owned(), end));
    }
    parse_quoted_string(src, start, b'"')
}

/// Drops Rust `//` and nested `/* ... */` comments while respecting strings, raw strings, and char
/// literals (`'"'`, `b'"'`, `'\''`).
fn strip_rust_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some((_, end)) = parse_rust_raw_string(src, i) {
            out.push_str(&src[i..end]);
            i = end;
        } else if let Some(end) = skip_rust_char_literal(src, i) {
            out.push_str(&src[i..end]);
            i = end;
        } else if bytes[i] == b'"' {
            if let Some((_, end)) = parse_quoted_string(src, i, b'"') {
                out.push_str(&src[i..end]);
                i = end;
            } else {
                out.push('"');
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Drops AS3 `//` and non-nested `/* ... */` comments while respecting `"..."` and `'...'` strings.
fn strip_as3_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            if let Some((_, end)) = parse_quoted_string(src, i, quote) {
                out.push_str(&src[i..end]);
                i = end;
            } else {
                out.push(quote as char);
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Removes `#[cfg(test)]` items (modules, functions, `use` statements, etc.) from comment-stripped
/// Rust source without truncating production code that follows a mid-file `#[cfg(test)]` item.
fn strip_cfg_test_items(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some((_, end)) = parse_rust_raw_string(src, i) {
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if let Some(end) = skip_rust_char_literal(src, i) {
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'"'
            && let Some((_, end)) = parse_quoted_string(src, i, b'"')
        {
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if src[i..].starts_with("#[cfg(test)]") {
            let mut pos = i + "#[cfg(test)]".len();
            // Skip additional attributes and the item header up to `;` or `{ ... }`.
            while pos < bytes.len() {
                if let Some((_, end)) = parse_rust_raw_string(src, pos) {
                    pos = end;
                } else if let Some(end) = skip_rust_char_literal(src, pos) {
                    pos = end;
                } else if bytes[pos] == b'"' {
                    pos = parse_quoted_string(src, pos, b'"').map_or(pos + 1, |(_, end)| end);
                } else if bytes[pos] == b';' {
                    pos += 1;
                    break;
                } else if bytes[pos] == b'{' {
                    pos += 1;
                    let mut depth = 1usize;
                    while pos < bytes.len() && depth > 0 {
                        if let Some((_, end)) = parse_rust_raw_string(src, pos) {
                            pos = end;
                        } else if let Some(end) = skip_rust_char_literal(src, pos) {
                            pos = end;
                        } else if bytes[pos] == b'"' {
                            pos =
                                parse_quoted_string(src, pos, b'"').map_or(pos + 1, |(_, end)| end);
                        } else if bytes[pos] == b'{' {
                            depth += 1;
                            pos += 1;
                        } else if bytes[pos] == b'}' {
                            depth -= 1;
                            pos += 1;
                        } else {
                            pos += 1;
                        }
                    }
                    break;
                } else {
                    pos += 1;
                }
            }
            out.push(' ');
            i = pos;
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn prod_rust_source(raw: &str) -> String {
    strip_cfg_test_items(&strip_rust_comments(raw))
}

fn skip_ws(src: &str, mut i: usize) -> usize {
    let bytes = src.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Skips an optional Rust turbofish `::<...>` (balanced angle brackets, ignoring `->`).
fn skip_turbofish(src: &str, i: usize) -> usize {
    let bytes = src.as_bytes();
    if !src[i..].starts_with("::<") {
        return i;
    }
    let mut pos = i + 3;
    let mut depth = 1usize;
    while pos < bytes.len() && depth > 0 {
        if pos + 1 < bytes.len() && bytes[pos] == b'-' && bytes[pos + 1] == b'>' {
            pos += 2;
            continue;
        }
        match bytes[pos] {
            b'<' => depth += 1,
            b'>' => depth -= 1,
            _ => {}
        }
        pos += 1;
    }
    pos
}

/// Extracts the first string literal argument of every `<receiver>.<method>[::<...>]( "lit" ... )`
/// call (requiring a word boundary before `receiver_prefix`).
fn extract_first_string_arg(src: &str, receiver_prefix: &str, methods: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some((_, end)) = parse_rust_raw_string(src, i) {
            i = end;
            continue;
        }
        if let Some(end) = skip_rust_char_literal(src, i) {
            i = end;
            continue;
        }
        if bytes[i] == b'"'
            && let Some((_, end)) = parse_quoted_string(src, i, b'"')
        {
            i = end;
            continue;
        }
        if src[i..].starts_with(receiver_prefix) && (i == 0 || !is_ident_byte(bytes[i - 1])) {
            let after_prefix = skip_ws(src, i + receiver_prefix.len());
            if bytes.get(after_prefix) == Some(&b'.') {
                let name_start = skip_ws(src, after_prefix + 1);
                let mut name_end = name_start;
                while name_end < bytes.len() && is_ident_byte(bytes[name_end]) {
                    name_end += 1;
                }
                let method = &src[name_start..name_end];
                if methods.contains(&method) {
                    let after_name = skip_ws(src, name_end);
                    let after_fish = skip_ws(src, skip_turbofish(src, after_name));
                    if bytes.get(after_fish) == Some(&b'(') {
                        let arg_start = skip_ws(src, after_fish + 1);
                        if let Some((lit, end)) = parse_rust_string_literal(src, arg_start) {
                            found.push(lit);
                            i = end;
                            continue;
                        }
                    }
                }
            }
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    found
}

/// Extracts the path (second string literal) from each `("alias", "path")` entry inside
/// `.get_many(&[ ... ])` or `.get_many(&vec![ ... ])` calls.
fn extract_get_many_paths(src: &str) -> Vec<String> {
    let mut found = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some((_, end)) = parse_rust_raw_string(src, i) {
            i = end;
            continue;
        }
        if let Some(end) = skip_rust_char_literal(src, i) {
            i = end;
            continue;
        }
        if bytes[i] == b'"'
            && let Some((_, end)) = parse_quoted_string(src, i, b'"')
        {
            i = end;
            continue;
        }
        if bytes[i] == b'.' {
            let name_start = skip_ws(src, i + 1);
            if src[name_start..].starts_with("get_many") {
                let after_name = name_start + "get_many".len();
                let next_is_ident = bytes.get(after_name).is_some_and(|b| is_ident_byte(*b));
                if !next_is_ident {
                    let after = skip_ws(src, after_name);
                    if bytes.get(after) == Some(&b'(') {
                        let mut pos = skip_ws(src, after + 1);
                        if bytes.get(pos) == Some(&b'&') {
                            pos = skip_ws(src, pos + 1);
                        }
                        if src[pos..].starts_with("vec!") {
                            pos = skip_ws(src, pos + "vec!".len());
                        }
                        if bytes.get(pos) == Some(&b'[') {
                            pos += 1;
                            let mut bracket_depth = 1usize;
                            while pos < bytes.len() && bracket_depth > 0 {
                                pos = skip_ws(src, pos);
                                if let Some((_, end)) = parse_rust_raw_string(src, pos) {
                                    pos = end;
                                    continue;
                                }
                                if let Some(end) = skip_rust_char_literal(src, pos) {
                                    pos = end;
                                    continue;
                                }
                                match bytes.get(pos) {
                                    Some(&b'[') => {
                                        bracket_depth += 1;
                                        pos += 1;
                                    }
                                    Some(&b']') => {
                                        bracket_depth -= 1;
                                        pos += 1;
                                    }
                                    Some(&b'"') => {
                                        pos = parse_quoted_string(src, pos, b'"')
                                            .map_or(pos + 1, |(_, end)| end);
                                    }
                                    Some(&b'(') if bracket_depth == 1 => {
                                        let p1 = skip_ws(src, pos + 1);
                                        if let Some((_, after_alias)) =
                                            parse_rust_string_literal(src, p1)
                                        {
                                            let comma = skip_ws(src, after_alias);
                                            if bytes.get(comma) == Some(&b',') {
                                                let p2 = skip_ws(src, comma + 1);
                                                if let Some((path, after_path)) =
                                                    parse_rust_string_literal(src, p2)
                                                {
                                                    found.push(path);
                                                    pos = after_path;
                                                    continue;
                                                }
                                            }
                                        }
                                        pos += 1;
                                    }
                                    _ => {
                                        pos += src[pos..].chars().next().map_or(1, char::len_utf8);
                                    }
                                }
                            }
                            i = pos;
                            continue;
                        }
                    }
                }
            }
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    found
}

/// Extracts all Rust string literals from comment-stripped source.
fn extract_all_rust_string_literals(src: &str) -> Vec<String> {
    let mut found = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some((raw, end)) = parse_rust_raw_string(src, i) {
            found.push(raw.to_owned());
            i = end;
        } else if let Some(end) = skip_rust_char_literal(src, i) {
            i = end;
        } else if bytes[i] == b'"' {
            if let Some((lit, end)) = parse_quoted_string(src, i, b'"') {
                found.push(lit);
                i = end;
            } else {
                i += 1;
            }
        } else {
            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

/// Extracts every `expose("name", ...)` / `expose('name', ...)` callback in `host/as3/turu/host/*.as`.
fn exposed_host_callbacks() -> BTreeSet<String> {
    let dir = repo_root().join("host/as3/turu/host");
    let mut files = Vec::new();
    collect_files(&dir, "as", &[], &mut files);
    assert!(!files.is_empty(), "no AS3 files found in {}", dir.display());
    let mut callbacks = BTreeSet::new();
    for file in files {
        let raw = fs::read_to_string(&file).unwrap();
        let src = strip_as3_comments(&raw);
        let bytes = src.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if (bytes[i] == b'"' || bytes[i] == b'\'')
                && let Some((_, end)) = parse_quoted_string(&src, i, bytes[i])
            {
                i = end;
                continue;
            }
            if src[i..].starts_with("expose")
                && (i == 0 || !is_ident_byte(bytes[i - 1]))
                && !bytes
                    .get(i + "expose".len())
                    .is_some_and(|b| is_ident_byte(*b))
            {
                let after = skip_ws(&src, i + "expose".len());
                if bytes.get(after) == Some(&b'(') {
                    let arg = skip_ws(&src, after + 1);
                    if let Some(&quote) = bytes.get(arg).filter(|&&q| q == b'"' || q == b'\'')
                        && let Some((name, end)) = parse_quoted_string(&src, arg, quote)
                    {
                        callbacks.insert(name);
                        i = end;
                        continue;
                    }
                }
            }
            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    callbacks
}

#[test]
fn every_bot_flash_callback_is_exposed_by_turu_swf() {
    let exposed = exposed_host_callbacks();
    assert!(
        exposed.len() >= 60,
        "expected >= 60 exposed callbacks in host/as3, got {}",
        exposed.len()
    );
    for required in [
        "hostInfo",
        "loadClient",
        "getGameObject",
        "getGameObjectS",
        "callGameFunction",
        "getMany",
        "snapshot",
        "questStates",
        "selectArrayObjectsWhere",
    ] {
        assert!(
            exposed.contains(required),
            "host/as3 is missing expected callback {required:?}"
        );
    }

    let bot_src = repo_root().join("bot/src");
    let mut files = Vec::new();
    collect_files(&bot_src, "rs", &["world_fake"], &mut files);
    assert!(
        !files.is_empty(),
        "no Rust files found in {}",
        bot_src.display()
    );

    let call_methods = ["call", "call_str", "call_bool", "call_json"];
    let mut missing = Vec::new();
    let mut checked = 0usize;
    for file in files {
        let raw = fs::read_to_string(&file).unwrap();
        let src = prod_rust_source(&raw);
        let mut names = extract_first_string_arg(&src, "flash", &call_methods);
        if file.ends_with("flash.rs") {
            names.extend(extract_first_string_arg(&src, "self", &call_methods));
        }
        for name in names {
            checked += 1;
            if !exposed.contains(&name) && !UNLISTED_DEBUG_CALLBACKS.contains(&name.as_str()) {
                missing.push(format!("{}: {name}", file.display()));
            }
        }
    }
    assert!(
        checked > 20,
        "scanner found too few Flash::call sites ({checked})"
    );
    assert!(
        missing.is_empty(),
        "bot/src calls callbacks not exposed by host/as3/turu/host/*.as:\n{}",
        missing.join("\n")
    );
}

#[test]
fn every_bot_flash_path_has_a_known_root() {
    let bot_src = repo_root().join("bot/src");
    let mut files = Vec::new();
    collect_files(&bot_src, "rs", &["world_fake"], &mut files);
    assert!(
        !files.is_empty(),
        "no Rust files found in {}",
        bot_src.display()
    );

    let path_methods = [
        "get",
        "get_opt",
        "get_or",
        "get_static",
        "get_key",
        "set",
        "set_key",
        "delete_key",
        "is_null",
        "call_game_function",
        "call_game_function_raw",
        "call_game_function_json",
        "select",
        "select_where",
        "get_array_item",
    ];
    let mut unknown = Vec::new();
    let mut checked = 0usize;
    for file in files {
        let raw = fs::read_to_string(&file).unwrap();
        let src = prod_rust_source(&raw);
        let mut paths = extract_first_string_arg(&src, "flash", &path_methods);
        if file.ends_with("flash.rs") {
            paths.extend(extract_first_string_arg(&src, "self", &path_methods));
        }
        paths.extend(extract_get_many_paths(&src));
        for path in paths {
            checked += 1;
            let root = path.split('.').next().unwrap_or("");
            if root.is_empty() || !KNOWN_ROOTS.contains(&root) {
                unknown.push(format!("{}: {path:?} (root {root:?})", file.display()));
            }
        }
    }
    assert!(
        checked > 40,
        "scanner found too few Flash path sites ({checked})"
    );
    assert!(
        unknown.is_empty(),
        "bot/src uses Flash paths with roots not in KNOWN_ROOTS (update turu_protocol's path router too):\n{}",
        unknown.join("\n")
    );
}

#[test]
fn bot_src_has_no_hardcoded_turu_host_name_checks() {
    let bot_src = repo_root().join("bot/src");
    let mut files = Vec::new();
    collect_files(&bot_src, "rs", &["world_fake"], &mut files);
    assert!(
        !files.is_empty(),
        "no Rust files found in {}",
        bot_src.display()
    );

    let mut host_info_files = 0usize;
    for file in files {
        let raw = fs::read_to_string(&file).unwrap();
        let src = prod_rust_source(&raw);
        if !src.contains("host_info") && !src.contains("HostInfo") {
            continue;
        }
        host_info_files += 1;
        for lit in extract_all_rust_string_literals(&src) {
            assert!(
                !lit.eq_ignore_ascii_case("turu") && !lit.eq_ignore_ascii_case("turu-protocol"),
                "{} mentions host_info/HostInfo and string literal {lit:?}; check features/callbacks instead of host_info().name",
                file.display()
            );
        }
    }
    assert!(
        host_info_files > 0,
        "expected at least flash.rs to mention HostInfo"
    );
}

#[test]
fn scanner_handles_comments_char_literals_raw_strings_cfg_test_and_turbofish() {
    let sample = r###"
        // Mentioning #[cfg(test)] in a comment must not truncate the file.
        // bot.flash.call("ignoredComment", vec![]);
        /* bot.flash.get::<String>("ignoredBlock.path"); */
        let quote = raw.trim().trim_matches('"').eq_ignore_ascii_case("true");
        let byte_quote = b'"';
        let json = r#"{"a": "b"}"#;
        #[cfg(test)]
        fn helper_only_in_tests() {
            bot.flash.call("ignoredTestHelper", vec![]);
        }
        bot.flash
            .call_bool(r#"isLoggedIn"#, vec![]);
        bot.flash.get_opt::<fn() -> i64>("world.myAvatar.objData.intGold");
        bot.flash.get_many(&vec![
            ("map", "world.strMapName"),
            ("cell", r"world.strFrame"),
        ]);
    "###;
    let prod = prod_rust_source(sample);
    assert_eq!(
        extract_first_string_arg(&prod, "flash", &["call", "call_bool"]),
        vec!["isLoggedIn"]
    );
    assert_eq!(
        extract_first_string_arg(&prod, "flash", &["get", "get_opt"]),
        vec!["world.myAvatar.objData.intGold"]
    );
    assert_eq!(
        extract_get_many_paths(&prod),
        vec!["world.strMapName", "world.strFrame"]
    );

    let as3 = "/* non-nested /* comment */ var q = '\"'; expose('singleQuoted', fn); expose(\"doubleQuoted\", fn);";
    let stripped_as3 = strip_as3_comments(as3);
    assert!(stripped_as3.contains("expose('singleQuoted', fn)"));
    assert!(stripped_as3.contains("expose(\"doubleQuoted\", fn)"));
}
