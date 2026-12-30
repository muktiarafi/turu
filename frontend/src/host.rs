//! Turu: what the bot windows ask of the operating system (file dialogs, the browser, the file
//! manager), so the same windows run where those work differently (Android's system picker
//! answers through an `Intent`). The app installs its [`Host`] once, with [`set`]; until then
//! (and without a window) nothing opens. Called `Platform` until 2026-11-23
//! (docs/NATIVE_UI_PROPOSAL.md, L1): in a process tab's client it forwards to the shell.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// What a file dialog asks: rfd's `AsyncFileDialog`, without the parent window.
#[derive(Debug, Clone, Default)]
pub struct FileDialog {
    pub title: Option<String>,
    pub directory: Option<PathBuf>,
    pub file_name: Option<String>,
    /// Name and extensions (without the dot; `*` for any).
    pub filters: Vec<(String, Vec<String>)>,
}

impl FileDialog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters
            .push((name.into(), extensions.iter().map(|e| (*e).to_owned()).collect()));
        self
    }

    pub fn set_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn set_directory(mut self, directory: impl AsRef<Path>) -> Self {
        self.directory = Some(directory.as_ref().to_owned());
        self
    }

    pub fn set_file_name(mut self, file_name: impl Into<String>) -> Self {
        self.file_name = Some(file_name.into());
        self
    }
}

/// Gets a file dialog's answer: the chosen path, `None` when cancelled. Called on any thread.
pub type Answer = Box<dyn FnOnce(Option<PathBuf>) + Send>;

pub trait Host: Send + Sync {
    /// Shows an "open file" dialog; false when it can't (one is open already). Called on the UI
    /// thread, and never waits for the answer.
    fn pick_file(&self, dialog: FileDialog, answer: Answer) -> bool;

    /// Shows a "save file" dialog, like [`Host::pick_file`].
    fn save_file(&self, dialog: FileDialog, answer: Answer) -> bool;

    /// Opens a web page in the browser.
    fn open_url(&self, url: &str);

    /// Shows a folder in the file manager.
    fn open_folder(&self, folder: &Path);

    /// Opens a file with the program the system associates with it.
    fn open_file(&self, path: &Path);

    /// Whether [`Host::pick_file`] and [`Host::save_file`] show dialogs; the windows
    /// hide what needs one when they don't.
    fn has_file_dialogs(&self) -> bool {
        true
    }

    /// Whether [`Host::open_file`] opens files in an app (Edit Script, Open VSCode).
    fn opens_files(&self) -> bool {
        true
    }

    /// Whether Army can start accounts in `turu` processes of their own (Army > Accounts' "In
    /// its own window" and "Without a window"); else only in tabs.
    fn launches_processes(&self) -> bool {
        true
    }

    /// Whether several clients work together: the Army menu (Accounts, Army Control, New Tab)
    /// and Plugins > Butler. Where it's false they're hidden.
    fn has_army(&self) -> bool {
        true
    }

    /// Whether the tabs are limited by Options > Application > Tab Limit (`AppSettings::tab_limit`):
    /// on Android, where Ruffle tabs count up to `slots::RUFFLE_MOST` and No Flash tabs can take
    /// the rest up to `slots::POOL`.
    fn limits_tabs(&self) -> bool {
        false
    }

    /// Options > Application saved another Tab Limit. Where each tab is a process of its own
    /// (Turu's Android app), the others and the shell read it again (`Bot::reload_tab_limit`).
    fn tab_limit_saved(&self) {}

    /// Whether Grid View (every tab at once) is offered: the nav bar's Grid. Where it's false
    /// the button is hidden and the frontend ignores `TabRequest::Grid`.
    fn has_grid_view(&self) -> bool {
        true
    }

    /// Whether the screen is touched rather than pointed at: no hover, so tooltips never show,
    /// and controls need finger-sized targets (48 points, Android's minimum).
    fn is_touch(&self) -> bool {
        false
    }

    /// Whether keyboard shortcuts work: Options > HotKeys and its bindings (VibeSkua's F10, F9,
    /// ...). The desktop only: both Android apps hide them.
    fn has_hotkeys(&self) -> bool {
        true
    }

