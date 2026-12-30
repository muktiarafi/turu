//! The control API's agent scope (docs/AQW_MCP_PROPOSAL.md, M1b): what a request made with the
//! agent token (`TURU_AGENT_TOKEN`, else the data folder's `agent-token`) may do. An AI agent
//! drives the bot through it, by way of the MCP server, so the rules live here in the engine,
//! where holding the token can't get around them:
//!
//! * **Routes.** Only those in [`ROUTES`]; anything else answers 403 `not_allowed`.
//! * **The lease.** A request that changes the game is refused with 409 `busy` while anything
//!   runs (the user's script, snippet, Auto or playlist included) or an auto-relogin is under
//!   way, and such requests are handled one at a time per bot (`crate::runs`).
//! * **A budget.** At most [`AgentConfig::actions_per_minute`] such requests a minute, joins at
//!   least [`AgentConfig::join_every_seconds`] apart (429 `rate_limited`), and after an agent run
//!   failed quickly, no new one for a while (429 `backing_off`, `crate::runs`).
//! * **Relogins.** Nothing the agent starts may relog on a crowded server: its runs and logins
//!   need a quiet Relogin Server, and it can't set a crowded one, nor Relogin Fallback or Auto
//!   Relogin Any (which pick any server), through the game options.
//! * **Script API calls.** `POST /call` runs one method of [`CALLS`] (for either token): reads
//!   any time, changes under the rules above. Nothing that loops until something happens (kills,
//!   hunts, waits), sells, sends packets, reaches Flash or sets options is on it. A shop item
//!   that costs AC isn't bought unless `agent.json` allows it, checked at the purchase.
//! * **Gated tools.** Selling, discarding, relogging, packets, Flash calls, snippets, the
//!   agent's own scripts, reading the game's chat and saying something in it ([`GATED_CALLS`], [`GATED_ROUTES`]) are
//!   refused unless their [`Switch`] is on in `agent.json` (all off by default); `turu-mcp` also
//!   asks the user to confirm each call of its tools, but reading the chat's. Once on, a Flash
//!   call, a snippet or a script of the agent's reaches anything the game holds, the login
//!   included.
//! * **Its helpers.** The skill timer, the drop grabber and the quest turn-ins the agent starts
//!   aren't runs, so its `/stop` stops them, as the user's Stop does ([`Workers`]).
//!
//! The full token keeps today's rules: none of this applies to it.
//!
//! **The limit.** The scope defends against a model talked into a bad call. An agent that has a
//! shell running as the same user as Turu can read the full token (`api-token`) and the web
//! monitor's key from the data folder; run Turu as another user, or in its container, for that.

use crate::control::ClockTime;
use crate::options::BotOptions;
use parking_lot::Mutex;
use serde::Deserialize;
use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

/// Who a control API request speaks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The full token: everything, with today's rules.
    User,
    /// The agent token: [`ROUTES`], with the rules above.
    Agent,
}

/// What a route is for the agent scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reads: allowed any time.
    Read,
    /// Changes the game: under the lease, the budget and one at a time.
    Act,
    /// Starts a run: as [`Access::Act`], and not while backing off.
    Start,
    /// `/stop`: always allowed, never counted.
    Stop,
}

