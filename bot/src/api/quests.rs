//! `bot.quests` (VibeSkua `ScriptQuest`).

use super::inventory::{self, Container};
use super::{Args, NameOrId, map, ok, player, wait};
use crate::Bot;
use crate::control::{ClockTime, Topics};
use crate::error::{BotError, BotResult};
use crate::events::BotEvent;
use crate::models::Quest;
use crate::skills::{Worker, nap};
use crate::state::AcceptReply;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

/// VibeSkua `RegisterCompleteInterval`.
const REGISTER_COMPLETE_INTERVAL: u64 = 2000;

/// How long [`accept`] waits for the server's `cmd: "acceptQuest"` reply before treating an
/// optimistic client-side accept as dropped and abandoning it so it can be retried.
const ACCEPT_ACK_WAIT: Duration = Duration::from_millis(2700);

/// [`load`] doesn't ask the server again for a quest it asked for less than this long ago. The
/// reply takes ~300 ms, and CoreBots' `ensureLoad` (like VibeSkua's) calls `Load` every 100 ms
/// until the quest shows, so each quest sent 3-6 identical `getQuests` and the server answered
/// "Please slow down. Last action was too soon!".
const LOAD_REPEAT_GAP: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Registry {
    /// Registered quest IDs, in registration order.
    quests: Vec<i64>,
    /// The reward to pick per quest (-1: none).
    rewards: HashMap<i64, i64>,
    /// When each quest was last turned in and accepted, on the bot's clock (a virtual clock in
    /// tests: a real `Instant` would keep a quest "just accepted" through a whole draft).
    complete_cooldowns: HashMap<i64, ClockTime>,
    accept_cooldowns: HashMap<i64, ClockTime>,
}

#[derive(Default)]
struct QuestShared {
    registry: Mutex<Registry>,
    /// The "Quest Thread" (VibeSkua `_Poll`).
    poller: Worker,
    /// Loads the registered quests to add their items to the drop list.
    loader: Worker,
    /// The `Logout` subscription.
    subscribed: OnceLock<u64>,
    /// When [`load`] last asked for each quest (pruned after [`LOAD_REPEAT_GAP`]).
    recent_loads: Mutex<HashMap<i64, ClockTime>>,
}

/// The registered-quest auto turn-in loop (VibeSkua `RegisterQuests`).
#[derive(Default)]
pub struct QuestRunner {
    shared: Arc<QuestShared>,
}

impl QuestRunner {
    /// VibeSkua `Registered`.
    pub fn registered(&self) -> Vec<i64> {
        self.shared.registry.lock().quests.clone()
    }

    /// `Registered` with VibeSkua `RegisteredRewards`: each quest and its reward (-1: none).
    pub fn registered_rewards(&self) -> Vec<(i64, i64)> {
        let registry = self.shared.registry.lock();
        registry
            .quests
            .iter()
            .map(|id| (*id, registry.rewards.get(id).copied().unwrap_or(-1)))
            .collect()
    }

    /// VibeSkua `RegisterQuests((questId, rewardId)...)`: registers the quests, adds the
    /// rewards (and, once loaded, the non-temporary requirements) to the drop list, starts
    /// the drop loop and the "Quest Thread", which every 2 s accepts the registered quests
    /// and turns in one that can be completed.
    pub fn register(&self, bot: &Arc<Bot>, quests: &[(i64, i64)]) {
        if quests.is_empty() {
            return;
        }
        self.subscribe(bot);
        {
            let mut registry = self.shared.registry.lock();
            for &(id, reward) in quests {
                if !registry.quests.contains(&id) {
                    registry.quests.push(id);
                }
                registry.rewards.insert(id, reward);
                if reward > 0 {
                    bot.drops.add(&[NameOrId::Id(reward)]);
                }
            }
        }
        if !bot.drops.running() {
            bot.drops.start(bot);
        }

        // Load the quests and add their requirements to the drop list in the background.
        self.shared.loader.stop(Duration::ZERO);
        let ids: Vec<i64> = quests.iter().map(|&(id, _)| id).collect();
        let weak = Arc::downgrade(bot);
        self.shared
            .loader
            .start(&bot.control, "Quest Loader", move |cancel| {
                for id in ids {
                    let Some(bot) = weak.upgrade() else { return };
                    let quest = match ensure_load_cancellable(&bot, id, Some(cancel)) {
                        Ok(Some(q)) => q,
                        Ok(None) => continue,
                        Err(_) => return,
                    };
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let items: Vec<NameOrId> = quest
                        .requirements
                        .iter()
                        .chain(&quest.accept_requirements)
                        .filter(|r| !r.temp)
                        .map(|r| NameOrId::Id(r.id))
                        .collect();
                    bot.drops.add(&items);
                }
            });

        let weak = Arc::downgrade(bot);
        let shared = self.shared.clone();
        self.shared
            .poller
            .start(&bot.control, "Quest Thread", move |cancel| {
                quest_loop(&weak, &shared, cancel)
            });
    }

    /// VibeSkua `UnregisterQuests`.
    pub fn unregister(&self, ids: &[i64]) {
        let mut registry = self.shared.registry.lock();
        registry.quests.retain(|q| !ids.contains(q));
        for id in ids {
            registry.rewards.remove(id);
            registry.complete_cooldowns.remove(id);
            registry.accept_cooldowns.remove(id);
        }
    }

    /// VibeSkua `UnregisterAllQuests`: clears the registry and stops the quest thread
    /// (waits up to 2 s). Called when a script ends.
    pub fn unregister_all(&self) {
        *self.shared.registry.lock() = Registry::default();
        self.shared.loader.stop(Duration::ZERO);
        self.shared.poller.stop(Duration::from_secs(2));
    }