    /// Whether [`Host::share_text`] opens the system's share sheet (Android): the log and
    /// crash report windows show Share then.
    fn shares_text(&self) -> bool {
        false
    }

    /// Hands a text to another app (mail, a chat, Drive) through the system's share sheet.
    fn share_text(&self, _subject: &str, _text: &str) {}

    /// Whether crash reports can be sent to Turu's developers automatically (builds with a Sentry
    /// DSN, Android and desktop): Turu then asks once, and Options > Application has a switch.
    fn uploads_crash_reports(&self) -> bool {
        false
    }

    /// Turns the automatic crash reports on or off now (the choice is kept in `settings.json`,
    /// `send_crash_reports`, which the app reads at start).
    fn set_crash_uploads(&self, _on: bool) {}

    /// Asks "Send crash reports?" with the system's own dialog (Android), which answers through
    /// `gui::turu::answer_crash_upload_question`; false where there is none, and the UI asks.
    fn ask_crash_uploads(&self, _question: &Question) -> bool {
        false
    }

    /// Whether [`Host::alert`] tells the user anything (Android's notifications): the tabs
    /// are watched for alerts only then (`turu::watch_alerts`).
    fn posts_alerts(&self) -> bool {
        false
    }

    /// Tells the user `title` and `text` the system's way, heard with the screen off (Android: a
    /// notification in the `kind`'s channel, while the app isn't on screen). Called on a thread
    /// of its own.
    fn alert(&self, _kind: Alert, _title: &str, _text: &str) {}

    /// Whether [`Host::install_package`] installs a downloaded app package (Android's APK):
    /// the update window then downloads and installs an update instead of linking to it.
    fn installs_packages(&self) -> bool {
        false
    }

    /// Hands the package at `path` (downloaded and checked) to the system's installer, which asks
    /// the user to confirm; the outcome comes back through `turu::package_install_finished`.
    /// Err when it couldn't start. Called on a thread of its own.
    fn install_package(&self, _path: &Path) -> Result<(), String> {
        Err("this platform doesn't install packages".into())
    }

    /// Plays VibeSkua's `Console.Beep()` ([`beep_sample`]: 800 Hz for 200 ms) on the system's
    /// default sound output, apart from the game's sound (heard while the game is muted), and
    /// returns once it has played. Called on a thread of its own (Notify Drop); nothing plays
    /// without a sound device or a window.
    fn beep(&self) {}

    /// Whether frame interpolation is on, as the user set it (Options > Application's switch): on
    /// Android it can be off for a while as the phone cools (docs/THERMAL_PROPOSAL.md).
    fn frame_interpolation(&self) -> bool {
        #[cfg(feature = "ruffle")]
        let on = ruffle_core::frame_interpolation::enabled();
        #[cfg(not(feature = "ruffle"))]
        let on = false;
        on
    }

    /// Turns Mugetsu's frame interpolation (`ruffle_core::frame_interpolation`) on or off from
    /// Options > Application, and saves the choice where the frontend reads it at start (the
    /// desktop: Mugetsu's `mugetsu-interpolation.txt`, also set by the game's right-click menu).
    fn set_frame_interpolation(&self, on: bool) {
        #[cfg(feature = "ruffle")]
        ruffle_core::frame_interpolation::set_enabled(on);
        // Ruffle's only: other clients draw the game themselves.
        #[cfg(not(feature = "ruffle"))]
        let _ = on;
    }

    /// The graphics APIs Options > Application offers, as (value, name), "" for Automatic, and
    /// the saved one's value; None where it doesn't offer them (the window has the game's
    /// right-click menu; a process tab's client has none: docs/TAB_PROCESSES_PROPOSAL.md, M5).
    fn graphics_choices(&self) -> Option<(Vec<(&'static str, &'static str)>, &'static str)> {
        None
    }

    /// Whether Automatic draws with its second choice, the first having stopped Turu too often
    /// (Android's `gl_guard`): the choice made again gives the first its tries again.
    fn graphics_fell_back(&self) -> bool {
        false
    }

    /// Restarts Turu with the graphics API `value` names (from `graphics_choices`), after asking.
    fn set_graphics(&self, _value: &str) {}