/// The routes the agent scope may use, by method and path (`/events` is answered apart: the
/// script log only, no view models). `GET /scripts/info?download=1` is answered as
/// [`Access::Act`]: it writes scripts.
pub const ROUTES: &[(&str, &str, Access)] = &[
    ("GET", "/status", Access::Read),
    ("GET", "/log", Access::Read),
    ("GET", "/gear", Access::Read),
    ("GET", "/game/options", Access::Read),
    ("GET", "/script/options", Access::Read),
    ("GET", "/tabs", Access::Read),
    ("GET", "/character", Access::Read),
    ("GET", "/inventory", Access::Read),
    ("GET", "/map", Access::Read),
    ("GET", "/quests", Access::Read),
    ("GET", "/quests/data", Access::Read),
    ("GET", "/scripts/search", Access::Read),
    ("GET", "/scripts/info", Access::Read),
    ("GET", "/scripts/core-docs", Access::Read),
    ("GET", "/wiki/page", Access::Read),
    ("GET", "/wiki/search", Access::Read),
    ("GET", "/cbo", Access::Read),
    ("POST", "/stop", Access::Stop),
    ("POST", "/script/load", Access::Act),
    ("POST", "/script/options", Access::Act),
    ("POST", "/game/options", Access::Act),
    ("POST", "/login", Access::Act),
    ("POST", "/map/join", Access::Act),
    ("POST", "/player/goto", Access::Act),
    ("POST", "/map/house", Access::Act),
    ("POST", "/quest/register", Access::Act),
    ("POST", "/equip", Access::Act),
    ("POST", "/bank/load", Access::Act),
    ("POST", "/cbo", Access::Act),
    ("GET", "/shop", Access::Read),
    ("GET", "/skills", Access::Read),
    ("GET", "/skills/bar", Access::Read),
    ("POST", "/skills/use", Access::Act),
    ("POST", "/combat/attack", Access::Act),
    ("POST", "/combat/cancel-target", Access::Act),
    // As `CALLS` has them, but what didn't happen is answered with why, and a quest the game
    // doesn't have is refused before the server is asked for it.
    ("GET", "/drops", Access::Read),
    ("POST", "/drops/pickup", Access::Act),
    ("POST", "/drops/pickup-all", Access::Act),
    ("POST", "/drops/reject-all", Access::Act),
    ("POST", "/quests/accept", Access::Act),
    ("POST", "/quests/complete", Access::Act),
    ("POST", "/quests/abandon", Access::Act),
    ("POST", "/inventory/to-bank", Access::Act),
    ("POST", "/bank/to-inventory", Access::Act),
    // Not `/loadout/save`: it writes over the user's sets.
    ("GET", "/loadouts", Access::Read),
    ("POST", "/loadout/equip", Access::Act),
    // Its access is the method's (`CALLS`), read from the body.
    ("POST", "/call", Access::Read),
    ("POST", "/script/start", Access::Start),
    ("POST", "/auto/attack", Access::Start),
    ("POST", "/auto/hunt", Access::Start),
    ("POST", "/hunt", Access::Start),
    ("POST", "/follow", Access::Start),
    ("POST", "/enhance", Access::Start),
    ("GET", "/runs/result", Access::Read),
    // Gated (`GATED_ROUTES`): refused unless agent.json turns their switch on.
    ("GET", "/chat", Access::Read),
    ("POST", "/relogin", Access::Act),
    ("POST", "/inventory/discard", Access::Act),
    ("POST", "/snippet", Access::Start),
    ("POST", "/script/run-source", Access::Start),
];

/// The agent scope's access to `method path`; `None` when it isn't allowed.
pub fn access(method: &str, path: &str) -> Option<Access> {
    ROUTES
        .iter()
        .find(|(m, p, _)| *m == method && *p == path)
        .map(|(_, _, access)| *access)
}

/// What a script API method is to `POST /call`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAccess {
    /// Reads the client's own state (no request to the server, nothing a running script would
    /// notice): allowed while anything runs.
    Read,
    /// Changes the game, or what the bot does: as [`Access::Act`]. A `false` answer is a failure.
    Act,
}

