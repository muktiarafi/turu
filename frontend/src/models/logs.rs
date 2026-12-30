//! Logs (the Script Loader's script log, Diagnostics > Logs): line-fed. The view says which logs
//! there are and how far each has got; the lines come after a point, never the whole buffer each
//! time: `GET /log?type=<kind>&since=<next>` and `event: log` on `/events?logs=...`, which the
//! control API already serves (a full buffer is 5,000 lines, about 1 MB). Clear and Diagnostics
//! are the actions.

use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use turu_bot::Bot;
use turu_bot::log::{LogKind, LogLine};

/// The logs a user reads, in the Logs window's order: the script's and the client's (debug).
/// Packets are the Packet Logger's (`models::packets`).
pub const KINDS: [(LogKind, &str, &str); 2] = [
    (LogKind::Script, "script", "Script"),
    (LogKind::Debug, "debug", "Client"),
];

/// Most recent lines included from each log buffer in a [`DiagnosticReport`].
const DIAGNOSTIC_LOG_LINES: usize = 250;
/// Most recent lines included from `crash/memory-<pid>.log` (after its header line).
const DIAGNOSTIC_MEMORY_LINES: usize = 15;
/// Maximum tail bytes read from `crash/memory-<pid>.log` so multi-day files stay bounded.
const DIAGNOSTIC_MEMORY_TAIL_BYTES: u64 = 16 * 1024;
/// Hard cap on the report's text (UTF-8 bytes) so it fits in share sheets and issue trackers.
const DIAGNOSTIC_MAX_BYTES: usize = 120 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct LogsView {
    pub logs: Vec<LogView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct LogView {
    /// Its name in the routes ("script").
    pub kind: &'static str,
    /// Its name for a user ("Script").
    pub title: &'static str,
    /// Lines held now.
    pub lines: usize,
    /// The number the next line will have: read `since` the last one seen.
    pub next: u64,
}

/// A redacted diagnostic bundle for bug reports (session summary, memory tail, Script + Client logs).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub text: String,
    /// Share-sheet / email subject ("Turu 0.4.0 diagnostic report").
    pub subject: String,
    /// Suggested file name ("turu-diagnostics-2026-12-11_23-15.txt").
    pub file_name: String,
    /// Whether any log section was truncated to stay within size/line limits.
    pub cut: bool,
}

/// Logs' view of `bot` now.
pub fn view(bot: &Bot) -> LogsView {
    LogsView {
        logs: KINDS
            .iter()
            .map(|&(kind, name, title)| {
                let buffer = bot.logs.get(kind);
                LogView {
                    kind: name,
                    title,
                    lines: buffer.len(),
                    next: buffer.since(u64::MAX).1,
                }
            })
            .collect(),
    }
}

/// Clears the log named `kind` ("script", "debug").
pub fn clear(bot: &Bot, kind: &str) -> Result<(), String> {
    let (kind, _, _) = KINDS
        .iter()
        .find(|(_, name, _)| *name == kind)
        .ok_or_else(|| format!("no log named {kind}"))?;
    bot.logs.get(*kind).clear();
    Ok(())
}