    /// Background silent audio keep-alive choices for Options > Application, as `(value, name)`,
    /// `""` for Automatic, and the saved choice's value; `None` where the platform doesn't offer
    /// it (Android only).
    fn background_audio_choices(&self) -> Option<(Vec<(&'static str, &'static str)>, &'static str)> {
        None
    }

    /// Saves the background silent audio keep-alive mode (`""`, `"on"`, or `"off"`) and wakes the
    /// slot status loop so changes apply live.
    fn set_background_audio(&self, _value: &str) {}

    /// The rest of the game's right-click menu in the window (Mugetsu's), for Options > Application
    /// where there's no such menu (a process tab's client): whether the FPS counter is on, or
    /// None where Options doesn't offer it.
    fn show_fps(&self) -> Option<bool> {
        None
    }

    /// Turns the FPS counter on or off, and saves it.
    fn set_show_fps(&self, _on: bool) {}

    /// Mugetsu 2.0.0's Performance mode (0 off, 1 balanced, 2 fast: the game drawn at 85% or 70%
    /// of its area's width and height and stretched), or None where Options doesn't offer it.
    fn performance(&self) -> Option<u8> {
        None
    }

    /// Sets Performance mode, from the next picture on, and saves it.
    fn set_performance(&self, _level: u8) {}

    /// The share of the game's area it is drawn at now (see `performance`): 1.0 for all of it.
    fn render_scale(&self) -> f64 {
        1.0
    }

    /// Options > Application's Cool Down When Hot and Draw Lightly in Battery Saver, as saved
    /// (docs/THERMAL_PROPOSAL.md, M2), or None where Options doesn't offer them (Android only).
    fn cooling_switches(&self) -> Option<crate::cooling::Switches> {
        None
    }

    /// Turns one of the cooling switches on or off, and saves it.
    fn set_cooling_switch(&self, _switch: crate::cooling::Switch, _on: bool) {}

    /// What cooling changes of this tab's drawing now, for Options' rows ("Lighter while ...").
    fn cooling_lightens(&self) -> crate::cooling::Lightens {
        crate::cooling::Lightens::default()
    }

    /// Mugetsu 2.0.0's memory limit in MB (0: none), or None where Options doesn't offer it.
    fn memory_limit_mb(&self) -> Option<u32> {
        None
    }

    /// Sets the memory limit and saves it.
    fn set_memory_limit_mb(&self, _mb: u32) {}

    /// The process's memory as the limit counts it (Task Manager's figure), in MB.
    fn memory_now_mb(&self) -> Option<u64> {
        None
    }

    /// Frees now what the game isn't using (Mugetsu's "Free memory now").
    fn free_memory(&self) {}

    /// Mugetsu 2.0.0's frame pacing, with frame interpolation: whether it's uncapped (pictures go
    /// out without waiting for the display's refresh), and the FPS limit then (0: none, 1: just
    /// under the display's rate, else that many a second); None where Options doesn't offer it
    /// (as `show_fps`; the window has the game's right-click menu).
    fn frame_pacing(&self) -> Option<(bool, u32)> {
        None
    }

    /// Picks uncapped pacing or v-sync, and saves it.
    fn set_uncapped(&self, _on: bool) {}

    /// Sets the FPS limit (as `frame_pacing` gives it), and saves it.
    fn set_fps_limit(&self, _limit: u32) {}

    /// Whether the window is full screen, or None where Options doesn't offer it (as `show_fps`).
    fn full_screen(&self) -> Option<bool> {
        None
    }

    /// Makes the window full screen (Esc leaves it) or not.
    fn set_full_screen(&self, _on: bool) {}

    /// Whether Options offers Open Log Folder (as `show_fps`).
    fn opens_log_folder(&self) -> bool {
        false
    }

    /// Opens the folder of Turu's log in the file manager.
    fn open_log_folder(&self) {}

    /// Android's Graphics Compatibility mode saved for the next start, or None where Options
    /// doesn't offer it (a computer has a `safe-drawing` file next to the program).
    fn graphics_compatibility(&self) -> Option<GraphicsCompatibility> {
        None
    }