/// The script API methods `POST /call` runs (`api::dispatch` names, as `bot/js/turu.ts` calls
/// them). Each ends on its own within seconds (a cooldown, a few tries); none loops until
/// something happens. Moves between maps, the bank's loading, quest registration, equipping and
/// the options have routes of their own, with their own rules. Not here as reads: the quest
/// checks that load the quest from the server first (`isUnlocked`, `isAvailable`, ...: `GET
/// /quests` answers them), and `player.hasTarget` (it drops a dead target). For the agent,
/// `boosts.useBoost` takes a boost of the inventory only, `boosts.getBoostId` doesn't search the
/// bank, and `bank.depositACMisc` banks at most [`MAX_AC_MISC`] a call.
pub const CALLS: &[(&str, CallAccess)] = &[
    ("player.alive", CallAccess::Read),
    ("player.inCombat", CallAccess::Read),
    ("player.state", CallAccess::Read),
    ("player.cell", CallAccess::Read),
    ("player.pad", CallAccess::Read),
    ("player.level", CallAccess::Read),
    ("player.gold", CallAccess::Read),
    ("player.health", CallAccess::Read),
    ("player.maxHealth", CallAccess::Read),
    ("player.mana", CallAccess::Read),
    ("player.maxMana", CallAccess::Read),
    ("player.currentClass", CallAccess::Read),
    ("player.currentClassRank", CallAccess::Read),
    ("map.name", CallAccess::Read),
    ("map.cells", CallAccess::Read),
    ("map.playerCount", CallAccess::Read),
    ("map.cellPlayers", CallAccess::Read),
    ("player.loaded", CallAccess::Read),
    ("map.loaded", CallAccess::Read),
    ("quests.active", CallAccess::Read),
    ("quests.registered", CallAccess::Read),
    ("quests.get", CallAccess::Read),
    ("quests.isInProgress", CallAccess::Read),
    ("quests.canComplete", CallAccess::Read),
    ("drops.current", CallAccess::Read),
    ("drops.toPickup", CallAccess::Read),
    ("drops.toPickupIds", CallAccess::Read),
    ("drops.running", CallAccess::Read),
    ("drops.exists", CallAccess::Read),
    ("inventory.contains", CallAccess::Read),
    ("inventory.getQuantity", CallAccess::Read),
    ("inventory.freeSlots", CallAccess::Read),
    ("tempInv.getQuantity", CallAccess::Read),
    ("bank.loaded", CallAccess::Read),
    ("bank.contains", CallAccess::Read),
    ("bank.getQuantity", CallAccess::Read),
    ("shops.isLoaded", CallAccess::Read),
    ("shops.id", CallAccess::Read),
    ("skills.timerRunning", CallAccess::Read),
    ("boosts.enabled", CallAccess::Read),
    ("boosts.isActive", CallAccess::Read),
    ("map.jump", CallAccess::Act),
    ("map.getMapItem", CallAccess::Act),
    ("player.rest", CallAccess::Act),
    ("combat.exit", CallAccess::Act),
    ("combat.cancelTarget", CallAccess::Act),
    ("quests.accept", CallAccess::Act),
    ("quests.complete", CallAccess::Act),
    ("quests.abandon", CallAccess::Act),
    ("quests.unregisterQuests", CallAccess::Act),
    ("drops.pickup", CallAccess::Act),
    ("drops.pickupAll", CallAccess::Act),
    ("drops.rejectAll", CallAccess::Act),
    ("drops.rejectExcept", CallAccess::Act),
    ("drops.add", CallAccess::Act),
    ("drops.remove", CallAccess::Act),
    ("drops.clear", CallAccess::Act),
    ("drops.start", CallAccess::Act),
    ("drops.stop", CallAccess::Act),
    ("shops.load", CallAccess::Act),
    ("shops.buyItem", CallAccess::Act),
    ("inventory.toBank", CallAccess::Act),
    ("bank.toInventory", CallAccess::Act),
    ("bank.swap", CallAccess::Act),
    ("bank.depositACMisc", CallAccess::Act),
    ("skills.startAdvanced", CallAccess::Act),
    ("skills.stop", CallAccess::Act),
    ("boosts.getBoostId", CallAccess::Act),
    ("boosts.useBoost", CallAccess::Act),
];

/// `method`'s access for `POST /call`; `None` when it isn't on [`CALLS`].
pub fn call_access(method: &str) -> Option<CallAccess> {
    CALLS
        .iter()
        .find(|(m, _)| *m == method)
        .map(|(_, access)| *access)
}

/// A gated tool (docs/AQW_MCP_PROPOSAL.md, M6): what spends, destroys, relogs, sends packets,
/// reaches Flash or runs the agent's own code. Off unless `agent.json` turns it on (and
/// `turu-mcp`'s config, which also asks the user to confirm each call); then under the lease and
/// the budget as any change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// `shops.sellItem`.
    Sell,
    /// `POST /inventory/discard`.
    Discard,
    /// `POST /relogin`, on a quiet server.
    Relogin,
    /// `send.packet`, `send.clientPacket`.
    Packets,
    /// `flash.*`: anything the game holds, the login included.
    FlashCalls,
    /// `POST /snippet`: TypeScript of the agent's.
    Snippets,
    /// `POST /script/run-source`: a script of the agent's.
    RunGoal,
    /// `GET /chat` and `/events?chat=1`: the game's chat, text anyone can write. A read: no
    /// lease, no budget, and `turu-mcp` asks no confirmation for it.
    Chat,
    /// `send.chat`, `send.tryChat` and `send.whisper`: saying something in the game, as this
    /// character, where other players read it. Apart from [`Switch::Chat`], which only reads.
    SendChat,
}

impl Switch {
    /// Its name in `agent.json`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Sell => "allowSell",
            Self::Discard => "allowDiscard",
            Self::Relogin => "allowRelogin",
            Self::Packets => "allowPackets",
            Self::FlashCalls => "allowFlashCalls",
            Self::Snippets => "allowSnippets",
            Self::RunGoal => "allowRunGoal",
            Self::Chat => "allowChat",
            Self::SendChat => "allowSendChat",
        }
    }

    pub fn on(self, config: &AgentConfig) -> bool {
        match self {
            Self::Sell => config.allow_sell,
            Self::Discard => config.allow_discard,
            Self::Relogin => config.allow_relogin,
            Self::Packets => config.allow_packets,
            Self::FlashCalls => config.allow_flash_calls,
            Self::Snippets => config.allow_snippets,
            Self::RunGoal => config.allow_run_goal,
            Self::Chat => config.allow_chat,
            Self::SendChat => config.allow_send_chat,
        }
    }
}

