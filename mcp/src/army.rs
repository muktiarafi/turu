//! Several bots (docs/AQW_MCP_PROPOSAL.md, M7): `tabs` lists what each configured Turu holds
//! (a desktop's tabs are reached as `<name>/<n>`), and the gated `army` tool sends one action to
//! several bots at once, for the bosses that need a party: `status`, `move_to` (one map and
//! room), `run_script` (one script with the same options), `stop`.
//!
//! Each bot gets the requests a single tool would send it, under that bot's own agent scope (its
//! lease, budget and `agent.json`). The army adds no power in the engine, only several bots in
//! one call, so its gate is this server's alone: `allow.army`, and the user's yes to a move or a
//! start, which names every bot. It never reaches the script API's `bot.army` (the army scripts'
//! sync log and accounts list) nor launches accounts: that needs their passwords.

use crate::api::{Api, Failure};
use crate::config::{BotEntry, is_tab_id};
use crate::confirm::{self, Gate};
use crate::gated::{fenced, invalid, plain, source};
use crate::server::{TOOL_DEADLINE, TuruMcp, answer, answer_failed, bounded, refusal};
use crate::summary;
use rmcp::handler::server::tool::{InputResponses, RequestState};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResponse, CallToolResult};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::time::Duration;
use turu_api_types::{ScriptStarted, Status, Stopped, TabRow, Tabs};

/// The most bots one `army` call reaches (AQW's parties are 4; a few more for spares).
pub const MAX_ARMY: usize = 8;
/// How long `tabs` waits for each Turu.
const TABS_WAIT: Duration = Duration::from_secs(10);
/// How long the army's bots have, so the answer (what each did) still arrives within the call.
const ARMY_WAIT: Duration = TOOL_DEADLINE.saturating_sub(Duration::from_secs(10));

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TabsArgs {}

/// One configured Turu and its tabs.
#[derive(Debug, Serialize)]
pub struct BotTabs {
    /// The config's name.
    pub bot: String,
    /// What a tool's `tab` takes for each: `<name>/<id>`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<TabAt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TabAt {
    pub tab: String,
    pub label: String,
    pub default: bool,
}

#[derive(Debug, Serialize)]
struct TabsBody {
    bots: Vec<BotTabs>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArmyAction {
    /// Each bot's status.
    Status,
    /// Join `map` in room `room` (one private room keeps the party together), at `cell` and `pad`.
    MoveTo,
    /// Start the script at `path` with `options` on each bot, as `run_script` does: a job each.
    RunScript,
    /// Stop what the agent started on each bot.
    Stop,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ArmyArgs {
    /// The bots, as a tool's `tab` names them (`main`, `alt`, `desk/2`): 2 to 8, each once.
    pub bots: Vec<String>,
    pub action: ArmyAction,
    /// `move_to`: the map, without a room.
    pub map: Option<String>,
    /// `move_to`: the room number all of them join (a private room: 1000 to 99999).
    pub room: Option<u32>,
    /// `move_to`: the cell (`Enter`) and pad (`Spawn`).
    pub cell: Option<String>,
    pub pad: Option<String>,
    /// `run_script`: the script's path, as `find_scripts` lists it.
    pub path: Option<String>,
    /// `run_script`: option values by name, the same for every bot.
    pub options: Option<Map<String, Value>>,
}

/// What one bot answered.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArmyResult {
    pub bot: String,
    pub ok: bool,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// `run_script`: the job to follow with `wait_job` (`tab` is this bot).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<turu_api_types::Cursor>,
}

#[derive(Debug, Serialize)]
struct ArmyBody {
    action: ArmyAction,
    results: Vec<ArmyResult>,
}

impl ArmyResult {
    fn failed(bot: &str, failure: &Failure) -> Self {
        Self {
            bot: bot.to_owned(),
            ok: false,
            summary: failure.message(),
            code: failure.code().map(str::to_owned),
            job: None,
            cursor: None,
        }
    }

