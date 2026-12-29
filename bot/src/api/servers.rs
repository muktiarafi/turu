//! `bot.servers` (VibeSkua `IScriptServers`, `ScriptServers.cs`) and auto-relogin (VibeSkua
//! `ScriptInterface.OnLogout` / `Relogin`, started by the watchdog in `background.rs`).
//!
//! The waits here run either on the script thread (a script calling `bot.servers.relogin()`,
//! where Stop ends them) or on the "Relogin" thread of an auto-relogin (where
//! [`cancel_relogin`] ends them).

use super::{Args, ok, player};
use crate::Bot;
use crate::error::{BotError, BotResult};
use crate::events::BotEvent;
use crate::models::Server;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The game's server list API (VibeSkua `GetServers`).
pub const SERVERS_URL: &str = "http://content.aq.com/game/api/data/servers";
/// The game server port when a server doesn't say.
const DEFAULT_PORT: i64 = 5588;
/// How long the UI waits before fetching a list that failed again.
const REFRESH_RETRY: Duration = Duration::from_secs(30);

type Fetcher = Arc<dyn Fn() -> Result<Vec<Server>, String> + Send + Sync>;

/// Server state shared by scripts, the watchdog and the UI.
pub struct ServerRunner {
    /// Turu: an auto-relogin is stopping the script to log in again (it starts it again after),
    /// so the script's run is suspended, not ended (`crate::runs`), and `runtime::script_stopping`
    /// skips `scriptStopping` handlers while it is set. Only the auto-relogin sets it: another
    /// login under way stops nothing.
    pub stopping_for_relogin: AtomicBool,
    /// VibeSkua `CachedServers`: the last list from [`SERVERS_URL`].
    cached: Mutex<Vec<Server>>,
    /// VibeSkua `ServerList` (`serialCmd.servers`) as the last background refresh read it, for
    /// the UI, which can't call into Flash.
    listed: Mutex<Vec<Server>>,
    /// VibeSkua `SetLoginInfo`: the login relogins use instead of the game's `loginInfo`.
    login_info: Mutex<Option<(String, String)>>,
    last_ip: Mutex<String>,
    last_name: Mutex<String>,
    /// Turu: the server the last `ensureRelogin` was asked for, for an auto-relogin before any
    /// login got in.
    requested: Mutex<String>,
    fetcher: Mutex<Fetcher>,
    /// A background refresh of the list (for the UI) is running.
    refreshing: AtomicBool,
    /// When the last background refresh started.
    refreshed_at: Mutex<Option<Instant>>,
    /// VibeSkua `_waitForLogin`: an auto-relogin is under way.
    waiting_for_login: AtomicBool,
    /// Cancels the running auto-relogin (VibeSkua `_reloginCTS`).
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// Turu: the auto-relogin is waiting before another round of attempts (Retry Relogin); a
    /// login asked for meanwhile cancels it instead of being refused.
    retry_waiting: AtomicBool,
}

impl Default for ServerRunner {
    fn default() -> Self {
        Self {
            cached: Mutex::new(Vec::new()),
            listed: Mutex::new(Vec::new()),
            login_info: Mutex::new(None),
            last_ip: Mutex::new(String::new()),
            last_name: Mutex::new(String::new()),
            requested: Mutex::new(String::new()),
            fetcher: Mutex::new(Arc::new(fetch_servers)),
            refreshing: AtomicBool::new(false),
            refreshed_at: Mutex::new(None),
            waiting_for_login: AtomicBool::new(false),
            cancel: Mutex::new(None),
            retry_waiting: AtomicBool::new(false),
            stopping_for_relogin: AtomicBool::new(false),
        }
    }
}

impl ServerRunner {
    /// The servers from the last fetch of the server list (empty before the first).
    pub fn cached(&self) -> Vec<Server> {
        self.cached.lock().clone()
    }

    /// The game's own server list (`serialCmd.servers`) as the last background refresh read it.
    pub fn listed(&self) -> Vec<Server> {
        self.listed.lock().clone()
    }

    /// A background refresh of the list is running.
    pub fn is_refreshing(&self) -> bool {
        self.refreshing.load(Ordering::Acquire)
    }

    /// Replaces how the server list is fetched (tests use a fixed list).
    pub fn set_fetcher(
        &self,
        fetcher: impl Fn() -> Result<Vec<Server>, String> + Send + Sync + 'static,
    ) {
        *self.fetcher.lock() = Arc::new(fetcher);
    }

    pub fn last_ip(&self) -> String {
        self.last_ip.lock().clone()
    }

    pub fn last_name(&self) -> String {
        self.last_name.lock().clone()
    }

    /// The `setLoginInfo` username without waiting on its lock (for the log's account names).
    pub(crate) fn try_login_info_name(&self) -> Option<String> {
        self.login_info
            .try_lock()?
            .as_ref()
            .map(|(username, _)| username.clone())
    }

    /// Whether saved credentials are available for [`ensure_relogin`].
    pub fn has_login_info(&self) -> bool {
        self.login_info.lock().is_some()
    }

    /// Turu: forgets the `setLoginInfo` login when another account logged in (`loginResponse`):
    /// it was left from an earlier login (the command line's, `bot.army.login`'s) and relogins
    /// would take the tab back to that account. Relogins then use the game's login.
    pub(crate) fn forget_login_info_unless(&self, username: &str) {
        let mut info = self.login_info.lock();
        if info
            .as_ref()
            .is_some_and(|(name, _)| !name.trim().eq_ignore_ascii_case(username.trim()))
        {
            *info = None;
        }
    }

    /// An auto-relogin is under way.
    pub fn is_relogging(&self) -> bool {
        self.waiting_for_login.load(Ordering::SeqCst)
    }

    /// An auto-relogin (not another login) is under way, from the moment it's decided, before
    /// its thread has stopped the script.
    pub fn is_auto_relogging(&self) -> bool {
        self.cancel.lock().is_some()
    }

    /// The auto-relogin under way only waits before trying again (Retry Relogin).
    pub fn is_waiting_to_retry(&self) -> bool {
        self.is_relogging() && self.retry_waiting.load(Ordering::Acquire)
    }

    /// Remembers the server we're on (the background timer, once per login).
    pub(crate) fn set_last(&self, ip: String, name: String) {
        if !ip.is_empty() {
            *self.last_ip.lock() = ip;
        }
        if !name.is_empty() {
            *self.last_name.lock() = name;
        }
    }
}

/// The game's server list, fetched now, with no bot (Android's shell, for Accounts' launch
/// options).
pub fn fetch_list() -> Result<Vec<Server>, String> {
    fetch_servers()
}