/// The script API methods `POST /call` runs for the agent only when their [`Switch`] is on, as
/// changes ([`CallAccess::Act`]). Apart from [`CALLS`], which never holds them.
pub const GATED_CALLS: &[(&str, Switch)] = &[
    ("shops.sellItem", Switch::Sell),
    ("send.packet", Switch::Packets),
    ("send.clientPacket", Switch::Packets),
    ("flash.get", Switch::FlashCalls),
    ("flash.getMany", Switch::FlashCalls),
    ("flash.set", Switch::FlashCalls),
    ("flash.call", Switch::FlashCalls),
    ("flash.callGameFunction", Switch::FlashCalls),
    ("send.chat", Switch::SendChat),
    ("send.tryChat", Switch::SendChat),
    ("send.whisper", Switch::SendChat),
];

/// The routes the agent may use only when their [`Switch`] is on (they're in [`ROUTES`] too).
pub const GATED_ROUTES: &[(&str, &str, Switch)] = &[
    ("POST", "/relogin", Switch::Relogin),
    ("GET", "/chat", Switch::Chat),
    ("POST", "/inventory/discard", Switch::Discard),
    ("POST", "/snippet", Switch::Snippets),
    ("POST", "/script/run-source", Switch::RunGoal),
];

/// The switch `method` needs for `POST /call`, if it's a gated one.
pub fn gated_call(method: &str) -> Option<Switch> {
    GATED_CALLS
        .iter()
        .find(|(m, _)| *m == method)
        .map(|(_, switch)| *switch)
}

/// The switch the route needs, if it's a gated one.
pub fn gated_route(method: &str, path: &str) -> Option<Switch> {
    GATED_ROUTES
        .iter()
        .find(|(m, p, _)| *m == method && *p == path)
        .map(|(_, _, switch)| *switch)
}

/// Why the agent may not use a gated tool now: its switch is off. `None` when it may.
pub fn gate_refusal(switch: Switch, config: &AgentConfig) -> Option<String> {
    (!switch.on(config)).then(|| {
        format!(
            "this is a gated tool: turn on {} in agent.json to let the agent use it",
            switch.key()
        )
    })
}

/// The most items one agent `bank.depositACMisc` banks.
pub const MAX_AC_MISC: i64 = 20;

/// The helpers the agent started that outlive its call: the skill timer, the drop grabber and
/// the registered quests' turn-ins. Its `/stop`, and the user's Stop, stop them; a run's start
/// takes over those its end stops. No lock is held across a game call or a helper's stop.
#[derive(Default)]
pub struct Workers {
    state: Mutex<WorkersState>,
}

/// The helpers, in [`Helper`] order.
const HELPERS: [Helper; 3] = [Helper::Skills, Helper::Drops, Helper::Quests];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Helper {
    Skills,
    Drops,
    Quests,
}

impl Helper {
    fn name(self) -> &'static str {
        match self {
            Self::Skills => "skills",
            Self::Drops => "drops",
            Self::Quests => "quests",
        }
    }

    fn running(self, bot: &crate::Bot) -> bool {
        match self {
            Self::Skills => bot.skills.timer_running(),
            Self::Drops => bot.drops.running(),
            Self::Quests => !bot.quests.registered().is_empty(),
        }
    }

    fn stop(self, bot: &crate::Bot) {
        match self {
            Self::Skills => bot.skills.stop(),
            Self::Drops => bot.drops.stop(),
            Self::Quests => bot.quests.unregister_all(),
        }
    }
}

#[derive(Default)]
struct WorkersState {
    /// The agent's, by [`HELPERS`].
    owned: [bool; 3],
    /// Numbers the stops and take-overs in order: `last_stop` is the latest stop's,
    /// `last_taken` each helper's latest take-over by a run (0: none yet).
    seq: u64,
    last_stop: u64,
    last_taken: [u64; 3],
}

/// What one call starts (`Some(true)`) or stops (`Some(false)`), by [`HELPERS`].
fn change_of(method: &str) -> [Option<bool>; 3] {
    match method {
        "skills.startAdvanced" => [Some(true), None, None],
        "skills.stop" => [Some(false), None, None],
        "drops.start" => [None, Some(true), None],
        "drops.stop" => [None, Some(false), None],
        // `/quest/register`: the quest runner, and the drop grabber it starts.
        "quests.register" => [None, Some(true), Some(true)],
        // The agent's quests end once none is left registered (`/quests/abandon` too).
        "quests.unregisterQuests" | "quests.abandon" => [None, None, Some(false)],
        _ => [None; 3],
    }
}