    fn done(bot: &str, summary: String) -> Self {
        Self {
            bot: bot.to_owned(),
            ok: true,
            summary,
            code: None,
            job: None,
            cursor: None,
        }
    }
}

/// What one bot is sent.
async fn act_on(api: Api, bot: BotEntry, action: ArmyAction, body: Value) -> ArmyResult {
    let name = bot.name.clone();
    match action {
        ArmyAction::Status => match api.get::<Status>(&bot, "/status", &[]).await {
            Ok(status) => ArmyResult::done(&name, summary::status(&status, None)),
            Err(e) => ArmyResult::failed(&name, &e),
        },
        ArmyAction::Stop => {
            let query = [("wait", "8".to_owned())];
            match api.post::<Stopped>(&bot, "/stop", &query, None).await {
                Ok(stopped) => ArmyResult::done(
                    &name,
                    format!(
                        "Stopped {}{}; {} still running.",
                        summary::count(stopped.stopping.len(), "run", "runs"),
                        if stopped.helpers.is_empty() {
                            String::new()
                        } else {
                            format!(" and {}", stopped.helpers.join(", "))
                        },
                        stopped.running.len()
                    ),
                ),
                Err(e) => ArmyResult::failed(&name, &e),
            }
        }
        ArmyAction::MoveTo => {
            let text = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
            let query = [
                ("map", text("map")),
                ("cell", text("cell")),
                ("pad", text("pad")),
            ];
            match api.post::<Value>(&bot, "/map/join", &query, None).await {
                Ok(place) => ArmyResult::done(
                    &name,
                    format!(
                        "In {} ({}).",
                        place["map"].as_str().unwrap_or("the map"),
                        place["cell"].as_str().unwrap_or("?")
                    ),
                ),
                Err(e) => ArmyResult::failed(&name, &e),
            }
        }
        ArmyAction::RunScript => {
            match api
                .post::<ScriptStarted>(&bot, "/script/start", &[], Some(&body))
                .await
            {
                Ok(started) => ArmyResult {
                    job: Some(started.run.id),
                    cursor: Some(started.cursor),
                    ..ArmyResult::done(&name, format!("Started as job {}.", started.run.id))
                },
                Err(e) => ArmyResult::failed(&name, &e),
            }
        }
    }
}

/// The army's line: a partial start or move first, as it's the one to act on.
fn army_summary(action: ArmyAction, results: &[ArmyResult]) -> String {
    let done = results.iter().filter(|r| r.ok).count();
    let failed: Vec<String> = results
        .iter()
        .filter(|r| !r.ok)
        .map(|r| format!("{} ({})", r.bot, r.code.as_deref().unwrap_or("failed")))
        .collect();
    let what = match action {
        ArmyAction::Status => "Read",
        ArmyAction::MoveTo => "Moved",
        ArmyAction::RunScript => "Started the script on",
        ArmyAction::Stop => "Stopped",
    };
    if failed.is_empty() {
        format!("{what} all {done} bots.")
    } else {
        let warn = match action {
            ArmyAction::MoveTo | ArmyAction::RunScript if done > 0 => {
                " The party is split: stop or move the others before going on."
            }
            _ => "",
        };
        format!(
            "{what} {done} of {} bots; not {}.{warn}",
            results.len(),
            failed.join(", ")
        )
    }
}

impl TuruMcp {
    async fn tabs_now(&self) -> CallToolResult {
        // Every Turu at once, each given a few seconds: one that hangs doesn't hide the others.
        let mut set = tokio::task::JoinSet::new();
        for (i, entry) in self.config.bots.iter().cloned().enumerate() {
            let api = self.api.clone();
            set.spawn(async move {
                let got =
                    tokio::time::timeout(TABS_WAIT, api.get::<Tabs>(&entry, "/tabs", &[])).await;
                (i, entry, got)
            });
        }
        let mut bots: Vec<(usize, BotTabs)> = Vec::new();
        while let Some(joined) = set.join_next().await {
            let Ok((i, entry, got)) = joined else {
                continue;
            };
            let row = match got {
                Ok(Ok(tabs)) => BotTabs {
                    bot: entry.name.clone(),
                    tabs: tabs
                        .tabs
                        .into_iter()
                        .filter(|t| is_tab_id(&t.id))
                        .map(|TabRow { id, label, default }| TabAt {
                            tab: format!("{}/{id}", entry.name),
                            label,
                            default,
                        })
                        .collect(),
                    error: None,
                },
                Ok(Err(e)) => BotTabs {
                    bot: entry.name.clone(),
                    tabs: Vec::new(),
                    error: Some(e.message()),
                },
                Err(_) => BotTabs {
                    bot: entry.name.clone(),
                    tabs: Vec::new(),
                    error: Some(format!("no answer within {} s", TABS_WAIT.as_secs())),
                },
            };
            bots.push((i, row));
        }
        bots.sort_by_key(|(i, _)| *i);
        let bots: Vec<BotTabs> = bots.into_iter().map(|(_, b)| b).collect();
        let reached = bots.iter().filter(|b| b.error.is_none()).count();
        let tabs: usize = bots.iter().map(|b| b.tabs.len()).sum();
        let summary = format!(
            "{} configured, {reached} answering, {} in all.",
            summary::count(self.config.bots.len(), "bot", "bots"),
            summary::count(tabs, "tab", "tabs")
        );
        answer(summary, TabsBody { bots })
    }

