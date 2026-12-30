//! Turu's bot engine: VibeSkua's script API in Rust, driven by TypeScript scripts.
//!
//! Start at [`Bot`]. Architecture: docs/ARCHITECTURE.md.

pub mod accounts;
pub mod agent;
pub mod api;
pub mod army;
pub mod auto;
mod background;
pub mod butler;
pub mod by_hand;
pub mod capture;
pub mod cbo;
pub mod chat;
pub mod chat_pace;
pub mod control;
pub mod control_api;
pub mod cosmetics;
mod counter_attack;
pub mod daily_tracker;
pub mod error;
pub mod events;
pub mod flash;
pub mod flash_order;
pub mod gear;
pub mod grabber;
pub mod guild;
pub mod host;
pub mod journal;
pub mod junk;
pub mod loadouts;
pub mod log;
pub mod map_items;
pub mod map_quests;
pub mod map_scripts;
pub mod map_shops;
pub mod models;
pub mod monitor;
pub mod monster_hud;
pub mod notifications;
pub mod options;
pub mod packet_filters;
pub mod paths;
pub mod perf;
pub mod player_packets;
pub mod quest_cache;
pub mod quick_scripts;
pub mod reads;
mod repeat_log;
pub mod repo;
pub mod routines;
pub mod runs;
pub mod scheduler;
pub mod script;
pub mod settings;
pub mod shared_job;
pub mod skill_editor;
pub mod skills;
pub mod spammer;
pub mod startup;
pub mod state;
pub mod stats;
pub mod tape;
pub mod target_auras;
#[doc(hidden)]
pub mod testing;
pub mod updates;
pub mod vault;
pub mod vitals;
pub mod webhooks;
pub mod wiki;
pub mod world_fake;

pub use error::{BotError, BotResult};
pub use host::{FlashArg, FlashHost, HostError};

use control::ScriptControl;
use events::EventBus;
use flash::Flash;
use log::Logs;
use options::BotOptions;
use parking_lot::{Mutex, RwLock};
use settings::AppSettings;
use state::GameState;
use std::sync::Arc;

/// `turu.swf`, Turu's host SWF (`host/`, docs/HOST_SWF_PROPOSAL.md): it loads the AQW client
/// from game.aq.com and exposes the game to the bot through ExternalInterface.
pub const TURU_SWF: &[u8] = include_bytes!("../assets/turu.swf");

/// The User-Agent for requests to the game's own servers (content.aq.com, game.aq.com,
/// account.aq.com): a browser's, as VibeSkua's Cosmetics sends, not Turu's name. Requests
/// elsewhere (GitHub, the cosmetics catalog) say `Turu/<version>`.
pub const GAME_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";

/// The script API (`import ... from "turu"`): the runtime scripts load, and the types editors
/// read from the scripts folder's `types/turu.ts`.
pub const TURU_TS: &str = include_str!("../js/turu.ts");

/// VibeSkua's shipped skill sets, used to seed the user's `AdvancedSkills.json`.
pub const DEFAULT_ADVANCED_SKILLS: &str = include_str!("../assets/AdvancedSkills.json");