impl Workers {
    /// Runs the agent's call `act`, which may start or stop a helper, and notes what it did. A
    /// helper is the agent's when the call succeeded, it runs now and didn't before (the user's
    /// isn't noted). A Stop while the call ran stops what it started; a run's start while it ran
    /// keeps it the run's.
    pub fn around<T, E>(
        &self,
        bot: &crate::Bot,
        method: &str,
        act: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let change = change_of(method);
        if change == [None; 3] {
            return act();
        }
        let (stopped_at, taken_at, was_owned) = {
            let state = self.state.lock();
            (state.last_stop, state.last_taken, state.owned)
        };
        let had = HELPERS.map(|h| h.running(bot));
        let done = act()?;
        let mut to_stop = Vec::new();
        {
            let mut state = self.state.lock();
            for (i, helper) in HELPERS.into_iter().enumerate() {
                // Started by this call: it didn't run before, or it was the agent's already (a
                // second start, a second quest). One the user had running stays the user's.
                let started = (!had[i] || was_owned[i]) && helper.running(bot);
                match change[i] {
                    Some(true) if started => {
                        let taken = state.last_taken[i] != taken_at[i];
                        let stopped = state.last_stop != stopped_at;
                        if taken && state.last_taken[i] > state.last_stop {
                            // A run started after any stop: the helper is the run's now.
                        } else if stopped {
                            to_stop.push(helper);
                        } else if !taken {
                            state.owned[i] = true;
                        }
                    }
                    Some(false) if helper != Helper::Quests || !helper.running(bot) => {
                        state.owned[i] = false;
                    }
                    _ => {}
                }
            }
        }
        for helper in to_stop {
            helper.stop(bot);
        }
        Ok(done)
    }

    /// A run of `kind` started for `holder`: it owns what its end stops (a script's and the
    /// agent's snippet's: all three; Auto's: the skills and drops; the user's Console snippet,
    /// which cleans up nothing: none), so the agent's `/stop` leaves those to it.
    pub fn forget(&self, kind: crate::journal::RunKind, holder: crate::runs::Holder) {
        use crate::journal::RunKind;
        let taken: &[Helper] = match (kind, holder) {
            (RunKind::Script, _) | (RunKind::Snippet, crate::runs::Holder::Agent) => &HELPERS,
            (RunKind::Auto, _) => &[Helper::Skills, Helper::Drops],
            (RunKind::Snippet, crate::runs::Holder::User) | (RunKind::Manual, _) => &[],
        };
        let mut state = self.state.lock();
        state.seq += 1;
        let seq = state.seq;
        for helper in taken {
            let i = *helper as usize;
            state.owned[i] = false;
            state.last_taken[i] = seq;
        }
    }

    /// A run started whose end stops all three (a snippet run of `script::snippet`, whoever
    /// holds it): the agent's `/stop` leaves them to it.
    pub fn forget_all(&self) {
        self.forget(crate::journal::RunKind::Script, crate::runs::Holder::User);
    }

    /// Stops the ones the agent started, and says which (`skills`, `drops`, `quests`).
    pub fn stop(&self, bot: &crate::Bot) -> Vec<&'static str> {
        let owned = {
            let mut state = self.state.lock();
            state.seq += 1;
            state.last_stop = state.seq;
            std::mem::take(&mut state.owned)
        };
        let mut stopped = Vec::new();
        for (i, helper) in HELPERS.into_iter().enumerate() {
            if owned[i] {
                helper.stop(bot);
                stopped.push(helper.name());
            }
        }
        stopped
    }
}

/// `/log` and `/events` give the agent the script log only: the debug log and the packets hold
/// what other players say and do.
pub fn log_allowed(kind: &str) -> bool {
    kind == "script"
}

/// The servers nothing the agent starts may relog on (CLAUDE.md: they're crowded).
pub const CROWDED_SERVERS: &[&str] = &["Twilly", "Artix", "Alteon"];

/// `server` is one of [`CROWDED_SERVERS`] ("Twilly" or "twilly (2)").
pub fn is_crowded(server: &str) -> bool {
    let name = server
        .trim()
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or_default();
    CROWDED_SERVERS.iter().any(|c| c.eq_ignore_ascii_case(name))
}

