//! Jobs (docs/AQW_MCP_PROPOSAL.md, M4): runs that outlast a tool call. A job's ID is the engine's
//! run ID, so a restarted `turu-mcp` (clients restart it mid-session) finds it again: nothing is
//! kept here. `run_script` starts a script as a job; `wait_job` follows it on `/events` from a
//! cursor until it ends, something asked for happens, or the call's time is up; `job_status`
//! answers at once. A `hunt` past its tool call is followed the same way.

use crate::api::Failure;
use crate::config::BotEntry;
use crate::server::{TOOL_DEADLINE, TuruMcp, answer, bad_request, bounded, failed};
use crate::summary;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ProgressNotificationParam};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};
use turu_api_types::{Cursor, Inventory, RunInfo, RunResult, ScriptStarted, Status};

/// What `wait_job` leaves for the rest of the call, inside [`TOOL_DEADLINE`]: a gap's check
/// near the end of the wait, then the end's result (one read waiting [`RESULT_WAIT`] at most) and
/// the item count.
const WAIT_MARGIN: Duration = Duration::from_secs(20);

/// The longest a job's result is waited for at once: a hunt's or an enhance's comes moments after
/// its end.
const RESULT_WAIT: u64 = 5;

/// The new log lines `wait_job` answers (the last ones), and the longest line.
const MAX_NEW_LOGS: usize = 50;
const MAX_LOG_LINE: usize = 500;

/// The longest `until.log` text.
const MAX_PATTERN: usize = 200;

/// How long `wait_job` reads the events a cursor replays for a job Turu doesn't know (it may be
/// the user's, whose end is in them), instead of waiting for news of a job that isn't running.
const REPLAY_ONLY: Duration = Duration::from_secs(3);

/// The journal's kinds of `/events` frame: their `seq` is the `news` cursor's (the web monitor's
/// `event` frames count their own).
const NEWS: [&str; 7] = ["run", "death", "quest", "map", "item", "level", "session"];

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RunScriptArgs {
    /// Which bot: its name in turu-mcp's config, or `<name>/<n>` for a desktop's tab (`tabs`
    /// lists them); the first when left out.
    pub tab: Option<String>,
    /// The script's path in the scripts folder, as `find_scripts` lists it (`farm/GoldFarm.ts`).
    pub path: String,
    /// Option values by name, as `script_info` lists them (a group's as an object under its
    /// name). Saved for the script before it starts; a wrong one starts nothing.
    pub options: Option<Map<String, Value>>,
    /// Put the script's other options back to their defaults first.
    pub reset_options: Option<bool>,
    /// Download the script (and what it imports) first, when it isn't downloaded or is outdated.
    pub download: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct JobArgs {
    pub tab: Option<String>,
    /// The job's number (`run_script`'s or `hunt`'s `job`).
    pub job: u64,
}

/// Where `/events` resumes: the `cursor` a job's start or the last `wait_job` answered.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub struct CursorArg {
    pub log: u64,
    pub news: u64,
}

/// An item count to wait for.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ItemGoal {
    /// The item's name (any case).
    pub name: String,
    /// Return once an arrival brings it to this many (inventory or temp inventory).
    pub quantity: i64,
}

/// What ends the wait early besides the job's end.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct Until {
    /// The character died.
    pub death: Option<bool>,
    /// The character reached this level.
    pub level: Option<u32>,
    /// An item reached a count.
    pub item: Option<ItemGoal>,
    /// A line of the script log contains this text (any case).
    pub log: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitJobArgs {
    pub tab: Option<String>,
    /// The job's number.
    pub job: u64,
    /// Where to read from: the `cursor` the job's start or the last `wait_job` answered, so
    /// nothing in between is missed. Left out: from now.
    pub cursor: Option<CursorArg>,
    /// Return early when one of these happens.
    pub until: Option<Until>,
    /// Seconds to wait at most (default and longest: 130, under the client's tool-call limit).
    /// Call again with the answer's `cursor` to keep waiting.
    pub timeout: Option<u64>,
}

/// `run_script`'s answer.
#[derive(Debug, Serialize)]
pub struct Started {
    pub job: u64,
    pub run: RunInfo,
    /// Pass it to `wait_job`.
    pub cursor: Cursor,
    /// Where the script's option values came from: `none`, `defaults`, `saved`.
    pub options: String,
}

