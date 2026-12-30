//! Options > Application (VibeSkua's `ApplicationOptionsView`): Turu's own settings in five
//! sections, every one saved at once: `settings.json` (`AppSettings`); Relogin Try Delay and
//! Relogin Watchdog, which are bot options, just those two fields of `options.json`; and what the
//! frontend keeps (Frame Interpolation, Graphics, Graphics Compatibility, ..., `Host`). The egui window
//! (`gui/turu/application_options.rs`) lays out [`entries`]; a native shell reads [`view`] and
//! sends [`set`] and [`act`]. Monitor & Control's links, phone QR code and keys are only in the full
//! window ([`KindView::Elsewhere`]).

use super::form::{KindView, OptionValue, OptionView, SectionView};
use crate::cooling::{Lightens, Switch};
use crate::host::GraphicsCompatibility;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use turu_bot::Bot;
use turu_bot::options::BotOptions;
use turu_bot::settings::{AppSettings, FreezeAnimations};
use turu_bot::webhooks::Notice;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Updates,
    Webhooks,
    Monitor,
    Report,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Self::General,
        Self::Updates,
        Self::Webhooks,
        Self::Monitor,
        Self::Report,
    ];

    pub fn chip(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Updates => "Updates",
            Self::Webhooks => "Webhooks",
            Self::Monitor => "Monitor",
            Self::Report => "Report",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General & Performance",
            Self::Updates => "Auto Updates & Sync",
            Self::Webhooks => "Webhooks & Alerts",
            Self::Monitor => "Monitor & Control",
            Self::Report => "Report to Another Monitor",
        }
    }
}