fn fetch_servers() -> Result<Vec<Server>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        // Cloudflare in front of SERVERS_URL refuses requests without a User-Agent.
        .user_agent(crate::GAME_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let text = client
        .get(SERVERS_URL)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// VibeSkua `GetServers(forceUpdate)`: the cached list, or a fresh one when it's empty or
/// `force`. A failed fetch returns an empty list and keeps the cache.
pub fn get_servers(bot: &Bot, force: bool) -> Vec<Server> {
    if !force {
        let cached = bot.servers.cached.lock();
        if !cached.is_empty() {
            return cached.clone();
        }
    }
    let fetcher = bot.servers.fetcher.lock().clone();
    let fetched = fetcher();
    if let Some(tape) = bot.flash.tape.get() {
        crate::tape::note_servers(&tape, fetched.as_deref().map_err(String::as_str));
    }
    match fetched {
        Ok(servers) if !servers.is_empty() => {
            *bot.servers.cached.lock() = servers.clone();
            servers
        }
        Ok(_) => Vec::new(),
        Err(e) => {
            bot.logs
                .debug
                .push(format!("Couldn't get the server list: {e}"));
            Vec::new()
        }
    }
}

/// Fetches the server list on another thread if it isn't cached yet (for the UI), and reads
/// the game's own list for when the fetch fails. A failed fetch is retried after 30 s.
pub fn refresh_in_background(bot: &Arc<Bot>) {
    if !bot.servers.cached.lock().is_empty()
        || bot
            .servers
            .refreshed_at
            .lock()
            .is_some_and(|at| at.elapsed() < REFRESH_RETRY)
        || bot.servers.refreshing.swap(true, Ordering::AcqRel)
    {
        return;
    }
    *bot.servers.refreshed_at.lock() = Some(Instant::now());
    let thread_bot = bot.clone();
    let spawned = std::thread::Builder::new()
        .name("Turu Servers".into())
        .spawn(move || {
            if get_servers(&thread_bot, false).is_empty() {
                let listed = server_list(&thread_bot).unwrap_or_default();
                if !listed.is_empty() {
                    *thread_bot.servers.listed.lock() = listed;
                }
            }
            thread_bot
                .servers
                .refreshing
                .store(false, Ordering::Release);
        });
    if spawned.is_err() {
        bot.servers.refreshing.store(false, Ordering::Release);
    }
}

/// VibeSkua `ServerList`: `serialCmd.servers`, the servers the game's login screen lists.
pub fn server_list(bot: &Bot) -> BotResult<Vec<Server>> {
    Ok(bot.flash.get_opt("serialCmd.servers")?.unwrap_or_default())
}

/// `sfc.isConnected` (false without `sfc`).
pub fn is_connected(bot: &Bot) -> BotResult<bool> {
    if bot.flash.is_null("sfc")? {
        return Ok(false);
    }
    bot.flash.get_or("sfc.isConnected", false)
}

/// VibeSkua `Player.Kicked`: the login screen shows its warning.
pub fn kicked(bot: &Bot) -> BotResult<bool> {
    bot.flash.call_bool("isKicked", vec![])
}

fn password(bot: &Bot) -> BotResult<String> {
    Ok(bot
        .flash
        .get_static::<String>("loginInfo.strPassword")?
        .unwrap_or_default())
}

/// VibeSkua `CachedUsername`: the `setLoginInfo` username, else the game's.
pub fn cached_username(bot: &Bot) -> BotResult<Option<String>> {
    if let Some((username, _)) = &*bot.servers.login_info.lock()
        && !username.trim().is_empty()
    {
        return Ok(Some(username.clone()));
    }
    let username = player::username(bot)?;
    Ok((!username.trim().is_empty() && username != "loginInfo.strUsername").then_some(username))
}

/// The password `username` logged in with: the `setLoginInfo` one, else the game's login screen's.
/// `None` when both are another account's (the login screen remembers the last one typed there,
/// whoever plays now).
pub fn password_of(bot: &Bot, username: &str) -> BotResult<Option<String>> {
    let same = |name: &str| name.trim().eq_ignore_ascii_case(username.trim());
    if let Some((name, password)) = &*bot.servers.login_info.lock()
        && same(name)
        && !password.is_empty()
    {
        return Ok(Some(password.clone()));
    }
    let shown = bot.flash.get_static::<String>("loginInfo.strUsername")?;
    if !shown.is_some_and(|name| same(&name)) {
        return Ok(None);
    }
    Ok(Some(password(bot)?).filter(|p| !p.is_empty() && p != "loginInfo.strPassword"))
}

/// The `setLoginInfo` username, without asking the game (callable from any thread).
pub fn login_name(bot: &Bot) -> Option<String> {
    bot.servers
        .login_info
        .lock()
        .as_ref()
        .map(|(username, _)| username.clone())
        .filter(|u| !u.trim().is_empty())
}

pub fn set_login_info(bot: &Bot, username: &str, password: &str) {
    bot.state.lock().note_username(username);
    *bot.servers.login_info.lock() = Some((username.to_owned(), password.to_owned()));
}

fn set_intentional(bot: &Bot, value: bool) {
    bot.state.lock().intentional_logout = value;
}

/// VibeSkua `Login(username, password)`: the game's `login`.
pub fn login(bot: &Bot, username: &str, password: &str) -> BotResult<()> {
    {
        let mut state = bot.state.lock();
        state.intentional_logout = false;
        // The bot's login, not one from the server list by hand.
        state.hand_login = false;
        state.note_username(username);
    }
    bot.flash
        .call_game_function("login", vec![username.into(), password.into()])
}

/// `Login(username, password)` that relogins also use from now on (`setLoginInfo`). Turu: the
/// game's remembered `loginInfo` is the login screen's account (the one it remembers, or the
/// last one typed there), so after the bot logged in another account (`bot.army.login`), a
/// relogin with it logged in the wrong account.
pub fn login_as(bot: &Bot, username: &str, password: &str) -> BotResult<()> {
    set_login_info(bot, username, password);
    login(bot, username, password)
}

/// VibeSkua `Login()`: logs in with the game's remembered `loginInfo`.
pub fn login_again(bot: &Bot) -> BotResult<()> {
    let (username, password) = (player::username(bot)?, password(bot)?);
    login(bot, &username, &password)
}

/// The login relogins use: `setLoginInfo`'s, else the game's.
fn login_for_relogin(bot: &Bot) -> BotResult<()> {
    let info = bot.servers.login_info.lock().clone();
    match info {
        Some((username, password)) => login(bot, &username, &password),
        None => login_again(bot),
    }
}

/// VibeSkua `Logout()`: the game's `logout`, then back to the login screen. An intentional
/// logout: auto-relogin doesn't bring you back.
pub fn logout(bot: &Bot) -> BotResult<()> {
    // VibeSkua sets this after `game.logout`; before it, the `logout` packet the call sends
    // can't be taken for a disconnect.
    set_intentional(bot, true);
    cancel_relogin(bot);
    bot.flash.call_game_function("logout", vec![])?;
    disconnect_to_login(bot);
    Ok(())
}

/// VibeSkua `DisconnectForRelogin`: back to the login screen without an intentional logout.
pub fn disconnect_for_relogin(bot: &Bot) {
    set_intentional(bot, false);
    disconnect_to_login(bot);
}

/// Back to the login screen, leaving `intentional_logout` as it is.
///
/// Turu: a login under way disconnects with this, not VibeSkua's `DisconnectForRelogin`: a Logout
/// clicked while it waited on the game was cleared by the disconnect that followed, and the
/// watchdog relogged a player who had logged out on purpose.
fn disconnect_to_login(bot: &Bot) {
    let flash = &bot.flash;
    let reset = flash.call("resetConnectionState", vec![]).is_ok();
    if is_connected(bot).unwrap_or(false) {
        let _ = flash.call_game_function("sfc.disconnect", vec![]);
    }
    let _ = flash.call("killLoginModals", vec![]);
    let login = flash
        .call_game_function("gotoAndPlay", vec!["Login".into()])
        .is_ok();
    // The session ends here, whether or not a `Logout` is sent for it (not during a relogin),
    // once the game was reached: a Stop fails these calls on the script thread, and the game,
    // still logged in, must keep its guild roster.
    if reset || login {
        bot.guild.end_session();
    }
}

/// Where a wait runs: the script thread (Stop ends it) or the relogin thread (`cancel` ends it).
pub struct Ctx<'a> {
    bot: &'a Bot,
    cancel: Option<Arc<AtomicBool>>,
}

impl<'a> Ctx<'a> {
    /// For calls from scripts: only Stop ends the waits.
    pub fn new(bot: &'a Bot) -> Self {
        Self { bot, cancel: None }
    }