/// `job_status`'s answer.
#[derive(Debug, Serialize)]
pub struct JobState {
    pub job: u64,
    /// `running`, `done`, or `unknown` (Turu keeps no record of it).
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<RunInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<RunResult>,
}

/// `wait_job`'s answer.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Waited {
    pub job: u64,
    /// The job ended (`result` says how).
    pub done: bool,
    /// What ended the wait: `ended`, `death`, `level`, `item`, `log` or `timeout`.
    pub reason: String,
    /// The line, level or count that matched `until`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<RunResult>,
    /// An auto-relogin stopped the script during the wait; it starts again once logged in, as
    /// the same job.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub relogin: bool,
    /// Script log lines written during the wait (the last ones).
    pub new_logs: Vec<String>,
    /// Lines left out of `newLogs`.
    #[serde(skip_serializing_if = "is_zero")]
    pub logs_left_out: usize,
    /// Some events were dropped before they could be read: the end was checked by asking.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gap: bool,
    /// Turu has no record of the job (not running, its end not kept): waiting again won't help.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
    /// `until.item`'s count read after the wait (decreases send no event).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_quantity: Option<i64>,
    /// Pass it to the next `wait_job`.
    pub cursor: Cursor,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes a reference"
)]
fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// How a job stands, read at once: its kept result, else whether it runs.
enum Standing {
    Done(Box<RunResult>),
    Running(Option<RunInfo>),
    Unknown,
}

impl TuruMcp {
    /// How `job` stands. `wait` (seconds) is how long its result may be waited for; it's waited
    /// for once at most in one call, so the call stays within its share of the tool's time.
    async fn standing(&self, bot: &BotEntry, job: u64, wait: u64) -> Result<Standing, Failure> {
        let read = |wait: u64| [("id", job.to_string()), ("wait", wait.to_string())];
        // A hunt's or an enhance's result is noted (not done) before it is seen running.
        let noted = match self
            .api
            .get::<RunResult>(bot, "/runs/result", &read(wait))
            .await
        {
            Ok(result) if result.done => return Ok(Standing::Done(Box::new(result))),
            Ok(_) => true,
            Err(e) if e.code() == Some("no_result") => false,
            Err(e) => return Err(e),
        };
        // Suspended by an auto-relogin, it's among the runs too.
        let status: Status = self.api.get(bot, "/status", &[]).await?;
        if let Some(run) = status.runs.into_iter().find(|r| r.id == job) {
            return Ok(Standing::Running(Some(run)));
        }
        // Not among the runs: it ended between the two reads (its outcome is noted before it
        // leaves them). A noted result is filled in moments after the end: wait for it, unless
        // this call has waited already.
        let again = if noted && wait == 0 { RESULT_WAIT } else { 0 };
        Ok(
            match self
                .api
                .get::<RunResult>(bot, "/runs/result", &read(again))
                .await
            {
                Ok(result) if result.done => Standing::Done(Box::new(result)),
                Ok(_) => Standing::Running(None),
                Err(e) if e.code() == Some("no_result") => Standing::Unknown,
                Err(e) => return Err(e),
            },
        )
    }