/// The bot. One per game client; shared (`Arc`) by the UI, the script thread and the
/// background threads.
pub struct Bot {
    /// What's left of each game socket's last message (`player_packets`).
    socket_buffers: player_packets::SocketBuffers,
    pub flash: Flash,
    pub control: Arc<ScriptControl>,
    pub state: Mutex<GameState>,
    pub options: RwLock<BotOptions>,
    /// Options > Application (`settings.json`).
    pub settings: RwLock<AppSettings>,
    /// `settings.json` as this bot last read or wrote it: [`Bot::save_settings`] writes only what
    /// changed since.
    settings_base: Mutex<serde_json::Value>,
    pub events: EventBus,
    pub logs: Logs,
    /// Numbered game news for watchers (`/events`): runs, deaths, turn-ins, maps, items, levels.
    pub journal: Arc<journal::Journal>,
    /// What the game's chat says to this client, from the server's socket (`/chat`).
    pub chat: chat::Chat,
    /// This character's guild and its members, from the server's socket (`/guild`).
    pub guild: Arc<guild::Guild>,
    /// What runs now and who holds it (`crate::runs`): the control API's agent scope reads it.
    pub runs: runs::Runs,
    /// The agent scope's budget of game changes (`crate::agent`).
    pub agent_budget: agent::Budget,
    /// The AQW Wiki reader (`/wiki/page`, `/wiki/search`).
    pub wiki: wiki::Wiki,
    /// The skill timer, drop grabber and quest turn-ins the agent started (`agent::Workers`).
    pub agent_workers: agent::Workers,
    /// What the control API's reads need from the app (`crate::reads`): the script repository
    /// and the map SWF reader, when this bot has its own.
    pub read_hooks: reads::Hooks,
    pub scripts: script::ScriptManager,
    pub skills: skills::SkillRunner,
    /// The counter-attack pause (`Combat.StopAttacking`, `UltraBossHelper`).
    pub combat: api::combat::CombatState,
    /// The Auto popup's Auto Attack / Auto Hunt.
    pub auto: auto::AutoState,
    pub drops: api::drops::DropRunner,
    pub handlers: api::handlers::HandlerRunner,
    pub boosts: api::boosts::BoostRunner,
    pub quests: api::quests::QuestRunner,
    pub servers: api::servers::ServerRunner,
    /// The command-line login, until the game has loaded.
    pub startup: Mutex<Option<startup::Startup>>,
    pub webhooks: webhooks::Webhooks,
    /// The web monitor's latest snapshot of this bot.
    pub monitor: monitor::Sampler,
    /// Following other accounts and summoning them (VibeSkua's ButlerV5 plugin).
    pub butler: butler::Butler,
    /// Keeps `gear/<username>.json` current (the launcher's view of this account's gear).
    pub gear: gear::GearCache,
    /// What Cosmetics shows over the real gear (VibeSkua's Cosmetics plugin).
    pub cosmetics: cosmetics::Look,
    /// Diagnostics > Interceptor: the game socket's packets (VibeSkua `GameProxy`). The app's
    /// socket wrapper holds a clone.
    pub capture: Arc<capture::CaptureProxy>,
    /// Diagnostics > Spammer.
    pub spammer: Arc<spammer::Spammer>,
    /// Scripts > Scheduler: the playlist this client runs.
    pub scheduler: scheduler::Scheduler,
    /// The army logs a script holds locked (`bot.army.withLock`).
    pub army: api::army::ArmyLocks,
    /// Diagnostics > Notification Center: the feed of game and script events.
    pub notifications: notifications::Feed,
    /// The Player HUD's class, HP and MP of the players in your room.
    pub vitals: vitals::Vitals,
    /// The Target Auras HUD's auras on your target and who cast them.
    pub target_auras: target_auras::TargetAuras,
    /// The Monster HUD's HP of the monsters in your cell.
    pub monster_hud: monster_hud::MonsterHud,
    pub paths: paths::Paths,
}

impl Bot {
    /// A bot on the data folder ([`paths::Paths::new`]).
    pub fn new() -> Arc<Self> {
        Self::with_paths(paths::Paths::new())
    }

