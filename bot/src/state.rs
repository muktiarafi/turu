//! Game state the bot learns from Flash events and packets (not read through `getGameObject`).
//!
//! Never hold the `bot.state` lock across a Flash call: packets are handled on the player's
//! thread and lock it too, so waiting on Flash with it held deadlocks.

use crate::api::NameOrId;
use crate::models::ItemBase;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// A `tryQuestComplete` sent, for the log of its outcome (Turu).
#[derive(Debug, Clone, Copy)]
pub(crate) struct TurnInSent {
    /// On the bot's clock.
    pub at: crate::control::ClockTime,
    /// Another quest's turn-in sent before it, and how long before.
    pub after: Option<(i64, Duration)>,
}

/// An `acceptQuest` sent, awaiting the server's `cmd: "acceptQuest"` reply (Turu).
#[derive(Debug, Clone, Copy)]
pub(crate) struct AcceptSent {
    /// On the bot's clock.
    pub at: crate::control::ClockTime,
}

/// The latest server `cmd: "acceptQuest"` reply seen for a quest (Turu).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AcceptReply {
    pub seq: u64,
    pub accepted: bool,
}

#[derive(Debug, Default)]
pub struct GameState {
    /// `requestLoadGame` arrived and `loadClient` was called.
    pub client_requested: bool,
    /// `loaded`: the game SWF finished loading.
    pub game_loaded: bool,
    /// Logged in and the world is up, as of the last background tick.
    pub in_game: bool,
    /// Has been in game at least once this session (distinguishes a dropped session from first login).
    pub ever_in_game: bool,
    /// `catchPackets` was called for this login (VibeSkua: the timer's `catching`).
    pub catching_packets: bool,
    /// When the last two `tryQuestComplete` packets for each quest were sent (earlier, latest),
    /// for the log of a refused turn-in.
    pub(crate) turn_ins_sent:
        HashMap<i64, (Option<crate::control::ClockTime>, crate::control::ClockTime)>,
    /// Turn-ins the server hasn't answered (`ccqr`) yet, by quest.
    pub(crate) unanswered_turn_ins: HashMap<i64, TurnInSent>,
    /// Accepts the server hasn't answered (`cmd: "acceptQuest"`) yet, by quest.
    pub(crate) unanswered_accepts: HashMap<i64, AcceptSent>,
    /// Accepts the server explicitly refused (`cmd: "acceptQuest"` with `bSuccess == 0`) while
    /// the client may still keep its optimistic `status = "p"`.
    pub(crate) refused_accepts: HashSet<i64>,
    /// Latest server `cmd: "acceptQuest"` reply per quest (monotonic `seq` + `bSuccess != 0`).
    pub(crate) accept_replies: HashMap<i64, AcceptReply>,
    /// Quests the server has acknowledged accepting in this session (cleared on `ccqr`,
    /// refusal, abandon, logout, disconnect, or login).
    pub(crate) server_accepted_quests: HashSet<i64>,
    /// The quest and time of the last `tryQuestComplete` sent.
    pub(crate) last_turn_in: Option<(i64, crate::control::ClockTime)>,
    /// When the last `acceptQuest` or `tryQuestComplete` was sent, by anyone (scripts, the
    /// game, the registered-quest loop): `quests::accept` and `complete` keep `ActionDelay`
    /// after it.
    pub(crate) last_quest_packet: Option<crate::control::ClockTime>,
    /// When the last `getQuests` was sent: `quests::load` keeps `ActionDelay` after it.
    pub(crate) last_get_quests: Option<crate::control::ClockTime>,
    /// The last reads of `isLoggedIn` and of the avatar's `intState`, reused for a moment by
    /// every thread (`api::player::logged_in` and `state`).
    pub(crate) logged_in_read: Option<(crate::control::ClockTime, bool)>,
    pub(crate) avatar_state_read: Option<(crate::control::ClockTime, i64)>,
    /// The logged-in username (`loginResponse`, then `loginInfo.strUsername`), as the game
    /// spells it. Used by packet handlers, which can't ask Flash.
    pub username: Option<String>,
    /// Every account that logged in here since Turu started, or was to, each once: the logs keep
    /// lines that name others than [`GameState::username`], which a diagnostic report takes out.
    pub usernames: Vec<String>,
    /// `moveToArea`: `strMapName` of the current map (what `world.strMapName` reads).
    pub map_name: Option<String>,
    /// `moveToArea`: `strMapFileName` of the current map (VibeSkua `Map.FilePath`).
    pub map_file_path: Option<String>,
    /// The last map name `Join` targeted or `moveToArea` reported (VibeSkua `Map.LastMap`).
    pub last_map: Option<String>,
    /// Items currently offered in the drop stack, by item ID (`dropItem` packets). A drop
    /// leaves it only when the server accepts its `getDrop` (VibeSkua `PickupResult`).
    pub drops: HashMap<i64, ItemBase>,
    /// Drops whose `getDrop` the server refused, with the free inventory slots when the request
    /// went out (VibeSkua `_refusedIDs`). The pickup loop sends one again only once a slot has
    /// freed up; a sale, a purchase or a bank move forgets them.
    pub refused_drops: HashMap<i64, i64>,
    /// Free inventory slots when each unanswered `getDrop` went out, by drop ID.
    pub(crate) pickups_sent: HashMap<i64, i64>,
    /// Counters for Combat > Stats.
    pub stats: Stats,
    /// Shop data from the last `loadShop` packet.
    pub shop_loaded_at: Option<crate::control::ClockTime>,
    /// The shops loaded in this client, by `loadShop` packet (VibeSkua `Shops.LoadedCache`;
    /// Grabber > Shops). A shop loaded again replaces its entry.
    pub loaded_shops: Vec<crate::models::ShopInfo>,
    /// Bank was loaded (`loadBank` packet) since login.
    pub bank_loaded: bool,
    /// When the game last sent the bank, in ms since 1970.
    pub bank_loaded_at: Option<u64>,
    /// The user clicked Logout / Change server (don't auto-relogin).
    pub intentional_logout: bool,
    /// Turu: the user picked a server on the login screen and that login hasn't reached the
    /// world yet. The watchdog leaves a login that fails ("Server is full") to the user instead
    /// of relogging on a server of its own choosing. Cleared in game and by the bot's logins.
    pub hand_login: bool,
    /// `dataLeaf.afk` as the last `uotls` packet about us said.
    pub afk: bool,
    /// The last `ct` about us had our HP at 0: combat packets repeat while we stay dead, and
    /// only the first counts as a death (VibeSkua `_playerDead`). Cleared at login.
    pub player_dead: bool,
    /// One-shot signals for `Wait.ForItemBuy`, `ForItemSell`, `ForBankLoad` (VibeSkua's
    /// `AutoResetEvent`s): set by the packet, consumed by the wait.
    pub signals: Signals,
    /// When `Hunt` last jumped to another cell (VibeSkua `_lastHuntTick`).
    pub last_hunt_jump: Option<crate::control::ClockTime>,
    /// What `options::apply` last pushed into the game.
    pub options_applied: crate::api::options::Applied,
    /// The game's frame rate when it was slowed down (Headless Mode, or a hidden tab),
    /// restored when neither applies any more (kept across relogins, unlike
    /// `options_applied`).
    pub before_slowed: Option<i32>,
    /// The game's quality when Headless Mode set it to LOW, restored when it's turned off.
    pub before_low_quality: Option<String>,
    /// turu.swf's modules on, and the walk speed it keeps (0: none). Kept across relogins, unlike
    /// `options_applied`: the SWF outlives a login, so an option turned off meanwhile must still
    /// be sent ([`crate::api::options::apply`]).
    pub swf_modules: std::collections::BTreeSet<&'static str>,
    pub swf_walk_speed: i32,
    /// This client is a tab the window doesn't show: [`crate::api::options::apply`] slows its
    /// game down (VibeSkua's tabbed host `WM_SKUA_THROTTLE`).
    pub hidden_tab: bool,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Signals {
    pub item_bought: bool,
    pub item_sold: bool,
    pub bank_loaded: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Stats {
    pub started: Option<Instant>,
    pub kills: u64,
    pub deaths: u64,
    pub drops: u64,
    pub quests_accepted: u64,
    pub quests_completed: u64,
    pub relogins: u64,
    /// Advanced Mode's live rates (VibeSkua `ScriptBotStats` gameplay metrics), sampled by the
    /// background thread; Reset starts them over too.
    pub gameplay: crate::stats::Gameplay,
}

impl Stats {
    /// VibeSkua `UpdateGameplaySnapshot` with this tab's kill and death counters.
    pub fn update_gameplay(&mut self, reading: Option<crate::stats::PlayerReading>, now: Instant) {
        let (kills, deaths) = (self.kills, self.deaths);
        self.gameplay.update(reading, kills, deaths, now);
    }
}

impl GameState {
    /// Adds a `dropItem` drop; a drop already in the stack gets its quantity added
    /// (VibeSkua `ScriptDrop.AddDrop`).
    pub fn add_drop(&mut self, item: ItemBase) {
        match self.drops.get_mut(&item.id) {
            Some(existing) => existing.quantity += item.quantity,
            None => {
                self.drops.insert(item.id, item);
            }
        }
    }

    /// VibeSkua `Drops.Exists`: `"*"` is any drop; names compare case-insensitively.
    pub fn drop_exists(&self, item: NameOrId) -> bool {
        match item {
            NameOrId::Name(name) if name.trim() == "*" => !self.drops.is_empty(),
            NameOrId::Name(name) => self.drops.values().any(|d| d.name_is(name)),
            NameOrId::Id(id) => self.drops.contains_key(&id),
        }
    }

    /// The drop with this name or ID.
    pub fn find_drop(&self, item: NameOrId) -> Option<&ItemBase> {
        match item {
            NameOrId::Name(name) => self.drops.values().find(|d| d.name_is(name)),
            NameOrId::Id(id) => self.drops.get(&id),
        }
    }

    /// Clears session-scoped quest accept and turn-in tracking (disconnect, logout, login).
    pub(crate) fn clear_quest_tracking(&mut self) {
        self.unanswered_turn_ins.clear();
        self.last_turn_in = None;
        self.unanswered_accepts.clear();
        self.refused_accepts.clear();
        self.accept_replies.clear();
        self.server_accepted_quests.clear();
    }

    /// An account logged in, spelled as the game does.
    pub fn set_username(&mut self, username: String) {
        self.note_username(&username);
        self.username = Some(username);
    }

    /// An account that logs in, or is about to: the logs may name it, even if the login fails.
    pub fn note_username(&mut self, username: &str) {
        let username = username.trim();
        // The path itself where the game has no name yet (`servers::cached_username`).
        if !username.is_empty()
            && username != "loginInfo.strUsername"
            && !self
                .usernames
                .iter()
                .any(|known| known.eq_ignore_ascii_case(username))
        {
            self.usernames.push(username.to_owned());
        }
    }

    /// Forgets what belongs to the last session (drops, bank, applied options).
    pub fn reset_session(&mut self) {
        self.drops.clear();
        self.refused_drops.clear();
        self.pickups_sent.clear();
        self.clear_quest_tracking();
        self.bank_loaded = false;
        self.bank_loaded_at = None;
        self.afk = false;
        self.catching_packets = false;
        self.options_applied = Default::default();
    }
}