/// Builds a redacted [`DiagnosticReport`] for `bot` (session metadata, current process memory log
/// tail, and the newest Script and Client log lines).
pub fn diagnostics(bot: &Bot) -> DiagnosticReport {
    let now = chrono::Local::now();
    let mode = if crate::turu::is_protocol_tab() {
        "No Flash (Protocol)"
    } else if crate::turu::headless_tab() {
        "Hidden Game (Ruffle)"
    } else {
        "Normal (Ruffle)"
    };
    let (in_game, map, relogins, usernames) = {
        let state = bot.state.lock();
        (
            state.in_game,
            state.map_name.clone(),
            state.stats.relogins,
            state.username.iter().chain(&state.usernames).cloned().collect(),
        )
    };
    let session = if in_game {
        "in_game"
    } else if bot.servers.is_relogging() {
        "relogging"
    } else {
        "logged_out"
    };
    let server = bot.servers.last_name();
    let script = bot
        .scripts
        .loaded()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "none".to_owned());
    let script_status = format!("{:?}", bot.scripts.status());
    let opts = bot.opts().clone();

    let mut header = String::with_capacity(2048);
    let _ = writeln!(header, "Turu {} diagnostic report", crate::turu::VERSION);
    let _ = writeln!(header, "Generated: {}", now.format("%Y-%m-%d %H:%M:%S %z"));
    let _ = writeln!(header, "Privacy: account names, house IDs, and API tokens redacted");
    let _ = writeln!(
        header,
        "Mode: {mode} (headlessMode option: {}, active cover: {})",
        opts.headless_mode,
        crate::turu::headless_mode()
    );
    let _ = writeln!(
        header,
        "Session: {session}, server: {}, map: {}, relogins: {relogins}",
        if server.is_empty() { "none" } else { &server },
        map.as_deref().unwrap_or("none")
    );
    let _ = writeln!(header, "Script: {script} ({script_status})");
    let _ = writeln!(
        header,
        "Options: autoRelogin={}, reloginWatchdog={}, safeRelogin={}, retryRelogin={}, loadTimeout={}ms, lagKiller={}",
        opts.auto_relogin,
        opts.relogin_watchdog,
        opts.safe_relogin,
        opts.retry_relogin,
        opts.load_timeout,
        opts.lag_killer
    );
    if !crate::turu::is_protocol_tab() {
        let host = crate::host::host();
        let switches_off = crate::host::drawing_switches_off();
        let drawing = format_drawing_summary(&DrawingSummary {
            performance: host.performance(),
            render_scale: host.render_scale(),
            cooling: host.cooling_lightens(),
            drawn_movie: crate::layout::drawn_movie(),
            frame_interpolation: host.frame_interpolation(),
            render_thread_active: host.render_thread_active(),
            render_thread_saved: host.render_thread(),
            graphics_compatibility_active: host.graphics_compatibility_active(),
            graphics_compatibility_saved: host.graphics_compatibility(),
            freeze_animations: bot.settings.read().freeze_animations,
            switches_off: &switches_off,
        });
        let _ = writeln!(header, "{drawing}");
    }

    if let Some(mem) = memory_log_tail(&crate::crash_reports::dir(), std::process::id()) {
        header.push_str("\n=== Process memory ===\n");
        header.push_str(&mem);
        if !mem.ends_with('\n') {
            header.push('\n');
        }
    }

    let (script_lines, script_total) = recent_lines(&bot.logs.script, DIAGNOSTIC_LOG_LINES);
    let (client_lines, client_total) = recent_lines(&bot.logs.debug, DIAGNOSTIC_LOG_LINES);
    let client_startup = bot.logs.debug.startup();
    let (accounts, token) = collect_secrets(bot, usernames);
    let (text, cut) = assemble_diagnostic_text(
        &header,
        (&script_lines, script_total),
        (&client_lines, client_total),
        &client_startup,
        &accounts,
        token.as_deref(),
        DIAGNOSTIC_MAX_BYTES,
    );

    DiagnosticReport {
        text,
        subject: format!("Turu {} diagnostic report", crate::turu::VERSION),
        file_name: format!("turu-diagnostics-{}.txt", now.format("%Y-%m-%d_%H-%M")),
        cut,
    }
}

/// Active rendering/drawing state recorded in a [`DiagnosticReport`]'s `Drawing:` header line.
struct DrawingSummary<'a> {
    performance: Option<u8>,
    render_scale: f64,
    cooling: crate::cooling::Lightens,
    drawn_movie: Option<((u32, u32), f64)>,
    frame_interpolation: bool,
    render_thread_active: Option<bool>,
    render_thread_saved: Option<bool>,
    graphics_compatibility_active: Option<crate::host::GraphicsCompatibility>,
    graphics_compatibility_saved: Option<crate::host::GraphicsCompatibility>,
    freeze_animations: turu_bot::settings::FreezeAnimations,
    switches_off: &'a [&'static str],
}