    fn check(&self) -> BotResult<()> {
        self.bot.control.check()?;
        if self
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Acquire))
        {
            return Err(BotError::Stopped);
        }
        Ok(())
    }

    fn sleep(&self, ms: u64) -> BotResult<()> {
        let control = &self.bot.control;
        let deadline = control.now() + Duration::from_millis(ms);
        loop {
            self.check()?;
            let left = deadline.since(control.now());
            if left.is_zero() {
                return Ok(());
            }
            // In slices: a relogin thread's cancel is only looked at between them.
            self.bot.sleep((left.as_millis() as u64).clamp(1, 100))?;
        }
    }

    /// VibeSkua `Wait.ForTrue(predicate, tries)`: 100 ms tries; errors count as false.
    fn wait_for(
        &self,
        mut predicate: impl FnMut() -> BotResult<bool>,
        tries: i64,
    ) -> BotResult<bool> {
        let mut i = 0;
        loop {
            self.check()?;
            match predicate() {
                Ok(true) => return Ok(true),
                Err(BotError::Stopped) => return Err(BotError::Stopped),
                _ => {}
            }
            if i >= tries {
                return Ok(false);
            }
            i += 1;
            self.sleep(100)?;
        }
    }
}

fn in_world(bot: &Bot) -> bool {
    player::playing(bot).unwrap_or(false) && player::world_loaded(bot).unwrap_or(false)
}

fn login_tries(bot: &Bot) -> i64 {
    (bot.opts().login_timeout / 100).into()
}

/// After a connect: waits for the world (VibeSkua `LoginTimeout / 100` tries).
fn wait_for_world(ctx: &Ctx) -> BotResult<bool> {
    set_intentional(ctx.bot, false);
    ctx.wait_for(|| Ok(in_world(ctx.bot)), login_tries(ctx.bot))?;
    Ok(player::playing(ctx.bot).unwrap_or(false))
}

/// VibeSkua `ConnectIP(ip[, port])`: the game's `connectTo`, then waits for the world.
pub fn connect_ip(ctx: &Ctx, ip: &str, port: Option<i64>) -> BotResult<bool> {
    let mut args = vec![ip.into()];
    if let Some(port) = port {
        args.push(port.into());
    }
    ctx.bot.flash.call_game_function("connectTo", args)?;
    wait_for_world(ctx)
}

/// VibeSkua `ConnectToServer`: turu.swf's `connectToServer` (checks the server like the
/// game's server list does), then waits for the world.
fn connect_to_server(ctx: &Ctx, server: &Server) -> BotResult<bool> {
    ctx.bot
        .flash
        .call("connectToServer", vec![server.to_game_json().into()])?;
    wait_for_world(ctx)
}

/// VibeSkua `Connect(serverName)`: the first server on the login screen whose name contains
/// `name`. (VibeSkua passes the IP back to `Connect(string)`, which never connects.)
pub fn connect(ctx: &Ctx, name: &str) -> BotResult<bool> {
    let server = server_list(ctx.bot)?
        .into_iter()
        .find(|s| s.name.contains(name));
    match server {
        Some(server) => connect_ip(ctx, &server.ip, None),
        None => Ok(false),
    }
}

/// A server by name, or a whole server (a script passing `bot.servers.serverList[0]`).
pub enum ServerArg {
    Name(String),
    Server(Server),
}

impl ServerArg {
    fn from_value(value: &Value) -> BotResult<Option<Self>> {
        match value {
            Value::Null => Ok(None),
            Value::String(name) => Ok(Some(Self::Name(name.clone()))),
            Value::Object(_) => serde_json::from_value(value.clone())
                .map(|s| Some(Self::Server(s)))
                .map_err(|e| BotError::InvalidArgument(format!("not a server: {e}"))),
            _ => Err(BotError::InvalidArgument(
                "a server must be a name or a server object".into(),
            )),
        }
    }
}

/// VibeSkua `Reconnect`: logs in again, waits `login_delay` ms and connects.
pub fn reconnect(ctx: &Ctx, server: &ServerArg, login_delay: u64) -> BotResult<bool> {
    login_again(ctx.bot)?;
    ctx.sleep(login_delay)?;
    match server {
        ServerArg::Name(name) => connect(ctx, name),
        ServerArg::Server(server) => connect_ip(ctx, &server.ip, None),
    }
}

fn relogin_log(bot: &Bot, message: impl AsRef<str>) {
    bot.log(format!("[Relogin] {}", message.as_ref()));
}

/// Why a server can't be used for a relogin (VibeSkua `GetBlacklistReason`). Turu: unlike
/// VibeSkua, a full server only rules itself out for a non-member: the game lets members into a server
/// past its player limit, and a login asked for Artix went to another server whenever Artix
/// was full, which it mostly is. While the account isn't known yet (the first login) it counts
/// as a member's; a non-member is then told "Server is full" and moves on at once.
pub fn blacklist_reason(server: &Server, non_member: bool) -> Option<&'static str> {
    if server.name.trim().is_empty() || server.ip.trim().is_empty() {
        Some("invalid")
    } else if !server.online {
        Some("offline")
    } else if server.name.to_lowercase().contains("test") {
        Some("test server")
    } else if non_member && server.max_players > 0 && server.player_count >= server.max_players {
        Some("full")
    } else if server.upgrade && non_member {
        Some("member-only")
    } else {
        None
    }
}

/// VibeSkua `IsNonMemberAccount`.
fn is_non_member(bot: &Bot) -> bool {
    if let Ok(Some(days)) = bot.flash.get_static::<i64>("objLogin.iUpgDays") {
        return days < 0;
    }
    if let Ok(Some(days)) = bot.flash.get_opt::<i64>("world.myAvatar.objData.iUpgDays") {
        return days < 0;
    }
    false
}

/// VibeSkua `BuildReloginCandidates`: the usable servers of the API list, then of the login
/// screen, once per name.
pub fn relogin_candidates(cached: &[Server], listed: &[Server], non_member: bool) -> Vec<Server> {
    let mut candidates: Vec<Server> = Vec::new();
    for server in cached.iter().chain(listed) {
        if blacklist_reason(server, non_member).is_some()
            || candidates
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(&server.name))
        {
            continue;
        }
        candidates.push(server.clone());
    }
    candidates
}

fn candidates(bot: &Bot) -> Vec<Server> {
    let cached = bot.servers.cached();
    let listed = server_list(bot).unwrap_or_default();
    relogin_candidates(&cached, &listed, is_non_member(bot))
}

/// The options [`select_server`] reads.
pub struct Preferences<'a> {
    /// `AutoReloginAny`: any server but the last one.
    pub any: bool,
    /// `ReloginServer`.
    pub relogin_server: &'a str,
    pub last_ip: &'a str,
    /// `ReloginFallback`: hop to any free server when the chosen ones can't be used.
    pub fallback: bool,
}

impl Preferences<'_> {
    fn with<T>(bot: &Bot, f: impl FnOnce(&Preferences) -> T) -> T {
        let (any, relogin_server, fallback) = {
            let o = bot.opts();
            (
                o.auto_relogin_any,
                o.relogin_server.clone(),
                o.relogin_fallback,
            )
        };
        let last_ip = bot.servers.last_ip();
        f(&Preferences {
            any,
            relogin_server: &relogin_server,
            last_ip: &last_ip,
            fallback,
        })
    }
}

/// VibeSkua `FindByName`. `tried` holds lowercase names.
fn find_by_name<'s>(
    candidates: &'s [Server],
    name: Option<&str>,
    exact: bool,
    tried: Option<&HashSet<String>>,
) -> Option<&'s Server> {
    let name = name.filter(|n| !n.trim().is_empty())?.to_lowercase();
    candidates.iter().find(|s| {
        let server = s.name.to_lowercase();
        let matches = if exact {
            server == name
        } else {
            server.contains(&name)
        };
        matches && tried.is_none_or(|t| !t.contains(&server))
    })
}