    /// The bots and what each is sent, checked; the question for a move or a start.
    fn prepare_army(
        &self,
        args: &ArmyArgs,
    ) -> Result<(Vec<BotEntry>, Value, Option<String>), Box<CallToolResult>> {
        if !(2..=MAX_ARMY).contains(&args.bots.len()) {
            return Err(invalid(format!("bots lists 2 to {MAX_ARMY} bots")));
        }
        let mut bots: Vec<BotEntry> = Vec::new();
        for tab in &args.bots {
            let bot = self.config.bot(Some(tab)).map_err(invalid)?;
            // A Turu named bare is its default tab, which may also be one named by number:
            // tabs of one Turu are named by number, all of them.
            // One Turu: the same address before any `/tabs/<n>`.
            let turu = |b: &BotEntry| b.api.split("/tabs/").next().unwrap_or_default().to_owned();
            let bare = |b: &BotEntry| !b.name.contains('/');
            if let Some(other) = bots
                .iter()
                .find(|b| b.api == bot.api || (turu(b) == turu(&bot) && (bare(b) || bare(&bot))))
            {
                return Err(invalid(format!(
                    "{} and {} may be one bot: name each of a desktop's tabs as <name>/<n> \
                     (`tabs` lists them)",
                    other.name, bot.name
                )));
            }
            bots.push(bot);
        }
        let names: Vec<&str> = bots.iter().map(|b| b.name.as_str()).collect();
        let names = names.join(", ");
        let unused = |what: &str, given: bool| -> Result<(), Box<CallToolResult>> {
            if given {
                Err(invalid(format!("{what} doesn't go with this action")))
            } else {
                Ok(())
            }
        };
        let moves =
            args.map.is_some() || args.room.is_some() || args.cell.is_some() || args.pad.is_some();
        let starts = args.path.is_some() || args.options.is_some();
        match args.action {
            ArmyAction::Status | ArmyAction::Stop => {
                unused("map, room, cell, pad, path or options", moves || starts)?;
                Ok((bots, Value::Null, None))
            }
            ArmyAction::MoveTo => {
                unused("path or options", starts)?;
                let map = args.map.as_deref().map(str::trim).unwrap_or_default();
                plain("map", map)?;
                if !map.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    return Err(invalid(
                        "map is the map's name alone, letters and digits; the room goes in room",
                    ));
                }
                let Some(room) = args.room.filter(|r| (1000..=99_999).contains(r)) else {
                    return Err(invalid(
                        "room is the private room all of them join, 1000 to 99999",
                    ));
                };
                let cell = args.cell.as_deref().map_or("Enter", str::trim);
                let pad = args.pad.as_deref().map_or("Spawn", str::trim);
                plain("cell", cell)?;
                plain("pad", pad)?;
                let at = format!("{map}-{room}");
                let message = format!(
                    "Let the AI agent move {} bots ({names}) to {at}, cell {cell}, pad {pad}?",
                    bots.len()
                );
                Ok((
                    bots,
                    json!({ "map": at, "cell": cell, "pad": pad }),
                    Some(message),
                ))
            }
            ArmyAction::RunScript => {
                unused("map, room, cell or pad", moves)?;
                let path = args.path.as_deref().map(str::trim).unwrap_or_default();
                plain("path", path)?;
                let mut body = json!({ "path": path });
                let mut shown = String::new();
                if let Some(options) = &args.options {
                    let text = serde_json::to_string_pretty(options)
                        .map_err(|e| invalid(e.to_string()))?;
                    source(&text).map_err(|_| {
                        invalid("options are too long, or have control or direction characters")
                    })?;
                    shown = format!(", with these options?\n\n{}", fenced(&text, "json"));
                    body["options"] = Value::Object(options.clone());
                }
                let message = format!(
                    "Let the AI agent start {path} on {} bots at once ({names}){}",
                    bots.len(),
                    if shown.is_empty() { "?" } else { &shown }
                );
                Ok((bots, body, Some(message)))
            }
        }
    }
}