    async fn run_script_now(&self, args: RunScriptArgs) -> CallToolResult {
        let bot = match self.config.bot(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        if args.path.trim().is_empty() {
            return bad_request("give the script's path".into());
        }
        let mut body = json!({ "path": args.path.trim() });
        if let Some(options) = args.options {
            body["options"] = Value::Object(options);
        }
        if args.reset_options == Some(true) {
            body["resetOptions"] = json!(true);
        }
        if args.download == Some(true) {
            body["download"] = json!(true);
        }
        match self
            .api
            .post::<ScriptStarted>(bot, "/script/start", &[], Some(&body))
            .await
        {
            Ok(started) => {
                let answer_body = Started {
                    job: started.run.id,
                    run: started.run,
                    cursor: started.cursor,
                    options: started.options,
                };
                answer(summary::job_started(&answer_body), answer_body)
            }
            Err(e) => failed(&e),
        }
    }

    async fn job_status_now(&self, args: JobArgs) -> CallToolResult {
        let bot = match self.config.bot(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let state = match self.standing(bot, args.job, 0).await {
            Ok(Standing::Done(result)) => JobState {
                job: args.job,
                state: "done",
                run: None,
                result: Some(*result),
            },
            Ok(Standing::Running(run)) => JobState {
                job: args.job,
                state: "running",
                run,
                result: None,
            },
            Ok(Standing::Unknown) => JobState {
                job: args.job,
                state: "unknown",
                run: None,
                result: None,
            },
            Err(e) => return failed(&e),
        };
        answer(summary::job_state(&state), state)
    }

    async fn wait_job_now(
        &self,
        args: WaitJobArgs,
        ctx: &RequestContext<RoleServer>,
    ) -> CallToolResult {
        let begun = Instant::now();
        let bot = match self.config.bot(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        let until = args.until.unwrap_or_default();
        if let Some(log) = &until.log
            && (log.trim().is_empty() || log.len() > MAX_PATTERN)
        {
            return bad_request(format!(
                "until.log is 1 to {MAX_PATTERN} characters of a log line"
            ));
        }
        if let Some(goal) = &until.item
            && (goal.name.trim().is_empty() || goal.quantity < 1)
        {
            return bad_request("until.item needs a name and a quantity of 1 or more".into());
        }
        let longest = TOOL_DEADLINE.saturating_sub(WAIT_MARGIN);
        let wait = args
            .timeout
            .map_or(longest, Duration::from_secs)
            .clamp(Duration::from_secs(1), longest);
        // From the cursor; without one, from now (read before the job's state, so an end in
        // between is still seen).
        let cursor = match args.cursor {
            Some(c) => Cursor {
                log: c.log,
                news: c.news,
            },
            None => match self.api.get::<Status>(bot, "/status", &[]).await {
                Ok(status) => status.cursor,
                Err(e) => return failed(&e),
            },
        };
        let mut waited = Waited {
            job: args.job,
            cursor,
            ..Waited::default()
        };
        // Its end was already read in the wait (after a gap).
        let mut settled = false;
        match self.standing(bot, args.job, 0).await {
            Ok(Standing::Done(result)) => {
                waited.done = true;
                waited.reason = "ended".into();
                waited.result = Some(*result);
            }
            Ok(Standing::Unknown) if args.cursor.is_none() => {
                let state = JobState {
                    job: args.job,
                    state: "unknown",
                    run: None,
                    result: None,
                };
                return answer(summary::job_state(&state), state);
            }
            Ok(standing) => {
                let mut left = wait.saturating_sub(begun.elapsed());
                if matches!(standing, Standing::Unknown) {
                    left = left.min(REPLAY_ONLY);
                }
                match self
                    .follow(bot, &until, left, &mut waited, ctx, begun)
                    .await
                {
                    Ok(true) => settled = true,
                    Ok(false) => {}
                    Err(e) => return failed(&e),
                }
            }
            Err(e) => return failed(&e),
        }
        if !waited.done && !settled {
            // The end can come after the wait gave up: ask.
            let wait_for_result = if waited.reason == "ended" {
                RESULT_WAIT
            } else {
                0
            };
            match self.standing(bot, args.job, wait_for_result).await {
                Ok(standing) => settle(&mut waited, standing),
                Err(e) => return failed(&e),
            }
        }
        if let Some(goal) = &until.item {
            waited.item_quantity = self.item_quantity(bot, &goal.name).await.ok();
        }
        answer(summary::waited(&waited), waited)
    }

    /// Reads `/events` from `waited.cursor` until the job ends, `until` matches or `wait` is up,
    /// keeping the cursor, the new log lines and what matched in `waited`. Answers whether it
    /// already asked how the job stands (after a gap) and settled `waited` with it.
    async fn follow(
        &self,
        bot: &BotEntry,
        until: &Until,
        wait: Duration,
        waited: &mut Waited,
        ctx: &RequestContext<RoleServer>,
        begun: Instant,
    ) -> Result<bool, Failure> {
        waited.reason = "timeout".into();
        if wait.is_zero() {
            return Ok(false);
        }
        let deadline = Instant::now() + wait;
        let query = [
            ("logs", "script".to_owned()),
            ("since_log", waited.cursor.log.to_string()),
            ("since_news", waited.cursor.news.to_string()),
        ];
        let mut response = self
            .api
            .open(bot, "/events", &query, wait + Duration::from_secs(5))
            .await?;
        let progress = ctx.meta.get_progress_token();
        let pattern = until.log.as_ref().map(|p| p.trim().to_lowercase());
        let mut buffer: Vec<u8> = Vec::new();
        let mut logs: Vec<String> = Vec::new();
        let mut left_out = 0usize;
        // The last new log line not yet sent as progress.
        let mut unsent: Option<String> = None;
        let mut settled = false;
        'read: loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let chunk = match tokio::time::timeout(left, response.chunk()).await {
                Err(_) => break,
                Ok(Ok(Some(chunk))) => chunk,
                // The stream ended (Turu closed it): the end is asked for after.
                Ok(Ok(None)) | Ok(Err(_)) => break,
            };
            // Bytes until a frame is whole: a character can be split between chunks.
            buffer.extend_from_slice(&chunk);
            let mut news_gap = false;
            while let Some(at) = buffer.windows(2).position(|w| w == b"\n\n") {
                let frame: Vec<u8> = buffer.drain(..at + 2).collect();
                let Some((event, data)) = parse_frame(&String::from_utf8_lossy(&frame)) else {
                    continue;
                };
                if NEWS.contains(&event.as_str())
                    && let Some(seq) = data.get("seq").and_then(Value::as_u64)
                {
                    waited.cursor.news = waited.cursor.news.max(seq + 1);
                }
                match event.as_str() {
                    "log" => {
                        if let Some(line) = data.get("line").and_then(Value::as_u64) {
                            waited.cursor.log = waited.cursor.log.max(line + 1);
                        }
                        let text = data.get("text").and_then(Value::as_str).unwrap_or_default();
                        let text: String = text.chars().take(MAX_LOG_LINE).collect();
                        let hit = pattern
                            .as_ref()
                            .is_some_and(|p| text.to_lowercase().contains(p.as_str()));
                        unsent = Some(text.clone());
                        logs.push(text.clone());
                        if logs.len() > MAX_NEW_LOGS {
                            logs.remove(0);
                            left_out += 1;
                        }
                        if hit {
                            waited.reason = "log".into();
                            waited.matched = Some(text);
                            break 'read;
                        }
                    }
                    "run" if data.get("runId").and_then(Value::as_u64) == Some(waited.job) => {
                        match data.get("state").and_then(Value::as_str) {
                            Some("ended") => {
                                waited.reason = "ended".into();
                                break 'read;
                            }
                            Some("suspended") => waited.relogin = true,
                            _ => {}
                        }
                    }
                    "death" if until.death == Some(true) => {
                        waited.reason = "death".into();
                        break 'read;
                    }
                    "level" => {
                        let level = data.get("level").and_then(Value::as_u64).unwrap_or(0);
                        if until.level.is_some_and(|l| level >= u64::from(l)) {
                            waited.reason = "level".into();
                            waited.matched = Some(level.to_string());
                            break 'read;
                        }
                    }
                    "item" => {
                        let name = data.get("name").and_then(Value::as_str).unwrap_or("");
                        let now = data.get("quantityNow").and_then(Value::as_i64);
                        let bank = data.get("bank").and_then(Value::as_bool) == Some(true);
                        if let (Some(goal), Some(now)) = (&until.item, now)
                            && !bank
                            && name.eq_ignore_ascii_case(goal.name.trim())
                            && now >= goal.quantity
                        {
                            waited.reason = "item".into();
                            waited.matched = Some(format!("{now} {name}"));
                            break 'read;
                        }
                    }
                    "gap" => {
                        // Reading resumes there (back, after a restart): so does the cursor.
                        waited.gap = true;
                        let at = data.get("resumeAt").and_then(Value::as_u64);
                        match (data.get("what").and_then(Value::as_str), at) {
                            (Some("news"), Some(at)) => {
                                waited.cursor.news = at;
                                news_gap = true;
                            }
                            (Some("log"), Some(at)) => waited.cursor.log = at,
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            // The job's end may be among the news dropped: ask rather than wait for it.
            if news_gap {
                match self.standing(bot, waited.job, 0).await? {
                    Standing::Running(_) => {}
                    standing => {
                        settle(waited, standing);
                        settled = true;
                        break;
                    }
                }
            }
            self.progress(ctx, progress.as_ref(), &mut unsent, begun)
                .await;
        }
        self.progress(ctx, progress.as_ref(), &mut unsent, begun)
            .await;
        waited.new_logs = logs;
        waited.logs_left_out = left_out;
        Ok(settled)
    }

    /// The last new log line as a progress notification, when the client asked for them.
    async fn progress(
        &self,
        ctx: &RequestContext<RoleServer>,
        token: Option<&rmcp::model::ProgressToken>,
        unsent: &mut Option<String>,
        begun: Instant,
    ) {
        if let (Some(token), Some(line)) = (token, unsent.take()) {
            let param =
                ProgressNotificationParam::new(token.clone(), begun.elapsed().as_secs_f64())
                    .with_message(line);
            let _ = ctx.peer.notify_progress(param).await;
        }
    }

    /// How many of `name` the inventory and the temp inventory hold.
    async fn item_quantity(&self, bot: &BotEntry, name: &str) -> Result<i64, Failure> {
        let inventory: Inventory = self
            .api
            .get(bot, "/inventory", &[("q", name.trim().to_owned())])
            .await?;
        Ok([inventory.inventory, inventory.temp]
            .into_iter()
            .flatten()
            .flat_map(|c| c.items)
            .filter(|i| i.name.eq_ignore_ascii_case(name.trim()))
            .map(|i| i.quantity)
            .sum())
    }
}

/// What the job's standing after a wait says: its end (the reason stays what `until` matched,
/// if anything did), or that Turu has no record of it.
fn settle(waited: &mut Waited, standing: Standing) {
    match standing {
        Standing::Done(result) => {
            waited.done = true;
            if waited.reason == "timeout" {
                waited.reason = "ended".into();
            }
            waited.result = Some(*result);
        }
        Standing::Unknown if waited.reason != "ended" => waited.unknown = true,
        // Ended in the journal; its result isn't kept (not the agent's).
        _ if waited.reason == "ended" => waited.done = true,
        _ => {}
    }
}

/// A server-sent event's name and its JSON data; `None` for a comment or a frame without data.
fn parse_frame(frame: &str) -> Option<(String, Value)> {
    let mut event = "message".to_owned();
    let mut data = String::new();
    for line in frame.lines() {
        if let Some(name) = line.strip_prefix("event:") {
            event = name.trim().to_owned();
        } else if let Some(more) = line.strip_prefix("data:") {
            data.push_str(more.trim_start());
        }
    }
    if data.is_empty() {
        return None;
    }
    serde_json::from_str(&data).ok().map(|data| (event, data))
}

#[tool_router(router = job_router, vis = "pub(crate)")]
impl TuruMcp {
    /// Start a script from the scripts folder as a job (the usual way to a long goal: levelling,
    /// a class's rank, a reputation, gold). Read its options with `script_info` first; `options`
    /// are saved for it before it starts, and a wrong one starts nothing. Answers the `job` and a
    /// `cursor`: follow it with `wait_job`, end it with `stop`. Refused as `busy` while anything
    /// else runs.
    #[tool]
    async fn run_script(
        &self,
        Parameters(args): Parameters<RunScriptArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.run_script_now(args)).await
    }

    /// Wait for a job (`run_script`'s, or a `hunt` that outlasted its call) from `cursor` until it
    /// ends, something in `until` happens (a death, a level, an item count, a log line), or
    /// `timeout`. Answers why it returned, the new script log lines and the next `cursor`; call
    /// again with that cursor while it runs.
    #[tool(annotations(read_only_hint = true))]
    async fn wait_job(
        &self,
        Parameters(args): Parameters<WaitJobArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.wait_job_now(args, &ctx)).await
    }

    /// How a job stands now, without waiting: running, done (with how it ended), or unknown to
    /// Turu (it keeps the last 16 of the agent's runs, until it restarts).
    #[tool(annotations(read_only_hint = true))]
    async fn job_status(
        &self,
        Parameters(args): Parameters<JobArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.job_status_now(args)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_server_sent_events() {
        let (event, data) =
            parse_frame("event: run\ndata: {\"runId\":4,\"state\":\"ended\"}\n\n").unwrap();
        assert_eq!((event.as_str(), &data["runId"]), ("run", &json!(4)));
        assert!(parse_frame(": keep-alive\n\n").is_none());
        assert!(parse_frame("event: log\ndata: not json\n\n").is_none());
    }
}