fn format_drawing_summary(summary: &DrawingSummary<'_>) -> String {
    let perf_label = match summary.performance {
        Some(0) => "off",
        Some(1) => "balanced",
        Some(2) => "fast",
        _ => "n/a",
    };
    let requested_pct = summary.render_scale * 100.0;
    let perf_str = if summary.cooling.render_scale {
        let reason = if summary.cooling.battery_saver {
            "battery_saver"
        } else {
            "hot"
        };
        format!("{perf_label} ({requested_pct:.0}%, cooling: {reason})")
    } else {
        format!("{perf_label} ({requested_pct:.0}%)")
    };

    let viewport = match summary.drawn_movie {
        Some(((area_w, area_h), eff_scale)) => {
            let scale_axis = |len: u32| {
                if eff_scale == 1.0 {
                    len
                } else {
                    ((f64::from(len) * eff_scale).round() as u32).max(1)
                }
            };
            let drawn_w = scale_axis(area_w);
            let drawn_h = scale_axis(area_h);
            format!("{drawn_w}x{drawn_h} in {area_w}x{area_h} ({:.0}%)", eff_scale * 100.0)
        }
        None => "not_drawn".to_owned(),
    };

    let interp = if summary.cooling.interpolation {
        format!("{} (held off by cooling)", summary.frame_interpolation)
    } else {
        summary.frame_interpolation.to_string()
    };

    let render_thread = {
        let active = match summary.render_thread_active {
            Some(true) => "true",
            Some(false) => "false",
            None => "unknown",
        };
        if let Some(saved) = summary.render_thread_saved
            && summary.render_thread_active != Some(saved)
        {
            format!("{active} (saved={saved})")
        } else {
            active.to_owned()
        }
    };

    let graphics_compatibility = match (
        summary.graphics_compatibility_active,
        summary.graphics_compatibility_saved,
    ) {
        (Some(active), Some(saved)) if active != saved => {
            format!("{} (saved={})", active.key(), saved.key())
        }
        (Some(active), _) => active.key().to_owned(),
        (None, Some(saved)) => format!("unknown (saved={})", saved.key()),
        (None, None) => "n/a".to_owned(),
    };

    let switches_off = if summary.switches_off.is_empty() {
        "none".to_owned()
    } else {
        format!("[{}]", summary.switches_off.join(", "))
    };

    format!(
        "Drawing: performance={perf_str}, viewport={viewport}, frameInterpolation={interp}, renderThread={render_thread}, graphicsCompatibility={graphics_compatibility}, freezeAnimations={}, switchesOff={switches_off}",
        summary.freeze_animations.key()
    )
}

/// Clones only the newest `max_lines` from `buffer` without snapshotting the entire ring buffer.
fn recent_lines(buffer: &turu_bot::log::LogBuffer, max_lines: usize) -> (Vec<LogLine>, usize) {
    let total = buffer.len();
    let next = buffer.since(u64::MAX).1;
    let from = next.saturating_sub(max_lines as u64);
    (buffer.since(from).0, total)
}

/// Redacts and assembles `header` + `Script log` + `Client log` within `max_bytes`, keeping the
/// header, memory summary, and pinned client startup lines intact and splitting remaining byte
/// budget across both log sections.
fn assemble_diagnostic_text(
    header: &str,
    script: (&[LogLine], usize),
    client: (&[LogLine], usize),
    client_startup: &[LogLine],
    accounts: &[String],
    token: Option<&str>,
    max_bytes: usize,
) -> (String, bool) {
    let header_redacted = redact_diagnostics(header, accounts, token);
    let (mut script_text, mut cut) = format_log_section("Script log", &[], script.0, script.1);
    let (mut client_text, client_cut) = format_log_section("Client log", client_startup, client.0, client.1);
    cut |= client_cut;

    script_text = redact_diagnostics(&script_text, accounts, token);
    client_text = redact_diagnostics(&client_text, accounts, token);
    let client_pinned: Vec<String> = client_startup
        .iter()
        .map(|line| {
            let mut formatted = redact_diagnostics(&line.formatted(), accounts, token);
            formatted.push('\n');
            formatted
        })
        .collect();

    let remaining = max_bytes.saturating_sub(header_redacted.len());
    if script_text.len() + client_text.len() > remaining {
        let half = remaining / 2;
        let (script_budget, client_budget) = if script_text.len() <= half {
            (script_text.len(), remaining.saturating_sub(script_text.len()))
        } else if client_text.len() <= half {
            (remaining.saturating_sub(client_text.len()), client_text.len())
        } else {
            (half, remaining.saturating_sub(half))
        };
        if script_text.len() > script_budget {
            script_text = truncate_section_tail(&script_text, &[], script_budget);
            cut = true;
        }
        if client_text.len() > client_budget {
            client_text = truncate_section_tail(&client_text, &client_pinned, client_budget);
            cut = true;
        }
    }

    let mut text = String::with_capacity(header_redacted.len() + script_text.len() + client_text.len());
    text.push_str(&header_redacted);
    text.push_str(&script_text);
    text.push_str(&client_text);
    (text, cut)
}

