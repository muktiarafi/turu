//! Turu's frontend pieces that don't depend on the window: what the desktop app (`app/`) and
//! other frontends share. The module names are the app's (`crate::turu`, `crate::grid`, ...), so
//! the app re-exports them at its root.
//!
//! See docs/ARCHITECTURE.md.

pub mod background_audio;
#[cfg(feature = "gpu")]
pub mod blit;
#[cfg(feature = "ruffle")]
pub mod capture;
pub mod client;
pub mod client_link;
pub mod cooling;
pub mod crash_reports;
pub mod documents;
#[cfg(feature = "ruffle")]
pub mod engine;
pub mod game_files;
pub mod gl_guard;
#[cfg(feature = "gpu")]
pub mod gpu_waiter;
pub mod graphics_tips;
pub mod grid;
pub mod held_buttons;
pub mod idle_kills;
pub mod init_failures;
pub mod layout;
pub mod map_items;
pub mod map_pads;
pub mod map_quests;
pub mod map_shops;
pub mod map_swf;
pub mod memory_kills;
pub mod models;
#[cfg(feature = "ruffle")]
pub mod movie_texture;
pub mod native_shell;
// Mugetsu's code (GPL-3.0, its author's): only for Ruffle.
pub mod host;
#[cfg(feature = "ruffle")]
pub mod pacing;
#[cfg(feature = "ruffle")]
pub mod players;
pub mod process_memory;
pub mod restart;
pub mod saved_tabs;
pub mod shell;
pub mod slots;
pub mod tabs_log;
pub mod touch;
pub mod turu;
pub mod window_requests;
pub mod window_target;