    /// A bot on a data folder of its own (`paths.root`), for a test that runs several bots at
    /// once and keeps their files apart (the draft run: each draft's options and army logs).
    pub fn with_paths(paths: paths::Paths) -> Arc<Self> {
        let control = Arc::new(ScriptControl::default());
        let options = paths.load_options().unwrap_or_default();
        let settings = paths.load_settings().unwrap_or_default();
        let settings_base = serde_json::to_value(&settings).unwrap_or_default();
        let events = EventBus::default();
        let journal = Arc::new(journal::Journal::default());
        {
            let journal = journal.clone();
            events.subscribe(move |event| journal.on_event(event));
        }
        let guild = Arc::new(guild::Guild::default());
        {
            // A session's roster ends with it (`loginResponse` and a closed socket clear it too:
            // `player_packets`).
            let guild = guild.clone();
            events.subscribe(move |event| {
                if matches!(
                    event,
                    events::BotEvent::Logout | events::BotEvent::ConnectionLost
                ) {
                    guild.end_session();
                }
            });
        }
        let bot = Arc::new(Self {
            flash: Flash::new(control.clone()),
            socket_buffers: player_packets::SocketBuffers::default(),
            control,
            state: Mutex::new(GameState::default()),
            options: RwLock::new(options),
            settings: RwLock::new(settings),
            settings_base: Mutex::new(settings_base),
            events,
            logs: Logs::default(),
            journal,
            chat: chat::Chat::default(),
            guild,
            runs: runs::Runs::default(),
            agent_budget: agent::Budget::default(),
            wiki: wiki::Wiki::default(),
            agent_workers: agent::Workers::default(),
            read_hooks: reads::Hooks::default(),
            scripts: script::ScriptManager::new(paths.clone()),
            skills: skills::SkillRunner::default(),
            combat: api::combat::CombatState::default(),
            auto: auto::AutoState::default(),
            drops: api::drops::DropRunner::default(),
            handlers: api::handlers::HandlerRunner::default(),
            boosts: api::boosts::BoostRunner::default(),
            quests: api::quests::QuestRunner::default(),
            servers: api::servers::ServerRunner::default(),
            startup: Mutex::new(None),
            webhooks: webhooks::Webhooks::default(),
            monitor: monitor::Sampler::default(),
            butler: butler::Butler::new(&paths),
            gear: gear::GearCache::default(),
            cosmetics: cosmetics::Look::default(),
            capture: Arc::default(),
            spammer: Arc::default(),
            scheduler: scheduler::Scheduler::default(),
            army: api::army::ArmyLocks::default(),
            notifications: notifications::Feed::default(),
            vitals: vitals::Vitals::default(),
            target_auras: target_auras::TargetAuras::default(),
            monster_hud: monster_hud::MonsterHud::default(),
            paths,
        });
        if let Some((target, from_start)) = tape::startup_target()
            && let Err(e) = bot.start_tape(&target, from_start)
        {
            tracing::warn!("Couldn't start the tape at {}: {e}", target.display());
        }
        background::start(&bot);
        webhooks::start(&bot);
        monitor::start(&bot);
        butler::start(&bot);
        gear::start(&bot);
        cosmetics::avatar::start(&bot);
        notifications::start(&bot);
        bot
    }

    /// Connects the bot to a running player (or disconnects it with `None`).
    pub fn set_host(&self, host: Option<Arc<dyn FlashHost>>) {
        if host.is_none() {
            let mut state = self.state.lock();
            // The logs outlive the game, and so must the names a report takes out of them.
            let usernames = std::mem::take(&mut state.usernames);
            *state = GameState {
                usernames,
                ..Default::default()
            };
        }
        // Another game (or none): its session isn't the last one's.
        self.guild.reset();
        api::combat::left_game(self);
        self.flash.set_host(host);
    }

    /// Handles a call made by `turu.swf` (`ExternalInterface.call`). Called on the player's
    /// thread while the player is locked: it must not call into Flash or block.
    pub fn on_flash_call(self: &Arc<Self>, name: &str, args: Vec<serde_json::Value>) {
        if let Some(tape) = self.flash.tape.get()
            && tape.event(name, &args)
        {
            tape::note_opening(&tape, self);
        }
        events::on_flash_call(self, name, args);
    }