/// VibeSkua `SelectReloginServer`: the preferred server, else (with `AutoReloginAny`) any
/// other than the last, else `ReloginServer`, else (only with `ReloginFallback`) the first;
/// servers in `attempted` go last, and once all were tried the list starts over. Without the
/// fallback, the preferred and Relogin Server are picked even after a failed attempt, and
/// `None` makes the caller wait and try again.
pub fn select_server(
    candidates: &[Server],
    preferred: Option<&str>,
    attempted: Option<&mut HashSet<String>>,
    prefs: &Preferences,
) -> Option<Server> {
    if candidates.is_empty() {
        return None;
    }
    let empty = HashSet::new();
    if !prefs.fallback {
        let tried = attempted.as_deref().unwrap_or(&empty);
        return find_by_name(candidates, preferred, true, None)
            .or_else(|| {
                prefs
                    .any
                    .then(|| {
                        candidates
                            .iter()
                            .filter(|s| !tried.contains(&s.name.to_lowercase()))
                            .find(|s| s.ip != prefs.last_ip)
                    })
                    .flatten()
            })
            .or_else(|| find_by_name(candidates, Some(prefs.relogin_server), true, None))
            .cloned();
    }
    {
        let tried = attempted.as_deref().unwrap_or(&empty);
        let untried = |s: &&Server| !tried.contains(&s.name.to_lowercase());
        let found = find_by_name(candidates, preferred, true, Some(tried))
            .or_else(|| {
                prefs
                    .any
                    .then(|| {
                        candidates
                            .iter()
                            .filter(untried)
                            .find(|s| s.ip != prefs.last_ip)
                    })
                    .flatten()
            })
            .or_else(|| find_by_name(candidates, Some(prefs.relogin_server), true, Some(tried)))
            .or_else(|| candidates.iter().find(untried));
        if let Some(server) = found {
            return Some(server.clone());
        }
    }
    if let Some(attempted) = attempted {
        attempted.clear();
    }
    find_by_name(candidates, preferred, true, None)
        .or_else(|| {
            prefs
                .any
                .then(|| candidates.iter().find(|s| s.ip != prefs.last_ip))
                .flatten()
        })
        .or_else(|| find_by_name(candidates, Some(prefs.relogin_server), true, None))
        .or_else(|| candidates.first())
        .cloned()
}

/// VibeSkua `SelectReloginServerByName`.
fn select_by_name(
    bot: &Bot,
    name: &str,
    exact: bool,
    mut attempted: Option<&mut HashSet<String>>,
) -> Option<Server> {
    let candidates = candidates(bot);
    if let Some(server) = find_by_name(&candidates, Some(name), exact, attempted.as_deref()) {
        return Some(server.clone());
    }
    Preferences::with(bot, |prefs| {
        select_server(&candidates, Some(name), attempted.take(), prefs)
    })
}

fn select(bot: &Bot) -> Option<Server> {
    let candidates = candidates(bot);
    Preferences::with(bot, |prefs| select_server(&candidates, None, None, prefs))
}

/// VibeSkua `RefreshServersSync`: fetches the list unless it's cached.
fn refresh_servers(bot: &Bot) {
    if bot.servers.cached.lock().is_empty() {
        let n = get_servers(bot, true).len();
        relogin_log(
            bot,
            format!("Refreshed server list ({n} servers from API)."),
        );
    }
}

/// Turns auto-relogin off while a script relogs (VibeSkua's `autoRelogSwitch`), and back.
struct AutoReloginOff<'a> {
    bot: &'a Bot,
    was: bool,
}

impl<'a> AutoReloginOff<'a> {
    fn new(bot: &'a Bot) -> Self {
        let was = std::mem::replace(&mut bot.options.write().auto_relogin, false);
        Self { bot, was }
    }
}

impl Drop for AutoReloginOff<'_> {
    fn drop(&mut self) {
        self.bot.options.write().auto_relogin = self.was;
    }
}

/// The start of every scripted relogin: log out (not intentionally) and log in again.
fn log_out_and_in(ctx: &Ctx) -> BotResult<()> {
    let bot = ctx.bot;
    // Turu: a Stop already made logs nothing out: no `Logout` for a session that goes on.
    ctx.check()?;
    // VibeSkua's LogoutRequestedMessage cancels an auto-relogin.
    cancel_relogin(bot);
    bot.events.emit(BotEvent::Logout);
    disconnect_for_relogin(bot);
    bot.state.lock().stats.relogins += 1;
    // Turu: VibeSkua logs in at once, but `gotoAndPlay("Login")` takes effect on the client's
    // next frame (half a second later headless, at 2 frames a second) and a `login` before it is
    // lost: the server list never came and the relogin timed out (in game, 2026-11-27; with 1 s
    // between them it worked). Wait for the login screen, up to 5 s.
    ctx.wait_for(|| Ok(login_screen_shown(bot)), 50)?;
    login_for_relogin(bot)
}

/// The login screen is up (`mcLogin` shown): a `login` now is taken.
fn login_screen_shown(bot: &Bot) -> bool {
    bot.flash.get_or("mcLogin.visible", false).unwrap_or(false)
}

/// Waits for the world after a relogin's connect and logs how it went.
fn finish_relogin(ctx: &Ctx, success: &str, failure: &str) -> BotResult<bool> {
    ctx.wait_for(|| Ok(in_world(ctx.bot)), login_tries(ctx.bot))?;
    let connected = player::playing(ctx.bot).unwrap_or(false);
    relogin_log(ctx.bot, if connected { success } else { failure });
    Ok(connected)
}

fn load_policy_and_clear(bot: &Bot, ip: &str, port: i64) {
    let _ = bot
        .flash
        .call("loadPolicyFile", vec![ip.into(), port.into()]);
    let _ = bot.flash.call("killLoginModals", vec![]);
}

/// VibeSkua `Relogin(Server)`: logs out and back in on `server` (or the best other one when
/// it can't be used, or none was given).
pub fn relogin(ctx: &Ctx, server: Option<Server>) -> BotResult<bool> {
    let bot = ctx.bot;
    refresh_servers(bot);
    let non_member = is_non_member(bot);
    let server = server.filter(|s| match blacklist_reason(s, non_member) {
        Some(reason) => {
            relogin_log(
                bot,
                format!("Skipping requested server {} ({reason}).", s.name),
            );
            false
        }
        None => true,
    });
    match server.or_else(|| select(bot)) {
        Some(server) => relogin_ip(ctx, &server.ip),
        None => {
            relogin_log(bot, "No eligible relogin server found.");
            Ok(false)
        }
    }
}

/// VibeSkua `ReloginIP`.
pub fn relogin_ip(ctx: &Ctx, ip: &str) -> BotResult<bool> {
    let bot = ctx.bot;
    if ip.trim().is_empty() {
        relogin_log(bot, "Cannot relogin: empty server IP.");
        return Ok(false);
    }
    let _off = AutoReloginOff::new(bot);
    relogin_log(bot, format!("Relogging using IP {ip}."));
    cancel_relogin(bot);
    ctx.sleep(2000)?;
    log_out_and_in(ctx)?;
    relogin_log(
        bot,
        format!("Waiting for server list screen before connecting to IP {ip}..."),
    );
    if !wait_for_server_list(ctx)? {
        relogin_log(
            bot,
            format!("Authentication timed out or froze while connecting to IP {ip}."),
        );
        return Ok(false);
    }
    ctx.sleep(100)?;
    load_policy_and_clear(bot, ip, DEFAULT_PORT);
    connect_ip(ctx, ip, None)?;
    finish_relogin(ctx, "Relogin by IP successful.", "Relogin by IP failed.")
}