#[cfg(test)]
mod tests {
    fn strip_comments_and_strings(src: &str) -> String {
        let bytes = src.as_bytes();
        let mut out = String::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                i += 2;
                let mut depth = 1usize;
                while i + 1 < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                out.push(' ');
                continue;
            }
            // Raw string literals: r"...", r#"..."#, br#"..."#, cr#"..."#.
            if bytes[i] == b'r' {
                let prev_ident = i > 0
                    && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
                    && !(matches!(bytes[i - 1], b'b' | b'c')
                        && (i < 2 || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_')));
                if !prev_ident {
                    let mut hashes = 0usize;
                    let mut j = i + 1;
                    while j < bytes.len() && bytes[j] == b'#' {
                        hashes += 1;
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'"' {
                        j += 1;
                        while j < bytes.len() {
                            if bytes[j] == b'"'
                                && bytes[j + 1..].len() >= hashes
                                && bytes[j + 1..j + 1 + hashes].iter().all(|&b| b == b'#')
                            {
                                j += 1 + hashes;
                                break;
                            }
                            j += 1;
                        }
                        i = j;
                        out.push(' ');
                        continue;
                    }
                }
            }
            if bytes[i] == b'"' {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                out.push(' ');
                continue;
            }
            // Char / byte literals ('"', '—', '\'', '\\', '\x22', '\u{22}') without eating
            // lifetimes (`'a`, `'static`). `bytes[i] == b'\''` is ASCII, so `i + 1` is always a
            // UTF-8 char boundary.
            if bytes[i] == b'\'' {
                if i + 2 < bytes.len() && bytes[i + 1] == b'\\' {
                    let mut j = i + 3;
                    while j < bytes.len() && bytes[j] != b'\'' && bytes[j] != b'\n' {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'\'' {
                        i = j + 1;
                        out.push(' ');
                        continue;
                    }
                } else if let Some(ch) = src[i + 1..].chars().next()
                    && ch != '\n'
                    && ch != '\''
                    && bytes.get(i + 1 + ch.len_utf8()) == Some(&b'\'')
                {
                    i += 2 + ch.len_utf8();
                    out.push(' ');
                    continue;
                }
            }
            out.push(if bytes[i].is_ascii() { bytes[i] as char } else { ' ' });
            i += 1;
        }
        out
    }

    fn count_thread_local_statics(src: &str) -> usize {
        let clean = strip_comments_and_strings(src);
        let bytes = clean.as_bytes();
        let mut count = 0;
        let mut pos = 0;
        while let Some(rel) = clean[pos..].find("thread_local!") {
            let start = pos + rel;
            let before_ok = start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
            let mut i = start + "thread_local!".len();
            if !before_ok {
                pos = i;
                continue;
            }
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let (open, close) = match bytes[i] {
                b'{' => (b'{', b'}'),
                b'(' => (b'(', b')'),
                b'[' => (b'[', b']'),
                _ => {
                    pos = i;
                    continue;
                }
            };
            let body_start = i + 1;
            let mut depth = 1usize;
            i = body_start;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == open {
                    depth += 1;
                } else if bytes[i] == close {
                    depth -= 1;
                }
                i += 1;
            }
            let body = &clean[body_start..i.saturating_sub(1)];
            // Only count top-level `static IDENT:` declarations inside the macro body.
            let body_bytes = body.as_bytes();
            let mut nested = 0usize;
            let mut k = 0;
            while k < body_bytes.len() {
                match body_bytes[k] {
                    b'{' | b'(' | b'[' => {
                        nested += 1;
                        k += 1;
                    }
                    b'}' | b')' | b']' => {
                        nested = nested.saturating_sub(1);
                        k += 1;
                    }
                    _ if nested == 0
                        && body[k..].starts_with("static")
                        && (k == 0
                            || !(body_bytes[k - 1].is_ascii_alphanumeric()
                                || matches!(body_bytes[k - 1], b'_' | b'\'')))
                        && body_bytes.get(k + 6).is_some_and(|b| b.is_ascii_whitespace()) =>
                    {
                        // Skip `static` + whitespace + optional `r#` + identifier + whitespace,
                        // then require a single `:` (not `::`).
                        let mut m = k + 6;
                        while m < body_bytes.len() && body_bytes[m].is_ascii_whitespace() {
                            m += 1;
                        }
                        if body[m..].starts_with("r#") {
                            m += 2;
                        }
                        let id_start = m;
                        while m < body_bytes.len() && (body_bytes[m].is_ascii_alphanumeric() || body_bytes[m] == b'_') {
                            m += 1;
                        }
                        while m < body_bytes.len() && body_bytes[m].is_ascii_whitespace() {
                            m += 1;
                        }
                        if m > id_start && body_bytes.get(m) == Some(&b':') && body_bytes.get(m + 1) != Some(&b':') {
                            count += 1;
                        }
                        k = m;
                    }
                    _ => k += 1,
                }
            }
            pos = i;
        }
        count
    }

    #[test]
    fn thread_local_counter_handles_edge_cases() {
        let sample = r###"
            // thread_local! { static IN_COMMENT: u8 = 0; }
            /* nested /* comment */ thread_local! { static IN_BLOCK: u8 = 0; } */
            const IGNORED: &str = "thread_local! { static IN_STR: u8 = 0; }";
            const CHARS: [char; 2] = ['—','"'];
            thread_local! {
                static WITH_LIFETIME: Cell<Option<&'static std::path::Path>> = const { Cell::new(None) };
                pub(crate) static r#type: Cell<u32> = const { Cell::new(0) };
            }
            std::thread_local!(static PAREN: u8 = const { 0 });
        "###;
        assert_eq!(count_thread_local_statics(sample), 3);
    }

    /// On Android (`aarch64-linux-android`), Rust has no `target_thread_local`, so every
    /// `thread_local!` `static` allocates a POSIX `pthread_key_t` via `std::sys::thread_local::os`
    /// on first access. Android Bionic enforces a hard process-wide limit of 128 keys (shared with
    /// ART, framework, GPU drivers, Sentry, Rust `std`, and dependencies), and `LazyKey::lazy_init`
    /// calls `std::process::abort()` when `pthread_key_create` returns `EAGAIN`. Keep our own
    /// Android-linked crates well below that ceiling by grouping TLS fields into per-module
    /// structs.
    #[test]
    fn android_thread_local_budget() {
        use std::path::{Path, PathBuf};

        const MAX_STATICS: usize = 45;

        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("frontend crate sits directly under workspace root");
        let roots = [
            "android/src",
            "api_types/src",
            "bot/src",
            "egui_ui/src",
            "frontend/src",
            "protocol/src",
            "shell/src",
            "ruffle/core/src",
            "ruffle/core/common/src",
            "ruffle/flv/src",
            "ruffle/frontend-utils/src",
            "ruffle/render/src",
            "ruffle/render/naga-agal/src",
            "ruffle/render/naga-pixelbender/src",
            "ruffle/render/pixel_bender/src",
            "ruffle/render/wgpu/src",
            "ruffle/swf/src",
            "ruffle/video/src",
            "ruffle/wstr/src",
            "ruffle/patches/egui-wgpu/src",
            "ruffle/patches/gc-arena/src",
            "ruffle/patches/gpu-allocator/src",
            "ruffle/patches/lyon_algorithms/src",
            "ruffle/patches/lyon_path/src",
            "ruffle/patches/lyon_tessellation/src",
            "ruffle/patches/wgpu-core/src",
            "ruffle/patches/wgpu-hal/src",
        ];

        fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect_rs(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }

        let mut files = Vec::new();
        for rel in roots {
            let dir = workspace.join(rel);
            assert!(dir.is_dir(), "expected Android source dir {}", dir.display());
            collect_rs(&dir, &mut files);
        }
        files.sort();

        let mut total = 0usize;
        let mut breakdown = Vec::new();
        for path in files {
            let src = std::fs::read_to_string(&path).expect("read source file");
            let n = count_thread_local_statics(&src);
            if n > 0 {
                total += n;
                let rel = path.strip_prefix(workspace).unwrap_or(&path);
                breakdown.push(format!("  {}: {n}", rel.display()));
            }
        }
        assert!(
            total <= MAX_STATICS,
            "Android-linked crates declare {total} thread_local! statics (budget: {MAX_STATICS}; \
             Android Bionic caps pthread_key_t at 128 process-wide). Consolidate fields into \
             per-module structs:\n{}",
            breakdown.join("\n")
        );
    }
}