pub enum Field {
    Bool(fn(&mut AppSettings) -> &mut bool),
    /// A number with its suffix, smallest and largest value.
    Int(fn(&mut AppSettings) -> &mut i32, &'static str, i32, i32),
    Text(fn(&mut AppSettings) -> &mut String),
    /// Text shown as dots (a key).
    Secret(fn(&mut AppSettings) -> &mut String),
    /// A client update switch: greyed on a nightly build, which doesn't update.
    ClientUpdates(fn(&mut AppSettings) -> &mut bool),
    OptionBool(fn(&mut BotOptions) -> &mut bool),
    OptionInt(fn(&mut BotOptions) -> &mut i32, &'static str),
    Test,
    ClearFlashCache,
    /// Where the monitor is served, with Open, Copy Link and Copy Key.
    MonitorLinks,
    /// Show / Hide the phone link's QR code.
    PhoneQr,
    RegenerateMonitorKey,
    /// Copy Report Settings and Regenerate, for the push key.
    PushKey,
    /// `send_crash_reports` (builds with Sentry only), applied at once.
    CrashReports,
    /// Check Now, for client updates.
    CheckClientUpdates,
    /// Mugetsu's frame interpolation, applied and saved by the frontend (`Host`).
    FrameInterpolation,
    /// The graphics API, chosen by the frontend, which restarts (`Host::graphics_choices`).
    Graphics,
    /// Background silent audio keep-alive on Android (`Host::background_audio_choices`).
    BackgroundAudio,
    /// Graphics Compatibility, saved by the frontend for the next start (`Host::graphics_compatibility`).
    GraphicsCompatibility,
    /// Render Thread, saved by the frontend for the next start (`Host::render_thread`).
    RenderThread,
    /// The FPS counter (`Host::show_fps`).
    ShowFps,
    /// Mugetsu 2.0.0's frame pacing, V-sync or Uncapped (`Host::frame_pacing`).
    FramePacing,
    /// Mugetsu 2.0.0's FPS limit while uncapped (`Host::frame_pacing`).
    FpsLimit,
    /// Mugetsu 2.0.0's Performance mode (`Host::performance`).
    Performance,
    /// Which background animations turu.swf stops (`AppSettings::freeze_animations`).
    FreezeAnimations,
    /// Cool Down When Hot or Draw Lightly in Battery Saver (`Host::cooling_switches`).
    Cooling(Switch),
    /// Mugetsu 2.0.0's memory limit (`Host::memory_limit_mb`).
    MemoryLimit,
    /// Free Memory Now (`Host::free_memory`).
    FreeMemory,
    /// The window full screen (`Host::full_screen`).
    FullScreen,
    /// Open, for the log's folder (`Host::open_log_folder`).
    OpenLogFolder,
}

pub struct Entry {
    pub section: Section,
    pub label: &'static str,
    pub description: &'static str,
    pub field: Field,
    /// VibeSkua's `RequiresRestart`.
    pub restart: bool,
}

macro_rules! entry {
    ($section:ident, $label:expr, $description:expr, $field:expr) => {
        Entry {
            section: Section::$section,
            label: $label,
            description: $description,
            field: $field,
            restart: false,
        }
    };
}

/// Every setting, in VibeSkua's order, then Turu's own.
pub fn entries() -> Vec<Entry> {
    let mut entries = vibeskua_entries();
    let platform = crate::host::host();
    if platform.uploads_crash_reports() {
        entries.insert(
            1,
            entry!(
                General,
                "Send Crash Reports",
                "When Turu crashes, send a report to its developers so they can fix it: what crashed, the device and system version, Turu's version. No account, password or game data",
                Field::CrashReports
            ),
        );
    }
    if platform.graphics_choices().is_some() {
        entries.push(Entry {
            restart: true,
            ..entry!(
                General,
                "Graphics",
                "Which graphics API draws the game. Automatic picks the one that works best on this device; try another if the game crashes or draws wrongly. On a computer Turu starts again, every tab with it; on a phone each tab takes it at its next start",
                Field::Graphics
            )
        });
    }
    if platform.background_audio_choices().is_some() {
        entries.push(entry!(
            General,
            "Background Audio Keep-Alive",
            "Plays an inaudible low-power audio stream in the background while a script or relogin runs, so aggressive phone battery managers (HiOS, XOS, itel OS, ColorOS, MIUI) do not pause or close active tabs off screen. Automatic turns this on for Infinix, TECNO and itel phones, or after Android pauses an active tab",
            Field::BackgroundAudio
        ));
    }
    if platform.graphics_compatibility().is_some() {
        entries.push(Entry {
            restart: true,
            ..entry!(
                General,
                "Graphics Compatibility",
                "If parts of the game flicker or disappear, try Compatibility. If that doesn't help, try Safe (formerly Safe Drawing). Safe can slow the game. Restart each tab to apply",
                Field::GraphicsCompatibility
            )
        });
    }
    if platform.render_thread().is_some() {
        entries.push(Entry {
            restart: true,
            ..entry!(
                General,
                "Render Thread",
                "Draws pictures on a thread of their own while the game runs. Can make crowded rooms smoother on faster phones, but may add lag or crash graphics on some devices. Ignored while Graphics Compatibility is set to Safe. Each tab takes it at its next start",
                Field::RenderThread
            )
        });
    }
    // The rest of the game's right-click menu in the window, where there's none (a process tab).
    if platform.show_fps().is_some() {
        entries.push(entry!(
            General,
            "Show FPS",
            "A small counter in the corner of the game: how many pictures of it are drawn a second. This tab at once, the others from their next start",
            Field::ShowFps
        ));
    }
    entries.push(entry!(
        General,
        "Player HUD",
        "A small panel over the game with the class, HP and MP of everyone in your cell, you first. Also in Combat > Player HUD",
        Field::Bool(|s| &mut s.show_player_hud)
    ));
    entries.push(entry!(
        General,
        "Target Auras",
        "A small panel over the game with the auras on the monster you attack, who cast each one and the time it has left. Also in Combat > Target Auras",
        Field::Bool(|s| &mut s.show_target_auras)
    ));
    entries.push(entry!(
        General,
        "Monster HUD",
        "A small panel over the game with the HP of the monsters in your cell, and the gap between two of one name (Ultra Gramiel's crystals). Tap a row to target it. Also in Combat > Monster HUD",
        Field::Bool(|s| &mut s.show_monster_hud)
    ));
    entries.push(entry!(
        General,
        "HUD Size",
        "How big the Player HUD, Target Auras and Monster HUD are drawn over the game, in percent",
        Field::Int(
            |s| &mut s.hud_size,
            "%",
            turu_bot::settings::HUD_SIZE_MIN,
            turu_bot::settings::HUD_SIZE_MAX
        )
    ));
    if platform.frame_pacing().is_some() {
        entries.push(entry!(
            General,
            "Frame Pacing",
            "With Frame Interpolation on: V-sync shows the in-between pictures in step with the display. Uncapped sends each one as soon as it's ready, for G-Sync and FreeSync monitors (on others the picture tears). This tab from its next game frame, the others from their next start",
            Field::FramePacing
        ));
        entries.push(entry!(
            General,
            "FPS Limit",
            "With Frame Pacing on Uncapped: the most pictures a second. Screen is just under the monitor's refresh rate, where a G-Sync or FreeSync monitor still follows. This tab from its next game frame, the others from their next start",
            Field::FpsLimit
        ));
    }
    if platform.performance().is_some() {
        entries.push(entry!(
            General,
            "Performance Mode",
            "Draws the game with fewer pixels (Balanced 85%, Fast 70% of its width and height) and stretches the picture: a little softer, and faster on laptops and built-in graphics. This tab at once, the others from their next start",
            Field::Performance
        ));
    }
    entries.push(entry!(
        General,
        "Freeze Animations",
        "Stops background animations in crowded rooms while keeping your character and monsters moving. Other Players stops other players' outfits and pets; Players & Map stops map scenery too",
        Field::FreezeAnimations
    ));
    if platform.cooling_switches().is_some() {
        entries.push(entry!(
            General,
            Switch::Hot.label(),
            "When the phone gets hot, the tab on screen draws more lightly (a faster Performance Mode, no Frame Interpolation) until it cools, so Android doesn't slow the phone down. Your settings stay as they are",
            Field::Cooling(Switch::Hot)
        ));
        entries.push(entry!(
            General,
            Switch::BatterySaver.label(),
            "While the phone's Battery Saver is on, the tab on screen draws more lightly (Performance Mode at least Balanced, no Frame Interpolation). Your settings stay as they are",
            Field::Cooling(Switch::BatterySaver)
        ));
    }
    if platform.memory_limit_mb().is_some() {
        entries.push(entry!(
            General,
            "Memory Limit",
            "Over it, this tab frees what the game isn't using (shapes not drawn for a while, spare textures, free heap), at most every 20 seconds. It counts what Task Manager shows for the tab's process; a room that needs more than the limit can't be held under it. This tab at once, the others from their next start",
            Field::MemoryLimit
        ));
        entries.push(entry!(
            General,
            "Free Memory Now",
            "Frees at once what this tab's game isn't using, loaded item files no player on screen uses included",
            Field::FreeMemory
        ));
    }
    if platform.full_screen().is_some() {
        entries.push(entry!(
            General,
            "Full Screen",
            "Turu's window fills the screen. Esc leaves full screen",
            Field::FullScreen
        ));
    }
    if platform.opens_log_folder() {
        entries.push(entry!(
            General,
            "Log Folder",
            "Opens the folder with Turu's log (ruffle.log), to send with a bug report",
            Field::OpenLogFolder
        ));
    }
    if platform.limits_tabs() {
        entries.push(entry!(
            General,
            "Tab Limit",
            TAB_LIMIT_ABOUT,
            Field::Int(|s| &mut s.tab_limit, "tabs", 1, crate::models::prompts::tab_max())
        ));
    }
    entries
}

/// Tab Limit's description, and what it says instead while above [`TAB_LIMIT_SAFE`].
const TAB_LIMIT_ABOUT: &str = "How many Ruffle tabs can be open at once (200-400 MB each). No Flash tabs don't count toward this limit: Turu runs up to 20 tabs in all";
const TAB_LIMIT_ABOVE_SAFE: &str = "More than 4 Ruffle tabs: when the phone runs short of memory, Android closes some, and each comes back to log in and start its script again. No Flash tabs don't count toward this limit. Lower it if tabs keep restarting";
/// The Tab Limit most phones hold (its default): above it, the description warns, and Android's
/// Options asks first (`AppOptionsPage.kt`).
pub const TAB_LIMIT_SAFE: i32 = 4;

fn vibeskua_entries() -> Vec<Entry> {
    vec![
        entry!(
            General,
            "Show Username in Title",
            "Whether to display logged-in character name in window title",
            Field::Bool(|s| &mut s.show_username_in_title)
        ),
        entry!(
            General,
            "Grandpa Mode",
            "Larger, easier-to-read text in logs and packet output",
            Field::Bool(|s| &mut s.grandpa_mode)
        ),
        Entry {
            restart: true,
            ..entry!(
                General,
                "Client Animation Frame-rate",
                "The frame rate the game client starts with; the game's own FPS setting, or Set FPS (Game options), takes over in game. 30 by default: the game's own 24 judders on a 60 Hz screen",
                Field::Int(|s| &mut s.starting_frame_rate, "FPS", 1, i32::MAX)
            )
        },
        entry!(
            General,
            "Frame Interpolation",
            "Draws in-between pictures at the display's refresh rate, so movement looks smoother. Costs more CPU and GPU time (and battery on a phone), and the game shows up to one frame later. Also in the game's right-click menu on a computer",
            Field::FrameInterpolation
        ),
        entry!(
            General,
            "Relogin Try Delay",
            "Delay in milliseconds between login attempts when disconnected",
            Field::OptionInt(|o| &mut o.relogin_try_delay, "ms")
        ),
        entry!(
            General,
            "Relogin Watchdog",
            "Watch for unexpected disconnections, even with no script running, and relog when Auto Relogin (Game Options) is on. Off leaves relogs to kicks and server logouts",
            Field::OptionBool(|o| &mut o.relogin_watchdog)
        ),
        entry!(
            General,
            "Auto-jump on Position Change",
            "Automatically jump when selecting a map cell or pad in the Jump control",
            Field::Bool(|s| &mut s.auto_jump_on_position_change)
        ),
        entry!(
            General,
            "Clear Flash Cache",
            "Deletes the game's saved data (SharedObjects), such as the remembered login. Restart Turu afterwards",
            Field::ClearFlashCache
        ),
        entry!(
            Updates,
            "Check for Client Updates",
            "Whether to check for new Turu versions when launching Turu, and every 6 hours",
            Field::ClientUpdates(|s| &mut s.check_client_updates)
        ),
        entry!(
            Updates,
            "Include Pre-releases",
            "Whether to offer alpha, beta and release-candidate versions too. A pre-release of Turu always offers them",
            Field::ClientUpdates(|s| &mut s.check_client_prereleases)
        ),
        entry!(Updates, "Check for Client Updates Now", "", Field::CheckClientUpdates),
        entry!(
            Updates,
            "Check for Script Updates",
            "Whether to check for scripts updates when launching Turu",
            Field::Bool(|s| &mut s.check_bot_scripts_updates)
        ),
        entry!(
            Updates,
            "Auto Update Scripts",
            "Whether to auto update scripts when launching Turu, needs \"Check for Scripts Updates\" to be true",
            Field::Bool(|s| &mut s.auto_update_bot_scripts)
        ),
        entry!(
            Updates,
            "Check for AdvanceSkill Sets Updates",
            "Whether to check for scripts updates when launching Turu",
            Field::Bool(|s| &mut s.check_advance_skill_sets_updates)
        ),
        entry!(
            Updates,
            "Auto Update AdvanceSkill Sets",
            "Whether to auto update advance skill sets when launching Turu, needs \"Check for AdvanceSkill Sets updates\" to be true",
            Field::Bool(|s| &mut s.auto_update_advance_skill_sets_updates)
        ),
        entry!(
            Webhooks,
            "Discord Webhook URL",
            "URL to send Discord notifications and live statistics when scripts start, stop, or crash",
            Field::Text(|s| &mut s.discord_webhook_url)
        ),
        entry!(Webhooks, "Test Discord Webhook", "", Field::Test),
        entry!(
            Webhooks,
            "Notify on Script Started",
            "Send alerts and initial statistics when a script starts running",
            Field::Bool(|s| &mut s.webhook_notify_started)
        ),
        entry!(
            Webhooks,
            "Notify on Script Stopped",
            "Send session summary and statistics when a script finishes or stops",
            Field::Bool(|s| &mut s.webhook_notify_stopped)
        ),
        entry!(
            Webhooks,
            "Notify on Script Crashed",
            "Send alerts when a script crashes with an error",
            Field::Bool(|s| &mut s.webhook_notify_crashed)
        ),
        entry!(
            Webhooks,
            "Notify on Relog",
            "Send alerts when Turu disconnects and relogs",
            Field::Bool(|s| &mut s.webhook_notify_relogged)
        ),
        entry!(
            Webhooks,
            "Notify on Item Drop",
            "Send webhook notifications when a specific item drops",
            Field::Bool(|s| &mut s.webhook_notify_item_drops)
        ),
        entry!(
            Webhooks,
            "Drop List",
            "Comma-separated list of items to notify on drop",
            Field::Text(|s| &mut s.webhook_notify_item_drops_list)
        ),
        entry!(
            Webhooks,
            "Enable Health Pings",
            "Whether to send periodic health and bot statistics pings to Discord",
            Field::Bool(|s| &mut s.webhook_notify_health_ping)
        ),
        entry!(
            Webhooks,
            "Health Ping Interval",
            "Minutes between health pings (e.g. 5, 10, 30)",
            Field::Int(|s| &mut s.webhook_ping_interval, "Min", 1, i32::MAX)
        ),
        entry!(
            Monitor,
            "Enable Monitor & Control",
            "Serve a live web dashboard for all your bots, accessible from a browser or your phone",
            Field::Bool(|s| &mut s.monitor_enabled)
        ),
        entry!(
            Monitor,
            "Allow Other Devices",
            "Listen on your local network so phones and Tailscale Serve (tailscale serve --bg <port>) can connect. Other devices need the monitor key; never expose this port to the public internet",
            Field::Bool(|s| &mut s.monitor_allow_other_devices)
        ),
        entry!(
            Monitor,
            "Allow Control",
            "Let the web dashboard control your bots: load/start/stop scripts and playlists, move, fight, manage gear/bank/drops/quests, send chat, use Butler, launch saved accounts, run Army Queue, manage tabs, change game options, and install Turu updates",
            Field::Bool(|s| &mut s.monitor_allow_control)
        ),
        entry!(
            Monitor,
            "Allow Raw Packets",
            "Let Monitor & Control (or a monitor this machine reports to) send raw server or client packets in Control. Requires Allow Control or Accept Commands; off by default",
            Field::Bool(|s| &mut s.monitor_allow_raw_packets)
        ),
        entry!(
            Monitor,
            "Monitor Port",
            "TCP port used for the web dashboard",
            Field::Int(|s| &mut s.monitor_port, "", 1024, 65535)
        ),
        entry!(Monitor, "Monitor Link", "", Field::MonitorLinks),
        entry!(
            Monitor,
            "Phone QR Code",
            "Scan with your phone's camera to open the dashboard with your monitor key (requires Allow Other Devices)",
            Field::PhoneQr
        ),
        entry!(
            Monitor,
            "Regenerate Key",
            "Generate a new monitor key; devices using the old key or link will lose access",
            Field::RegenerateMonitorKey
        ),
        entry!(
            Monitor,
            "Push Key",
            "Used by other machines to report their bots here (use Copy Report Settings to copy the address and key together)",
            Field::PushKey
        ),
        entry!(
            Report,
            "Report To",
            "URL of another Turu monitor (e.g. https://my-pc.tail1234.ts.net or http://100.101.102.103:9021) to display this machine's bots there. Leave empty to disable",
            Field::Text(|s| &mut s.monitor_report_to)
        ),
        entry!(
            Report,
            "Push Key",
            "Push key from the target monitor's Copy Report Settings",
            Field::Secret(|s| &mut s.monitor_report_key)
        ),
        entry!(
            Report,
            "Machine Name",
            "Display name for this machine on the remote dashboard (defaults to this computer's hostname)",
            Field::Text(|s| &mut s.monitor_machine_name)
        ),
        entry!(
            Report,
            "Accept Commands",
            "Allow the remote monitor to control this machine's bots (scripts, playlists, movement, combat, gear, drops, quests, chat, Butler, etc.). Viewing logs and chat works either way",
            Field::Bool(|s| &mut s.monitor_accept_commands)
        ),
    ]
}

/// Applies `settings`, as Options > Application changed them, and saves them. `tab_limit_before`
/// is their Tab Limit before the edit: one the edit left alone stays as `bot` has it now, as
/// another process's may have come in since the copy was made (`Bot::reload_tab_limit`).
pub fn save_settings(bot: &Arc<Bot>, mut settings: AppSettings, tab_limit_before: i32) {
    let tab_limit_changed = settings.tab_limit != tab_limit_before;
    {
        let mut live = bot.settings.write();
        if !tab_limit_changed {
            settings.tab_limit = live.tab_limit;
        }
        *live = settings.clone();
    }
    crate::turu::apply_monitor(&settings);
    for (_, tab_bot) in crate::turu::tabs() {
        if !Arc::ptr_eq(&tab_bot, bot) {
            *tab_bot.settings.write() = settings.clone();
        }
    }
    bot.save_settings();
    // Once it's in the file, which the others read.
    if tab_limit_changed {
        crate::host::host().tab_limit_saved();
    }
}

/// Applies Relogin Try Delay and Relogin Watchdog now and saves them, leaving the other saved
/// options as they are (those wait for the Game window's Save).
pub fn save_relogin_options(bot: &Arc<Bot>, edited: &BotOptions) {
    {
        let mut live = bot.options.write();
        live.relogin_try_delay = edited.relogin_try_delay;
        live.relogin_watchdog = edited.relogin_watchdog;
    }
    let mut saved = bot.paths.load_options().unwrap_or_default();
    saved.relogin_try_delay = edited.relogin_try_delay;
    saved.relogin_watchdog = edited.relogin_watchdog;
    if let Err(e) = bot.paths.save_options(&saved) {
        tracing::warn!("Couldn't save the bot options: {e}");
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct AppOptionsView {
    pub sections: Vec<SectionView>,
    pub options: Vec<OptionView>,
    /// The last action's outcome ("Cleared ...", "Checking for updates…"), and whether it went
    /// wrong.
    pub note: Option<String>,
    pub failed: bool,
}

/// What [`act`] did last, per process (the window's own notes are the egui window's).
static NOTE: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);

fn note(text: impl Into<String>, failed: bool) {
    *NOTE.lock().unwrap_or_else(|e| e.into_inner()) = Some((text.into(), failed));
}

/// The choices a platform-backed option offers: (key, words).
fn choices(field: &Field) -> Option<Vec<(String, String)>> {
    let platform = crate::host::host();
    let pairs = |list: &[(i64, &str)]| list.iter().map(|(v, w)| (v.to_string(), (*w).to_owned())).collect();
    Some(match field {
        Field::Graphics => platform
            .graphics_choices()?
            .0
            .into_iter()
            .map(|(value, name)| (value.to_owned(), name.to_owned()))
            .collect(),
        Field::BackgroundAudio => platform
            .background_audio_choices()?
            .0
            .into_iter()
            .map(|(value, name)| (value.to_owned(), name.to_owned()))
            .collect(),
        Field::GraphicsCompatibility => GraphicsCompatibility::ALL
            .into_iter()
            .map(|mode| (mode.key().to_owned(), mode.label().to_owned()))
            .collect(),
        Field::FramePacing => pairs(&[(0, "V-sync"), (1, "Uncapped")]),
        Field::FpsLimit => {
            let limit = platform.frame_pacing().map_or(0, |(_, limit)| limit);
            let mut list: Vec<(String, String)> =
                pairs(&[(0, "Off"), (1, "Screen"), (60, "60"), (120, "120"), (144, "144")]);
            if !list.iter().any(|(v, _)| *v == limit.to_string()) {
                list.push((limit.to_string(), limit.to_string()));
            }
            list
        }
        Field::Performance => pairs(&[(0, "Off"), (1, "Balanced"), (2, "Fast")]),
        Field::FreezeAnimations => FreezeAnimations::ALL
            .into_iter()
            .map(|(v, label)| (v.key().to_owned(), label.to_owned()))
            .collect(),
        Field::MemoryLimit => pairs(&[(0, "Off"), (1024, "1 GB"), (2048, "2 GB"), (3072, "3 GB")]),
        _ => return None,
    })
}

fn kind(field: &Field) -> KindView {
    let action = |label| KindView::Action { label, login: false };
    match field {
        Field::Bool(_) | Field::ClientUpdates(_) | Field::OptionBool(_) => KindView::Switch,
        Field::FrameInterpolation
        | Field::RenderThread
        | Field::ShowFps
        | Field::FullScreen
        | Field::CrashReports
        | Field::Cooling(_) => KindView::Switch,
        Field::Int(_, unit, min, max) => KindView::Number {
            min: *min,
            max: Some(*max),
            unit: (!unit.is_empty()).then_some(*unit),
        },
        Field::OptionInt(_, unit) => KindView::Number {
            min: 0,
            max: None,
            unit: Some(*unit),
        },
        Field::Text(_) => KindView::Text { hint: "" },
        Field::Secret(_) => KindView::Secret,
        Field::Graphics
        | Field::BackgroundAudio
        | Field::GraphicsCompatibility
        | Field::FramePacing
        | Field::FpsLimit
        | Field::Performance
        | Field::FreezeAnimations
        | Field::MemoryLimit => KindView::Choice {
            choices: choices(field).unwrap_or_default(),
            again: matches!(field, Field::Graphics) && crate::host::host().graphics_fell_back(),
        },
        Field::Test => action("Test"),
        Field::ClearFlashCache => action("Clear"),
        Field::CheckClientUpdates => action("Check Now"),
        Field::FreeMemory => action("Free"),
        Field::OpenLogFolder => action("Open"),
        Field::MonitorLinks | Field::PhoneQr | Field::RegenerateMonitorKey | Field::PushKey => KindView::Elsewhere,
    }
}

/// An option's value now.
fn value(field: &Field, settings: &AppSettings, options: &BotOptions) -> OptionValue {
    let platform = crate::host::host();
    let (mut settings, mut options) = (settings.clone(), options.clone());
    match field {
        Field::Bool(access) | Field::ClientUpdates(access) => OptionValue::Switch(*access(&mut settings)),
        Field::OptionBool(access) => OptionValue::Switch(*access(&mut options)),
        Field::Int(access, ..) => OptionValue::Number(i64::from(*access(&mut settings))),
        Field::OptionInt(access, _) => OptionValue::Number(i64::from(*access(&mut options))),
        Field::Text(access) | Field::Secret(access) => OptionValue::Text(access(&mut settings).clone()),
        Field::FrameInterpolation => OptionValue::Switch(platform.frame_interpolation()),
        Field::GraphicsCompatibility => {
            OptionValue::Text(platform.graphics_compatibility().unwrap_or_default().key().to_owned())
        }
        Field::RenderThread => OptionValue::Switch(platform.render_thread() == Some(true)),
        Field::ShowFps => OptionValue::Switch(platform.show_fps() == Some(true)),
        Field::FullScreen => OptionValue::Switch(platform.full_screen() == Some(true)),
        Field::CrashReports => OptionValue::Switch(settings.send_crash_reports == Some(true)),
        Field::Graphics => OptionValue::Text(
            platform
                .graphics_choices()
                .map(|(_, saved)| saved.to_owned())
                .unwrap_or_default(),
        ),
        Field::BackgroundAudio => OptionValue::Text(
            platform
                .background_audio_choices()
                .map(|(_, saved)| saved.to_owned())
                .unwrap_or_default(),
        ),
        Field::FramePacing => OptionValue::Text(
            if platform.frame_pacing().is_some_and(|(on, _)| on) {
                "1"
            } else {
                "0"
            }
            .into(),
        ),
        Field::FpsLimit => OptionValue::Text(platform.frame_pacing().map_or(0, |(_, limit)| limit).to_string()),
        Field::Performance => OptionValue::Text(platform.performance().unwrap_or(0).to_string()),
        Field::FreezeAnimations => OptionValue::Text(settings.freeze_animations.key().to_owned()),
        Field::MemoryLimit => OptionValue::Text(platform.memory_limit_mb().unwrap_or(0).to_string()),
        Field::Cooling(switch) => OptionValue::Switch(platform.cooling_switches().is_some_and(|on| match switch {
            Switch::Hot => on.hot,
            Switch::BatterySaver => on.battery_saver,
        })),
        _ => OptionValue::None,
    }
}

/// Whether the option can be changed here now (nightly builds don't update).
fn usable(field: &Field) -> bool {
    match field {
        Field::ClientUpdates(_) => !turu_bot::updates::this_is_nightly(),
        Field::CheckClientUpdates => {
            !turu_bot::updates::this_is_nightly()
                && !turu_bot::updates::state().checking
                && (!crate::turu::launched_by_army() || crate::turu::updates_from_shell())
        }
        Field::ClearFlashCache => crate::turu::save_directory().is_some(),
        _ => true,
    }
}

/// What a row says now: its description, or why it reads otherwise ("Lighter while the phone is
/// hot", from `Host::cooling_lightens`). The egui window and [`view`] both show this.
pub fn description(entry: &Entry, settings: &AppSettings, lightens: Lightens) -> &'static str {
    match &entry.field {
        Field::Test if settings.discord_webhook_url.trim().is_empty() => "Set the Discord Webhook URL first",
        Field::Int(..) if entry.description == TAB_LIMIT_ABOUT && settings.tab_limit > TAB_LIMIT_SAFE => {
            TAB_LIMIT_ABOVE_SAFE
        }
        Field::Graphics if crate::host::host().graphics_fell_back() => GRAPHICS_FELL_BACK,
        Field::Performance if lightens.render_scale && lightens.battery_saver => PERFORMANCE_SAVER,
        Field::Performance if lightens.render_scale => PERFORMANCE_HOT,
        Field::FrameInterpolation if lightens.interpolation && lightens.battery_saver => INTERPOLATION_SAVER,
        Field::FrameInterpolation if lightens.interpolation => INTERPOLATION_HOT,
        _ => entry.description,
    }
}

/// Graphics' row while Automatic draws with Vulkan because OpenGL ES stopped Turu (Android).
const GRAPHICS_FELL_BACK: &str = "OpenGL ES stopped Turu on this phone, so Automatic draws with Vulkan. Choose Automatic again to try OpenGL ES once more, from each tab's next start";

/// Performance Mode's and Frame Interpolation's rows while cooling draws more lightly than they say
/// (docs/THERMAL_PROPOSAL.md).
const PERFORMANCE_HOT: &str = "Lighter while the phone is hot: a faster mode until it cools, then this one again. A change here is kept. Cool Down When Hot turns this off";
const PERFORMANCE_SAVER: &str = "Lighter while Battery Saver is on: a faster mode until Battery Saver ends, then this one again. A change here is kept. Draw Lightly in Battery Saver turns this off";
const INTERPOLATION_HOT: &str = "Lighter while the phone is hot: off until it cools, then on again. A change here is kept. Cool Down When Hot turns this off";
const INTERPOLATION_SAVER: &str = "Lighter while Battery Saver is on: off until Battery Saver ends, then on again. A change here is kept. Draw Lightly in Battery Saver turns this off";

/// Application Options' view now.
pub fn view(bot: &Arc<Bot>) -> AppOptionsView {
    let settings = bot.settings.read().clone();
    let options = bot.options.read().clone();
    let note = NOTE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let lightens = crate::host::host().cooling_lightens();
    let description = |e: &Entry| description(e, &settings, lightens);
    AppOptionsView {
        sections: Section::ALL
            .iter()
            .map(|s| SectionView {
                chip: s.chip(),
                title: s.title(),
            })
            .collect(),
        options: entries()
            .iter()
            .map(|e| {
                let v = value(&e.field, &settings, &options);
                OptionView {
                    label: e.label,
                    description: description(e),
                    section: e.section.chip(),
                    group: "",
                    kind: kind(&e.field),
                    saved: v.clone(),
                    value: v,
                    differs: false,
                    applies: !matches!(e.field, Field::Test) || !settings.discord_webhook_url.trim().is_empty(),
                    unused: !usable(&e.field),
                    restart: e.restart,
                }
            })
            .collect(),
        failed: note.as_ref().is_some_and(|(_, failed)| *failed),
        note: note.map(|(text, _)| text),
    }
}

/// Sets the option labelled `label` (in `section`: two are called "Push Key") to `value`, saving
/// it as the egui window does.
pub fn set(bot: &Arc<Bot>, section: &str, label: &str, value: &Value) -> Result<(), String> {
    let list = entries();
    let entry = list
        .iter()
        .find(|e| e.label == label && e.section.chip() == section)
        .ok_or_else(|| format!("no option named {label}"))?;
    if !usable(&entry.field) {
        return Err(format!("{label} can't be changed here"));
    }
    let wrong = || format!("not a value for {label}: {value}");
    let platform = crate::host::host();
    let mut settings = bot.settings.read().clone();
    let tab_limit = settings.tab_limit;
    let mut options = bot.options.read().clone();
    let (mut settings_changed, mut options_changed) = (false, false);
    let mut crash_uploads = None;
    let number = || value.as_i64().ok_or_else(wrong);
    let key = || value.as_str().map(str::to_owned).ok_or_else(wrong);
    match &entry.field {
        Field::Bool(access) | Field::ClientUpdates(access) => {
            *access(&mut settings) = value.as_bool().ok_or_else(wrong)?;
            settings_changed = true;
        }
        Field::OptionBool(access) => {
            *access(&mut options) = value.as_bool().ok_or_else(wrong)?;
            options_changed = true;
        }
        Field::Int(access, _, min, max) => {
            *access(&mut settings) = i32::try_from(number()?).map_err(|_| wrong())?.clamp(*min, *max);
            settings_changed = true;
        }
        Field::OptionInt(access, _) => {
            *access(&mut options) = i32::try_from(number()?).map_err(|_| wrong())?.max(0);
            options_changed = true;
        }
        Field::Text(access) | Field::Secret(access) => {
            *access(&mut settings) = key()?;
            settings_changed = true;
        }
        Field::FrameInterpolation => platform.set_frame_interpolation(value.as_bool().ok_or_else(wrong)?),
        Field::GraphicsCompatibility => {
            let choice = key()?;
            let mode = GraphicsCompatibility::from_key(&choice).ok_or_else(wrong)?;
            platform.set_graphics_compatibility(mode);
        }
        Field::RenderThread => platform.set_render_thread(value.as_bool().ok_or_else(wrong)?),
        Field::ShowFps => platform.set_show_fps(value.as_bool().ok_or_else(wrong)?),
        Field::FullScreen => platform.set_full_screen(value.as_bool().ok_or_else(wrong)?),
        Field::CrashReports => {
            let on = value.as_bool().ok_or_else(wrong)?;
            settings.send_crash_reports = Some(on);
            crash_uploads = Some(on);
            settings_changed = true;
        }
        Field::Graphics => {
            let choice = key()?;
            let (list, _) = platform.graphics_choices().ok_or_else(wrong)?;
            let (value, _) = list.into_iter().find(|(v, _)| *v == choice).ok_or_else(wrong)?;
            platform.set_graphics(value);
        }
        Field::BackgroundAudio => {
            let choice = key()?;
            let (list, _) = platform.background_audio_choices().ok_or_else(wrong)?;
            let (value, _) = list.into_iter().find(|(v, _)| *v == choice).ok_or_else(wrong)?;
            platform.set_background_audio(value);
        }
        Field::FramePacing => platform.set_uncapped(key()? == "1"),
        Field::FpsLimit => platform.set_fps_limit(key()?.parse().map_err(|_| wrong())?),
        Field::Performance => platform.set_performance(key()?.parse().map_err(|_| wrong())?),
        Field::FreezeAnimations => {
            let choice = key()?;
            settings.freeze_animations = FreezeAnimations::from_key(&choice).ok_or_else(wrong)?;
            settings_changed = true;
        }
        Field::MemoryLimit => platform.set_memory_limit_mb(key()?.parse().map_err(|_| wrong())?),
        Field::Cooling(switch) => platform.set_cooling_switch(*switch, value.as_bool().ok_or_else(wrong)?),
        _ => return Err(format!("{label} is an action, not an option")),
    }
    if settings_changed {
        save_settings(bot, settings, tab_limit);
    }
    if let Some(on) = crash_uploads {
        platform.set_crash_uploads(on);
    }
    if options_changed {
        save_relogin_options(bot, &options);
    }
    Ok(())
}

/// Runs the action labelled `label`: Test (the webhook), Clear (the Flash cache; the shell asks
/// first), Check Now, Free (memory), Open (the log's folder).
pub fn run(bot: &Arc<Bot>, label: &str) -> Result<(), String> {
    let list = entries();
    let entry = list
        .iter()
        .find(|e| e.label == label)
        .ok_or_else(|| format!("no option named {label}"))?;
    if !usable(&entry.field) {
        return Err(format!("{label} can't run now"));
    }
    match &entry.field {
        Field::Test => {
            if bot.settings.read().discord_webhook_url.trim().is_empty() {
                return Err("Set the Discord Webhook URL first".into());
            }
            bot.webhooks.send(Notice::Test);
            note("Sent a test message to the webhook.", false);
        }
        Field::ClearFlashCache => {
            let dir = crate::turu::save_directory().ok_or("No SharedObjects folder")?;
            match std::fs::remove_dir_all(dir) {
                Ok(()) => note(format!("Cleared {}. Restart Turu.", dir.display()), false),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => note("The Flash cache is already empty.", false),
                Err(e) => note(format!("Couldn't clear {}: {e}", dir.display()), true),
            }
        }
        Field::CheckClientUpdates => {
            crate::turu::check_client_updates_now();
            note("Checking for updates…", false);
        }
        Field::FreeMemory => crate::host::host().free_memory(),
        Field::OpenLogFolder => crate::host::host().open_log_folder(),
        _ => return Err(format!("{label} isn't an action")),
    }
    Ok(())
}

/// Application Options' actions (`POST /models/app-options/do`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "typegen",
    derive(facet::Facet),
    facet(tag = "action", rename_all = "kebab-case")
)]
#[serde(tag = "action", rename_all = "kebab-case")]
#[repr(C)]
pub enum AppOptionsAct {
    /// Sets the option labelled `label` in the section whose chip is `section` ([`set`]).
    Set {
        section: String,
        label: String,
        value: OptionValue,
    },
    /// Runs the action labelled `label` ([`run`]).
    Run { label: String },
}