/// Formats a single log section (`\n=== <title> ... ===\n...`), placing any `pinned` startup lines
/// not already in `lines` right after the heading; returns whether older lines were omitted by the
/// line limit.
fn format_log_section(title: &str, pinned: &[LogLine], lines: &[LogLine], total: usize) -> (String, bool) {
    let shown = lines.len();
    let skip = total.saturating_sub(shown);
    let mut out = String::new();
    let _ = writeln!(out, "\n=== {title} ({shown} of {total} lines) ===");
    for line in pinned {
        if !lines.iter().any(|l| line.time == l.time && line.text == l.text) {
            let _ = writeln!(out, "{}", line.formatted());
        }
    }
    if skip > 0 {
        let _ = writeln!(out, "... ({skip} older lines omitted)");
    }
    for line in lines {
        let _ = writeln!(out, "{}", line.formatted());
    }
    (out, skip > 0)
}

/// Reads the header line and last [`DIAGNOSTIC_MEMORY_LINES`] of `crash/memory-<pid>.log` using a
/// bounded tail read so long-running files are never loaded whole into memory.
fn memory_log_tail(crash_dir: &std::path::Path, pid: u32) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(crash_dir.join(format!("memory-{pid}.log"))).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut header = String::new();
    {
        let mut reader = BufReader::new(&mut file);
        let mut limited = reader.by_ref().take(4096);
        let _ = limited.read_line(&mut header);
    }
    let header_trimmed = header.trim_end_matches(['\r', '\n']);
    if header_trimmed.is_empty() {
        return None;
    }
    let tail_start = file_len.saturating_sub(DIAGNOSTIC_MEMORY_TAIL_BYTES);
    file.seek(SeekFrom::Start(tail_start)).ok()?;
    let mut tail_bytes = Vec::new();
    file.take(DIAGNOSTIC_MEMORY_TAIL_BYTES)
        .read_to_end(&mut tail_bytes)
        .ok()?;
    let tail_text = String::from_utf8_lossy(&tail_bytes);
    let mut tail_lines: Vec<&str> = tail_text.lines().collect();
    if !tail_lines.is_empty() {
        // Drop either the partial first line (when seeking past 0) or the header already captured.
        tail_lines.remove(0);
    }
    let skip = tail_lines.len().saturating_sub(DIAGNOSTIC_MEMORY_LINES);
    let mut out = String::from(header_trimmed);
    out.push('\n');
    if tail_start > 0 || skip > 0 {
        out.push_str("... (earlier readings omitted)\n");
    }
    for line in &tail_lines[skip..] {
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

/// Collects account names and any API token to scrub from diagnostic text. `usernames`: every
/// account that logged in since Turu started, or was to: the logs name more than the current one.
fn collect_secrets(bot: &Bot, usernames: Vec<String>) -> (Vec<String>, Option<String>) {
    let mut accounts: Vec<String> = Vec::new();
    for username in usernames {
        let trimmed = username.trim();
        if trimmed.len() >= 2 && !accounts.iter().any(|a| a.eq_ignore_ascii_case(trimmed)) {
            accounts.push(trimmed.to_owned());
        }
    }
    if !cfg!(test) {
        let list = turu_bot::accounts::Accounts::load(&bot.paths.accounts_file());
        for acc in list.accounts {
            let trimmed = acc.username.trim();
            if trimmed.len() >= 2 && !accounts.iter().any(|a| a.eq_ignore_ascii_case(trimmed)) {
                accounts.push(trimmed.to_owned());
            }
        }
    }
    // Longest first so a longer name is redacted before any shorter prefix/substring.
    accounts.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let token = std::env::var("TURU_API_TOKEN")
        .ok()
        .map(|t| t.trim().to_owned())
        .filter(|t| t.len() >= 8);
    (accounts, token)
}

/// Redacts account names (case-insensitively), `house-<digits>` IDs, and any API token.
/// Short names (<= 3 chars) require ASCII word boundaries so words like `in_game` or `relogins`
/// are not mangled.
fn redact_diagnostics(input: &str, accounts: &[String], token: Option<&str>) -> String {
    let mut text = redact_house_ids(input);
    if let Some(tok) = token {
        text = text.replace(tok, "<token>");
    }
    for account in accounts {
        let whole_word = account.len() <= 3;
        text = replace_ascii_case_insensitive(&text, account, "<account>", whole_word);
    }
    text
}

/// Replaces `house-<digits>` (any ASCII case on `house-`) with `house-<redacted>`.
fn redact_house_ids(input: &str) -> String {
    const PREFIX: &[u8] = b"house-";
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut last = 0;
    while i + PREFIX.len() < bytes.len() {
        if bytes[i..i + PREFIX.len()].eq_ignore_ascii_case(PREFIX) && bytes[i + PREFIX.len()].is_ascii_digit() {
            let mut end = i + PREFIX.len();
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            out.push_str(&input[last..i]);
            out.push_str("house-<redacted>");
            i = end;
            last = end;
        } else {
            i += 1;
            while i < bytes.len() && !input.is_char_boundary(i) {
                i += 1;
            }
        }
    }
    out.push_str(&input[last..]);
    out
}

/// UTF-8-safe ASCII case-insensitive replacement, optionally requiring ASCII word boundaries.
fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str, whole_word: bool) -> String {
    if needle.is_empty() || needle.len() > haystack.len() {
        return haystack.to_owned();
    }
    let h_bytes = haystack.as_bytes();
    let n_bytes = needle.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = String::with_capacity(haystack.len());
    let mut i = 0;
    let mut last = 0;
    while i + n_bytes.len() <= h_bytes.len() {
        let end = i + n_bytes.len();
        let boundary_ok =
            !whole_word || ((i == 0 || !is_word(h_bytes[i - 1])) && (end == h_bytes.len() || !is_word(h_bytes[end])));
        if boundary_ok
            && haystack.is_char_boundary(i)
            && haystack.is_char_boundary(end)
            && h_bytes[i..end].eq_ignore_ascii_case(n_bytes)
        {
            out.push_str(&haystack[last..i]);
            out.push_str(replacement);
            i = end;
            last = i;
        } else {
            i += 1;
            while i < h_bytes.len() && !haystack.is_char_boundary(i) {
                i += 1;
            }
        }
    }
    out.push_str(&haystack[last..]);
    out
}