    /// Starts recording a tape to `target` (a file, or a folder for a new file), replacing a
    /// recording already running (which is finished). Recording begins when the player joins a
    /// map, or at once with `from_start`. Returns the file it writes.
    pub fn start_tape(
        &self,
        target: &std::path::Path,
        from_start: bool,
    ) -> std::io::Result<std::path::PathBuf> {
        let options = serde_json::to_value(&*self.options.read()).unwrap_or_default();
        let recorder = tape::Recorder::start(target, from_start, options)?;
        let path = recorder.path().to_owned();
        tracing::info!("Recording a tape to {}", path.display());
        if from_start {
            tape::note_opening(&recorder, self);
        }
        if let Some(old) = self.flash.tape.set(Some(recorder)) {
            old.stop();
        }
        Ok(path)
    }

    /// Stops the tape being recorded, if any, and returns its file.
    pub fn stop_tape(&self) -> Option<std::path::PathBuf> {
        let recorder = self.flash.tape.set(None)?;
        recorder.stop();
        Some(recorder.path().to_owned())
    }

    /// `bot.log(...)`: a line in the script log. In the app's log (`ruffle.log`, the terminal) it
    /// starts with the account, as several clients write there (Turu).
    pub fn log(&self, text: impl Into<String>) {
        let text = text.into();
        match self.log_name() {
            Some(name) => tracing::info!(target: "turu::script", "[{name}] {text}"),
            None => tracing::info!(target: "turu::script", "{text}"),
        }
        self.logs.script.push(text);
    }

    /// A line in the Debug log that also goes to the app's log, with the account (Turu: what the
    /// game refused, for runs looked at afterwards). Never waits and never asks the game, so
    /// packet handlers can call it.
    pub(crate) fn note(&self, text: impl Into<String>) {
        let text = text.into();
        match self.log_name() {
            Some(name) => tracing::info!(target: "turu::debug", "[{name}] {text}"),
            None => tracing::info!(target: "turu::debug", "{text}"),
        }
        self.logs.debug.push(text);
    }

    /// The account, for the app's log: the logged-in character, else the login being used.
    /// Never waits on a lock (a caller may hold one) and never asks the game.
    pub(crate) fn log_name(&self) -> Option<String> {
        let character = self.state.try_lock().and_then(|s| s.username.clone());
        character
            .or_else(|| self.servers.try_login_info_name())
            .filter(|n| !n.trim().is_empty())
    }

    pub fn should_exit(&self) -> bool {
        self.control.should_exit()
    }

    pub fn opts(&self) -> parking_lot::RwLockReadGuard<'_, BotOptions> {
        self.options.read()
    }

    /// Writes the live options to `options.json`; a failure is logged too.
    pub fn save_options(&self) -> std::io::Result<()> {
        let result = self.paths.save_options(&self.options.read());
        if let Err(e) = &result {
            tracing::warn!("Couldn't save the bot options: {e}");
        }
        result
    }

    /// Saves the settings this bot changed, keeping what other processes (and tabs) saved since
    /// it last read them, which it takes up ([`paths::Paths::merge_settings`]).
    pub fn save_settings(&self) {
        let mut base = self.settings_base.lock();
        let mine = self.settings.read().clone();
        match self.paths.merge_settings(&base, &mine) {
            Ok((settings, saved)) => {
                *self.settings.write() = settings;
                *base = saved;
            }
            Err(e) => tracing::warn!("Couldn't save the application settings: {e}"),
        }
    }

    /// Takes up the Tab Limit another process saved in `settings.json`, unless this bot has one of
    /// its own still to save. It counts as read from the file, so the next [`Self::save_settings`]
    /// doesn't write it back over a later one.
    pub fn reload_tab_limit(&self) {
        const KEY: &str = "tabLimit";
        let mut base = self.settings_base.lock();
        let Some(saved) = self.paths.load_settings() else {
            return;
        };
        let mut settings = self.settings.write();
        // Not in a file that never had it: every process then goes by the default.
        let last = base.get(KEY).cloned();
        let last = last.unwrap_or_else(|| AppSettings::default().tab_limit.into());
        if last != settings.tab_limit {
            return;
        }
        settings.tab_limit = saved.tab_limit;
        base[KEY] = saved.tab_limit.into();
    }
}