    /// VibeSkua unregisters everything on logout. The handler only touches our own state.
    fn subscribe(&self, bot: &Bot) {
        self.shared.subscribed.get_or_init(|| {
            let shared = Arc::downgrade(&self.shared);
            bot.events.subscribe(move |event| {
                if let (BotEvent::Logout, Some(shared)) = (event, shared.upgrade()) {
                    *shared.registry.lock() = Registry::default();
                    shared.loader.cancel();
                    shared.poller.cancel();
                }
            })
        });
    }
}

fn quest_loop(weak: &Weak<Bot>, shared: &QuestShared, cancel: &AtomicBool) {
    let mut last_complete = None;
    loop {
        let Some(bot) = weak.upgrade() else { return };
        let last_complete = last_complete.get_or_insert_with(|| bot.control.now());
        let result = (|| -> BotResult<()> {
            if player::playing(&bot)? {
                let registered = shared.registry.lock().quests.clone();
                if !registered.is_empty() {
                    complete_registered(&bot, shared, &registered, last_complete, cancel)?;
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {}
            // Turu: Stop is meant for the script or Auto Attack/Hunt, but this loop runs as a
            // script thread too, so it sees it. VibeSkua's loop ends only on its own token
            // (`UnregisterAllQuests`, which a script's end and logout call): stopping Auto
            // Attack left the registered quests listed but never turned in again.
            Err(BotError::Stopped) => {
                tracing::debug!("Quest Thread: Stop requested; the quests stay registered");
            }
            Err(e) => tracing::debug!("Quest processing iteration failed; it will retry: {e}"),
        }
        if !rest(&bot, REGISTER_COMPLETE_INTERVAL, cancel) {
            return;
        }
    }
}

/// Sleeps between passes; false once the loop is cancelled. While Stop is in effect `bot.sleep`
/// fails, so this sleeps without it: only `cancel` ends the loop.
fn rest(bot: &Bot, ms: u64, cancel: &AtomicBool) -> bool {
    match nap(bot, ms, cancel) {
        Ok(go_on) => go_on,
        Err(_) => {
            let deadline = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < deadline {
                if cancel.load(Ordering::Acquire) {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            !cancel.load(Ordering::Acquire)
        }
    }
}

/// Waits (`tries` x 100 ms) for `predicate`, ending early when the loop is cancelled.
fn wait_cancellable(
    bot: &Bot,
    tries: i64,
    cancel: &AtomicBool,
    mut predicate: impl FnMut() -> BotResult<bool>,
) -> BotResult<bool> {
    for _ in 0..tries {
        if wait::safe(predicate())? {
            return Ok(true);
        }
        if !nap(bot, wait::WAIT_SLEEP, cancel)? {
            return Ok(false);
        }
    }
    wait::safe(predicate())
}

/// Slim quest fields read by the registered-quest loop (`questStates`).
/// Deserializes from both the 5-field summary JSON and older full-quest JSON on recorded tapes.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
struct QuestSummary {
    #[serde(rename = "QuestID", deserialize_with = "crate::models::lenient_i64")]
    id: i64,
    #[serde(rename = "sName", deserialize_with = "crate::models::lenient_string")]
    name: String,
    status: Value,
    #[serde(rename = "bOnce", deserialize_with = "crate::models::lenient_bool")]
    once: bool,
    #[serde(rename = "sField", deserialize_with = "crate::models::lenient_string")]
    field: String,
}

impl QuestSummary {
    fn completable(&self) -> bool {
        self.status.as_str() == Some("c")
    }
}

impl From<Quest> for QuestSummary {
    fn from(quest: Quest) -> Self {
        Self {
            id: quest.id,
            name: quest.name,
            status: quest.status.map_or(Value::Null, Value::String),
            once: quest.once,
            field: quest.field,
        }
    }
}

/// What a pass of the registered-quest loop read of a quest when it began.
struct QuestState {
    in_progress: bool,
    quest: Option<QuestSummary>,
}

/// turu.swf's `questStates`: whether each quest is in progress and its 5-field `world.questTree`
/// summary, in one call rather than two reads a quest (docs/HOST_SWF_PROPOSAL.md, "After M7").
/// `None` when the answer can't be read: the pass then reads each quest itself.
fn quest_states(bot: &Bot, ids: &[i64]) -> BotResult<Option<HashMap<i64, QuestState>>> {
    let ids_arg = crate::FlashArg::List(ids.iter().map(|&id| id.into()).collect());
    let raw = bot.flash.call("questStates", vec![ids_arg])?;
    let Ok(answer) = serde_json::from_str::<serde_json::Map<String, Value>>(raw.trim()) else {
        return Ok(None);
    };
    let hidden = unacknowledged_quest_ids(bot);
    let mut states = HashMap::new();
    for &id in ids {
        let Some(entry) = answer.get(&id.to_string()) else {
            continue;
        };
        let quest = entry
            .get("quest")
            .filter(|q| q.is_object())
            .and_then(|q| serde_json::from_value::<QuestSummary>(q.clone()).ok())
            .map(|mut q| {
                if q.id == 0 {
                    q.id = id;
                }
                q
            })
            .filter(|q| q.id == id);
        let in_progress =
            entry.get("inProgress").and_then(Value::as_bool) == Some(true) && !hidden.contains(&id);
        states.insert(id, QuestState { in_progress, quest });
    }
    Ok(Some(states))
}

/// VibeSkua `_CompleteQuest`: accepts registered quests that aren't in progress (2 s
/// cooldown each) and turns in the first one that can be completed (3 s cooldown), with
/// `tryQuestComplete` as many times as the game allows. What each quest is at the start of the
/// pass is read in one call ([`quest_states`]); once the pass accepts a quest, which takes
/// seconds, the rest of it reads the game again.
fn complete_registered(
    bot: &Bot,
    shared: &QuestShared,
    registered: &[i64],
    last_complete: &mut ClockTime,
    cancel: &AtomicBool,
) -> BotResult<()> {
    if bot.control.now().since(*last_complete) > Duration::from_secs(60) {
        let mut registry = shared.registry.lock();
        let quests = registry.quests.clone();
        registry
            .complete_cooldowns
            .retain(|k, _| quests.contains(k));
        registry.accept_cooldowns.retain(|k, _| quests.contains(k));
    }
    let delay = bot.opts().action_delay.max(0) as u64;
    let accept_again = |quest: i64| -> BotResult<()> {
        wait::for_action_cooldown(bot, "acceptQuest", 40)?;
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let accepted = accept_cancellable(bot, quest, Some(cancel))?;
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        shared
            .registry
            .lock()
            .accept_cooldowns
            .insert(quest, bot.control.now());
        let in_progress = if accepted {
            wait_cancellable(bot, 20, cancel, || is_in_progress(bot, quest))?
        } else {
            false
        };
        tracing::debug!(
            "Quest Thread: accepted quest {quest} (accept: {accepted}, in progress: {in_progress})"
        );
        nap(bot, delay, cancel)?;
        Ok(())
    };

    let mut states = quest_states(bot, registered)?;
    for &quest in registered {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut state = states.as_mut().and_then(|s| s.remove(&quest));
        let recently_tried = shared
            .registry
            .lock()
            .complete_cooldowns
            .get(&quest)
            .is_some_and(|t| bot.control.now().since(*t) < Duration::from_secs(3));
        if recently_tried {
            continue;
        }
        let in_progress = match &state {
            Some(state) => state.in_progress,
            None => is_in_progress(bot, quest)?,
        };
        if !in_progress {
            let recently_accepted = shared
                .registry
                .lock()
                .accept_cooldowns
                .get(&quest)
                .is_some_and(|t| bot.control.now().since(*t) < Duration::from_secs(2));
            if recently_accepted {
                continue;
            }
            accept_again(quest)?;
            // Accepting took seconds: from here, this pass reads the game again.
            states = None;
            state = None;
        }

        let data = match state {
            Some(state) => state.quest,
            None => get(bot, quest)?.map(QuestSummary::from),
        };
        let Some(data) = data.filter(QuestSummary::completable) else {
            continue;
        };
        let turn_ins = if data.once || !data.field.is_empty() {
            1
        } else {
            let max: Option<Value> = bot
                .flash
                .call_game_function_json("world.maximumQuestTurnIns", vec![quest.into()])?;
            crate::api::packets::num(max.as_ref()).unwrap_or(1)
        };
        let reward = shared
            .registry
            .lock()
            .rewards
            .get(&quest)
            .copied()
            .unwrap_or(-1);
        wait::for_action_cooldown(bot, "tryQuestComplete", 40)?;
        // The items may be gone by now (another turn-in, a bank move).
        if !can_complete(bot, quest)? {
            tracing::debug!(
                "Quest Thread: quest {quest} is no longer completable; not turning it in"
            );
            continue;
        }
        let room = map::room_id(bot)?;
        bot.flash.send_packet(&format!(
            "%xt%zm%tryQuestComplete%{room}%{quest}%{reward}%false%{turn_ins}%wvz%"
        ))?;
        shared
            .registry
            .lock()
            .complete_cooldowns
            .insert(quest, bot.control.now());
        tracing::debug!(
            "Quest Thread: turning in quest {quest} ({}) with reward {reward}, {turn_ins} turn-in(s)",
            data.name.trim()
        );
        let left = wait_cancellable(bot, 20, cancel, || Ok(!is_in_progress(bot, quest)?))?;
        if left {
            tracing::debug!("Quest Thread: quest {quest} turned in");
        } else {
            tracing::debug!("Quest Thread: quest {quest} still in progress 2 s after the turn-in");
        }
        nap(bot, delay, cancel)?;

        // The game re-accepts by itself when AQW Lite's "Reaccept quest" is on.
        if !bot.flash.get_or("litePreference.data.bReaccept", false)? {
            accept_again(quest)?;
        }
        *last_complete = bot.control.now();
        // One turn-in per pass: the game handles one at a time.
        break;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Quest data
// ---------------------------------------------------------------------------------------

/// `world.questTree`: the quests the client has loaded.
pub fn tree(bot: &Bot) -> BotResult<Vec<Quest>> {
    let raw: Option<Value> = bot.flash.get_opt("world.questTree")?;
    Ok(raw.map(Quest::tree_from).unwrap_or_default())
}

/// The loaded quest with this ID (VibeSkua `TryGetQuest`). Turu reads that one quest
/// (`world.questTree.<id>`), not the whole tree: scripts ask in loops, and the tree of a client
/// that loaded many quests is large.
pub fn get(bot: &Bot, id: i64) -> BotResult<Option<Quest>> {
    let raw: Option<Value> = bot.flash.get_opt(&format!("world.questTree.{id}"))?;
    Ok(raw
        .map(|quest| Quest::tree_from(serde_json::json!({ id.to_string(): quest })))
        .and_then(|quests| quests.into_iter().find(|q| q.id == id)))
}

/// VibeSkua `Load(ids)`: `world.showQuests("1,2,3", "q")`, in chunks of 30 (sleeping
/// `actionDelay` between chunks) for 30 or more.
///
/// Turu leaves out the quests it asked for less than [`LOAD_REPEAT_GAP`] ago, whose reply is
/// likely on its way: asking again only draws "too soon" from the server.
pub fn load(bot: &Bot, ids: &[i64]) -> BotResult<()> {
    let ids: Vec<i64> = {
        let mut recent = bot.quests.shared.recent_loads.lock();
        let now = bot.control.now();
        recent.retain(|_, at| now.since(*at) < LOAD_REPEAT_GAP);
        let mut fresh = Vec::with_capacity(ids.len());
        for &id in ids {
            if !recent.contains_key(&id) && !fresh.contains(&id) {
                fresh.push(id);
            }
        }
        for &id in &fresh {
            recent.insert(id, now);
        }
        fresh
    };
    if ids.is_empty() {
        return Ok(());
    }
    let ids = &ids[..];
    // Turu: a `getQuests` sent ~300 ms after another (CoreStory's `preLoad` right after a
    // quest's `ensureLoad`) is dropped ("Please slow down"); keep `ActionDelay` after the last.
    let gap = Duration::from_millis(bot.opts().action_delay.max(0) as u64);
    let last = bot.state.lock().last_get_quests;
    let now = bot.control.now();
    if let Some(wait) = last.and_then(|at| gap.checked_sub(now.since(at)))
        && !wait.is_zero()
    {
        // Rounded up: whole milliseconds cut short would send it up to 1 ms early.
        bot.sleep(wait.as_micros().div_ceil(1000) as u64)?;
    }
    let join = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    if ids.len() < 30 {
        return bot
            .flash
            .call_game_function("world.showQuests", vec![join(ids).into(), "q".into()]);
    }
    let delay = bot.opts().action_delay.max(0) as u64;
    for chunk in ids.chunks(30) {
        bot.flash
            .call_game_function("world.showQuests", vec![join(chunk).into(), "q".into()])?;
        bot.sleep(delay)?;
    }
    Ok(())
}

fn ensure_load_cancellable(
    bot: &Bot,
    id: i64,
    cancel: Option<&AtomicBool>,
) -> BotResult<Option<Quest>> {
    // VibeSkua `Wait.ForTrue(loaded, () => Load(id), 20, 1000)`.
    for i in 0..=20 {
        let found = match get(bot, id) {
            Ok(quest) => quest,
            Err(BotError::Stopped) => return Err(BotError::Stopped),
            Err(_) => None,
        };
        if found.is_some() {
            return Ok(found);
        }
        if i == 20 {
            break;
        }
        wait::swallow(load(bot, &[id]))?;
        match cancel {
            Some(cancel) => {
                if !nap(bot, 1000, cancel)? {
                    return Ok(None);
                }
            }
            None => bot.sleep(1000)?,
        }
    }
    get(bot, id)
}

/// VibeSkua `EnsureLoad(id)`: loads the quest and waits (20 tries of 1 s) until the client
/// has it.
pub fn ensure_load(bot: &Bot, id: i64) -> BotResult<Option<Quest>> {
    ensure_load_cancellable(bot, id, None)
}

// Shared with other modules (wait, kill). Signatures are fixed.

/// Raw `world.isQuestInProgress(id)` as reported by the client (may be optimistically true
/// before the server replies to `acceptQuest`).
pub(crate) fn client_in_progress(bot: &Bot, id: i64) -> BotResult<bool> {
    let raw = bot
        .flash
        .call_game_function_raw("world.isQuestInProgress", vec![id.into()])?;
    Ok(crate::flash::parse_bool(&raw))
}

/// Whether the last `%xt%zm%acceptQuest%` sent for `id` has not yet received a server
/// `cmd: "acceptQuest"` reply.
pub(crate) fn accept_unanswered(bot: &Bot, id: i64) -> bool {
    bot.state.lock().unanswered_accepts.contains_key(&id)
}

/// Whether the server explicitly refused (`bSuccess == 0`) the last accept for `id`.
fn accept_refused(bot: &Bot, id: i64) -> bool {
    bot.state.lock().refused_accepts.contains(&id)
}

/// Whether `id` has an unacknowledged or explicitly refused accept in flight/lingering.
fn accept_pending_or_refused(bot: &Bot, id: i64) -> bool {
    let state = bot.state.lock();
    state.unanswered_accepts.contains_key(&id) || state.refused_accepts.contains(&id)
}

/// Snapshot of quest IDs that are currently awaiting an accept reply or were refused by the
/// server (so active/in-progress reads hide optimistic client-side `status = "p"`).
pub(crate) fn unacknowledged_quest_ids(bot: &Bot) -> HashSet<i64> {
    let state = bot.state.lock();
    state
        .unanswered_accepts
        .keys()
        .chain(&state.refused_accepts)
        .copied()
        .collect()
}

fn accept_reply(bot: &Bot, id: i64) -> AcceptReply {
    bot.state
        .lock()
        .accept_replies
        .get(&id)
        .copied()
        .unwrap_or_default()
}

fn cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Acquire))
}

/// Clears a client-side optimistic accept that the server never acknowledged (or refused),
/// so `world.acceptQuest` will send a fresh packet on the next attempt.
///
/// Keeps `id` in `unanswered_accepts`/`refused_accepts` until `world.abandonQuest` finishes so
/// concurrent readers cannot observe a transient false `is_in_progress == true` window.
fn abandon_unacknowledged(bot: &Bot, id: i64, cancel: Option<&AtomicBool>) -> BotResult<()> {
    bot.state.lock().server_accepted_quests.remove(&id);
    bot.flash
        .call_game_function("world.abandonQuest", vec![id.into()])?;
    let gone = match cancel {
        Some(c) => wait_cancellable(bot, 10, c, || Ok(!client_in_progress(bot, id)?))?,
        None => wait::until(bot, || Ok(!client_in_progress(bot, id)?), 10)?,
    };
    if gone || !client_in_progress(bot, id)? {
        let mut state = bot.state.lock();
        state.unanswered_accepts.remove(&id);
        state.refused_accepts.remove(&id);
    }
    Ok(())
}

/// `world.isQuestInProgress(id)`.
///
/// Turu: returns `false` while an outgoing `acceptQuest` for `id` is still awaiting the server's
/// `cmd: "acceptQuest"` reply or was explicitly refused (`bSuccess: 0`). AQW's client marks
/// `status = "p"` optimistically as soon as `world.acceptQuest` runs, so if the server drops or
/// refuses the packet, reporting `true` would make callers skip retrying and farm forever for
/// quest-gated drops that never drop.
pub fn is_in_progress(bot: &Bot, id: i64) -> BotResult<bool> {
    if accept_pending_or_refused(bot, id) {
        return Ok(false);
    }
    client_in_progress(bot, id)
}

/// The quest's turn-in requirements are met (`status == "c"` in `world.questTree`).
///
/// Turu: returns `false` when the quest's accept has not been acknowledged (or was refused) by
/// the server, even if the client already set `status = "c"` optimistically.
pub fn can_complete(bot: &Bot, id: i64) -> BotResult<bool> {
    if accept_pending_or_refused(bot, id) {
        return Ok(false);
    }
    Ok(get(bot, id)?.is_some_and(|q| q.completable()))
}

// ---------------------------------------------------------------------------------------
// Accept and complete
// ---------------------------------------------------------------------------------------

/// Turu: waits until `ActionDelay` has passed since the last quest packet (`acceptQuest` or
/// `tryQuestComplete`, whoever sent it). The game's own `world.lock` cooldowns let a turn-in go
/// out ~20 ms after the previous one's reply, ~500 ms after that turn-in, and the server drops
/// it ("Please slow down. Last action was too soon!"): CoreBots' `ensureCompleteQuests` (as in
/// Swordhaven's rep farm) lost every quest after the first and waited a retry for each.
fn space_quest_packet(bot: &Bot) -> BotResult<()> {
    let gap = Duration::from_millis(bot.opts().action_delay.max(0) as u64);
    let last = bot.state.lock().last_quest_packet;
    let now = bot.control.now();
    if let Some(wait) = last.and_then(|at| gap.checked_sub(now.since(at)))
        && !wait.is_zero()
    {
        // Rounded up: whole milliseconds cut short would send it up to 1 ms early.
        bot.sleep(wait.as_micros().div_ceil(1000) as u64)?;
    }
    Ok(())
}

/// Handles a quest whose accept was refused (`bSuccess: 0`): abandons any lingering
/// client-side optimistic status, or clears `refused_accepts` when the client (such as
/// `turu_protocol`) already cleared `status` itself.
fn clear_refused_accept(bot: &Bot, id: i64, cancel: Option<&AtomicBool>) -> BotResult<()> {
    if client_in_progress(bot, id)? {
        abandon_unacknowledged(bot, id, cancel)?;
    } else {
        bot.state.lock().refused_accepts.remove(&id);
    }
    Ok(())
}

fn stop_waiting(bot: &Bot, cancel: Option<&AtomicBool>) -> bool {
    cancelled(cancel) || bot.should_exit()
}

/// VibeSkua `Accept(id)`: waits for the `acceptQuest` cooldown, accepts and waits (14
/// tries) until it's in progress.
///
/// Turu: AQW's client (`Game*.swf`, and `turu_protocol`) marks `questTree[id].status = "p"`
/// optimistically before the server replies. If the server drops or refuses the packet, the client
/// can still report it in progress while quest-gated drops never drop. When a packet was sent (or
/// [`crate::FlashHost::async_outgoing_packets`] is true for a quest not already acknowledged by
/// the server), wait up to [`ACCEPT_ACK_WAIT`] for the server's reply; if none arrives or the
/// server refuses (`bSuccess: 0`), abandon any stale client-side quest and return `false` so
/// `ensureAccept` / callers can retry cleanly.
pub fn accept(bot: &Bot, id: i64) -> BotResult<bool> {
    accept_cancellable(bot, id, None)
}

fn accept_cancellable(bot: &Bot, id: i64, cancel: Option<&AtomicBool>) -> BotResult<bool> {
    // An earlier accept (e.g. AQW Lite's `bReaccept` or a prior caller) is still awaiting a
    // server reply. Wait out the rest of its ack window before deciding it was dropped, so we
    // don't abandon a reply that is still on the wire.
    let earlier_sent_at = bot.state.lock().unanswered_accepts.get(&id).map(|s| s.at);
    if let Some(sent_at) = earlier_sent_at {
        let remaining = ACCEPT_ACK_WAIT.saturating_sub(bot.control.now().since(sent_at));
        let tries = remaining.as_millis().div_ceil(u128::from(wait::WAIT_SLEEP)) as i64;
        if tries > 0 {
            wait::until_on(
                bot,
                Topics::QUESTS | Topics::SESSION,
                || Ok(cancelled(cancel) || !player::playing(bot)? || !accept_unanswered(bot, id)),
                tries,
            )?;
        }
        if stop_waiting(bot, cancel) || !player::playing(bot)? {
            return Ok(false);
        }
        if !accept_unanswered(bot, id)
            && !accept_refused(bot, id)
            && accept_reply(bot, id).accepted
            && client_in_progress(bot, id)?
        {
            return Ok(true);
        }
        if accept_unanswered(bot, id) {
            bot.note(format!(
                "Quest {id}: no acceptQuest reply from the server for an earlier accept; \
                 abandoning it before accepting again."
            ));
            abandon_unacknowledged(bot, id, cancel)?;
        }
    }

    if stop_waiting(bot, cancel) {
        return Ok(false);
    }

    // If a previous accept was explicitly refused (`bSuccess: 0`), clear any lingering optimistic
    // client state so `world.acceptQuest` will actually send a fresh packet.
    if accept_refused(bot, id) && player::playing(bot)? {
        clear_refused_accept(bot, id, cancel)?;
    }

    if stop_waiting(bot, cancel) {
        return Ok(false);
    }

    wait::for_action_cooldown(bot, "acceptQuest", 40)?;
    if stop_waiting(bot, cancel) {
        return Ok(false);
    }
    space_quest_packet(bot)?;
    if stop_waiting(bot, cancel) {
        return Ok(false);
    }

    let (already_acked, reply_before) = {
        let state = bot.state.lock();
        (
            state.server_accepted_quests.contains(&id),
            state.accept_replies.get(&id).copied().unwrap_or_default(),
        )
    };
    let started = bot.control.now();

    bot.flash
        .call_game_function("world.acceptQuest", vec![id.into()])?;

    // Wait up to 14 × 50 ms (700 ms, matching `wait::for_quest_accept`), exiting early if the
    // server explicitly replies (including `bSuccess: 0` refusal) or the caller cancels.
    wait::for_true_on(
        bot,
        Topics::QUESTS | Topics::SESSION,
        || {
            Ok(cancelled(cancel)
                || !player::playing(bot)?
                || accept_reply(bot, id).seq != reply_before.seq
                || is_in_progress(bot, id)?)
        },
        None,
        14,
        wait::WAIT_SLEEP / 2,
    )?;

    if stop_waiting(bot, cancel) || !player::playing(bot)? {
        return Ok(false);
    }

    let reply = accept_reply(bot, id);
    if reply.seq != reply_before.seq {
        if !reply.accepted {
            clear_refused_accept(bot, id, cancel)?;
        }
        return Ok(reply.accepted && client_in_progress(bot, id)?);
    }

    // Did we send an accept packet (or queue one on an async-outbox host like `turu_protocol`
    // where `Direction::Sent` arrives after `world.acceptQuest` returns) that hasn't received a
    // server reply yet?
    let expecting_ack =
        accept_unanswered(bot, id) || (bot.flash.async_outgoing_packets() && !already_acked);
    if expecting_ack && client_in_progress(bot, id)? {
        let remaining = ACCEPT_ACK_WAIT.saturating_sub(bot.control.now().since(started));
        let tries = (remaining.as_millis().div_ceil(u128::from(wait::WAIT_SLEEP)) as i64).max(1);
        wait::until_on(
            bot,
            Topics::QUESTS | Topics::SESSION,
            || {
                Ok(cancelled(cancel)
                    || !player::playing(bot)?
                    || (!accept_unanswered(bot, id)
                        && accept_reply(bot, id).seq != reply_before.seq)
                    || !client_in_progress(bot, id)?)
            },
            tries,
        )?;

        if stop_waiting(bot, cancel) || !player::playing(bot)? {
            return Ok(false);
        }

        let reply = accept_reply(bot, id);
        if reply.seq != reply_before.seq {
            if !reply.accepted {
                clear_refused_accept(bot, id, cancel)?;
            }
            return Ok(reply.accepted && client_in_progress(bot, id)?);
        }

        if client_in_progress(bot, id)? {
            bot.note(format!(
                "Quest {id}: no acceptQuest reply from the server while the client shows it in \
                 progress; abandoning it so it can be accepted again."
            ));
            abandon_unacknowledged(bot, id, cancel)?;
            return Ok(false);
        }
    }

    is_in_progress(bot, id)
}

/// CoreBots' `AbandonQuest(id)`: gives up a quest in progress (`world.abandonQuest`), waits (20
/// tries) until it isn't in progress, and stops turning it in automatically. False when it
/// wasn't in progress, or still is.
pub fn abandon(bot: &Bot, id: i64) -> BotResult<bool> {
    bot.quests.unregister(&[id]);
    let tracked = accept_pending_or_refused(bot, id);
    if !tracked && !client_in_progress(bot, id)? {
        return Ok(false);
    }
    bot.state.lock().server_accepted_quests.remove(&id);
    bot.flash
        .call_game_function("world.abandonQuest", vec![id.into()])?;
    let gone = wait::until(bot, || Ok(!client_in_progress(bot, id)?), 20)?;
    if gone {
        let mut state = bot.state.lock();
        state.unanswered_accepts.remove(&id);
        state.refused_accepts.remove(&id);
    }
    Ok(gone)
}

/// VibeSkua `Accept(params ids)`: each one, sleeping `actionDelay` after it.
pub fn accept_many(bot: &Bot, ids: &[i64]) -> BotResult<()> {
    let delay = bot.opts().action_delay.max(0) as u64;
    for &id in ids {
        accept(bot, id)?;
        bot.sleep(delay)?;
    }
    Ok(())
}

/// VibeSkua `EnsureAccept(id)`: up to `questAcceptAndCompleteTries` accepts.
pub fn ensure_accept(bot: &Bot, id: i64) -> BotResult<bool> {
    let (tries, delay) = {
        let o = bot.opts();
        (
            o.quest_accept_and_complete_tries,
            o.action_delay.max(0) as u64,
        )
    };
    for _ in 0..tries {
        accept(bot, id)?;
        if is_in_progress(bot, id)? {
            break;
        }
        bot.sleep(delay)?;
    }
    is_in_progress(bot, id)
}

/// VibeSkua `Complete(id, itemId, special)`: waits for the `tryQuestComplete` cooldown,
/// turns it in and waits (10 tries) until it's no longer in progress.
pub fn complete(bot: &Bot, id: i64, item_id: i64, special: bool) -> BotResult<bool> {
    wait::for_action_cooldown(bot, "tryQuestComplete", 40)?;
    space_quest_packet(bot)?;
    bot.flash.call_game_function(
        "world.tryQuestComplete",
        vec![id.into(), item_id.into(), special.into()],
    )?;
    wait::for_quest_complete(bot, id, 10)?;
    // Turu: the reply often takes longer than those 10 tries (0.5 s); wait for it rather than
    // let `ensureComplete` send the turn-in again (a second packet the server drops, or answers
    // for a quest already turned in).
    if client_in_progress(bot, id)? && turn_in_unanswered(bot, id) {
        wait::until(
            bot,
            || Ok(!turn_in_unanswered(bot, id) && !client_in_progress(bot, id)?),
            10,
        )?;
    }
    Ok(!accept_pending_or_refused(bot, id) && !client_in_progress(bot, id)?)
}

/// VibeSkua `EnsureComplete(id, itemId, special)`: up to `questAcceptAndCompleteTries`.
///
/// Turu: when none of those turn-ins got a reply, the quest is abandoned, accepted again and
/// given one more round. The server drops an accept sent too soon after another quest packet
/// ("Please slow down") while the client still shows the quest in progress; every turn-in is
/// then ignored, and a script looping on `ensureComplete` (CoreNation's `deal`, quest 4777)
/// never got out. VibeSkua has no such recovery.
pub fn ensure_complete(bot: &Bot, id: i64, item_id: i64, special: bool) -> BotResult<bool> {
    if id != 0 {
        // Turu: if an accept (e.g. AQW Lite's `bReaccept`) is still unacknowledged or was refused,
        // resolve/re-accept it first instead of treating `is_in_progress == false` as a completed
        // turn-in.
        if accept_pending_or_refused(bot, id) && !ensure_accept(bot, id)? {
            return Ok(false);
        }
        let (tries, delay) = {
            let o = bot.opts();
            (
                o.quest_accept_and_complete_tries,
                o.action_delay.max(0) as u64,
            )
        };
        for round in 0..2 {
            if round == 1 {
                if !turn_in_unanswered(bot, id) {
                    break;
                }
                if !reaccept(bot, id, tries, delay)? {
                    return Ok(false);
                }
            }
            for _ in 0..tries {
                complete(bot, id, item_id, special)?;
                if !accept_pending_or_refused(bot, id) && !client_in_progress(bot, id)? {
                    return Ok(true);
                }
                bot.sleep(delay)?;
            }
        }
    }
    Ok(!accept_pending_or_refused(bot, id) && !client_in_progress(bot, id)?)
}

/// Whether the quest's last `tryQuestComplete` is still waiting for its `ccqr` (a refused
/// turn-in has its reply, so it doesn't count).
fn turn_in_unanswered(bot: &Bot, id: i64) -> bool {
    bot.state.lock().unanswered_turn_ins.contains_key(&id)
}

/// Turu: abandons the quest, reloads it and accepts it again (the steps of CoreBots' stuck
/// check for registered quests), `ActionDelay * 2` apart so none is dropped as too soon.
/// Returns whether the re-accept succeeded.
fn reaccept(bot: &Bot, id: i64, tries: i32, delay: u64) -> BotResult<bool> {
    bot.note(format!(
        "Quest {id}: no reply to {tries} turn-ins while it shows in progress; abandoning it and \
         accepting it again."
    ));
    bot.sleep(delay * 2)?;
    abandon_unacknowledged(bot, id, None)?;
    bot.sleep(delay * 2)?;
    load(bot, &[id])?;
    bot.sleep(delay * 2)?;
    let accepted = accept(bot, id)?;
    bot.sleep(delay)?;
    Ok(accepted)
}

// ---------------------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------------------

/// VibeSkua `CanCompleteFullCheck`: `canComplete`, or every turn-in and accept requirement
/// is in the temp inventory, inventory, bank or house (nothing is moved).
pub fn can_complete_full_check(bot: &Bot, id: i64) -> BotResult<bool> {
    if can_complete(bot, id)? {
        return Ok(true);
    }
    let Some(quest) = ensure_load(bot, id)? else {
        return Ok(false);
    };
    for item in quest.requirements.iter().chain(&quest.accept_requirements) {
        if !inventory::check(bot, NameOrId::Id(item.id), item.quantity, false)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn game_int(bot: &Bot, path: &str, args: Vec<crate::FlashArg>) -> BotResult<i64> {
    let value: Option<Value> = bot.flash.call_game_function_json(path, args)?;
    Ok(crate::api::packets::num(value.as_ref()).unwrap_or_default())
}

/// VibeSkua `IsDailyComplete`: `world.getAchievement(field, index) > 0`.
pub(crate) fn daily_complete(bot: &Bot, quest: &Quest) -> BotResult<bool> {
    Ok(game_int(
        bot,
        "world.getAchievement",
        vec![quest.field.clone().into(), quest.index.into()],
    )? > 0)
}

/// The quest chain's value at `slot` (`world.getQuestValue`).
pub(crate) fn quest_value(bot: &Bot, slot: i64) -> BotResult<i64> {
    game_int(bot, "world.getQuestValue", vec![slot.into()])
}

/// The quest chain's value at `quest`'s slot (`world.getQuestValue`); `None` without a slot.
pub(crate) fn chain_value(bot: &Bot, quest: &Quest) -> BotResult<Option<i64>> {
    if quest.slot < 0 {
        return Ok(None);
    }
    quest_value(bot, quest.slot).map(Some)
}

/// VibeSkua `IsUnlocked`: the chain value reached `value - 1` (or the quest has no slot).
fn unlocked(bot: &Bot, quest: &Quest) -> BotResult<bool> {
    Ok(chain_value(bot, quest)?.is_none_or(|v| v >= quest.value - 1))
}

/// VibeSkua `HasBeenCompleted`: the chain value reached `value`.
fn completed_before(bot: &Bot, quest: &Quest) -> BotResult<bool> {
    Ok(chain_value(bot, quest)?.is_none_or(|v| v >= quest.value))
}

/// VibeSkua `IsAvailable`: not done today, unlocked, membership, level, class points,
/// faction reputation and accept requirements.
pub fn is_available(bot: &Bot, id: i64) -> BotResult<bool> {
    let Some(quest) = ensure_load(bot, id)? else {
        return Ok(false);
    };
    if daily_complete(bot, &quest)? || !unlocked(bot, &quest)? {
        return Ok(false);
    }
    // Read only for a member quest, as before: scripts ask in loops.
    let member = !quest.upgrade
        || bot
            .flash
            .get_or::<i64>("world.myAvatar.objData.iUpgDays", -1)?
            >= 0;
    if !member {
        return Ok(false);
    }
    let level = bot
        .flash
        .get_or::<i64>("world.myAvatar.dataLeaf.intLevel", 0)?;
    may_accept(bot, &quest, member, level, None)
}

/// The rest of [`is_available`], from what's read already (the control API's `/quests` reads
/// them once for every quest): membership, level, class points, faction reputation and the
/// accept requirements in `inv`. Without `inv`, the inventory is read only when the cheaper
/// checks pass and the quest has accept requirements.
pub(crate) fn may_accept(
    bot: &Bot,
    quest: &Quest,
    member: bool,
    level: i64,
    inv: Option<&[crate::models::ItemBase]>,
) -> BotResult<bool> {
    if quest.upgrade && !member {
        return Ok(false);
    }
    if level < quest.level {
        return Ok(false);
    }
    if quest.required_class_id > 0
        && game_int(
            bot,
            "world.myAvatar.getCPByID",
            vec![quest.required_class_id.into()],
        )? < quest.required_class_points
    {
        return Ok(false);
    }
    if quest.required_faction_id > 1
        && game_int(
            bot,
            "world.myAvatar.getRep",
            vec![quest.required_faction_id.into()],
        )? < quest.required_faction_rep
    {
        return Ok(false);
    }
    if quest.accept_requirements.is_empty() {
        return Ok(true);
    }
    let read;
    let inv = match inv {
        Some(inv) => inv,
        None => {
            read = inventory::items(bot, Container::Inventory)?;
            &read
        }
    };
    Ok(quest
        .accept_requirements
        .iter()
        .all(|r| inventory::contains_in(inv, NameOrId::Name(&r.name), r.quantity)))
}

/// VibeSkua `UpdateQuest(id)`: tells the client (a fake `updateQuest` packet) that the
/// quest's chain value is reached, fixing stale quest locks.
pub fn update_quest(bot: &Bot, id: i64) -> BotResult<bool> {
    let Some(quest) = ensure_load(bot, id)? else {
        return Ok(false);
    };
    update_quest_slot(bot, quest.value, quest.slot)?;
    Ok(true)
}

/// [`update_quest`] off the script thread: the wait for the quest to load ends early (false)
/// once `cancel` is set.
pub fn update_quest_cancellable(bot: &Bot, id: i64, cancel: &AtomicBool) -> BotResult<bool> {
    let Some(quest) = ensure_load_cancellable(bot, id, Some(cancel))? else {
        return Ok(false);
    };
    update_quest_slot(bot, quest.value, quest.slot)?;
    Ok(true)
}

/// VibeSkua `UpdateQuest(value, slot)`: the same fake `updateQuest` packet with a chain value and
/// quest slot of your own.
pub fn update_quest_slot(bot: &Bot, value: i64, slot: i64) -> BotResult<()> {
    let packet = format!(
        "{{\"t\":\"xt\",\"b\":{{\"r\":-1,\"o\":{{\"cmd\":\"updateQuest\",\"iValue\":{value},\"iIndex\":{slot}}}}}}}"
    );
    bot.flash
        .call("sendClientPacket", vec![packet.into(), "json".into()])?;
    Ok(())
}

fn with_quest(bot: &Bot, id: i64, f: impl FnOnce(&Quest) -> BotResult<bool>) -> BotResult<bool> {
    match ensure_load(bot, id)? {
        Some(quest) => f(&quest),
        None => Ok(false),
    }
}

/// Quest IDs from `(...ids)` (an array argument).
fn ids(args: &Args, i: usize) -> Vec<i64> {
    match args.value(i) {
        Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
            .collect(),
        Value::Number(n) => n.as_i64().into_iter().collect(),
        _ => Vec::new(),
    }
}

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    match name {
        "tree" => ok(tree(bot)?),
        "active" => {
            let quests = tree(bot)?;
            let hidden = unacknowledged_quest_ids(bot);
            ok(quests
                .into_iter()
                .filter(|q| q.active() && !hidden.contains(&q.id))
                .collect::<Vec<_>>())
        }
        "registered" => ok(bot.quests.registered()),
        "load" => ok(load(bot, &ids(&args, 0))?),
        "ensureLoad" => ok(ensure_load(bot, args.i64(0)?)?),
        "get" => ok(get(bot, args.i64(0)?)?),
        "accept" => ok(accept(bot, args.i64(0)?)?),
        "acceptMany" => ok(accept_many(bot, &ids(&args, 0))?),
        "abandon" => ok(abandon(bot, args.i64(0)?)?),
        "ensureAccept" => ok(ensure_accept(bot, args.i64(0)?)?),
        "complete" => ok(complete(
            bot,
            args.i64(0)?,
            args.i64_or(1, -1),
            args.bool_or(2, false),
        )?),
        "ensureComplete" => ok(ensure_complete(
            bot,
            args.i64(0)?,
            args.i64_or(1, -1),
            args.bool_or(2, false),
        )?),
        "isInProgress" => ok(is_in_progress(bot, args.i64(0)?)?),
        "canComplete" => ok(can_complete(bot, args.i64(0)?)?),
        "canCompleteFullCheck" => ok(can_complete_full_check(bot, args.i64(0)?)?),
        "isUnlocked" => ok(with_quest(bot, args.i64(0)?, |q| unlocked(bot, q))?),
        "hasBeenCompleted" => ok(with_quest(bot, args.i64(0)?, |q| completed_before(bot, q))?),
        "isDailyComplete" => ok(with_quest(bot, args.i64(0)?, |q| daily_complete(bot, q))?),
        "isAvailable" => ok(is_available(bot, args.i64(0)?)?),
        "updateQuest" => {
            if args.is_missing(1) {
                update_quest(bot, args.i64(0)?)?;
            } else {
                update_quest_slot(bot, args.i64(0)?, args.i64(1)?)?;
            }
            ok(())
        }
        "registerQuests" => {
            let quests: Vec<(i64, i64)> = ids(&args, 0).into_iter().map(|id| (id, -1)).collect();
            bot.quests.register(bot, &quests);
            ok(())
        }
        "unregisterQuests" => {
            bot.quests.unregister(&ids(&args, 0));
            ok(())
        }
        "unregisterAll" => {
            bot.quests.unregister_all();
            ok(())
        }
        _ => Err(BotError::UnknownMethod(format!("quests.{name}"))),
    }
}
