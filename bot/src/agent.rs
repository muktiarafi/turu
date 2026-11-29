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
    ("POST", "/script/start", Access::Start),
    ("POST", "/auto/attack", Access::Start),
    ("POST", "/auto/hunt", Access::Start),
];

/// The agent scope's access to `method path`; `None` when it isn't allowed.
pub fn access(method: &str, path: &str) -> Option<Access> {
    ROUTES
        .iter()
        .find(|(m, p, _)| *m == method && *p == path)
        .map(|(_, _, access)| *access)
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
    /// The least time between two map joins.
    pub join_every_seconds: u32,
    /// Let the agent relog on the crowded servers.
    pub allow_crowded_servers: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            actions_per_minute: 20,
            join_every_seconds: 3,
            allow_crowded_servers: false,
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
    /// Counts a request at `now`, or refuses it. `join` for a map join.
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
            allow_crowded_servers: false,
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