/// VibeSkua `Relogin(serverName)`: the first usable server whose name contains `name`, else
/// the best other one.
pub fn relogin_named(ctx: &Ctx, name: &str) -> BotResult<bool> {
    let bot = ctx.bot;
    refresh_servers(bot);
    let lower = name.to_lowercase();
    let requested = bot
        .servers
        .cached()
        .into_iter()
        .chain(server_list(bot).unwrap_or_default())
        .find(|s| s.name.to_lowercase().contains(&lower));
    if let Some(requested) = requested
        && let Some(reason) = blacklist_reason(&requested, is_non_member(bot))
    {
        relogin_log(
            bot,
            format!(
                "Server {} is excluded ({reason}), selecting fallback.",
                requested.name
            ),
        );
    }
    let Some(server) = select_by_name(bot, name, false, None).or_else(|| select(bot)) else {
        relogin_log(bot, "No eligible relogin server found.");
        return Ok(false);
    };
    let _off = AutoReloginOff::new(bot);
    relogin_log(
        bot,
        format!(
            "Relogging on server {} [{}/{}].",
            server.name, server.player_count, server.max_players
        ),
    );
    log_out_and_in(ctx)?;
    relogin_log(
        bot,
        format!(
            "Waiting for server list screen before connecting to {}...",
            server.name
        ),
    );
    if !wait_for_server_list(ctx)? {
        relogin_log(
            bot,
            format!(
                "Authentication timed out or froze while connecting to {}.",
                server.name
            ),
        );
        return Ok(false);
    }
    ctx.sleep(100)?;
    let port = if server.port > 0 {
        server.port
    } else {
        DEFAULT_PORT
    };
    load_policy_and_clear(bot, &server.ip, port);
    connect_to_server(ctx, &server)?;
    finish_relogin(
        ctx,
        &format!("Relogin successful on {}.", server.name),
        &format!("Relogin failed on {}.", server.name),
    )
}

/// Turu: a login that isn't an auto-relogin (the command-line login, a script's or the control
/// API's `ensureRelogin`) counts as one while it runs. Its retries disconnect, and the game's
/// `connectionLost` that follows started an auto-relogin of its own (VibeSkua's rule: only
/// `_waitForLogin` holds it back), which fought this login over the tab: seven tabs logging in
/// at once kept logging in and out, on two servers. (Scripted relogins turn auto-relogin off.)
struct LoginUnderWay<'a> {
    bot: &'a Bot,
    marked: bool,
}

impl<'a> LoginUnderWay<'a> {
    fn new(bot: &'a Bot) -> Self {
        let marked = !bot.servers.waiting_for_login.swap(true, Ordering::AcqRel);
        Self { bot, marked }
    }
}

impl Drop for LoginUnderWay<'_> {
    fn drop(&mut self) {
        // Unless an auto-relogin started meanwhile (after a cancel): it clears the flag itself.
        if self.marked && self.bot.servers.cancel.lock().is_none() {
            self.bot
                .servers
                .waiting_for_login
                .store(false, Ordering::Release);
        }
    }
}

/// Turu: where an auto-relogin logs back in: `ReloginServer` (or with `AutoReloginAny`, another
/// server) when set, else the server you were on, else the one the last login asked for.
/// VibeSkua takes the first server of the list then, which put accounts on whatever server
/// came first.
fn reconnect_target(bot: &Bot) -> Option<String> {
    let (any, relogin_server) = {
        let o = bot.opts();
        (o.auto_relogin_any, o.relogin_server.clone())
    };
    if any || !relogin_server.trim().is_empty() {
        return None;
    }
    [
        bot.servers.last_name(),
        bot.servers.requested.lock().clone(),
    ]
    .into_iter()
    .find(|name| !name.trim().is_empty())
}

/// VibeSkua `EnsureRelogin([serverName])`: logs in (up to `ReloginTries` attempts, trying other
/// servers) unless you're already playing. Log out first.
pub fn ensure_relogin(ctx: &Ctx, name: Option<&str>) -> BotResult<bool> {
    let bot = ctx.bot;
    let _under_way = LoginUnderWay::new(bot);
    if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
        *bot.servers.requested.lock() = name.to_owned();
    }
    // Turu: VibeSkua clears it here for an auto-relogin too. That one only starts with it clear:
    // set since, it's a Logout clicked meanwhile.
    if ctx.cancel.is_none() {
        set_intentional(bot, false);
    }
    get_servers(bot, true);
    ctx.check()?;
    let server = name
        .and_then(|n| select_by_name(bot, n, true, None))
        .or_else(|| select(bot));
    let fallback = bot.opts().relogin_fallback;
    let preferred = match (&server, fallback) {
        (Some(server), true) => server.name.clone(),
        (None, true) => {
            relogin_log(
                bot,
                match name {
                    Some(n) => {
                        format!("No eligible servers available for requested relogin target {n}.")
                    }
                    None => "No eligible servers available for auto relogin.".into(),
                },
            );
            return Ok(false);
        }
        // Without the fallback the requested (or Relogin) server stays the target for every
        // retry, usable now or not.
        (_, false) => name
            .map(str::to_owned)
            .or_else(|| server.as_ref().map(|s| s.name.clone()))
            .unwrap_or_else(|| bot.opts().relogin_server.clone()),
    };
    relogin_log(
        bot,
        match (name, &server) {
            (Some(n), Some(server)) => format!(
                "Auto relogin started for target {n}. Preferred server: {}.",
                server.name
            ),
            (None, Some(server)) => {
                format!("Auto relogin started. Preferred server: {}.", server.name)
            }
            (Some(n), None) => format!(
                "Requested relogin target {n} is not eligible right now; retrying until it is or the tries run out."
            ),
            (None, None) => format!(
                "Relogin server {preferred} is not eligible right now; retrying until it is or the tries run out."
            ),
        },
    );
    ensure_login(ctx, &preferred)
}

/// VibeSkua `WaitReloginDelay`: `ReloginTryDelay` plus 400-1000 ms.
fn relogin_delay(ctx: &Ctx) -> BotResult<()> {
    let delay = ctx.bot.opts().relogin_try_delay;
    if delay <= 0 {
        return Ok(());
    }
    ctx.sleep(delay as u64 + jitter(400, 1000))
}

fn jitter(min: u64, max: u64) -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as u64);
    min + nanos % (max - min)
}

/// `mcConnDetail.txtDetail.text`, the loading screen's message ("null" when it's not shown).
pub fn conn_detail(bot: &Bot) -> String {
    if bot.flash.is_null("mcConnDetail.stage").unwrap_or(true) {
        return "null".into();
    }
    bot.flash
        .get_or("mcConnDetail.txtDetail.text", "null".to_owned())
        .unwrap_or_else(|_| "null".into())
}