    /// Saves Graphics Compatibility for the next start (the switches are read once at startup).
    fn set_graphics_compatibility(&self, _mode: GraphicsCompatibility) {}

    /// Graphics Compatibility mode active in this process right now (as opposed to
    /// [`Host::graphics_compatibility`], which is the setting saved for the next start), or `None`
    /// where unknown / not applicable.
    fn graphics_compatibility_active(&self) -> Option<GraphicsCompatibility> {
        None
    }

    /// Whether the render thread (`RUFFLE_RENDER_THREAD`) is saved on for the next start, or None
    /// where Options doesn't offer it (a computer has a `render-thread` file next to the program).
    fn render_thread(&self) -> Option<bool> {
        None
    }

    /// Saves Render Thread for the next start (read once at startup, ignored in Safe mode).
    fn set_render_thread(&self, _on: bool) {}

    /// Whether the render thread is active in this process right now (as opposed to
    /// [`Host::render_thread`], which is the setting saved for the next start), or `None` where
    /// unknown / not applicable.
    fn render_thread_active(&self) -> Option<bool> {
        None
    }
}

/// Mugetsu's speed-ups and drawing fixes, which its player turns on when AQW is played: the switch, and
/// the name of a file that turns it off (`no-<name>`, next to the program on a computer).
///
/// Turu needs `lean-scripts` and `lean-frames` in particular: they replace Turu's own marks
/// for clips that stand still (dropped from ruffle-aqw for Mugetsu's); and `lazy-shapes`, which
/// replaces ruffle-aqw's own freeing of parsed shapes. (Mugetsu 3.0.0's `capture-safe` isn't here:
/// it is for the window Mugetsu draws itself, `desktop/src/gui/controller.rs`.)
pub const DEFAULT_ON: [(&str, &str); 11] = [
    // The per-frame walks skip the branches with nothing to do: frame construction and frame
    // scripts, and `enter_frame`.
    ("RUFFLE_LEAN_SCRIPTS", "lean-scripts"),
    ("RUFFLE_LEAN_FRAMES", "lean-frames"),
    // A recorded walk draws the branches that haven't changed from the last recording.
    ("RUFFLE_LEAN_RENDER", "lean-render"),
    // Overlay and hard light layers read straight from their atlas pages.
    ("RUFFLE_PAGE_BLENDS", "page-blends"),
    // New shapes are uploaded through an encoder of their own.
    ("RUFFLE_SHAPE_UPLOADS", "shape-uploads"),
    // The mouse pick skips plain branches the pointer is outside of.
    ("RUFFLE_PICK_BOUNDS", "pick-bounds"),
    // Small snapshots the game takes of its own art (darkened skill icons) are kept sharp.
    ("RUFFLE_SHARP_SNAPSHOTS", "sharp-snapshots"),
    // Clips put on the stage between two frames run their first frame scripts before the next
    // picture (colour-custom gear no longer shows in its drawn colours for a moment).
    ("RUFFLE_EARLY_SCRIPTS", "early-scripts"),
    // Mugetsu 3.0.0: on a screen bigger than 1080p, a cached or filtered object too big for
    // Flash's limits there, but not at 1080p, is drawn smaller instead of losing its filters.
    ("RUFFLE_CACHE_REDUCTION", "cache-reduction"),
    // Mugetsu 3.0.0: a shape's parsed outline is dropped when nothing has asked for it for about
    // 15 seconds, and read again from the file's data when needed.
    (LAZY_SHAPES, "lazy-shapes"),
    // Mugetsu 3.0.0: objects keep their filters in the pictures the game takes of a room's
    // backdrop, as in Flash (curtains a colour filter turns red are no longer blue).
    ("RUFFLE_SNAPSHOT_FILTERS", "snapshot-filters"),
];

const LAZY_SHAPES: &str = "RUFFLE_LAZY_SHAPES";
const NO_STILL: (&str, &str) = ("RUFFLE_NO_STILL", "1");

/// Reuse the old marker. Older builds treat any contents as Safe Drawing.
const DRAWING_FILE: &str = "safe-drawing.txt";

