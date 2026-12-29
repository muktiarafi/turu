//! The tools that change the game (docs/AQW_MCP_PROPOSAL.md, M3a): each a route of the control
//! API, or a script API method through `POST /call`, under the agent scope's rules in Turu (the
//! lease, the budget, the method list, no AC purchases). They end within seconds; nothing here
//! loops until something happens (`goto` looks for the player for at most 30 s).

use crate::api::Failure;
use crate::config::BotEntry;
use crate::confirm::Gate;
use crate::server::{
    TuruMcp, answer, answer_rows, bad_request, bounded, didnt, failed, refusal, within,
};
use crate::summary;
use rmcp::handler::server::tool::{InputResponses, RequestState};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResponse, CallToolResult};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use turu_api_types::{
    CallReply, Cbo, DropReport, Drops, EquipFailure, EquipReport, Inventory, ItemMove, ItemRow,
    MapInfo, QuestAct, Quests, RunResult, RunStarted, Shop, ShopRow, Skills, Status,
};

/// The most repeats one tool call makes (map items): each counts against Turu's budget (20
/// changes a minute by default).
const MAX_REPEATS: u32 = 10;

/// The most turn-ins one `quests complete` makes: each after the first is an accept and a
/// turn-in, so 5 are 9 changes of the budget.
const MAX_TURN_INS: u32 = 5;

/// A name or an ID, as the game's items and monsters are given.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum NameOrId {
    Id(i64),
    Name(String),
}

impl NameOrId {
    pub(crate) fn value(&self) -> Value {
        match self {
            Self::Id(id) => json!(id),
            Self::Name(name) => json!(name),
        }
    }

