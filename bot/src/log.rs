//! Log buffers the UI shows (Script Loader's "SCRIPT LOG", Diagnostics > Logs, Packet Logger).

use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    /// `bot.log(...)` and script lifecycle messages.
    Script,
    /// Flash `debug` messages and bot internals.
    Debug,
    /// Outgoing `%xt%zm%...%` packets (VibeSkua: the `packet` event).
    Packet,
}

#[derive(Debug, Clone)]
pub struct LogLine {
    pub time: chrono::DateTime<chrono::Local>,
    pub text: String,
}

impl LogLine {
    pub fn formatted(&self) -> String {
        format!("[{}] {}", self.time.format("%H:%M:%S"), self.text)
    }
}

/// Maximum number of startup hardware/drawing lines pinned in [`LogBuffer`] so long sessions or
/// log clears don't lose GPU/driver identification in diagnostic reports.
const MAX_STARTUP_LINES: usize = 8;

const STARTUP_DEBUG_PREFIXES: [&str; 4] = [
    "Graphics: ",
    "Device: ",
    "Graphics Compatibility: ",
    "Render Thread: ",
];

fn is_startup_debug_line(text: &str) -> bool {
    STARTUP_DEBUG_PREFIXES
        .iter()
        .any(|prefix| text.starts_with(prefix))
}

pub struct LogBuffer {
    name: &'static str,
    lines: Mutex<VecDeque<LogLine>>,
    /// Pinned startup hardware/drawing lines (populated only for the `"debug"` buffer).
    startup: Mutex<Vec<LogLine>>,
    capacity: usize,
    /// Bumped on every change, so the UI can tell when to scroll.
    version: AtomicU64,
    /// Lines pushed so far: the next line's number (the control API's `since`).
    pushed: AtomicU64,
}

impl LogBuffer {
    pub fn new(name: &'static str, capacity: usize) -> Self {
        Self {
            name,
            lines: Mutex::new(VecDeque::new()),
            startup: Mutex::new(Vec::new()),
            capacity,
            version: AtomicU64::new(0),
            pushed: AtomicU64::new(0),
        }
    }

    pub fn push(&self, text: impl Into<String>) {
        let text = text.into();
        if self.name == "debug" {
            tracing::info!(target: "turu", "{text}");
        }
        let line = LogLine {
            time: chrono::Local::now(),
            text,
        };
        if self.name == "debug" && is_startup_debug_line(&line.text) {
            let mut startup = self.startup.lock();
            if startup.len() < MAX_STARTUP_LINES {
                startup.push(line.clone());
            }
        }
        let mut lines = self.lines.lock();
        if lines.len() >= self.capacity {
            lines.pop_front();
        }
        lines.push_back(line);
        self.version.fetch_add(1, Ordering::Relaxed);
        self.pushed.fetch_add(1, Ordering::Relaxed);
    }