/// Android's Graphics Compatibility choice (`Host::graphics_compatibility`), applied at each tab's
/// start without changing the graphics backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphicsCompatibility {
    /// Normal drawing speed-ups ([`DEFAULT_ON`]).
    #[default]
    Normal,
    /// Normal speed-ups plus full redraws (`RUFFLE_NO_STILL=1`).
    Compatibility,
    /// Plain drawing ([`SAFE_DRAWING`], same as old Safe Drawing).
    Safe,
}

impl GraphicsCompatibility {
    pub const ALL: [Self; 3] = [Self::Normal, Self::Compatibility, Self::Safe];

    pub fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Compatibility => "compatibility",
            Self::Safe => "safe",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Compatibility => "Compatibility",
            Self::Safe => "Safe",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }

    /// Old releases tested only for presence, including an empty marker.
    pub fn load(root: &Path) -> Self {
        let path = root.join(DRAWING_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) if text.trim() == Self::Compatibility.key() => Self::Compatibility,
            Ok(_) => Self::Safe,
            Err(_) if path.exists() => Self::Safe,
            Err(_) => Self::Normal,
        }
    }

    /// Keep Normal as the absence of a file, and the original marker for Safe.
    pub fn save(self, root: &Path) -> std::io::Result<()> {
        let path = root.join(DRAWING_FILE);
        match self {
            Self::Normal => match std::fs::remove_file(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                result => result,
            },
            Self::Compatibility => std::fs::write(path, self.key()),
            Self::Safe => std::fs::write(path, "on\n"),
        }
    }
}

/// Safe Drawing: the switches (and their values) for Ruffle's plain ways of drawing, for
/// graphics drivers that misdraw (streaks, garbled colours, parts of maps missing). With them
/// [`drawing_switches`] leaves [`DEFAULT_ON`] off too (but for `lazy-shapes`), as Mugetsu 2.0.0's `safe-drawing` does.
/// It only tells whether a speed-up is at fault; single `no-<name>` files (a computer) or
/// `--env` lines (`turu-args.txt` on Android) find which.
pub const SAFE_DRAWING: [(&str, &str); 9] = [
    ("RUFFLE_NO_SHARED_SHAPES", "1"),
    ("RUFFLE_NO_ATLAS", "1"),
    ("RUFFLE_NO_CACHE_BATCH", "1"),
    ("RUFFLE_NO_PASS_MERGE", "1"),
    ("RUFFLE_SLOW_MULTIPLY", "1"),
    // Turu: auto-caching settled containers with many complex blends (Overlay/HardLight/etc.).
    ("RUFFLE_NO_AUTO_BLEND_CACHE", "1"),
    // Turu: ruffle-aqw's OpenGL replay skips calls that set what is already set (both levers on
    // unless `RUFFLE_GL_LEVERS` lists them): a suspect on phones drawing with OpenGL, which
    // Mugetsu doesn't have. An empty list turns both off.
    ("RUFFLE_GL_LEVERS", ""),
    // Turu: ruffle-aqw merges a frame's Vulkan command buffers into a few (wgpu-hal's
    // `vulkan::record`), which Mugetsu doesn't: a suspect where Vulkan draws garbage. Without it
    // each pass has its own again, which takes more memory on Adreno.
    ("RUFFLE_VK_NO_MERGE", "1"),
    // Turu: Mugetsu keeps what stands still as a finished picture and draws only the 16 x 16
    // tiles that change (`surface::still`), which its `safe-drawing` leaves on: a suspect where
    // the game's picture is garbled in such a grid, or parts of it are missing or flicker.
    NO_STILL,
];

/// The switches to set (with their values) before Ruffle reads them. Without Safe Drawing
/// (`safe`): [`DEFAULT_ON`], less those whose `no-<name>` file `flag` says is there. With it:
/// [`SAFE_DRAWING`], and of [`DEFAULT_ON`] only those whose own `<name>` file brings one back
/// (to find the one at fault). Never one already set from outside (`RUFFLE_LEAN_RENDER=every`,
/// for tests).
pub fn drawing_switches(flag: impl Fn(&str) -> bool, safe: bool) -> Vec<(&'static str, &'static str)> {
    let mode = if safe {
        GraphicsCompatibility::Safe
    } else {
        GraphicsCompatibility::Normal
    };
    drawing_switches_for_mode(flag, mode)
}