    pub(crate) fn text(&self) -> String {
        match self {
            Self::Id(id) => id.to_string(),
            Self::Name(name) => name.clone(),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MoveArgs {
    /// Which bot: its name in turu-mcp's config, or `<name>/<n>` for a desktop's tab (`tabs`
    /// lists them); the first when left out.
    pub tab: Option<String>,
    /// The map to join (`battleon`, or `battleon-1234` for a room). Left out: jump to `cell` in
    /// the map you're in.
    pub map: Option<String>,
    /// The cell (`Enter` when joining a map).
    pub cell: Option<String>,
    /// The pad (`Spawn` when joining a map, `Left` when jumping).
    pub pad: Option<String>,
    /// Go to your house instead.
    pub house: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LoginArgs {
    /// Which bot: its name in turu-mcp's config, or `<name>/<n>` for a desktop's tab (`tabs`
    /// lists them); the first when left out.
    pub tab: Option<String>,
    /// The server (never Twilly, Artix or Alteon); Turu's Relogin Server when left out.
    pub server: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GotoArgs {
    /// Which bot: its name in turu-mcp's config, or `<name>/<n>` for a desktop's tab (`tabs`
    /// lists them); the first when left out.
    pub tab: Option<String>,
    /// The player to go to, on this server (the game's `/goto`).
    pub player: String,
    /// Seconds to wait for the player to show up in your room (1 to 30, 10 by default): a goto
    /// into another map waits for it to load.
    pub wait: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FollowArgs {
    /// Which bot: its name in turu-mcp's config, or `<name>/<n>` for a desktop's tab (`tabs`
    /// lists them); the first when left out.
    pub tab: Option<String>,
    /// The player to follow, on this server.
    pub player: String,
    /// In their cell, attack the monsters there with the class's skill set.
    pub fight: Option<bool>,
    /// Seconds before Turu stops it (10 to 3600, 600 by default).
    pub timeout: Option<u64>,
}

/// How long `follow` looks for an early end before answering the job.
const FOLLOW_LOOK: u64 = 3;

/// How long `goto` waits for the player to show up, by default and at most.
const GOTO_WAIT: u64 = 10;
const GOTO_WAIT_MAX: u64 = 30;

/// How often `goto` looks for the player while it waits.
const GOTO_POLL: Duration = Duration::from_millis(500);

/// A failure waiting longer won't clear: `goto` answers it at once rather than at the end of
/// its wait.
fn lasting(failure: &Failure) -> bool {
    match failure {
        Failure::NoToken { .. } | Failure::Unreachable { .. } | Failure::Unreadable(_) => true,
        Failure::Refused { error, .. } => matches!(
            error.code.as_str(),
            "not_logged_in" | "unauthorized" | "unknown_tab" | "game_not_running" | "not_allowed"
        ),
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QuestAction {
    /// The quests in progress, with what each still needs.
    Active,
    /// Accept quest `id`.
    Accept,
    /// Turn in quest `id` (`count` times, accepting it again between; `reward`: the item ID to
    /// pick on a choose-a-reward quest).
    Complete,
    /// Give up quest `id`.
    Abandon,
    /// Accept and turn in `id` in the background whenever it's ready, while you do other things.
    Register,
    /// Stop turning in `id` in the background.
    Unregister,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct QuestsArgs {
    pub tab: Option<String>,
    pub action: QuestAction,
    /// The quest ID (all but `active`).
    pub id: Option<i64>,
    /// `complete`: how many times (default 1, at most 5).
    pub count: Option<u32>,
    /// `complete`, `register`: the reward's item ID for a quest that lets you choose.
    pub reward: Option<i64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DropAction {
    /// The drops waiting to be picked up, and the list the drop grabber picks up.
    List,
    /// Pick up `items` (all waiting drops when left out).
    Pickup,
    /// Reject the waiting drops, but those in `keep`.
    Reject,
    /// Add `items` to the drop grabber's list and start it: it picks them up as they drop.
    Whitelist,
    /// Empty the drop grabber's list and stop it.
    Clear,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DropsArgs {
    pub tab: Option<String>,
    pub action: DropAction,
    /// Item names or IDs (`pickup`, `whitelist`).
    pub items: Option<Vec<NameOrId>>,
    /// `reject`: the drops to leave waiting.
    pub keep: Option<Vec<NameOrId>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MapItemArgs {
    pub tab: Option<String>,
    /// The map item's ID (`map_info` with `items` lists them).
    pub id: i64,
    /// How many times to pick it up (default 1, at most 10).
    pub quantity: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EquipArgs {
    pub tab: Option<String>,
    /// The item or class, by name or ID: from the inventory, or from the bank when it's there.
    pub item: NameOrId,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BankAction {
    /// Load the bank (its items show in `inventory` afterwards).
    Load,
    /// Move `item` from the inventory to the bank (classes stay out on servers with inventory
    /// pools).
    Deposit,
    /// Move `item` from the bank to the inventory.
    Withdraw,
    /// Bank the AC-tagged notes, items, resources and quest items nothing uses (never equipped,
    /// enhanced, or picked in CoreBots Options), to free bag space; at most `limit`, and 20.
    DepositAcMisc,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BankArgs {
    pub tab: Option<String>,
    pub action: BankAction,
    /// `deposit`, `withdraw`: the item, by name or ID.
    pub item: Option<NameOrId>,
    /// `deposit_ac_misc`: at most this many (default and most: 20). `load`: the most items to
    /// list (default 100, at most 300; `inventory` with `q` finds one).
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShopAction {
    /// The shop loaded now: its items with price, AC, member, requirements, and whether you own
    /// each.
    View,
    /// Load shop `id` (you must be in its map), then view it.
    Load,
    /// Buy `item` from the loaded shop (`quantity`; `shop_item_id` picks one of two entries with
    /// one name). Items that cost Adventure Coins are refused, unless AC purchases are turned on:
    /// then the user is asked to confirm each.
    Buy,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ShopArgs {
    pub tab: Option<String>,
    pub action: ShopAction,
    /// `load`: the shop ID (`map_info` with `shops` lists the map's: load only the one you need).
    pub id: Option<i64>,
    /// `buy`: the item, by name or ID.
    pub item: Option<NameOrId>,
    /// `buy`: how many (one purchase's worth when left out).
    pub quantity: Option<i64>,
    /// `buy`: the entry's `shopItemId` from `view`.
    pub shop_item_id: Option<i64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillAction {
    /// The classes with skill sets, and their modes (`class` filters by name).
    List,
    /// Start using a class's skills in `mode` (`Base` when left out): the equipped class's when
    /// `class` is left out. They keep going until `stop`.
    Start,
    /// Stop using skills.
    Stop,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SkillsArgs {
    pub tab: Option<String>,
    pub action: SkillAction,
    pub class: Option<String>,
    pub mode: Option<String>,
    /// `start`: equip `class` first when it isn't.
    pub equip: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoostAction {
    /// Which boosts are on now.
    Status,
    /// Use a boost of `kind` from the inventory (withdraw one from the bank first).
    Use,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BoostsArgs {
    pub tab: Option<String>,
    pub action: BoostAction,
    /// `use`: `Gold`, `Experience`, `Reputation` or `Class`.
    pub kind: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SettingsAction {
    /// The bot's game options (Options > Game).
    Game,
    /// Set game options from `values` (until the next script stops). Turu refuses a crowded
    /// relogin server, Relogin Fallback and Auto Relogin Any.
    SetGame,
    /// CoreBots Options: the classes for farming, solo, dodging and bosses, gear, private rooms.
    Cbo,
    /// Set CoreBots Options keys from `values` (`null` or `""` removes one).
    SetCbo,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SettingsArgs {
    pub tab: Option<String>,
    pub action: SettingsAction,
    /// `set_game`, `set_cbo`: `{"name": value, ...}`.
    pub values: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RestArgs {
    pub tab: Option<String>,
    /// Wait until HP and MP are full (a few seconds at most).
    pub full: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TabArgs {
    pub tab: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct HuntArgs {
    pub tab: Option<String>,
    /// The monster's name (`"A|B"` for either, `"*"` for any in the cell).
    pub monster: String,
    /// The map to join first (left out: the map you're in).
    pub map: Option<String>,
    /// Kill in this cell (jumping there first). Left out: hunt the monster through the map's
    /// cells.
    pub cell: Option<String>,
    pub pad: Option<String>,
    /// Hunt until you have `quantity` of this drop (it's picked up as it drops).
    pub item: Option<String>,
    /// With `item`: how many to have (default 1).
    pub quantity: Option<i64>,
    /// With `item`: it goes to the temp inventory (a quest item).
    pub temp: Option<bool>,
    /// Without `item`: how many to kill (default 1).
    pub count: Option<u64>,
    /// Seconds before Turu stops the hunt and reports what it got (default 60, 5 to 1800). A
    /// hunt still going when this call's time is up comes back as a job for `wait_job`.
    pub timeout: Option<u64>,
}

/// CoreAdvanced's enhancement types.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
pub enum EnhancementType {
    Fighter,
    Thief,
    Hybrid,
    Wizard,
    Healer,
    SpellBreaker,
    Lucky,
}

impl EnhancementType {
    fn name(self) -> &'static str {
        match self {
            Self::Fighter => "Fighter",
            Self::Thief => "Thief",
            Self::Hybrid => "Hybrid",
            Self::Wizard => "Wizard",
            Self::Healer => "Healer",
            Self::SpellBreaker => "SpellBreaker",
            Self::Lucky => "Lucky",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EnhanceArgs {
    pub tab: Option<String>,
    /// The item to enhance, as named in the inventory: a class, helm, cape or weapon (armors
    /// aren't enhanced: the class takes the armor enhancement).
    pub item: String,
    /// The enhancement type (`Lucky` suits most farming; a class's wiki page names its best).
    #[serde(rename = "type")]
    pub kind: EnhancementType,
}

/// A hunt's or an enhance's answer: the run it started and how it ended (`result` null when
/// the tool call's time ran out first).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunBody {
    started: RunStarted,
    result: Option<RunResult>,
}

/// A step's outcome when a tool makes several calls (`count`, `quantity`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Repeated {
    asked: u32,
    done: u32,
    /// Why it stopped early, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<String>,
    /// Turu's code for the refusal that stopped it, if one did (`busy`, `rate_limited`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip)]
    refused: Option<Failure>,
}

impl Repeated {
    /// The tool's answer: `what` happened `done` times; a refusal before anything happened is
    /// Turu's (its code kept), a failure before anything happened is `failed`.
    fn answer(self, what: &str) -> CallToolResult {
        if self.done == 0 {
            if let Some(refused) = &self.refused {
                return failed(refused);
            }
            return refusal(format!("{what}: it didn't happen."), Some("failed"));
        }
        let summary = match &self.stopped {
            None => format!("{what} {}.", summary::times(self.done)),
            Some(why) => format!(
                "{what} {} of {}, then stopped: {}.",
                summary::times(self.done),
                self.asked,
                why.trim_end_matches('.')
            ),
        };
        answer(summary, self)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DropsBody {
    waiting: Vec<DropRow>,
    /// The drop grabber's list, by name and by item ID.
    whitelist: Vec<String>,
    whitelist_ids: Vec<i64>,
    grabber_running: bool,
    /// The IDs of `waiting` the server refused last time (the bag was full).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    refused: Vec<i64>,
}

/// A drop, without its description (anyone's text).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DropRow {
    id: i64,
    name: String,
    quantity: i64,
}

/// `item` names `row`: its ID, or its name as the game spells it (any case).
fn is_row(row: &ItemRow, item: &NameOrId) -> bool {
    match item {
        NameOrId::Id(id) => row.id == *id,
        NameOrId::Name(name) => row
            .name
            .trim()
            .eq_ignore_ascii_case(&game_name(name.trim())),
    }
}

/// `drops` with nothing to pick up or reject.
const NO_DROPS: &str = "No drop is waiting.";
/// `drops` `reject` when `keep` names every drop waiting, or none waits.
const KEPT_ALL: &str = "Nothing to reject: no drop waits but those to keep.";

/// `ids` as the API takes several.
fn joined(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// The entry `buyItem` would take: by `shop_item_id` when given, else the first by ID or name
/// (ignoring case), as Turu finds it.
fn shop_entry<'a>(shop: &'a Shop, item: &NameOrId, shop_item_id: i64) -> Option<&'a ShopRow> {
    shop.items.iter().find(|row| {
        let item = match item {
            NameOrId::Id(id) => row.id == *id,
            NameOrId::Name(name) => row
                .name
                .trim()
                .eq_ignore_ascii_case(&game_name(name.trim())),
        };
        item && (shop_item_id <= 0 || row.shop_item_id == shop_item_id)
    })
}

/// The game's spelling of a name (its HTML entities decoded), as Turu's `game_name` makes it.
fn game_name(name: &str) -> String {
    name.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// An entry Turu refuses the agent unless AC purchases are on: AC with a price.
fn is_paid_ac(row: &ShopRow) -> bool {
    row.ac && row.cost > 0
}

fn names(items: &[NameOrId]) -> Value {
    Value::Array(items.iter().map(NameOrId::value).collect())
}

fn listed(items: &[NameOrId]) -> String {
    items
        .iter()
        .map(NameOrId::text)
        .collect::<Vec<_>>()
        .join(", ")
}

fn need<T>(value: Option<T>, what: &str, action: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("{action} needs {what}"))
}

/// Why a quest wasn't accepted, turned in or given up, in Turu's words.
fn said(not: &QuestAct) -> String {
    let why = not.message.as_deref().unwrap_or("the game refused it");
    format!("{}.", why.trim_end_matches('.'))
}

/// An accept that found the quest in progress: what was asked for is so.
fn is_accepted(act: &str, done: &QuestAct) -> bool {
    act == "accept" && done.reason.as_deref() == Some("in_progress")
}

/// How long before the tool call's deadline a run's wait gives up, so the answer still arrives.
const RESULT_MARGIN: Duration = Duration::from_secs(8);

impl TuruMcp {
    /// Starts a run at `path` (`/hunt`, `/enhance`) and waits for its result within the tool
    /// call's time: the answer's summary from `summarize`.
    pub(crate) async fn run_and_wait(
        &self,
        bot: &BotEntry,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        summarize: impl Fn(&RunStarted, Option<&RunResult>) -> String,
    ) -> CallToolResult {
        let begun = Instant::now();
        let started = match self.api.post::<RunStarted>(bot, path, query, body).await {
            Ok(started) => started,
            Err(e) => return failed(&e),
        };
        let id = started.run.id.to_string();
        let mut result = None;
        loop {
            let left = crate::server::TOOL_DEADLINE
                .saturating_sub(begun.elapsed())
                .saturating_sub(RESULT_MARGIN);
            if left.is_zero() {
                break;
            }
            let wait = left.as_secs().clamp(1, 25).to_string();
            let query = [("id", id.clone()), ("wait", wait)];
            match self.api.get::<RunResult>(bot, "/runs/result", &query).await {
                Ok(read) if read.done => {
                    result = Some(read);
                    break;
                }
                Ok(_) => {}
                // The run started: say so, with why its end couldn't be read.
                Err(e) => {
                    let summary = format!(
                        "{} Its end couldn't be read: {}",
                        summarize(&started, None),
                        e.message()
                    );
                    return answer(summary, RunBody { started, result });
                }
            }
        }
        let summary = summarize(&started, result.as_ref());
        answer(summary, RunBody { started, result })
    }

    /// `/equip` of `item`, as the tool answers it, and whether it's on (now or already).
    async fn equip_now(&self, bot: &BotEntry, item: &str) -> (bool, CallToolResult) {
        let query = [("item", item.to_owned())];
        let report = match self
            .api
            .post::<EquipReport>(bot, "/equip", &query, None)
            .await
        {
            Ok(report) => report,
            Err(e) => return (false, failed(&e)),
        };
        let summary = summary::equip(item, &report);
        if report.equipped.is_empty() && report.already_worn.is_empty() {
            (false, refusal(summary, Some("failed")))
        } else {
            (true, answer(summary, report))
        }
    }

    pub(crate) fn bot_for(&self, tab: Option<&str>) -> Result<BotEntry, String> {
        self.config.bot(tab)
    }

    /// One script API method through `POST /call`.
    pub(crate) async fn call(
        &self,
        bot: &BotEntry,
        method: &str,
        args: Vec<Value>,
    ) -> Result<CallReply, Failure> {
        let body = json!({ "method": method, "args": args });
        self.api.post(bot, "/call", &[], Some(&body)).await
    }

    /// [`Self::call`] as a tool's answer: `ok` says what happened, `not` what didn't.
    pub(crate) async fn call_answer(
        &self,
        bot: &BotEntry,
        method: &str,
        args: Vec<Value>,
        ok: String,
        not: String,
    ) -> CallToolResult {
        match self.call(bot, method, args).await {
            Ok(reply) if reply.failed => refusal(not, Some("failed")),
            Ok(reply) => answer(ok, reply),
            Err(e) => failed(&e),
        }
    }

    /// `POST /quests/<act>` for one quest (`accept`, `complete`, `abandon`).
    async fn quest_act(
        &self,
        bot: &BotEntry,
        act: &str,
        id: i64,
        reward: Option<i64>,
    ) -> Result<QuestAct, Failure> {
        let query = [
            ("id", id.to_string()),
            // -1 is the script API's "no choice".
            (
                "reward",
                reward
                    .filter(|r| *r > 0)
                    .map(|r| r.to_string())
                    .unwrap_or_default(),
            ),
        ];
        self.api
            .post(bot, &format!("/quests/{act}"), &query, None)
            .await
    }

    /// Turns quest `id` in `times` times, accepting it again between, until one doesn't happen.
    async fn turn_in(
        &self,
        bot: &BotEntry,
        id: i64,
        reward: Option<i64>,
        times: u32,
    ) -> CallToolResult {
        let mut all = Repeated {
            asked: times,
            done: 0,
            stopped: None,
            code: None,
            refused: None,
        };
        'rounds: for round in 0..times {
            let acts: &[&str] = if round == 0 {
                &["complete"]
            } else {
                &["accept", "complete"]
            };
            for act in acts {
                let reward = reward.filter(|_| *act == "complete");
                match self.quest_act(bot, act, id, reward).await {
                    Ok(done) if done.done || is_accepted(act, &done) => {}
                    // Nothing happened at all: the quest's own answer says why.
                    Ok(not) if all.done == 0 => return didnt(said(&not), not),
                    Ok(not) => {
                        all.stopped = Some(said(&not));
                        break 'rounds;
                    }
                    Err(e) => {
                        all.stopped = Some(e.message());
                        all.code = e.code().map(str::to_owned);
                        all.refused = Some(e);
                        break 'rounds;
                    }
                }
            }
            all.done += 1;
        }
        all.answer(&format!("Turned in quest {id}"))
    }

    /// `POST /drops/...`'s report as the tool's answer: a failure when drops were asked for and
    /// none went. `missing` are those asked for that weren't waiting; `none` is the summary when
    /// there was nothing to do.
    async fn drop_answer(
        &self,
        bot: &BotEntry,
        path: &str,
        ids: Option<&[i64]>,
        missing: Vec<EquipFailure>,
        none: &str,
    ) -> CallToolResult {
        let mut report = DropReport::default();
        // Asked for by name or ID and none of them there: nothing to send.
        if ids.is_none_or(|ids| !ids.is_empty()) {
            let query = [("ids", ids.map(joined).unwrap_or_default())];
            report = match self.api.post(bot, path, &query, None).await {
                Ok(report) => report,
                Err(e) => return failed(&e),
            };
        }
        report.left.extend(missing);
        let summary = summary::drop_report(&report, none);
        if report.picked.is_empty() && report.rejected.is_empty() && !report.left.is_empty() {
            didnt(summary, report)
        } else {
            answer(summary, report)
        }
    }

    async fn login_now(&self, args: LoginArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        // `/login` takes the server as the one to log back in to, even while playing: moving to
        // another is `relogin`'s, which the user confirms.
        match self.api.get::<Status>(bot, "/status", &[]).await {
            Ok(status) if status.place.as_ref().is_some_and(|p| p.playing) => {
                let summary = format!("Already playing: {}", summary::status(&status, None));
                return answer(summary, status);
            }
            Ok(_) => {}
            Err(e) => return failed(&e),
        }
        let mut server = args.server.unwrap_or_default().trim().to_owned();
        if server.is_empty() {
            // Named, so a server that's full or down isn't swapped for another, maybe a crowded one.
            let options = match self.api.get::<Value>(bot, "/game/options", &[]).await {
                Ok(options) => options,
                Err(e) => return failed(&e),
            };
            server = options["reloginServer"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned();
        }
        match self
            .api
            .post::<Status>(bot, "/login", &[("server", server)], None)
            .await
        {
            // `/login` answers `/status`, `playing` saying whether it got into the game.
            Ok(status) if status.place.as_ref().is_some_and(|p| p.playing) => {
                let summary = format!("Logged in: {}", summary::status(&status, None));
                answer(summary, status)
            }
            Ok(status) => didnt(
                "The login didn't reach the game: `logs` may say why.".into(),
                status,
            ),
            Err(e) => failed(&e),
        }
    }

    /// `method` up to `times` times, stopping at the first failure or refusal.
    async fn repeat(
        &self,
        bot: &BotEntry,
        times: u32,
        mut step: impl FnMut(u32) -> Vec<(&'static str, Vec<Value>)>,
    ) -> Repeated {
        let mut done = 0;
        for i in 0..times {
            for (method, args) in step(i) {
                match self.call(bot, method, args).await {
                    Ok(reply) if reply.failed => {
                        return Repeated {
                            asked: times,
                            done,
                            stopped: Some(format!("{method} didn't happen")),
                            code: None,
                            refused: None,
                        };
                    }
                    Ok(_) => {}
                    Err(e) => {
                        return Repeated {
                            asked: times,
                            done,
                            stopped: Some(e.message()),
                            code: e.code().map(str::to_owned),
                            refused: Some(e),
                        };
                    }
                }
            }
            done += 1;
        }
        Repeated {
            asked: times,
            done,
            stopped: None,
            code: None,
            refused: None,
        }
    }

    async fn move_now(&self, args: MoveArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let place = if args.house == Some(true) {
            self.api.post::<Value>(bot, "/map/house", &[], None).await
        } else if let Some(map) = args.map {
            let query = [
                ("map", map),
                ("cell", args.cell.unwrap_or_default()),
                ("pad", args.pad.unwrap_or_default()),
            ];
            self.api.post::<Value>(bot, "/map/join", &query, None).await
        } else if let Some(cell) = args.cell {
            let pad = args.pad.unwrap_or_else(|| "Left".into());
            if let Err(e) = self
                .call(bot, "map.jump", vec![json!(cell), json!(pad)])
                .await
            {
                return failed(&e);
            }
            // A jump answers nothing: where the player is now says whether it happened.
            return match self.call(bot, "player.cell", vec![]).await {
                Ok(now) => {
                    let here = now.value.as_str().unwrap_or_default().to_owned();
                    if here.eq_ignore_ascii_case(&cell) {
                        answer(
                            format!("Jumped to {here} ({pad})."),
                            json!({ "cell": here }),
                        )
                    } else {
                        refusal(
                            format!(
                                "Didn't reach {cell}: still in {here} (is it a cell of this map?)."
                            ),
                            Some("failed"),
                        )
                    }
                }
                Err(e) => failed(&e),
            };
        } else {
            return bad_request("move_to needs map, cell or house".into());
        };
        match place {
            Ok(place) => answer(summary::place(&place), place),
            Err(e) => failed(&e),
        }
    }

    async fn follow_now(&self, args: FollowArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let query = [
            ("player", args.player.clone()),
            (
                "fight",
                if args.fight == Some(true) { "1" } else { "" }.into(),
            ),
            (
                "timeout",
                args.timeout.map(|t| t.to_string()).unwrap_or_default(),
            ),
        ];
        let started = match self
            .api
            .post::<RunStarted>(bot, "/follow", &query, None)
            .await
        {
            Ok(started) => started,
            Err(e) => return failed(&e),
        };
        // A follow that can't go on ends at once (a refused jump): a short look for it.
        let look = [
            ("id", started.run.id.to_string()),
            ("wait", FOLLOW_LOOK.to_string()),
        ];
        let result = match self.api.get::<RunResult>(bot, "/runs/result", &look).await {
            Ok(read) if read.done => Some(read),
            _ => None,
        };
        let summary = summary::follow(args.player.trim(), &started, result.as_ref());
        answer(summary, RunBody { started, result })
    }

    async fn goto_now(&self, args: GotoArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let player = args.player.trim().to_owned();
        if player.is_empty() {
            return bad_request("goto needs player".into());
        }
        let wait = Duration::from_secs(args.wait.unwrap_or(GOTO_WAIT).clamp(1, GOTO_WAIT_MAX));
        if let Err(e) = self
            .api
            .post::<Value>(bot, "/player/goto", &[("name", player.clone())], None)
            .await
        {
            return failed(&e);
        }
        // The route answers as soon as the goto is sent. It worked once the map has loaded and
        // the player is in your cell: in the room isn't enough (a goto into their cell may still
        // be on its way, or refused), nor is a room whose map is still loading.
        let deadline = Instant::now() + wait;
        // Whether a look got an answer, and the error of the last one that didn't.
        let mut answered = false;
        let mut last_error = None;
        loop {
            // Each look gets at least `GOTO_POLL`, the one at the deadline too.
            let left = deadline.saturating_duration_since(Instant::now());
            let look = self.goto_landed(bot, &player);
            match tokio::time::timeout(left.max(GOTO_POLL), look).await {
                Ok(Ok(Some(map))) => return answer(summary::goto(&player, &map), map),
                Ok(Ok(None)) => {
                    answered = true;
                    last_error = None;
                }
                Ok(Err(e)) if lasting(&e) => return failed(&e),
                Ok(Err(e)) => last_error = Some(e),
                Err(_) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            tokio::time::sleep(left.min(GOTO_POLL)).await;
        }
        if let Some(e) = last_error {
            return failed(&e);
        }
        if !answered {
            return refusal(
                format!(
                    "Couldn't tell whether you reached {player}: Turu didn't answer within {} s.",
                    wait.as_secs()
                ),
                Some("failed"),
            );
        }
        let place =
            match tokio::time::timeout(GOTO_POLL * 4, self.api.get::<MapInfo>(bot, "/map", &[]))
                .await
            {
                Ok(Ok(map)) if map.room.is_empty() || map.map == "-1" => {
                    "a map that's still loading".into()
                }
                Ok(Ok(map)) => format!("still in {} ({})", map.room, map.cell),
                Ok(Err(e)) => return failed(&e),
                Err(_) => "Turu didn't say where you are".into(),
            };
        refusal(
            format!(
                "Didn't reach {player} within {} s: {place}. They may be offline, on another \
                 server, in a map you can't enter, or not accepting gotos.",
                wait.as_secs()
            ),
            Some("failed"),
        )
    }

    /// Where `goto` landed, once the map has loaded and `player` is in your cell; `None` until
    /// then.
    async fn goto_landed(&self, bot: &BotEntry, player: &str) -> Result<Option<MapInfo>, Failure> {
        // Your items and art, and the map with its connection screen gone.
        for loaded in ["player.loaded", "map.loaded"] {
            if self.call(bot, loaded, vec![]).await?.value != json!(true) {
                return Ok(None);
            }
        }
        let cell = self.call(bot, "map.cellPlayers", vec![]).await?;
        let here = cell
            .value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|name| name.trim().eq_ignore_ascii_case(player));
        if !here {
            return Ok(None);
        }
        // Read after the cell's players, so it's where they were found. A map between two
        // rooms has no name yet (`-1`) or no cell: not landed.
        let map = self.api.get::<MapInfo>(bot, "/map", &[]).await?;
        if map.map.is_empty() || map.map == "-1" || map.cell.is_empty() {
            return Ok(None);
        }
        Ok(Some(map))
    }

    async fn quests_now(&self, args: QuestsArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        if let QuestAction::Active = args.action {
            return match self.api.get::<Quests>(bot, "/quests", &[]).await {
                Ok(quests) => answer(summary::quests(Some(&quests), None), quests),
                Err(e) => failed(&e),
            };
        }
        let id = match need(args.id, "id", "this action") {
            Ok(id) => id,
            Err(e) => return bad_request(e),
        };
        match args.action {
            QuestAction::Active => unreachable!("answered above"),
            QuestAction::Accept => match self.quest_act(bot, "accept", id, None).await {
                Ok(done) if done.done => answer(format!("Accepted {} ({id}).", done.name), done),
                Ok(done) if is_accepted("accept", &done) => answer(said(&done), done),
                Ok(not) => didnt(said(&not), not),
                Err(e) => failed(&e),
            },
            QuestAction::Complete => {
                let times = args.count.unwrap_or(1).clamp(1, MAX_TURN_INS);
                self.turn_in(bot, id, args.reward, times).await
            }
            QuestAction::Abandon => match self.quest_act(bot, "abandon", id, None).await {
                Ok(done) if done.done => answer(format!("Abandoned {} ({id}).", done.name), done),
                Ok(not) => didnt(said(&not), not),
                Err(e) => failed(&e),
            },
            QuestAction::Register => {
                // `known`: an ID the quest data doesn't have would disconnect the character.
                let query = [
                    ("id", id.to_string()),
                    ("reward", args.reward.unwrap_or(-1).to_string()),
                    ("known", "1".to_owned()),
                ];
                match self
                    .api
                    .post::<Value>(bot, "/quest/register", &query, None)
                    .await
                {
                    Ok(body) => answer(
                        format!("Quest {id} is turned in whenever it's ready."),
                        body,
                    ),
                    Err(e) => failed(&e),
                }
            }
            QuestAction::Unregister => {
                self.call_answer(
                    bot,
                    "quests.unregisterQuests",
                    vec![json!([id])],
                    format!("Quest {id} is no longer turned in in the background."),
                    String::new(),
                )
                .await
            }
        }
    }

    async fn drops_now(&self, args: DropsArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let items = args.items.unwrap_or_default();
        match args.action {
            DropAction::List => {
                let drops = match self.api.get::<Drops>(bot, "/drops", &[]).await {
                    Ok(drops) => drops,
                    Err(e) => return failed(&e),
                };
                let waiting: Vec<DropRow> = drops
                    .items
                    .into_iter()
                    .map(|d| DropRow {
                        id: d.id,
                        name: d.name.trim().to_owned(),
                        quantity: d.quantity,
                    })
                    .collect();
                let body = DropsBody {
                    waiting,
                    whitelist: drops.names,
                    whitelist_ids: drops.ids,
                    grabber_running: drops.running,
                    refused: drops.refused,
                };
                let summary = summary::drops(
                    body.waiting.len(),
                    &body.whitelist,
                    body.whitelist_ids.len(),
                    body.grabber_running,
                );
                answer(summary, body)
            }
            DropAction::Pickup if items.is_empty() => {
                self.drop_answer(bot, "/drops/pickup-all", None, vec![], NO_DROPS)
                    .await
            }
            DropAction::Pickup => {
                let waiting = match self.api.get::<Drops>(bot, "/drops", &[]).await {
                    Ok(drops) => drops.items,
                    Err(e) => return failed(&e),
                };
                let ids: Vec<i64> = waiting
                    .iter()
                    .filter(|row| items.iter().any(|item| is_row(row, item)))
                    .map(|row| row.id)
                    .collect();
                let missing = items
                    .iter()
                    .filter(|item| !waiting.iter().any(|row| is_row(row, item)))
                    .map(|item| EquipFailure {
                        item: item.text(),
                        reason: "isn't among the drops waiting".into(),
                    })
                    .collect();
                self.drop_answer(bot, "/drops/pickup", Some(&ids), missing, NO_DROPS)
                    .await
            }
            DropAction::Reject => {
                let keep = args.keep.unwrap_or_default();
                if keep.is_empty() {
                    return self
                        .drop_answer(bot, "/drops/reject-all", None, vec![], NO_DROPS)
                        .await;
                }
                let waiting = match self.api.get::<Drops>(bot, "/drops", &[]).await {
                    Ok(drops) => drops.items,
                    Err(e) => return failed(&e),
                };
                // By ID, so what falls meanwhile is left too.
                let ids: Vec<i64> = waiting
                    .iter()
                    .filter(|row| !keep.iter().any(|item| is_row(row, item)))
                    .map(|row| row.id)
                    .collect();
                self.drop_answer(bot, "/drops/reject-all", Some(&ids), vec![], KEPT_ALL)
                    .await
            }
            DropAction::Whitelist => {
                if items.is_empty() {
                    return bad_request("whitelist needs items".into());
                }
                if let Err(e) = self.call(bot, "drops.add", vec![names(&items)]).await {
                    return failed(&e);
                }
                self.call_answer(
                    bot,
                    "drops.start",
                    vec![],
                    format!("The drop grabber picks up {} as they drop.", listed(&items)),
                    String::new(),
                )
                .await
            }
            DropAction::Clear => {
                if let Err(e) = self.call(bot, "drops.clear", vec![]).await {
                    return failed(&e);
                }
                self.call_answer(
                    bot,
                    "drops.stop",
                    vec![],
                    "The drop grabber's list is empty and it's stopped.".into(),
                    String::new(),
                )
                .await
            }
        }
    }

    async fn map_item_now(&self, args: MapItemArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let times = args.quantity.unwrap_or(1).clamp(1, MAX_REPEATS);
        let id = args.id;
        let done = self
            .repeat(bot, times, |_| vec![("map.getMapItem", vec![json!(id)])])
            .await;
        done.answer(&format!("Picked up map item {id}"))
    }

    async fn bank_now(&self, args: BankArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        match args.action {
            BankAction::Load => {
                if let Err(e) = self.api.post::<Value>(bot, "/bank/load", &[], None).await {
                    return failed(&e);
                }
                let query = [("container", "bank".to_owned())];
                match self.api.get::<Inventory>(bot, "/inventory", &query).await {
                    Ok(mut inv) => {
                        crate::trim::cut(&mut inv, args.limit);
                        answer_rows(
                            format!("Bank loaded: {}", summary::inventory(&inv, false)),
                            &inv,
                            &crate::trim::INVENTORY,
                        )
                    }
                    Err(e) => failed(&e),
                }
            }
            BankAction::Deposit | BankAction::Withdraw => {
                let item = match need(args.item, "item", "deposit and withdraw") {
                    Ok(item) => item,
                    Err(e) => return bad_request(e),
                };
                let (path, place) = if matches!(args.action, BankAction::Deposit) {
                    ("/inventory/to-bank", "bank")
                } else {
                    ("/bank/to-inventory", "inventory")
                };
                let query = [("item", item.text())];
                match self.api.post::<ItemMove>(bot, path, &query, None).await {
                    Ok(done) if done.moved => {
                        answer(format!("{} is in the {place}.", done.item), done)
                    }
                    Ok(not) => {
                        let why = not.message.as_deref().unwrap_or("the game refused it");
                        didnt(format!("{} wasn't moved: {why}.", not.item), not)
                    }
                    Err(e) => failed(&e),
                }
            }
            BankAction::DepositAcMisc => {
                let limit = args.limit.unwrap_or(0);
                match self
                    .call(bot, "bank.depositACMisc", vec![json!(limit)])
                    .await
                {
                    Ok(reply) => {
                        let banked: Vec<String> =
                            serde_json::from_value(reply.value.clone()).unwrap_or_default();
                        answer(
                            format!(
                                "Banked {}.",
                                summary::count(banked.len(), "AC item", "AC items")
                            ),
                            reply,
                        )
                    }
                    Err(e) => failed(&e),
                }
            }
        }
    }

    /// Before `buy`: the loaded shop and the entry Turu would buy (matched as Turu matches it:
    /// the name, and the `shop_item_id` when given). Refused when the shop can't be read or has no
    /// such entry, so nothing is bought that wasn't looked at here; an entry that costs Adventure
    /// Coins is refused unless AC purchases are on.
    async fn buy_entry(&self, args: &ShopArgs) -> Result<(Shop, ShopRow), Box<CallToolResult>> {
        let bot = self
            .bot_for(args.tab.as_deref())
            .map_err(|e| Box::new(bad_request(e)))?;
        let item = need(args.item.as_ref(), "item", "buy").map_err(|e| Box::new(bad_request(e)))?;
        if let Some(quantity) = args.quantity
            && quantity != -1
            && quantity < 1
        {
            return Err(Box::new(bad_request(
                "quantity is 1 or more (-1 or left out: one purchase)".into(),
            )));
        }
        let shop = self
            .api
            .get::<Shop>(&bot, "/shop", &[])
            .await
            .map_err(|e| Box::new(failed(&e)))?;
        let Some(row) = shop_entry(&shop, item, args.shop_item_id.unwrap_or(0)).cloned() else {
            return Err(Box::new(refusal(
                format!(
                    "{} isn't in the loaded shop{}: see shop view.",
                    item.text(),
                    args.shop_item_id
                        .map(|id| format!(" as entry {id}"))
                        .unwrap_or_default()
                ),
                Some("failed"),
            )));
        };
        if is_paid_ac(&row) && !self.config.allow.ac_buy {
            return Err(Box::new(refusal(
                format!(
                    "{} costs {} AC: buying with Adventure Coins is off (turu-mcp's allow.acBuy, \
                     and Turu's agent.json allowAcBuy).",
                    row.name.trim(),
                    row.cost
                ),
                Some("not_allowed"),
            )));
        }
        Ok((shop, row))
    }

    async fn shop_now(&self, args: ShopArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        match args.action {
            ShopAction::View => {}
            ShopAction::Load => {
                let id = match need(args.id, "id", "load") {
                    Ok(id) => id,
                    Err(e) => return bad_request(e),
                };
                match self.call(bot, "shops.load", vec![json!(id)]).await {
                    Ok(reply) if reply.failed => {
                        return refusal(
                            format!("Shop {id} didn't load (is it in this map?)."),
                            Some("failed"),
                        );
                    }
                    Ok(_) => {}
                    Err(e) => return failed(&e),
                }
            }
            ShopAction::Buy => {
                let item = match need(args.item, "item", "buy") {
                    Ok(item) => item,
                    Err(e) => return bad_request(e),
                };
                let call_args = vec![
                    item.value(),
                    json!(args.quantity.unwrap_or(-1)),
                    json!(args.shop_item_id.unwrap_or(0)),
                ];
                return self
                    .call_answer(
                        bot,
                        "shops.buyItem",
                        call_args,
                        format!("Bought {}.", item.text()),
                        format!(
                            "{} wasn't bought (not in the loaded shop, a requirement, gold or \
                             bag space: see shop view).",
                            item.text()
                        ),
                    )
                    .await;
            }
        }
        match self.api.get::<Shop>(bot, "/shop", &[]).await {
            Ok(shop) => answer_rows(summary::shop(&shop), &shop, &["/items"]),
            Err(e) => failed(&e),
        }
    }

    async fn skills_now(&self, args: SkillsArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        match args.action {
            SkillAction::List => {
                let query = [("class", args.class.unwrap_or_default())];
                match self.api.get::<Skills>(bot, "/skills", &query).await {
                    Ok(skills) => answer(summary::skills(&skills), skills),
                    Err(e) => failed(&e),
                }
            }
            SkillAction::Start => {
                let mode = args.mode.unwrap_or_else(|| "Base".into());
                let class = args.class.filter(|c| !c.trim().is_empty());
                let which = class.clone().unwrap_or_else(|| "the equipped class".into());
                // Equipping through `/equip`: out of combat, from the bank, and it says if it
                // failed (the skills' own equip doesn't).
                if args.equip == Some(true)
                    && let Some(class) = &class
                    && let (false, refused) = self.equip_now(bot, class).await
                {
                    return refused;
                }
                let call_args = vec![
                    class.map_or(Value::Null, Value::String),
                    json!(false),
                    json!(mode),
                ];
                self.call_answer(
                    bot,
                    "skills.startAdvanced",
                    call_args,
                    format!("Using {which}'s {mode} skills until stopped."),
                    String::new(),
                )
                .await
            }
            SkillAction::Stop => {
                self.call_answer(
                    bot,
                    "skills.stop",
                    vec![],
                    "Stopped using skills.".into(),
                    String::new(),
                )
                .await
            }
        }
    }

    async fn boosts_now(&self, args: BoostsArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        match args.action {
            BoostAction::Status => {
                match self
                    .api
                    .get::<turu_api_types::Character>(bot, "/character", &[])
                    .await
                {
                    Ok(character) => {
                        let on = character.boosts.clone();
                        answer(summary::boosts(&on), json!({ "boosts": on }))
                    }
                    Err(e) => failed(&e),
                }
            }
            BoostAction::Use => {
                let kind = match need(args.kind, "kind", "use") {
                    Ok(kind) => kind,
                    Err(e) => return bad_request(e),
                };
                let id = match self
                    .call(bot, "boosts.getBoostId", vec![json!(kind), json!(false)])
                    .await
                {
                    Ok(reply) => reply.value.as_i64().unwrap_or_default(),
                    Err(e) => return failed(&e),
                };
                if id <= 0 {
                    return refusal(
                        format!(
                            "No {kind} boost in the inventory (look in the bank with inventory, \
                             and withdraw one first)."
                        ),
                        Some("failed"),
                    );
                }
                self.call_answer(
                    bot,
                    "boosts.useBoost",
                    vec![json!(id)],
                    format!("Used a {kind} boost (item {id})."),
                    String::new(),
                )
                .await
            }
        }
    }

    async fn settings_now(&self, args: SettingsArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let values = args.values.map(Value::Object);
        match args.action {
            SettingsAction::Game => match self.api.get::<Value>(bot, "/game/options", &[]).await {
                Ok(options) => answer("The bot's game options.".into(), options),
                Err(e) => failed(&e),
            },
            SettingsAction::SetGame => {
                let values = match need(values, "values", "set_game") {
                    Ok(values) => values,
                    Err(e) => return bad_request(e),
                };
                match self
                    .api
                    .post::<Value>(bot, "/game/options", &[], Some(&values))
                    .await
                {
                    Ok(options) => answer("Game options set.".into(), options),
                    Err(e) => failed(&e),
                }
            }
            SettingsAction::Cbo => match self.api.get::<Cbo>(bot, "/cbo", &[]).await {
                Ok(cbo) => answer(summary::cbo(&cbo), cbo),
                Err(e) => failed(&e),
            },
            SettingsAction::SetCbo => {
                let values = match need(values, "values", "set_cbo") {
                    Ok(values) => values,
                    Err(e) => return bad_request(e),
                };
                match self.api.post::<Cbo>(bot, "/cbo", &[], Some(&values)).await {
                    Ok(cbo) => answer(format!("Set. {}", summary::cbo(&cbo)), cbo),
                    Err(e) => failed(&e),
                }
            }
        }
    }
}

#[tool_router(router = act_router, vis = "pub(crate)")]
impl TuruMcp {
    /// Go somewhere: join `map` (at `cell` and `pad`), jump to `cell` in the map you're in, or
    /// go to your `house`. Joins are spaced a few seconds apart by Turu.
    #[tool(annotations(destructive_hint = false))]
    async fn move_to(
        &self,
        Parameters(args): Parameters<MoveArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.move_now(args)).await
    }

    /// Log the character in when it's logged out, with the login Turu has (it never shows the
    /// password), on `server` or Turu's Relogin Server. Does nothing when it's playing already;
    /// `status` says whether it is.
    #[tool(annotations(destructive_hint = false, idempotent_hint = true))]
    async fn login(
        &self,
        Parameters(args): Parameters<LoginArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.login_now(args)).await
    }

    /// Go to another player on this server (the game's `/goto`), into their map and cell, then
    /// wait until the map has loaded and they're in your cell. Spaced as a join by Turu.
    #[tool(annotations(destructive_hint = false))]
    async fn goto(
        &self,
        Parameters(args): Parameters<GotoArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.goto_now(args)).await
    }

    /// Follow another player on this server as a job: a jump to their cell when they change
    /// cell, a goto when they leave the room, and with `fight` an attack on the monsters in their
    /// cell. Ends at `timeout`, at `stop`, or when the player is lost (4 gotos that didn't find
    /// them). It's a run: while it follows, other changes (`equip`, ...) answer `busy`; `stop`
    /// first, then follow again.
    #[tool(name = "follow", annotations(destructive_hint = false))]
    async fn follow_player(
        &self,
        Parameters(args): Parameters<FollowArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.follow_now(args)).await
    }

    /// Quests by hand: `active` (in progress, with what each needs), `accept`, `complete`
    /// (`count` times, `reward` for a choose-a-reward quest), `abandon`, `register` (turned in in
    /// the background whenever ready) and `unregister`. Read a quest's requirements with `quest`
    /// first.
    #[tool]
    async fn quests(
        &self,
        Parameters(args): Parameters<QuestsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.quests_now(args)).await
    }

    /// Drops: `list` (waiting, and the drop grabber's list), `pickup` (`items`, else all),
    /// `reject` (all but `keep`), `whitelist` (the grabber picks `items` up as they drop) and
    /// `clear`.
    #[tool]
    async fn drops(
        &self,
        Parameters(args): Parameters<DropsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.drops_now(args)).await
    }

    /// Pick up a map item (`map_info` with `items` lists the map's): what some quests need.
    #[tool(annotations(destructive_hint = false))]
    async fn get_map_item(
        &self,
        Parameters(args): Parameters<MapItemArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.map_item_now(args)).await
    }

    /// Put on an item or a class, by name or ID, from the bank if it's there; leaves combat
    /// first.
    #[tool(annotations(destructive_hint = false, idempotent_hint = true))]
    async fn equip(
        &self,
        Parameters(args): Parameters<EquipArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, async {
            let bot = match self.bot_for(args.tab.as_deref()) {
                Ok(bot) => bot,
                Err(e) => return bad_request(e),
            };
            let bot = &bot;
            self.equip_now(bot, &args.item.text()).await.1
        })
        .await
    }

    /// The bank: `load` it, `deposit` or `withdraw` an `item`, or `deposit_ac_misc` (bank the
    /// unused AC notes, items, resources and quest items to free bag space).
    #[tool(annotations(destructive_hint = false))]
    async fn bank(
        &self,
        Parameters(args): Parameters<BankArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.bank_now(args)).await
    }

    /// Shops: `view` the loaded shop, `load` shop `id` (in its map), `buy` an `item` from it. A
    /// field an item doesn't show (`ac`, `member`, `owned`, ...) is false or empty. Never guess a
    /// shop's `id`: the server disconnects a character that asks for one that doesn't exist.
    /// Items that cost Adventure Coins are refused, unless AC purchases are turned on: then the
    /// user is asked to confirm each.
    #[tool]
    async fn shop(
        &self,
        Parameters(mut args): Parameters<ShopArgs>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if !matches!(args.action, ShopAction::Buy) {
            if state.is_some() {
                return Ok(refusal(
                    "Only an AC purchase is confirmed: call shop again without the answer.".into(),
                    Some("not_confirmed"),
                )
                .into());
            }
            return Ok(bounded(&ctx, self.shop_now(args)).await.into());
        }
        let found = match within(&ctx, self.buy_entry(&args)).await {
            Ok(Ok(found)) => found,
            Ok(Err(refused)) => return Ok((*refused).into()),
            Err(ended) => return Ok((*ended).into()),
        };
        let (shop, row) = found;
        // Exactly the entry looked at, by its ID.
        args.shop_item_id = Some(row.shop_item_id);
        // A retry carries an answer about an AC purchase: if the entry isn't one now, the shop
        // changed under the question, and whatever was answered wasn't about this.
        if state.is_some() && !is_paid_ac(&row) {
            return Ok(refusal(
                "The shop changed while the user was asked: nothing was bought; ask again.".into(),
                Some("not_confirmed"),
            )
            .into());
        }
        if is_paid_ac(&row) {
            let bot = self
                .bot_for(args.tab.as_deref())
                .map(|b| b.name.clone())
                .unwrap_or_default();
            let purchases = match args.quantity {
                Some(q) if q >= 1 => format!("{q} of"),
                _ => "one purchase of".into(),
            };
            let message = format!(
                "Let the AI agent spend Adventure Coins on bot {bot}: buy {purchases} \"{}\" (item \
                 {}, entry {}) from {} (shop {}), at {} AC per purchase of {}?",
                row.name.trim(),
                row.id,
                row.shop_item_id,
                shop.name.trim(),
                shop.id,
                row.cost,
                row.quantity.max(1)
            );
            // The entry as shown: a shop that changed by the retry asks again.
            let call = crate::confirm::call_of(
                "shop",
                &json!({ "args": &args, "shop": shop.id, "row": &row }),
            );
            let retry = crate::confirm::Retry { state, responses };
            if let Gate::Answer(answer) = crate::confirm::ask(&ctx, &call, &message, retry).await {
                return Ok(*answer);
            }
            // The user may have taken a while: the shop must still hold what they said yes to.
            match within(&ctx, self.buy_entry(&args)).await {
                Ok(Ok((now_shop, now_row))) if now_shop.id == shop.id && now_row == row => {}
                Ok(Ok(_)) => {
                    return Ok(refusal(
                        "The shop changed while the user was asked: nothing was bought; ask \
                         again."
                            .into(),
                        Some("not_confirmed"),
                    )
                    .into());
                }
                Ok(Err(refused)) => return Ok((*refused).into()),
                Err(ended) => return Ok((*ended).into()),
            }
        }
        Ok(bounded(&ctx, self.shop_now(args)).await.into())
    }

    /// Skills: `list` the classes with skill sets and their modes, `start` a class's skills in a
    /// mode (they keep going until `stop`), `stop`.
    #[tool(annotations(destructive_hint = false))]
    async fn skills(
        &self,
        Parameters(args): Parameters<SkillsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.skills_now(args)).await
    }

    /// Boosts: `status` (which are on), `use` one of a `kind` (Gold, Experience, Reputation,
    /// Class) from the inventory.
    #[tool]
    async fn boosts(
        &self,
        Parameters(args): Parameters<BoostsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.boosts_now(args)).await
    }

    /// Settings: the bot's `game` options and `set_game`, CoreBots Options (`cbo`: the classes
    /// scripts farm, solo, dodge and fight bosses with, gear, private rooms) and `set_cbo`.
    #[tool]
    async fn settings(
        &self,
        Parameters(args): Parameters<SettingsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.settings_now(args)).await
    }

    /// Rest to regain HP and MP (out of combat).
    #[tool(annotations(destructive_hint = false))]
    async fn rest(
        &self,
        Parameters(args): Parameters<RestArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, async {
            let bot = match self.bot_for(args.tab.as_deref()) {
                Ok(bot) => bot,
                Err(e) => return bad_request(e),
            };
            let bot = &bot;
            self.call_answer(
                bot,
                "player.rest",
                vec![json!(args.full == Some(true))],
                "Resting.".into(),
                String::new(),
            )
            .await
        })
        .await
    }

    /// Kill a monster a number of times, or until you have enough of a drop: joins `map` and
    /// jumps to `cell` first when given, starts the class's skill set, picks the item up, and
    /// cleans up after (skills and drops stopped). Turu stops it at `timeout` and reports what it
    /// got; it waits here for the end. Refused while anything else runs.
    #[tool(annotations(destructive_hint = false))]
    async fn hunt(
        &self,
        Parameters(args): Parameters<HuntArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, async {
            let bot = match self.bot_for(args.tab.as_deref()) {
                Ok(bot) => bot,
                Err(e) => return bad_request(e),
            };
            let bot = &bot;
            let text = |v: &Option<String>| v.clone().unwrap_or_default();
            let number = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_default();
            let query = [
                ("monster", args.monster.clone()),
                ("map", text(&args.map)),
                ("cell", text(&args.cell)),
                ("pad", text(&args.pad)),
                ("item", text(&args.item)),
                (
                    "quantity",
                    args.quantity.map(|n| n.to_string()).unwrap_or_default(),
                ),
                (
                    "temp",
                    if args.temp == Some(true) { "1" } else { "" }.into(),
                ),
                ("count", number(args.count)),
                ("timeout", number(args.timeout)),
            ];
            self.run_and_wait(bot, "/hunt", &query, None, summary::hunt)
                .await
        })
        .await
    }

    /// Enhance one inventory item with a gold enhancement of `type`, as CoreBots does (the
    /// standard enhancement shops for your level), even when CoreBots Options turn auto-enhance
    /// off. Waits for it and says what the item has afterwards. Needs the scripts downloaded.
    #[tool]
    async fn enhance(
        &self,
        Parameters(args): Parameters<EnhanceArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, async {
            let bot = match self.bot_for(args.tab.as_deref()) {
                Ok(bot) => bot,
                Err(e) => return bad_request(e),
            };
            let bot = &bot;
            let query = [
                ("item", args.item.clone()),
                ("type", args.kind.name().to_owned()),
            ];
            self.run_and_wait(bot, "/enhance", &query, None, summary::enhance)
                .await
        })
        .await
    }

    /// Leave combat (stops attacking and steps out).
    #[tool(annotations(destructive_hint = false, idempotent_hint = true))]
    async fn exit_combat(
        &self,
        Parameters(args): Parameters<TabArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, async {
            let bot = match self.bot_for(args.tab.as_deref()) {
                Ok(bot) => bot,
                Err(e) => return bad_request(e),
            };
            let bot = &bot;
            self.call_answer(
                bot,
                "combat.exit",
                vec![],
                "Out of combat.".into(),
                String::new(),
            )
            .await
        })
        .await
    }

    /// Stop what you (the agent) started: your script, snippet or Auto, the skills, the drop
    /// grabber and registered quests. Never the user's own run: Turu refuses that (`not_yours`).
    #[tool(annotations(destructive_hint = false, idempotent_hint = true))]
    async fn stop(
        &self,
        Parameters(args): Parameters<TabArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, async {
            let bot = match self.bot_for(args.tab.as_deref()) {
                Ok(bot) => bot,
                Err(e) => return bad_request(e),
            };
            let bot = &bot;
            let query = [("wait", "8".to_owned())];
            match self.api.post::<Value>(bot, "/stop", &query, None).await {
                Ok(body) => answer(summary::stopped(&body), body),
                Err(e) => failed(&e),
            }
        })
        .await
    }
}