/// VibeSkua `EnsureLogin`.
fn ensure_login(ctx: &Ctx, preferred: &str) -> BotResult<bool> {
    let bot = ctx.bot;
    let max = bot.opts().relogin_tries;
    let mut tries = 0;
    let mut attempted = HashSet::new();
    // Turu: servers that said they're full during this login (the list's counts lag behind).
    let mut full: HashSet<String> = HashSet::new();
    let preferred = Some(preferred.to_owned());
    while !player::playing(bot).unwrap_or(false) && tries < max {
        ctx.check()?;
        tries += 1;
        let n = get_servers(bot, true).len();
        relogin_log(
            bot,
            format!("Attempt {tries}/{max}: refreshed server list ({n} servers)."),
        );
        let mut candidates = candidates(bot);
        if candidates
            .iter()
            .all(|s| full.contains(&s.name.to_lowercase()))
        {
            // All of them were full: their counts may have dropped since.
            full.clear();
        }
        candidates.retain(|s| !full.contains(&s.name.to_lowercase()));
        // Turu: the requested server is tried again while it's usable (VibeSkua drops it after
        // a failed attempt and takes the first server of the list, so a burst of logins that
        // timed out scattered the accounts over servers).
        if let Some(preferred) = &preferred {
            attempted.remove(&preferred.to_lowercase());
        }
        let target = Preferences::with(bot, |prefs| {
            select_server(
                &candidates,
                preferred.as_deref(),
                Some(&mut attempted),
                prefs,
            )
        });
        let Some(target) = target else {
            relogin_log(
                bot,
                format!("Attempt {tries}/{max}: no eligible servers available."),
            );
            if tries < max {
                relogin_delay(ctx)?;
            }
            continue;
        };
        attempted.insert(target.name.to_lowercase());
        relogin_log(
            bot,
            format!(
                "Attempt {tries}/{max}: trying {} [{}/{}].",
                target.name, target.player_count, target.max_players
            ),
        );

        let mut disconnected = false;
        // Tear the last session down, and give the server time to drop it.
        if is_connected(bot).unwrap_or(false) || tries > 1 {
            disconnect_to_login(bot);
            disconnected = true;
            let (safe, delay) = {
                let o = bot.opts();
                (o.safe_relogin, o.relogin_try_delay)
            };
            let backoff = if safe {
                (10000 + (tries - 2) * 3000).max(delay)
            } else {
                delay.max(4000)
            };
            relogin_log(
                bot,
                format!(
                    "Waiting {:.1}s ghost session backoff before attempt {tries}...",
                    backoff as f64 / 1000.0
                ),
            );
            ctx.sleep(backoff.max(0) as u64)?;
        }

        // Turu: like `log_out_and_in`, `gotoAndPlay("Login")` takes effect on the client's next
        // frame (up to 500 ms later at 2 FPS in the background) and a `login` call before
        // `mcLogin` is visible is silently lost. Also reset to the Login frame if `mcConnDetail`
        // is still up (e.g. session-restore failure or direct `ensure_relogin`).
        if !login_screen_shown(bot) || (!disconnected && conn_detail(bot) != "null") {
            if !disconnected {
                disconnect_to_login(bot);
            }
            ctx.wait_for(|| Ok(login_screen_shown(bot)), 50)?;
        }

        login_for_relogin(bot)?;
        relogin_log(
            bot,
            format!("Attempt {tries}/{max}: waiting for server list screen."),
        );
        if !wait_for_server_list(ctx)? {
            relogin_log(
                bot,
                format!("Attempt {tries}/{max}: server list screen not ready."),
            );
            if tries < max {
                relogin_delay(ctx)?;
            }
            continue;
        }

        let port = if target.port > 0 {
            target.port
        } else {
            DEFAULT_PORT
        };
        load_policy_and_clear(bot, &target.ip, port);
        // The last attempt's message may still be up for a moment: it isn't this server's.
        let stale = conn_detail(bot);
        let clicked = bot
            .flash
            .call_bool("clickServer", vec![target.name.as_str().into()])
            .unwrap_or(false);
        if !clicked {
            relogin_log(
                bot,
                format!(
                    "Server {} button not clickable in UI, initiating direct bridge connection to {}:{port}...",
                    target.name, target.ip
                ),
            );
            let direct = bot
                .flash
                .call("connectToServer", vec![target.to_game_json().into()]);
            if direct.is_err() {
                let port = (target.port > 0).then_some(target.port);
                let mut args = vec![target.ip.as_str().into()];
                args.extend(port.map(crate::FlashArg::from));
                bot.flash.call_game_function("connectTo", args)?;
            }
        }

        // At most 15 s for the world, so a stuck load doesn't hang the relogin.
        let deadline = bot.control.now() + Duration::from_millis(server_list_timeout(bot));
        while !in_world(bot) && bot.control.now() < deadline {
            let detail = conn_detail(bot);
            let fresh = if detail == stale { "null" } else { &detail };
            let lower = fresh.to_ascii_lowercase();
            if ["lost", "banned", "closed"]
                .iter()
                .any(|w| lower.contains(w))
            {
                relogin_log(
                    bot,
                    format!("Connection dropped during world entry: {fresh}"),
                );
                break;
            }
            // Turu: a full server says so (the loading screen's "Server is full. Try another
            // server" after the click, or the login screen's "Server is Full!" dialog): try
            // another at once instead of waiting out the timeout.
            if let Some(message) = full_message(bot, fresh) {
                relogin_log(
                    bot,
                    format!(
                        "{} is full ('{message}'). Trying another server.",
                        target.name
                    ),
                );
                let _ = bot.flash.call("killLoginModals", vec![]);
                full.insert(target.name.to_lowercase());
                break;
            }
            ctx.sleep(250)?;
        }
        if in_world(bot) {
            relogin_log(
                bot,
                format!("Connected successfully to {}. World loaded.", target.name),
            );
            return Ok(true);
        }
        // Turu: what the world check saw, to tell a login that never got in from one the check
        // missed.
        relogin_log(
            bot,
            format!(
                "Attempt {tries}/{max} failed on {} (connected: {}, avatar state: {}, world: {}). \
                 Watchdog aborting attempt.",
                target.name,
                describe(player::logged_in(bot)),
                describe(player::state(bot)),
                describe(player::world_loaded(bot)),
            ),
        );
        disconnect_to_login(bot);
        if tries < max {
            relogin_delay(ctx)?;
        }
    }
    let playing = player::playing(bot).unwrap_or(false);
    if !playing {
        relogin_log(bot, "Unable to reconnect within configured retries.");
    }
    Ok(playing)
}

/// The loading screen's message or the login screen's dialog when it says the server is full.
fn full_message(bot: &Bot, detail: &str) -> Option<String> {
    let is_full = |text: &str| text.to_lowercase().contains("full");
    if is_full(detail) {
        return Some(detail.to_owned());
    }
    let modal = bot
        .flash
        .call_str("getActiveModalMessage", vec![])
        .unwrap_or_default();
    let modal = modal.trim();
    (modal != "null" && is_full(modal)).then(|| modal.to_owned())
}

/// A read of the game for the log: its value, or why it failed.
fn describe<T: std::fmt::Display>(read: BotResult<T>) -> String {
    match read {
        Ok(value) => value.to_string(),
        Err(e) => format!("unreadable ({e})"),
    }
}

/// `LoginTimeout`, at most 15 s.
fn server_list_timeout(bot: &Bot) -> u64 {
    let timeout = bot.opts().login_timeout;
    if timeout > 0 {
        timeout.min(15000) as u64
    } else {
        15000
    }
}

fn server_list_ready(bot: &Bot) -> bool {
    let flash = &bot.flash;
    flash.get_or("mcLogin.visible", false).unwrap_or(false)
        && !flash.is_null("mcLogin.sl.iList").unwrap_or(true)
        && flash
            .get_or::<i64>("mcLogin.sl.iList.numChildren", 0)
            .unwrap_or(0)
            > 0
        && server_list(bot)
            .unwrap_or_default()
            .iter()
            .any(|s| !s.name.trim().is_empty() && !s.ip.trim().is_empty())
}