/// Truncates a log section to `max_bytes`, preserving its `\n=== <title> ===\n` heading, any
/// `pinned` startup lines (each ending with `\n`), and the newest lines on a clean UTF-8 line
/// boundary.
fn truncate_section_tail(section: &str, pinned: &[String], max_bytes: usize) -> String {
    if section.len() <= max_bytes {
        return section.to_owned();
    }
    let heading_end = section
        .strip_prefix('\n')
        .and_then(|rest| rest.find('\n').map(|idx| idx + 2))
        .unwrap_or(0);
    let heading = &section[..heading_end];
    if max_bytes < heading.len() {
        return String::new();
    }
    let body = &section[heading_end..];
    let marker = "... (truncated to most recent lines)\n";
    let pinned_bytes: usize = pinned.iter().map(String::len).sum();
    let prefix_len = heading.len() + pinned_bytes + marker.len();
    if max_bytes <= prefix_len {
        let mut out = heading.to_owned();
        for line in pinned {
            if out.len() + line.len() <= max_bytes {
                out.push_str(line);
            }
        }
        return out;
    }
    let keep = max_bytes - prefix_len;
    let mut start = body.len().saturating_sub(keep);
    while start < body.len() && !body.is_char_boundary(start) {
        start += 1;
    }
    if let Some(nl) = body[start..].find('\n') {
        start += nl + 1;
    }
    let tail = &body[start..];
    let mut out = String::with_capacity(max_bytes.min(section.len()));
    out.push_str(heading);
    for line in pinned {
        let trimmed = line.trim_end_matches('\n');
        if !tail.lines().any(|t| t == trimmed) {
            out.push_str(line);
        }
    }
    out.push_str(marker);
    out.push_str(tail);
    out
}

/// The logs' actions (`POST /models/logs/do`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "typegen",
    derive(facet::Facet),
    facet(tag = "action", rename_all = "kebab-case")
)]
#[serde(tag = "action", rename_all = "kebab-case")]
#[repr(C)]
pub enum LogsAct {
    /// Clears the log of `kind` ("script", "debug", ...).
    Clear { kind: String },
    /// Builds a redacted diagnostic report for sharing or saving.
    Diagnostics,
}

