//! What `turu-mcp` may reach: `--config <file>` (or `TURU_MCP_CONFIG`), else one Turu at
//! `TURU_API_URL` (default `http://127.0.0.1:9091`) with the token in `TURU_AGENT_TOKEN`.
//!
//! ```json
//! { "bots": [ { "name": "main", "api": "http://127.0.0.1:9091", "tokenEnv": "TURU_AGENT_TOKEN" },
//!             { "name": "alt",  "api": "http://127.0.0.1:9092", "tokenEnv": "TURU_AGENT_TOKEN_ALT" } ] }
//! ```
//!
//! Tokens are read from the environment, never from the file, so the file can be shared. Fields
//! of later milestones (`reloginServer`, `waitCap`) are read when they're used; unknown ones are
//! ignored.
//!
//! `allow` turns the gated tools on (docs/AQW_MCP_PROPOSAL.md, M6), each off by default and off
//! without a file:
//!
//! ```json
//! { "bots": [ ... ],
//!   "allow": { "acBuy": false, "sell": false, "discard": false, "relogin": false,
//!              "sendPacket": false, "flashCall": false, "snippet": false, "runGoal": false } }
//! ```
//!
//! A tool turned on here is listed, and each call asks the user to confirm it; Turu still refuses
//! it unless its own `agent.json` turns it on too.

use serde::Deserialize;
use std::path::Path;

/// The default control API address (`turu --headless --api`'s).
pub const DEFAULT_API: &str = "http://127.0.0.1:9091";
/// The environment variable holding a bot's agent token, unless its entry names another.
pub const DEFAULT_TOKEN_ENV: &str = "TURU_AGENT_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotEntry {
    /// What a tool's `tab` names it by.
    pub name: String,
    /// The control API's base URL.
    pub api: String,
    #[serde(default = "default_token_env")]
    pub token_env: String,
}

fn default_token_env() -> String {
    DEFAULT_TOKEN_ENV.to_owned()
}

/// The gated tools turned on (`allow`): all off by default. An unknown name is an error, so a
/// typo doesn't leave a tool off unnoticed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Allow {
    /// `shop`'s `buy` of an item that costs Adventure Coins.
    pub ac_buy: bool,
    pub sell: bool,
    pub discard: bool,
    pub relogin: bool,
    pub send_packet: bool,
    pub flash_call: bool,
    pub snippet: bool,
    pub run_goal: bool,
}

impl Allow {
    /// Whether the gated tool `name` is on (`false` for a name that isn't a gated tool's).
    pub fn tool(&self, name: &str) -> bool {
        match name {
            "sell" => self.sell,
            "discard" => self.discard,
            "relogin" => self.relogin,
            "send_packet" => self.send_packet,
            "flash_call" => self.flash_call,
            "snippet" => self.snippet,
            "run_goal" => self.run_goal,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub bots: Vec<BotEntry>,
    #[serde(default)]
    pub allow: Allow,
}

impl Config {
    /// One bot from the environment: `TURU_API_URL`, and its token in `TURU_AGENT_TOKEN`.
    pub fn from_env() -> Result<Self, String> {
        let api = std::env::var("TURU_API_URL")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_API.to_owned());
        let config = Self {
            bots: vec![BotEntry {
                name: "main".into(),
                api: api.trim().to_owned(),
                token_env: default_token_env(),
            }],
            allow: Allow::default(),
        };
        config.check().map_err(|e| format!("TURU_API_URL: {e}"))?;
        Ok(config)
    }

    /// The file's bots, checked: at least one, names unique, each API an `http://` URL.
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        let config = self;
        if config.bots.is_empty() {
            return Err("list at least one bot in \"bots\"".into());
        }
        for (i, bot) in config.bots.iter().enumerate() {
            if config.bots[..i]
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case(&bot.name))
            {
                return Err(format!("two bots are named {}", bot.name));
            }
            if !bot.api.starts_with("http://") {
                return Err(format!(
                    "{}: the API is a plain http:// URL (use an SSH tunnel to reach another machine)",
                    bot.name
                ));
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The bot a tool's `tab` names (its name, ignoring case), or the first.
    pub fn bot(&self, tab: Option<&str>) -> Result<&BotEntry, String> {
        match tab.map(str::trim).filter(|t| !t.is_empty()) {
            None => self.bots.first().ok_or_else(|| "no bot configured".into()),
            Some(name) => self
                .bots
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| {
                    let names: Vec<&str> = self.bots.iter().map(|b| b.name.as_str()).collect();
                    format!("no bot named {name}: {}", names.join(", "))
                }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_bots_and_picks_one() {
        let config = Config::parse(
            r#"{ "bots": [ { "name": "main", "api": "http://127.0.0.1:9091" },
                          { "name": "alt", "api": "http://127.0.0.1:9092", "tokenEnv": "ALT" } ],
                 "allow": { "acBuy": false }, "waitCap": 150 }"#,
        )
        .unwrap();
        assert_eq!(config.bot(None).unwrap().name, "main");
        assert_eq!(config.bot(Some("ALT")).unwrap().token_env, "ALT");
        assert_eq!(
            config.bot(Some("main")).unwrap().token_env,
            DEFAULT_TOKEN_ENV
        );
        assert!(config.bot(Some("other")).unwrap_err().contains("main, alt"));
    }

    #[test]
    fn the_gated_tools_are_off_unless_allowed() {
        let config =
            Config::parse(r#"{ "bots": [ { "name": "main", "api": "http://127.0.0.1:9091" } ] }"#)
                .unwrap();
        assert_eq!(config.allow, Allow::default());
        assert!(!config.allow.tool("sell"));
        let config = Config::parse(
            r#"{ "bots": [ { "name": "main", "api": "http://127.0.0.1:9091" } ],
                 "allow": { "sell": true, "runGoal": true } }"#,
        )
        .unwrap();
        assert!(config.allow.tool("sell") && config.allow.tool("run_goal"));
        assert!(!config.allow.tool("snippet") && !config.allow.ac_buy);
        // A misspelt switch is an error, not a tool left off quietly.
        assert!(
            Config::parse(
                r#"{ "bots": [ { "name": "a", "api": "http://x" } ], "allow": { "sel": true } }"#
            )
            .is_err()
        );
        assert_eq!(Config::from_env().unwrap().allow, Allow::default());
    }

    #[test]
    fn refuses_what_it_cant_use() {
        assert!(Config::parse(r#"{ "bots": [] }"#).is_err());
        assert!(
            Config::parse(r#"{ "bots": [ { "name": "a", "api": "https://example.com" } ] }"#)
                .is_err()
        );
        assert!(
            Config::parse(
                r#"{ "bots": [ { "name": "a", "api": "http://x" }, { "name": "A", "api": "http://y" } ] }"#
            )
            .is_err()
        );
    }
}