/// `<data>/agent.json`: what the agent scope allows. Read by the engine; no route writes it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentConfig {
    /// Requests that change the game, per minute per bot.
    pub actions_per_minute: u32,
    /// The least time between two moves into another room: map joins, gotos, house joins, the
    /// hunts that name a map, and follows' starts.
    pub join_every_seconds: u32,
    /// Let the agent relog on the crowded servers.
    pub allow_crowded_servers: bool,
    /// Let the agent buy shop items that cost Adventure Coins.
    pub allow_ac_buy: bool,
    /// The gated tools ([`Switch`]): each off unless turned on here, and in `turu-mcp`'s config.
    pub allow_sell: bool,
    pub allow_discard: bool,
    pub allow_relogin: bool,
    pub allow_packets: bool,
    pub allow_flash_calls: bool,
    pub allow_snippets: bool,
    pub allow_run_goal: bool,
    /// Let the agent read the game's chat (`/chat`, `/events?chat=1`): text anyone can write.
    pub allow_chat: bool,
    /// Let the agent say things in the game's chat and whisper (`send.chat`, `send.tryChat`,
    /// `send.whisper`).
    pub allow_send_chat: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            actions_per_minute: 20,
            join_every_seconds: 3,
            allow_crowded_servers: false,
            allow_ac_buy: false,
            allow_sell: false,
            allow_discard: false,
            allow_relogin: false,
            allow_packets: false,
            allow_flash_calls: false,
            allow_snippets: false,
            allow_run_goal: false,
            allow_chat: false,
            allow_send_chat: false,
        }
    }
}

impl AgentConfig {
    /// The file's settings; the defaults when there's no file. A file that can't be read is
    /// logged and the defaults apply.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("{}: {e}; using the defaults", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }
}

/// Why the budget refuses a request, and when to try again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub message: String,
    pub retry_after: Duration,
}

/// The agent's requests that changed the game lately, per bot: the budget.
#[derive(Default)]
pub struct Budget {
    state: Mutex<BudgetState>,
}

#[derive(Default)]
struct BudgetState {
    /// When each counted request came, the last minute's.
    recent: VecDeque<ClockTime>,
    last_join: Option<ClockTime>,
}

const MINUTE: Duration = Duration::from_secs(60);

impl Budget {
    /// Counts a request at `now`, or refuses it. `join` for a move into another room (a map
    /// join, a goto, a house join, a hunt that names a map).
    pub fn take(&self, config: &AgentConfig, join: bool, now: ClockTime) -> Result<(), Refused> {
        let mut state = self.state.lock();
        while state
            .recent
            .front()
            .is_some_and(|&t| now.since(t) >= MINUTE)
        {
            state.recent.pop_front();
        }
        if state.recent.len() >= config.actions_per_minute as usize {
            let oldest = state.recent.front().copied().unwrap_or(now);
            return Err(Refused {
                message: format!(
                    "the agent may change the game {} times a minute",
                    config.actions_per_minute
                ),
                retry_after: MINUTE.saturating_sub(now.since(oldest)),
            });
        }
        let gap = Duration::from_secs(config.join_every_seconds.into());
        if join && let Some(last) = state.last_join {
            let since = now.since(last);
            if since < gap {
                return Err(Refused {
                    message: format!("joins are {} s apart", config.join_every_seconds),
                    retry_after: gap - since,
                });
            }
        }
        state.recent.push_back(now);
        if join {
            state.last_join = Some(now);
        }
        Ok(())
    }
}

/// Why the agent may not start a run, or log in, with these relogin options: a crowded or
/// unset Relogin Server, or an option that relogs on any server. `None` when it may.
pub fn relogin_refusal(options: &BotOptions, config: &AgentConfig) -> Option<String> {
    if config.allow_crowded_servers {
        return None;
    }
    let server = options.relogin_server.trim();
    if server.is_empty() || is_crowded(server) {
        return Some(format!(
            "set a quiet Relogin Server first (Options > Game, reloginServer: now {}): the \
             agent's runs never relog on {}",
            if server.is_empty() { "unset" } else { server },
            CROWDED_SERVERS.join(", ")
        ));
    }
    if options.relogin_fallback || options.auto_relogin_any {
        return Some(
            "turn off Relogin Fallback and Auto Relogin Any first: they relog on any server".into(),
        );
    }
    None
}