pub fn act(bot: &Bot, act: LogsAct) -> Result<serde_json::Value, String> {
    match act {
        LogsAct::Clear { kind } => {
            clear(bot, &kind)?;
            Ok(serde_json::json!({}))
        }
        LogsAct::Diagnostics => super::to_json(&diagnostics(bot)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_account_names_house_ids_and_tokens() {
        let raw = "Logged in as Questwalker\nYou joined \"house-70945279\"\nquestwalker is in House-123\ntoken=secret-token-12345";
        let redacted = redact_diagnostics(raw, &["Questwalker".to_owned()], Some("secret-token-12345"));
        assert!(!redacted.to_ascii_lowercase().contains("questwalker"));
        assert!(!redacted.contains("70945279"));
        assert!(!redacted.contains("123"));
        assert!(!redacted.contains("secret-token-12345"));
        assert!(redacted.contains("Logged in as <account>"));
        assert!(redacted.contains("house-<redacted>"));
        assert!(redacted.contains("token=<token>"));
    }

    #[test]
    fn diagnostics_redacts_the_accounts_logged_in_before() {
        let bot = Bot::new();
        bot.state.lock().set_username("Questwalker".to_owned());
        bot.logs.script.push("Loading mailbox for questwalker.");
        bot.state.lock().set_username("Moonherald".to_owned());
        bot.logs.script.push("Loading mailbox for moonherald.");
        // Logging in again doesn't list an account twice.
        bot.state.lock().set_username("Questwalker".to_owned());
        assert_eq!(bot.state.lock().usernames, ["Questwalker", "Moonherald"]);
        // An account whose login hasn't finished, or failed, is named too.
        turu_bot::api::servers::set_login_info(&bot, "Dawnseeker", "");
        bot.logs.script.push("Logging in as Dawnseeker");
        // The logs outlive the tab's game.
        bot.set_host(None);

        let text = diagnostics(&bot).text.to_ascii_lowercase();
        assert_eq!(text.matches("loading mailbox for <account>.").count(), 2);
        for name in ["questwalker", "moonherald", "dawnseeker"] {
            assert!(!text.contains(name), "{name}");
        }
    }

    #[test]
    fn diagnostics_includes_header_and_redacted_logs() {
        let bot = Bot::new();
        {
            let mut state = bot.state.lock();
            state.username = Some("Questwalker".to_owned());
            state.map_name = Some("house-999111".to_owned());
            state.in_game = true;
        }
        bot.logs.script.push("Farming as Questwalker");
        bot.logs.debug.push("You joined \"house-999111\"");

        let report = diagnostics(&bot);
        assert!(report.text.contains("diagnostic report"));
        assert!(report.text.contains("Session: in_game"));
        assert!(report.text.contains("Farming as <account>"));
        assert!(report.text.contains("house-<redacted>"));
        assert!(!report.text.contains("Questwalker"));
        assert!(!report.text.contains("999111"));
        assert!(report.file_name.starts_with("turu-diagnostics-"));
        assert!(report.file_name.ends_with(".txt"));
        assert!(!report.cut);
    }

    #[test]
    fn short_account_names_use_word_boundaries() {
        let raw = "Session: in_game\nLogged in as in\nrelogins: 1\nClient log: log joined";
        let redacted = redact_diagnostics(raw, &["log".to_owned(), "in".to_owned()], None);
        assert!(redacted.contains("Session: in_game"));
        assert!(redacted.contains("relogins: 1"));
        assert!(redacted.contains("Logged <account> as <account>"));
        assert!(redacted.contains("Client <account>: <account> joined"));
    }

    #[test]
    fn huge_client_log_keeps_header_and_script_log_intact() {
        let now = chrono::Local::now();
        let script = vec![LogLine {
            time: now,
            text: "Farming Void Aura".to_owned(),
        }];
        let client: Vec<LogLine> = (0..50)
            .map(|i| LogLine {
                time: now,
                text: format!("client-entry-{i:02}-{}", "x".repeat(40)),
            })
            .collect();
        let (text, cut) = assemble_diagnostic_text(
            "Turu test header\nSession: in_game\n",
            (&script, script.len()),
            (&client, client.len()),
            &[],
            &[],
            None,
            600,
        );
        assert!(cut);
        assert!(text.len() <= 600);
        assert!(text.starts_with("Turu test header\nSession: in_game\n"));
        assert!(text.contains("Farming Void Aura"));
        assert!(text.contains("=== Client log"));
        assert!(text.contains("client-entry-49"));
    }

    #[test]
    fn truncate_section_tail_preserves_heading_utf8_and_line_boundary() {
        let section =
            "\n=== Client log (4 of 4 lines) ===\nline1-padding-0123456789\nline2-ééé-0123456789\nline3\nline4\n";
        let cut = truncate_section_tail(section, &[], 90);
        assert!(cut.starts_with("\n=== Client log (4 of 4 lines) ===\n... (truncated"));
        assert!(cut.ends_with("line4\n"));
        assert!(cut.len() <= 90);

        // When max_bytes is smaller than the heading itself, return empty so len <= max_bytes holds.
        assert_eq!(truncate_section_tail(section, &[], 10), "");

        // Exact line comparison: a suffix match inside a longer tail line does not suppress a pinned line.
        let pinned = vec!["Graphics: gl\n".to_owned()];
        let section_with_suffix = "\n=== Client log (3 of 3 lines) ===\nGraphics: gl\npadding-0123456789-0123456789-0123456789-0123456789\nnote: Graphics: gl\n";
        let cut_pinned = truncate_section_tail(section_with_suffix, &pinned, 115);
        assert!(cut_pinned.len() <= 115);
        assert!(cut_pinned.starts_with("\n=== Client log (3 of 3 lines) ===\nGraphics: gl\n... (truncated"));
        assert!(cut_pinned.ends_with("note: Graphics: gl\n"));
    }

    #[test]
    fn format_drawing_summary_covers_viewport_cooling_and_switches() {
        use crate::cooling::Lightens;
        use crate::host::GraphicsCompatibility;
        use turu_bot::settings::FreezeAnimations;

        let floored = format_drawing_summary(&DrawingSummary {
            performance: Some(2),
            render_scale: 0.70,
            cooling: Lightens::default(),
            drawn_movie: Some(((1380, 720), 550.0 / 720.0)),
            frame_interpolation: false,
            render_thread_active: Some(false),
            render_thread_saved: Some(true),
            graphics_compatibility_active: Some(GraphicsCompatibility::Normal),
            graphics_compatibility_saved: Some(GraphicsCompatibility::Normal),
            freeze_animations: FreezeAnimations::Others,
            switches_off: &[],
        });
        assert_eq!(
            floored,
            "Drawing: performance=fast (70%), viewport=1054x550 in 1380x720 (76%), frameInterpolation=false, renderThread=false (saved=true), graphicsCompatibility=normal, freezeAnimations=others, switchesOff=none"
        );

        let cooling_saver = format_drawing_summary(&DrawingSummary {
            performance: Some(0),
            render_scale: 0.85,
            cooling: Lightens {
                render_scale: true,
                interpolation: true,
                battery_saver: true,
            },
            drawn_movie: None,
            frame_interpolation: true,
            render_thread_active: Some(true),
            render_thread_saved: Some(true),
            graphics_compatibility_active: None,
            graphics_compatibility_saved: None,
            freeze_animations: FreezeAnimations::All,
            switches_off: &["RUFFLE_NO_ATLAS", "lean-render"],
        });
        assert_eq!(
            cooling_saver,
            "Drawing: performance=off (85%, cooling: battery_saver), viewport=not_drawn, frameInterpolation=true (held off by cooling), renderThread=true, graphicsCompatibility=n/a, freezeAnimations=all, switchesOff=[RUFFLE_NO_ATLAS, lean-render]"
        );

        // Changed from Compatibility to Safe before restart: active switches still reflect Compatibility.
        let pending_restart = format_drawing_summary(&DrawingSummary {
            performance: Some(1),
            render_scale: 0.70,
            cooling: Lightens {
                render_scale: true,
                interpolation: false,
                battery_saver: false,
            },
            drawn_movie: Some(((1920, 1080), 1.0)),
            frame_interpolation: false,
            render_thread_active: None,
            render_thread_saved: None,
            graphics_compatibility_active: Some(GraphicsCompatibility::Compatibility),
            graphics_compatibility_saved: Some(GraphicsCompatibility::Safe),
            freeze_animations: FreezeAnimations::Off,
            switches_off: &["RUFFLE_NO_STILL"],
        });
        assert_eq!(
            pending_restart,
            "Drawing: performance=balanced (70%, cooling: hot), viewport=1920x1080 in 1920x1080 (100%), frameInterpolation=false, renderThread=unknown, graphicsCompatibility=compatibility (saved=safe), freezeAnimations=off, switchesOff=[RUFFLE_NO_STILL]"
        );
    }

    #[test]
    fn diagnostics_includes_drawing_line() {
        let bot = Bot::new();
        let report = diagnostics(&bot);
        assert!(report.text.contains("Drawing: performance="));
        assert!(report.text.contains("viewport="));
        assert!(report.text.contains("graphicsCompatibility=n/a"));
        assert!(report.text.contains("freezeAnimations=off"));
        assert!(report.text.contains("switchesOff="));
    }

    #[test]
    fn diagnostics_preserves_pinned_startup_lines_past_limit_and_truncation() {
        // Under DIAGNOSTIC_LOG_LINES: startup lines appear once, not duplicated.
        let small = Bot::new();
        small.logs.debug.push("Graphics: gl on PowerVR Rogue GE8320");
        small.logs.debug.push("Device: OpenGL ES 3.2");
        small.logs.debug.push("Game client loaded");
        let small_report = diagnostics(&small);
        assert_eq!(
            small_report
                .text
                .matches("Graphics: gl on PowerVR Rogue GE8320")
                .count(),
            1
        );
        assert_eq!(small_report.text.matches("Device: OpenGL ES 3.2").count(), 1);

        // Over DIAGNOSTIC_LOG_LINES: pinned startup lines stay at the top of Client log above the
        // omitted-lines marker and are redacted like the rest of the report.
        let bot = Bot::new();
        bot.state.lock().username = Some("Questwalker".to_owned());
        bot.logs
            .debug
            .push("Graphics: gl on PowerVR Rogue GE8320 (Questwalker)");
        bot.logs.debug.push("Device: OpenGL ES 3.2");
        for i in 0..300 {
            bot.logs.debug.push(format!("debug-line-{i:03}"));
        }
        let report = diagnostics(&bot);
        assert!(report.cut);
        assert!(!report.text.contains("Questwalker"));
        let heading_pos = report
            .text
            .find("=== Client log (250 of 302 lines) ===")
            .expect("client log heading");
        let gfx_pos = report
            .text
            .find("Graphics: gl on PowerVR Rogue GE8320 (<account>)")
            .expect("pinned graphics line");
        let dev_pos = report.text.find("Device: OpenGL ES 3.2").expect("pinned device line");
        let omitted_pos = report
            .text
            .find("... (52 older lines omitted)")
            .expect("omitted lines marker");
        assert!(heading_pos < gfx_pos && gfx_pos < dev_pos && dev_pos < omitted_pos);
        assert!(report.text.contains("debug-line-299"));

        // Tight max_bytes tail truncation still keeps heading + pinned startup lines intact.
        let (recent, total) = recent_lines(&bot.logs.debug, DIAGNOSTIC_LOG_LINES);
        let startup = bot.logs.debug.startup();
        let (tight, cut) = assemble_diagnostic_text(
            "Turu test header\n",
            (&[], 0),
            (&recent, total),
            &startup,
            &["Questwalker".to_owned()],
            None,
            450,
        );
        assert!(cut);
        assert!(tight.len() <= 450, "tight len was {}", tight.len());
        let tight_heading = tight
            .find("=== Client log (250 of 302 lines) ===")
            .expect("tight heading");
        let tight_gfx = tight
            .find("Graphics: gl on PowerVR Rogue GE8320 (<account>)")
            .expect("tight pinned graphics line");
        let tight_dev = tight.find("Device: OpenGL ES 3.2").expect("tight pinned device line");
        let tight_trunc = tight
            .find("... (truncated to most recent lines)")
            .expect("tight truncation marker");
        assert!(tight_heading < tight_gfx && tight_gfx < tight_dev && tight_dev < tight_trunc);
        assert!(tight.contains("debug-line-299"));
    }
}