#[tool_router(router = army_router, vis = "pub(crate)")]
impl TuruMcp {
    /// The configured Turus and their tabs: what each tool's `tab` can name (`<name>/<n>` for a
    /// desktop's tab).
    #[tool(annotations(read_only_hint = true))]
    async fn tabs(
        &self,
        Parameters(_args): Parameters<TabsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.tabs_now()).await
    }

    /// GATED (moves and starts ask the user). One action on several bots at once, for a party:
    /// `status`, `move_to` (one map and private room), `run_script` (one script and its options,
    /// a job on each to follow with `wait_job` and its `tab`), `stop`. Each bot answers under its
    /// own rules; when some fail, the party is split: say so and stop or move the others.
    #[tool]
    async fn army(
        &self,
        Parameters(args): Parameters<ArmyArgs>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if !self.config.allow.army {
            return Ok(refusal(
                "army is off (turu-mcp's config: allow)".into(),
                Some("not_allowed"),
            )
            .into());
        }
        let (bots, body, message) = match self.prepare_army(&args) {
            Ok(prepared) => prepared,
            Err(refused) => return Ok((*refused).into()),
        };
        if let Some(message) = message {
            let names: Vec<&str> = bots.iter().map(|b| b.api.as_str()).collect();
            let call = confirm::call_of(
                "army",
                &json!({ "args": &args, "bots": names, "body": &body }),
            );
            let retry = confirm::Retry { state, responses };
            if let Gate::Answer(answer) = confirm::ask(&ctx, &call, &message, retry).await {
                return Ok(*answer);
            }
        } else if state.is_some() {
            return Ok(refusal(
                "Only a move or a start is confirmed: call army again without the answer.".into(),
                Some("not_confirmed"),
            )
            .into());
        }
        let action = args.action;
        let names: Vec<String> = bots.iter().map(|b| b.name.clone()).collect();
        let work = async {
            // Each bot's answer in its place; one that doesn't come within the army's time, or
            // whose task failed, is said so, and the others' answers (their jobs) are kept.
            let mut slots: Vec<Option<ArmyResult>> = names.iter().map(|_| None).collect();
            let mut set = tokio::task::JoinSet::new();
            for (i, bot) in bots.into_iter().enumerate() {
                let (api, body) = (self.api.clone(), body.clone());
                set.spawn(async move { (i, act_on(api, bot, action, body).await) });
            }
            let deadline = tokio::time::Instant::now() + ARMY_WAIT;
            while let Ok(Some(joined)) = tokio::time::timeout_at(deadline, set.join_next()).await {
                if let Ok((i, result)) = joined {
                    slots[i] = Some(result);
                }
            }
            set.abort_all();
            let results: Vec<ArmyResult> = slots
                .into_iter()
                .zip(&names)
                .map(|(slot, name)| {
                    slot.unwrap_or_else(|| ArmyResult {
                        ok: false,
                        code: Some("timeout".into()),
                        ..ArmyResult::done(
                            name,
                            format!(
                                "No answer within {} s: it may or may not have happened; look \
                                 with status.",
                                ARMY_WAIT.as_secs()
                            ),
                        )
                    })
                })
                .collect();
            let summary = army_summary(action, &results);
            if results.iter().any(|r| r.ok) {
                answer(summary, ArmyBody { action, results })
            } else {
                answer_failed(summary, ArmyBody { action, results })
            }
        };
        Ok(bounded(&ctx, work).await.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(bot: &str, ok: bool) -> ArmyResult {
        ArmyResult {
            code: (!ok).then(|| "busy".to_owned()),
            ..ArmyResult::done(bot, String::new())
        }
        .with_ok(ok)
    }

    impl ArmyResult {
        fn with_ok(mut self, ok: bool) -> Self {
            self.ok = ok;
            self
        }
    }

    #[test]
    fn a_split_party_is_said_first() {
        let all = [result("main", true), result("alt", true)];
        assert_eq!(
            army_summary(ArmyAction::RunScript, &all),
            "Started the script on all 2 bots."
        );
        let split = [
            result("main", true),
            result("alt", false),
            result("desk/2", true),
        ];
        let said = army_summary(ArmyAction::RunScript, &split);
        assert!(
            said.starts_with("Started the script on 2 of 3 bots; not alt (busy)."),
            "{said}"
        );
        assert!(said.contains("party is split"), "{said}");
        let none = [result("main", false), result("alt", false)];
        assert!(!army_summary(ArmyAction::MoveTo, &none).contains("split"));
    }
}