/// Compatibility keeps the normal speed-ups except for partial redraws. An explicit environment
/// setting still wins, as it does with Safe Drawing.
pub fn drawing_switches_for_mode(
    flag: impl Fn(&str) -> bool,
    mode: GraphicsCompatibility,
) -> Vec<(&'static str, &'static str)> {
    let safe = mode == GraphicsCompatibility::Safe;
    let extra: &[(&'static str, &'static str)] = match mode {
        GraphicsCompatibility::Normal => &[],
        GraphicsCompatibility::Compatibility => &[NO_STILL],
        GraphicsCompatibility::Safe => &SAFE_DRAWING,
    };
    let default_on = DEFAULT_ON
        .iter()
        .filter(|(var, name)| {
            // Turu: `lazy-shapes` stays on: it frees memory and draws nothing differently, and
            // nothing else lets go of parsed shapes.
            !flag(&format!("no-{name}")) && (!safe || *var == LAZY_SHAPES || flag(name))
        })
        .map(|(var, _)| (*var, "1"));
    extra
        .iter()
        .copied()
        .chain(default_on)
        .filter(|(var, _)| std::env::var_os(var).is_none())
        .collect()
}

/// The speed-ups switched off in this process, for the log: Safe Drawing's switches that are
/// set as it sets them, and the names of [`DEFAULT_ON`]'s that aren't set.
pub fn drawing_switches_off() -> Vec<&'static str> {
    let safe = SAFE_DRAWING
        .into_iter()
        // (Set at all, or for the GL levers to the empty list.)
        .filter(|(var, value)| std::env::var_os(var).is_some_and(|v| *value == "1" || v == *value))
        .map(|(var, _)| var);
    let default_on = DEFAULT_ON
        .into_iter()
        .filter(|(var, _)| std::env::var_os(var).is_none())
        .map(|(_, name)| name);
    safe.chain(default_on).collect()
}

/// The beep's pitch and length: .NET's `Console.Beep()` (800 Hz, 200 ms).
pub const BEEP_HZ: f32 = 800.0;
pub const BEEP_MS: u64 = 200;

/// The beep's sample `frame` at `sample_rate`, in -1..=1: a sine at [`BEEP_HZ`] for [`BEEP_MS`],
/// faded in and out over 5 ms so it doesn't click, then silence.
/// What an alert ([`Host::alert`]) is about; Android posts each kind in a channel of its own
/// (`Alerts.kt`, which numbers them the same).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    /// An item Notify Drop watches dropped.
    Drop = 0,
    /// A tab's script finished, failed or was stopped.
    ScriptStopped = 1,
}

/// A question for the system's own dialog ([`Host::ask_crash_uploads`]): `message` and,
/// smaller, `note`; a link (`link`, opening `link_url`) that leaves it open; `no` and `yes`.
#[derive(Clone, Debug)]
pub struct Question {
    pub title: String,
    pub message: String,
    pub note: String,
    pub link: String,
    pub link_url: String,
    pub no: String,
    pub yes: String,
}

pub fn beep_sample(frame: u64, sample_rate: u32) -> f32 {
    let rate = sample_rate.max(1) as f32;
    let length = rate * BEEP_MS as f32 / 1000.0;
    let t = frame as f32;
    if t >= length {
        return 0.0;
    }
    let fade = rate * 0.005;
    let envelope = (t / fade).min((length - t) / fade).min(1.0);
    0.4 * envelope * (std::f32::consts::TAU * BEEP_HZ * t / rate).sin()
}

static HOST: OnceLock<Arc<dyn Host>> = OnceLock::new();

/// Installs the app's host; false when one is already installed.
pub fn set(host: Arc<dyn Host>) -> bool {
    HOST.set(host).is_ok()
}

/// The installed host, or one that opens nothing.
pub fn host() -> &'static dyn Host {
    HOST.get().map_or(&NoHost, |p| p.as_ref())
}

/// Without a window: dialogs don't open, and what would open is logged.
struct NoHost;

impl Host for NoHost {
    fn pick_file(&self, _dialog: FileDialog, _answer: Answer) -> bool {
        false
    }