    pub fn clear(&self) {
        self.lines.lock().clear();
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    /// Clears the log and returns what it held, for an undo ([`Self::restore`]).
    pub fn take(&self) -> Vec<LogLine> {
        let lines = std::mem::take(&mut *self.lines.lock());
        self.version.fetch_add(1, Ordering::Relaxed);
        lines.into()
    }

    /// Puts back lines [`Self::take`] returned, before the ones pushed since, as many as the
    /// capacity keeps (the oldest go first).
    pub fn restore(&self, earlier: Vec<LogLine>) {
        let mut lines = self.lines.lock();
        let mut all: VecDeque<LogLine> = earlier.into();
        all.extend(std::mem::take(&mut *lines));
        while all.len() > self.capacity {
            all.pop_front();
        }
        *lines = all;
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> Vec<LogLine> {
        self.lines.lock().iter().cloned().collect()
    }

    /// Snapshot of pinned startup hardware/drawing lines (non-empty only for the `"debug"` buffer).
    /// Survives ring-buffer eviction, [`Self::clear`], and [`Self::take`].
    pub fn startup(&self) -> Vec<LogLine> {
        self.startup.lock().clone()
    }

    /// The lines numbered `from` and later that are still kept, and the next line's number.
    /// Lines are numbered from 0 in the order they were pushed.
    pub fn since(&self, from: u64) -> (Vec<LogLine>, u64) {
        let lines = self.lines.lock();
        let next = self.pushed.load(Ordering::Relaxed);
        let first = next.saturating_sub(lines.len() as u64);
        let skip = usize::try_from(from.saturating_sub(first)).unwrap_or(usize::MAX);
        (lines.iter().skip(skip).cloned().collect(), next)
    }

    /// Up to `limit` newest lines paired with their 0-based sequence numbers, and the next
    /// sequence number, under one lock without cloning the entire ring buffer.
    pub fn tail(&self, limit: usize) -> (Vec<(u64, LogLine)>, u64) {
        let lines = self.lines.lock();
        let next = self.pushed.load(Ordering::Relaxed);
        if limit == 0 || lines.is_empty() {
            return (Vec::new(), next);
        }
        let first = next.saturating_sub(lines.len() as u64);
        let skip = lines.len().saturating_sub(limit);
        let out = lines
            .iter()
            .skip(skip)
            .enumerate()
            .map(|(offset, line)| (first + (skip + offset) as u64, line.clone()))
            .collect();
        (out, next)
    }

    pub fn len(&self) -> usize {
        self.lines.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// When the newest line was logged, and how long ago.
    pub fn last_time(&self) -> Option<(chrono::DateTime<chrono::Local>, std::time::Duration)> {
        let time = self.lines.lock().back()?.time;
        Some((
            time,
            (chrono::Local::now() - time).to_std().unwrap_or_default(),
        ))
    }

    /// The newest logged line's message text, without cloning the whole buffer.
    pub fn last_text(&self) -> Option<String> {
        self.lines.lock().back().map(|line| line.text.clone())
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn text(&self) -> String {
        let lines = self.lines.lock();
        let mut out = String::new();
        for line in lines.iter() {
            out.push_str(&line.formatted());
            out.push('\n');
        }
        out
    }
}

pub struct Logs {
    pub script: LogBuffer,
    pub debug: LogBuffer,
    pub packets: LogBuffer,
    /// Diagnostics > Logger is on: outgoing packets go to `packets`.
    pub packet_logging: std::sync::atomic::AtomicBool,
    /// The Logger's unticked "Show" filters, bit `i` for `packet_filters::LOGGER_FILTERS[i]`:
    /// packets they take aren't logged (VibeSkua `LogPackets`). 0: every filter ticked.
    pub packet_hidden: std::sync::atomic::AtomicU32,
}

impl Default for Logs {
    fn default() -> Self {
        Self {
            script: LogBuffer::new("script", 5000),
            debug: LogBuffer::new("debug", 5000),
            packets: LogBuffer::new("packets", 1000),
            packet_logging: std::sync::atomic::AtomicBool::new(false),
            packet_hidden: std::sync::atomic::AtomicU32::new(0),
        }
    }
}

/// `TURU_PACKET_LOG` (set, not `0`): every packet the client sends also goes to the app's log
/// (target `turu::packet`), as Diagnostics > Logger does in the window. Without a window it's the
/// only way to see them: which action the server called "too soon", say.
pub fn packets_to_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TURU_PACKET_LOG").is_ok_and(|v| !v.is_empty() && v != "0"))
}

impl Logs {
    /// Whether the Logger keeps `packet` with its current filters.
    pub fn keeps_packet(&self, packet: &str) -> bool {
        let hidden = self.packet_hidden.load(Ordering::Relaxed);
        let checked: Vec<bool> = (0..crate::packet_filters::LOGGER_FILTERS.len())
            .map(|i| hidden & (1 << i) == 0)
            .collect();
        crate::packet_filters::logger_keeps(packet, &checked)
    }

    pub fn get(&self, kind: LogKind) -> &LogBuffer {
        match kind {
            LogKind::Script => &self.script,
            LogKind::Debug => &self.debug,
            LogKind::Packet => &self.packets,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LogBuffer;

    fn texts(buffer: &LogBuffer) -> Vec<String> {
        buffer.snapshot().into_iter().map(|l| l.text).collect()
    }

    /// Undoing a Clear puts the old lines back before the ones logged since, within the
    /// capacity, and keeps `since` numbering them as before.
    #[test]
    fn restores_what_was_taken() {
        let buffer = LogBuffer::new("script", 3);
        buffer.push("a");
        buffer.push("b");
        let taken = buffer.take();
        assert!(buffer.is_empty());
        buffer.push("c");
        buffer.push("d");
        buffer.restore(taken);
        assert_eq!(texts(&buffer), ["b", "c", "d"]);
        let (lines, next) = buffer.since(1);
        assert_eq!(next, 4);
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn tail_returns_newest_lines_with_sequence_numbers() {
        let buffer = LogBuffer::new("script", 4);
        assert_eq!(buffer.tail(5).0.len(), 0);
        assert_eq!(buffer.tail(5).1, 0);

        for i in 0..6 {
            buffer.push(format!("line {i}"));
        }
        let (tail, next) = buffer.tail(2);
        assert_eq!(next, 6);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].0, 4);
        assert_eq!(tail[0].1.text, "line 4");
        assert_eq!(tail[1].0, 5);
        assert_eq!(tail[1].1.text, "line 5");

        // limit > len returns all buffered lines with accurate sequence numbers.
        let (all, next) = buffer.tail(20);
        assert_eq!(next, 6);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].0, 2);
        assert_eq!(all[3].0, 5);

        let (empty, next) = buffer.tail(0);
        assert!(empty.is_empty());
        assert_eq!(next, 6);

        // Post-clear and post-restore behavior stays monotonic and never underflows.
        let taken = buffer.take();
        assert!(buffer.tail(5).0.is_empty());
        assert_eq!(buffer.tail(5).1, 6);
        buffer.push("after-clear");
        let (post_clear, next) = buffer.tail(5);
        assert_eq!(next, 7);
        assert_eq!(post_clear.len(), 1);
        assert_eq!(post_clear[0].0, 6);
        assert_eq!(post_clear[0].1.text, "after-clear");

        buffer.restore(taken);
        let (restored, next) = buffer.tail(10);
        assert_eq!(next, 7);
        assert_eq!(restored.len(), 4);
        assert_eq!(restored[3].0, 6);
        assert_eq!(restored[3].1.text, "after-clear");
    }

    #[test]
    fn pins_startup_debug_lines_across_eviction_and_clear() {
        let debug = LogBuffer::new("debug", 3);
        debug.push("Graphics: gl on PowerVR Rogue GE8320");
        debug.push("Device: OpenGL ES 3.2");
        debug.push("Graphics Compatibility: Compatibility");
        debug.push("Render Thread: pictures are drawn on a render thread");
        debug.push("Game client loaded");
        debug.push("You joined \"battleon\"");

        // Ring buffer evicted the earliest lines, but startup() still holds all 4 pinned lines.
        assert_eq!(
            texts(&debug),
            [
                "Render Thread: pictures are drawn on a render thread",
                "Game client loaded",
                "You joined \"battleon\"",
            ]
        );
        let pinned = |b: &LogBuffer| b.startup().into_iter().map(|l| l.text).collect::<Vec<_>>();
        assert_eq!(
            pinned(&debug),
            [
                "Graphics: gl on PowerVR Rogue GE8320",
                "Device: OpenGL ES 3.2",
                "Graphics Compatibility: Compatibility",
                "Render Thread: pictures are drawn on a render thread",
            ]
        );

        // clear() and take() do not drop pinned startup lines.
        debug.clear();
        assert!(debug.is_empty());
        assert_eq!(pinned(&debug).len(), 4);
        let _ = debug.take();
        assert_eq!(pinned(&debug).len(), 4);

        // Capped at MAX_STARTUP_LINES.
        for i in 0..10 {
            debug.push(format!("Graphics: extra-{i}"));
        }
        assert_eq!(pinned(&debug).len(), super::MAX_STARTUP_LINES);

        // Non-debug buffers ignore matching prefixes.
        let script = LogBuffer::new("script", 8);
        script.push("Graphics: ignored");
        script.push("Device: ignored");
        assert!(script.startup().is_empty());
    }
}