/// VibeSkua `WaitForServerListReady`: after `login`, waits (at most 15 s) for the server list.
/// A login error dialog fails it at once; a ban ends the relogin.
fn wait_for_server_list(ctx: &Ctx) -> BotResult<bool> {
    let bot = ctx.bot;
    let deadline = bot.control.now() + Duration::from_millis(server_list_timeout(bot));
    while bot.control.now() < deadline {
        ctx.check()?;
        let modal = bot
            .flash
            .call_str("getActiveModalMessage", vec![])
            .unwrap_or_default();
        let modal = modal.trim();
        if !modal.is_empty() && modal != "null" {
            let lower = modal.to_lowercase();
            // A lockout's dialog stays on screen so you can read why (VibeSkua c8e1fb9); any
            // other login warning is cleared.
            if lower.contains("banned") || lower.contains("disabled") {
                relogin_log(
                    bot,
                    format!(
                        "FATAL: Account lockout detected ('{modal}'). Halting auto re-login loop."
                    ),
                );
                set_intentional(bot, true);
                // VibeSkua swallows this and tries again; with the account locked that's no use.
                return Err(BotError::Other(format!("account lockout: {modal}")));
            }
            relogin_log(
                bot,
                format!("Login modal warning detected: '{modal}'. Clearing dialog."),
            );
            let _ = bot.flash.call("killLoginModals", vec![]);
            return Ok(false);
        }
        if server_list_ready(bot) {
            let _ = bot.flash.call("loadPolicyFiles", vec![]);
            return Ok(true);
        }
        ctx.sleep(250)?;
    }
    if server_list_ready(bot) {
        let _ = bot.flash.call("loadPolicyFiles", vec![]);
        return Ok(true);
    }
    relogin_log(
        bot,
        "Server list screen failed to load (authentication timeout or modal lock). Resetting login UI.",
    );
    let _ = bot.flash.call("killLoginModals", vec![]);
    let _ = bot.flash.call("resetConnectionState", vec![]);
    let _ = bot
        .flash
        .call_game_function("gotoAndPlay", vec!["Login".into()]);
    Ok(false)
}

/// VibeSkua `CancelRelogin`: ends a running auto-relogin.
pub fn cancel_relogin(bot: &Bot) {
    if let Some(cancel) = bot.servers.cancel.lock().take() {
        cancel.store(true, Ordering::Release);
    }
    bot.servers
        .waiting_for_login
        .store(false, Ordering::Release);
}

/// VibeSkua `BeginLogout`: unless auto-relogin is off, one is already running or the logout
/// was intentional, stops the script, waits, logs back in and restarts the script if it was
/// running. The work runs on a "Relogin" thread, so this can be called from anywhere (also
/// from `Bot::on_flash_call`). Returns `true` if a relogin thread was spawned.
pub fn begin_logout(bot: &Arc<Bot>, logout_notified: bool) -> bool {
    // A script holding the options lock only delays the check to the relogin thread.
    if bot.options.try_read().is_some_and(|o| !o.auto_relogin) || {
        let state = bot.state.lock();
        // Turu: a login from the server list that didn't get in is the user's to retry.
        state.intentional_logout || (state.hand_login && !state.in_game)
    } {
        return false;
    }
    if bot.servers.waiting_for_login.swap(true, Ordering::SeqCst) {
        return false;
    }
    // A Stop from an earlier relogin is forgotten now, before a Stop can come for this one.
    bot.runs.forget_abandoned();
    let cancel = Arc::new(AtomicBool::new(false));
    *bot.servers.cancel.lock() = Some(cancel.clone());
    let thread_bot = bot.clone();
    let thread_cancel = cancel.clone();
    let spawned = std::thread::Builder::new()
        .name("Relogin".into())
        .spawn(move || {
            let bot = thread_bot;
            // The script this relogin stops (and may start again): its run, as it was.
            let mut stopped = None;
            let restart = match auto_relogin(&bot, logout_notified, &thread_cancel, &mut stopped) {
                Ok(restart) => restart,
                Err(BotError::Stopped) => {
                    bot.log("Auto re-login cancelled.");
                    false
                }
                Err(e) => {
                    bot.log(format!("Auto re-login failed: {e}"));
                    false
                }
            };
            // Cancelled after it decided to restart (a Stop meanwhile): don't.
            let restart = restart && !thread_cancel.load(Ordering::Acquire);
            if restart {
                bot.runs.restart_pending(true);
            } else if let Some(run) = &stopped {
                // The script it stopped won't start again: its run ends here, once it has
                // stopped (a cancel can come while that run is still stopping), and before this
                // relogin is over, so a newer one can't be mistaken for it.
                let waited = std::time::Instant::now();
                let still = || {
                    bot.runs
                        .of(crate::journal::RunKind::Script)
                        .is_some_and(|r| r.id == run.id)
                };
                while still() && waited.elapsed() < Duration::from_secs(30) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                crate::runs::relogin_gave_up(&bot, Some(run.id));
            }
            finish_auto_relogin(&bot, &thread_cancel);
            if restart {
                restart_script(&bot, stopped.as_ref());
                bot.runs.restart_pending(false);
            }
        });
    if spawned.is_err() {
        finish_auto_relogin(bot, &cancel);
        return false;
    }
    true
}

/// Another round of relogin attempts is wanted: Retry Relogin is on and nobody logged out on
/// purpose. Auto Relogin isn't read again: it was on when the relogin began, and the script it
/// stopped turned it off (`reset_after_script`, VibeSkua's `ScriptStopped`).
fn retry_relogin(bot: &Bot) -> bool {
    let wanted = bot.opts().retry_relogin;
    wanted && !bot.state.lock().intentional_logout
}

fn finish_auto_relogin(bot: &Bot, cancel: &Arc<AtomicBool>) {
    let mut current = bot.servers.cancel.lock();
    if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, cancel)) {
        *current = None;
        bot.servers
            .waiting_for_login
            .store(false, Ordering::Release);
    }
}

/// Turu: with Retry Relogin on, the waits (minutes) before each further round of `ReloginTries`
/// attempts once a round failed; the last repeats. VibeSkua gives up after one round (its
/// `RetryRelogin` is read nowhere), so a network drop of a few minutes ended an unattended run.
const RELOGIN_RETRY_MINUTES: [u64; 4] = [1, 2, 5, 10];

/// VibeSkua `OnLogout` and `Relogin(delay, startScript)`; whether the script it stopped should
/// restart (`restart_script`, once the relogin is over).
fn auto_relogin(
    bot: &Arc<Bot>,
    logout_notified: bool,
    cancel: &Arc<AtomicBool>,
    stopped_run: &mut Option<crate::runs::Run>,
) -> BotResult<bool> {
    if !bot.opts().auto_relogin || bot.state.lock().intentional_logout {
        return Ok(false);
    }
    let ctx = Ctx {
        bot,
        cancel: Some(cancel.clone()),
    };
    // Turu: cancelled before its thread got here (a Stop right after the drop): stop nothing.
    ctx.check()?;
    bot.log("Auto re-login triggered.");
    let was_running = bot.scripts.is_running();
    // The run it stops, read with `was_running` (a script just starting may not have one yet:
    // read again once it has stopped, below).
    let running = was_running
        .then(|| bot.runs.of(crate::journal::RunKind::Script))
        .flatten();
    if !logout_notified {
        bot.events.emit(BotEvent::Logout);
    }
    ctx.check()?;
    // Only now that it will stop it: a relogin cancelled before this stopped nothing.
    *stopped_run = running;
    bot.servers
        .stopping_for_relogin
        .store(was_running, Ordering::Release);
    crate::script::stop(bot);
    let stopped = (|| {
        // Turu: if the script had already entered `script_stopping` (which resets `bot.control`)
        // just before `stopping_for_relogin` was set, re-assert stop after `FORCE_STOP_AFTER`
        // (and periodically thereafter) so an in-flight `scriptStopping` handler cannot deadlock
        // auto-relogin while we still wait for the script thread to exit.
        let mut last_stop = bot.control.now();
        while bot.scripts.is_running() {
            if bot.control.now().since(last_stop) >= crate::script::FORCE_STOP_AFTER {
                bot.control.request_stop();
                last_stop = bot.control.now();
            }
            ctx.sleep(50)?;
        }
        ctx.check()
    })();
    bot.servers
        .stopping_for_relogin
        .store(false, Ordering::Release);
    if was_running && stopped_run.is_none() {
        *stopped_run = bot.runs.suspended();
    }
    stopped?;

    let kicked = kicked(bot).unwrap_or(false);
    // Cancelled during that call: disconnect nothing.
    ctx.check()?;
    bot.events
        .emit(BotEvent::ReloginTriggered { was_kicked: kicked });
    let (safe, delay) = {
        let o = bot.opts();
        (o.safe_relogin, o.relogin_try_delay)
    };
    let delay = match (safe, kicked) {
        (true, true) => 20000,
        (true, false) => delay.max(10000),
        (false, _) => delay.max(800),
    };
    disconnect_to_login(bot);
    bot.log(format!("Waiting {delay}ms for re-login."));
    ctx.sleep(delay as u64)?;

    bot.state.lock().stats.relogins += 1;
    let mut relogged = ensure_relogin(&ctx, reconnect_target(bot).as_deref())?;
    let mut round = 0;
    while !relogged && retry_relogin(bot) {
        let minutes = RELOGIN_RETRY_MINUTES[round.min(RELOGIN_RETRY_MINUTES.len() - 1)];
        round += 1;
        bot.log(format!(
            "Re-login failed; trying again in {minutes} min (Retry Relogin)."
        ));
        bot.servers.retry_waiting.store(true, Ordering::Release);
        let waited = ctx.sleep(minutes * 60_000);
        bot.servers.retry_waiting.store(false, Ordering::Release);
        waited?;
        if player::playing(bot).unwrap_or(false) {
            // Logged in from the game's screen meanwhile.
            relogged = true;
            break;
        }
        if !retry_relogin(bot) {
            break;
        }
        bot.state.lock().stats.relogins += 1;
        relogged = ensure_relogin(&ctx, reconnect_target(bot).as_deref())?;
    }
    ctx.check()?;
    if was_running && !relogged {
        bot.log("Skipping script restart because re-login did not succeed.");
    }
    bot.log(format!(
        "Re-login was {}.",
        if relogged {
            "successful"
        } else {
            "cancelled or unsuccessful"
        }
    ));
    Ok(was_running && relogged)
}