    fn save_file(&self, _dialog: FileDialog, _answer: Answer) -> bool {
        false
    }

    fn open_url(&self, url: &str) {
        tracing::info!("Not opened without a window: {url}");
    }

    fn open_folder(&self, folder: &Path) {
        tracing::info!("Not opened without a window: {}", folder.display());
    }

    fn open_file(&self, path: &Path) {
        tracing::info!("Not opened without a window: {}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_ON, DRAWING_FILE, GraphicsCompatibility, SAFE_DRAWING, drawing_switches, drawing_switches_for_mode,
    };

    fn vars(files: &'static [&'static str], safe: bool) -> Vec<&'static str> {
        drawing_switches(|name| files.contains(&name), safe)
            .into_iter()
            .map(|(var, _)| var)
            .collect()
    }

    #[test]
    fn the_speed_ups_are_on_without_safe_drawing() {
        let all: Vec<_> = DEFAULT_ON.iter().map(|(var, _)| *var).collect();
        assert_eq!(vars(&[], false), all);
        assert!(!vars(&["no-lean-render"], false).contains(&"RUFFLE_LEAN_RENDER"));
        // A speed-up's own file changes nothing without Safe Drawing.
        assert_eq!(vars(&["lean-render"], false), all);
    }

    #[test]
    fn safe_drawing_turns_them_all_off_but_the_freeing_of_shapes() {
        let mut switches = drawing_switches(|_| false, true);
        assert_eq!(switches.pop(), Some((super::LAZY_SHAPES, "1")));
        assert_eq!(switches, SAFE_DRAWING);
        assert!(!vars(&["no-lazy-shapes"], true).contains(&super::LAZY_SHAPES));
        // The GL levers' empty list turns both off (`gles::aqw::levers`).
        assert!(switches.contains(&("RUFFLE_GL_LEVERS", "")));
        // Vulkan's merged command buffers (wgpu-hal's `merge_enabled`).
        assert!(switches.contains(&("RUFFLE_VK_NO_MERGE", "1")));
        assert!(!vars(&[], false).contains(&"RUFFLE_VK_NO_MERGE"));
        // The part of the stage that stands still is drawn for every picture (`surface::still`).
        assert!(switches.contains(&("RUFFLE_NO_STILL", "1")));
        assert!(!vars(&[], false).contains(&"RUFFLE_NO_STILL"));
    }

    #[test]
    fn a_speed_ups_own_file_brings_it_back_under_safe_drawing() {
        let vars = vars(&["lean-render"], true);
        assert!(vars.contains(&"RUFFLE_LEAN_RENDER"));
        assert!(!vars.contains(&"RUFFLE_LEAN_SCRIPTS"));
        assert!(
            !super::drawing_switches(|n| ["lean-render", "no-lean-render"].contains(&n), true)
                .iter()
                .any(|(var, _)| *var == "RUFFLE_LEAN_RENDER")
        );
    }

    #[test]
    fn compatibility_adds_only_full_redraws_to_normal() {
        let normal = drawing_switches_for_mode(|_| false, GraphicsCompatibility::Normal);
        let mut compat = drawing_switches_for_mode(|_| false, GraphicsCompatibility::Compatibility);
        assert_eq!(compat.remove(0), ("RUFFLE_NO_STILL", "1"));
        assert_eq!(compat, normal);
        assert!(compat.contains(&("RUFFLE_SHAPE_UPLOADS", "1")));
    }

    #[test]
    fn graphics_compatibility_preserves_legacy_markers_and_round_trips() {
        use GraphicsCompatibility::{Compatibility, Normal, Safe};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(GraphicsCompatibility::load(root), Normal);
        for marker in ["on\n", ""] {
            std::fs::write(root.join(DRAWING_FILE), marker).unwrap();
            assert_eq!(GraphicsCompatibility::load(root), Safe);
        }
        for mode in [Compatibility, Safe, Normal, Normal, Compatibility, Normal] {
            mode.save(root).unwrap();
            assert_eq!(GraphicsCompatibility::load(root), mode);
        }
        assert!(!root.join(DRAWING_FILE).exists());
    }
}