/// Why the agent may not set these game options (a body of `/game/options`) over `current`;
/// `None` when it may. The options as they'd be afterwards are judged: a crowded or unset Relogin
/// Server, Relogin Fallback or Auto Relogin Any on, or Auto Relogin on over any of those. A body
/// the options don't take is left to the route to refuse.
pub fn options_refusal(
    current: &BotOptions,
    values: &serde_json::Map<String, serde_json::Value>,
    config: &AgentConfig,
) -> Option<String> {
    if config.allow_crowded_servers {
        return None;
    }
    let mut after = current.clone();
    for (name, value) in values {
        if after.set(name, value.clone()).is_err() {
            return None;
        }
    }
    let touches = |names: &[&str]| names.iter().any(|n| values.contains_key(*n));
    if touches(&["reloginServer"]) {
        let name = after.relogin_server.trim();
        if name.is_empty() || is_crowded(name) {
            return Some(format!(
                "the agent can't set reloginServer to {}: pick a quiet server",
                if name.is_empty() { "nothing" } else { name }
            ));
        }
    }
    for (name, on) in [
        ("reloginFallback", after.relogin_fallback),
        ("autoReloginAny", after.auto_relogin_any),
    ] {
        if touches(&[name]) && on {
            return Some(format!(
                "the agent can't turn {name} on: it relogs on any server"
            ));
        }
    }
    if touches(&["autoRelogin"])
        && after.auto_relogin
        && let Some(why) = relogin_refusal(&after, config)
    {
        return Some(format!("the agent can't turn autoRelogin on: {why}"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> ClockTime {
        ClockTime::default() + Duration::from_secs(seconds)
    }

    #[test]
    fn crowded_servers_in_any_case_and_with_a_suffix() {
        assert!(is_crowded("Twilly"));
        assert!(is_crowded("twilly (2)"));
        assert!(is_crowded("ARTIX"));
        assert!(!is_crowded("Yorumi"));
        assert!(!is_crowded("Twig"));
        assert!(is_crowded(" Twilly"));
        assert!(is_crowded("\tArtix\n"));
    }

    #[test]
    fn the_budget_counts_a_minute_and_spaces_joins() {
        let budget = Budget::default();
        let config = AgentConfig {
            actions_per_minute: 3,
            join_every_seconds: 3,
            ..AgentConfig::default()
        };
        assert!(budget.take(&config, true, at(0)).is_ok());
        let refused = budget.take(&config, true, at(1)).unwrap_err();
        assert_eq!(refused.retry_after, Duration::from_secs(2));
        assert!(budget.take(&config, false, at(1)).is_ok());
        assert!(budget.take(&config, true, at(4)).is_ok());
        let refused = budget.take(&config, false, at(5)).unwrap_err();
        assert_eq!(refused.retry_after, Duration::from_secs(55));
        // A minute after the first, room for one more.
        assert!(budget.take(&config, false, at(60)).is_ok());
    }

    #[test]
    fn the_agent_cant_set_a_crowded_server_or_any_server_options() {
        let config = AgentConfig::default();
        let quiet = BotOptions {
            relogin_server: "Yorumi".into(),
            ..BotOptions::default()
        };
        let refused = |current: &BotOptions, v: serde_json::Value| {
            options_refusal(current, v.as_object().unwrap(), &config).is_some()
        };
        for body in [
            serde_json::json!({ "reloginServer": "Artix" }),
            serde_json::json!({ "reloginServer": " Twilly" }),
            serde_json::json!({ "reloginServer": "\tAlteon\t" }),
            serde_json::json!({ "reloginServer": "" }),
            serde_json::json!({ "reloginFallback": true }),
            serde_json::json!({ "autoReloginAny": true }),
        ] {
            assert!(refused(&quiet, body.clone()), "{body}");
        }
        assert!(!refused(
            &quiet,
            serde_json::json!({ "reloginServer": "Twig" })
        ));
        assert!(!refused(
            &quiet,
            serde_json::json!({ "reloginFallback": false })
        ));
        assert!(!refused(&quiet, serde_json::json!({ "autoRelogin": true })));
        // Auto Relogin over the default Relogin Server (Twilly) relogs on a crowded server.
        assert!(refused(
            &BotOptions::default(),
            serde_json::json!({ "autoRelogin": true })
        ));
        // Other options pass whatever the Relogin Server.
        assert!(!refused(
            &BotOptions::default(),
            serde_json::json!({ "privateRooms": true })
        ));
        let allowed = AgentConfig {
            allow_crowded_servers: true,
            ..AgentConfig::default()
        };
        let body = serde_json::json!({ "reloginServer": "Twilly" });
        assert!(options_refusal(&quiet, body.as_object().unwrap(), &allowed).is_none());
    }

    #[test]
    fn every_call_is_listed_once_and_none_loops_sells_or_sets_options() {
        for (i, (method, _)) in CALLS.iter().enumerate() {
            assert!(
                CALLS[i + 1..].iter().all(|(m, _)| m != method),
                "{method} twice"
            );
            let (module, name) = method.split_once('.').unwrap();
            assert!(
                !matches!(
                    module,
                    "kill"
                        | "hunt"
                        | "wait"
                        | "send"
                        | "flash"
                        | "army"
                        | "options"
                        | "servers"
                        | "handlers"
                        | "config"
                        // Chat and the roster are the gated `/chat` and the user's `/guild`.
                        | "chat"
                        | "guild"
                ),
                "{method}"
            );
            assert!(
                !name.starts_with("ensure") && !name.starts_with("sell") && name != "join",
                "{method}"
            );
        }
    }

    fn bot() -> std::sync::Arc<crate::Bot> {
        let root = std::env::temp_dir().join(format!(
            "turu-unit-workers-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        crate::Bot::with_paths(crate::paths::Paths { root })
    }

    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// The agent's registration of `id`, as `/quest/register` makes it.
    fn register(bot: &std::sync::Arc<crate::Bot>, id: i64, during: impl FnOnce()) {
        let _ = bot.agent_workers.around(bot, "quests.register", || {
            during();
            bot.quests.register(bot, &[(id, -1)]);
            Ok::<(), ()>(())
        });
    }

    #[test]
    fn a_helper_started_again_while_the_agent_stops_is_stopped() {
        let bot = bot();
        register(&bot, 1, || {});
        assert_eq!(bot.quests.registered(), [1]);
        // A second quest while the agent's Stop runs: Stop ends the first, the call starts the
        // runner again, and it's stopped as the call ends.
        register(&bot, 2, || {
            assert_eq!(bot.agent_workers.stop(&bot), ["drops", "quests"]);
        });
        assert!(bot.quests.registered().is_empty());
        bot.drops.stop();
    }

    #[test]
    fn a_run_started_after_a_stop_keeps_what_the_call_started() {
        let bot = bot();
        register(&bot, 1, || {
            bot.agent_workers.stop(&bot);
            bot.agent_workers
                .forget(crate::journal::RunKind::Script, crate::runs::Holder::User);
        });
        // The run's now: neither stopped nor the agent's.
        assert_eq!(bot.quests.registered(), [1]);
        assert!(bot.agent_workers.stop(&bot).is_empty());
        bot.quests.unregister_all();
        bot.drops.stop();
    }

    #[test]
    fn the_agents_quests_end_when_none_is_left() {
        let bot = bot();
        let unregister = |id: i64| {
            let _ = bot
                .agent_workers
                .around(&bot, "quests.unregisterQuests", || {
                    bot.quests.unregister(&[id]);
                    Ok::<(), ()>(())
                });
        };
        register(&bot, 1, || {});
        unregister(1);
        // The user's quest afterwards isn't the agent's to stop.
        bot.quests.register(&bot, &[(5, -1)]);
        assert!(!bot.agent_workers.stop(&bot).contains(&"quests"));
        assert_eq!(bot.quests.registered(), [5]);
        bot.quests.unregister_all();
        // One of two left: still the agent's.
        register(&bot, 1, || {});
        register(&bot, 2, || {});
        unregister(1);
        assert!(bot.agent_workers.stop(&bot).contains(&"quests"));
        assert!(bot.quests.registered().is_empty());
        bot.drops.stop();
    }

    #[test]
    fn what_the_user_had_running_isnt_the_agents() {
        let bot = bot();
        bot.quests.register(&bot, &[(1, -1)]);
        register(&bot, 2, || {});
        assert!(!bot.agent_workers.stop(&bot).contains(&"quests"));
        assert_eq!(bot.quests.registered().len(), 2);
        bot.quests.unregister_all();
        bot.drops.stop();
    }

    #[test]
    fn gated_calls_and_routes_are_apart_from_the_open_ones() {
        for (method, _) in GATED_CALLS {
            assert!(call_access(method).is_none(), "{method} is open in CALLS");
            assert_eq!(
                GATED_CALLS.iter().filter(|(m, _)| m == method).count(),
                1,
                "{method} twice"
            );
        }
        for (method, path, _) in GATED_ROUTES {
            assert!(
                access(method, path).is_some(),
                "{method} {path} isn't routed"
            );
        }
        // Off by default, each named by its own key.
        let config = AgentConfig::default();
        let mut keys = Vec::new();
        for switch in GATED_CALLS
            .iter()
            .map(|(_, s)| *s)
            .chain(GATED_ROUTES.iter().map(|(_, _, s)| *s))
        {
            assert!(gate_refusal(switch, &config).is_some());
            keys.push(switch.key());
        }
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 9);
        let on: AgentConfig = serde_json::from_str(
            r#"{"allowSell":true,"allowDiscard":true,"allowRelogin":true,"allowPackets":true,
               "allowFlashCalls":true,"allowSnippets":true,"allowRunGoal":true,"allowChat":true,
               "allowSendChat":true}"#,
        )
        .unwrap();
        for (_, switch) in GATED_CALLS {
            assert!(gate_refusal(*switch, &on).is_none());
        }
        for (_, _, switch) in GATED_ROUTES {
            assert!(gate_refusal(*switch, &on).is_none());
        }
    }

    #[test]
    fn every_route_is_in_the_route_table_once() {
        for (i, (method, path, _)) in ROUTES.iter().enumerate() {
            assert!(
                ROUTES[i + 1..]
                    .iter()
                    .all(|(m, p, _)| (m, p) != (method, path)),
                "{method} {path} twice"
            );
        }
    }
}