/// Restarts the script the auto-relogin stopped, once the relogin is over (so a drop from now
/// on starts another).
///
/// Turu: Auto Relogin goes back on first. It was on when the relogin began, but stopping the
/// script turned it off (`reset_after_script`, VibeSkua's `ScriptStopped`) and the script only
/// turns it on again once it has started: a drop in between (after a Mac's sleep, the socket
/// can die a second after the relogin) went unhandled, the script found itself logged out and
/// stopped, and `--exit-on-script-stop` quit an unattended run.
///
/// Turu: the run the relogin stopped (`stopped`) resumes, with its number and holder, if it's
/// still suspended for the loaded script. Else an agent's script isn't started again (the user
/// stopped it, it ended by itself, or another script was loaded: the agent's runs are never
/// restarted as the user's), and a user's starts as a new run, as before.
fn restart_script(bot: &Arc<Bot>, stopped: Option<&crate::runs::Run>) {
    // Stopped during the relogin (`/stop`, or the user's Stop of the agent's script).
    if bot.runs.take_abandoned() {
        bot.log("Skipping script restart: it was stopped during the re-login.");
        crate::runs::relogin_gave_up(bot, stopped.map(|r| r.id));
        return;
    }
    // Turu: the engine's own script (the agent's enhance) ended for good; nothing restarts.
    // With no run read (the relogin caught it starting), by how the last script ended.
    let generated = match stopped {
        Some(run) => run
            .path
            .as_deref()
            .is_some_and(|p| crate::script::is_generated(bot, p)),
        None => bot
            .scripts
            .last_end()
            .1
            .is_some_and(|e| crate::script::is_generated(bot, &e.script)),
    };
    if generated {
        bot.log("Skipping script restart: the stopped script was one Turu wrote for one run.");
        crate::runs::relogin_gave_up(bot, stopped.map(|r| r.id));
        return;
    }
    let loaded = bot.scripts.loaded();
    let resume = stopped
        .map(|r| r.id)
        .filter(|&id| bot.runs.can_resume(id, loaded.as_deref()));
    // (Or whoever's run Stop queue ended since the look above: it isn't there to resume either.)
    if resume.is_none()
        && (bot.runs.take_abandoned()
            || stopped.is_some_and(|r| r.holder == crate::runs::Holder::Agent))
    {
        bot.log("Skipping script restart: the script was stopped during the re-login.");
        crate::runs::relogin_gave_up(bot, stopped.map(|r| r.id));
        return;
    }
    bot.options.write().auto_relogin = true;
    let restarted = crate::script::restart_after_relogin(bot, resume);
    // The agent's run was abandoned in between: nothing started; a user's starts afresh.
    let restarted = match restarted {
        Err(_)
            if resume.is_some()
                && !bot.runs.is_abandoned()
                && stopped.is_some_and(|r| r.holder == crate::runs::Holder::User) =>
        {
            crate::script::restart_after_relogin(bot, None)
        }
        other => other,
    };
    if let Err(e) = restarted {
        bot.log(format!("Couldn't restart the script: {e}"));
        crate::runs::relogin_gave_up(bot, stopped.map(|r| r.id));
    }
}

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    let ctx = Ctx::new(bot);
    match name {
        "serverList" => ok(server_list(bot)?),
        "cachedServers" => ok(bot.servers.cached()),
        "getServers" => ok(get_servers(bot, args.bool_or(0, false))),
        "lastIp" => ok(bot.servers.last_ip()),
        "lastName" => ok(bot.servers.last_name()),
        "isIntentionalLogout" => ok(bot.state.lock().intentional_logout),
        "setIntentionalLogout" => {
            set_intentional(bot, args.bool_or(0, false));
            ok(())
        }
        "isConnected" => ok(is_connected(bot)?),
        "cachedUsername" => ok(cached_username(bot)?),
        "setLoginInfo" => {
            set_login_info(bot, args.str(0)?, args.str(1)?);
            ok(())
        }
        "login" => {
            match (args.opt_str(0), args.opt_str(1)) {
                (Some(username), Some(password)) => login_as(bot, username, password)?,
                _ => login_again(bot)?,
            }
            ok(())
        }
        "logout" => ok(logout(bot)?),
        "disconnectForRelogin" => {
            disconnect_for_relogin(bot);
            ok(())
        }
        "connect" => match ServerArg::from_value(args.value(0))? {
            Some(ServerArg::Name(name)) => ok(connect(&ctx, &name)?),
            Some(ServerArg::Server(server)) => ok(connect_ip(&ctx, &server.ip, None)?),
            None => Err(BotError::InvalidArgument(
                "argument 1 must be a server".into(),
            )),
        },
        "connectIp" => ok(connect_ip(&ctx, args.str(0)?, args.opt_i64(1))?),
        "reconnect" => {
            let Some(server) = ServerArg::from_value(args.value(0))? else {
                return Err(BotError::InvalidArgument(
                    "argument 1 must be a server".into(),
                ));
            };
            ok(reconnect(
                &ctx,
                &server,
                args.i64_or(1, 2000).max(0) as u64,
            )?)
        }
        "relogin" => match ServerArg::from_value(args.value(0))? {
            Some(ServerArg::Name(name)) => ok(relogin_named(&ctx, &name)?),
            Some(ServerArg::Server(server)) => ok(relogin(&ctx, Some(server))?),
            None => ok(relogin(&ctx, None)?),
        },
        "reloginIp" => ok(relogin_ip(&ctx, args.str(0)?)?),
        "ensureRelogin" => ok(ensure_relogin(&ctx, args.opt_str(0))?),
        _ => Err(BotError::UnknownMethod(format!("servers.{name}"))),
    }
}