pub fn act(bot: &Arc<Bot>, act: AppOptionsAct) -> Result<(), String> {
    match act {
        AppOptionsAct::Set { section, label, value } => set(bot, &section, &label, &value.to_json()),
        AppOptionsAct::Run { label } => run(bot, &label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_another_option_keeps_a_tab_limit_that_came_in_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let paths = || turu_bot::paths::Paths {
            root: dir.path().to_owned(),
        };
        let (bot, other) = (Bot::with_paths(paths()), Bot::with_paths(paths()));
        // Options edits a copy, and another process's Tab Limit comes in before it's saved.
        let mut edited = bot.settings.read().clone();
        let before = edited.tab_limit;
        edited.grandpa_mode = !edited.grandpa_mode;
        other.settings.write().tab_limit = 6;
        other.save_settings();
        bot.reload_tab_limit();
        save_settings(&bot, edited.clone(), before);
        let saved = paths().load_settings().unwrap();
        assert_eq!((saved.tab_limit, saved.grandpa_mode), (6, edited.grandpa_mode));

        // An edit of Tab Limit itself is saved.
        let mut edited = bot.settings.read().clone();
        edited.tab_limit = 3;
        save_settings(&bot, edited, 6);
        assert_eq!(paths().load_settings().unwrap().tab_limit, 3);
    }

    #[test]
    fn freeze_animations_sets_views_and_rejects_invalid_keys() {
        let dir = std::env::temp_dir().join(format!("turu-app-options-freeze-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir.clone() });

        set(&bot, "General", "Freeze Animations", &serde_json::json!("others")).unwrap();
        assert_eq!(bot.settings.read().freeze_animations, FreezeAnimations::Others);

        let current = view(&bot);
        let option = current
            .options
            .iter()
            .find(|o| o.section == "General" && o.label == "Freeze Animations")
            .expect("Freeze Animations option present");
        assert_eq!(option.value, OptionValue::Text("others".into()));

        assert!(set(&bot, "General", "Freeze Animations", &serde_json::json!("invalid")).is_err());
        assert_eq!(bot.settings.read().freeze_animations, FreezeAnimations::Others);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
