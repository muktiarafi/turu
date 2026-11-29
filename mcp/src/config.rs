//! What `turu-mcp` may reach: `--config <file>` (or `TURU_MCP_CONFIG`), else one Turu at
//! `TURU_API_URL` (default `http://127.0.0.1:9091`) with the token in `TURU_AGENT_TOKEN`.
//!
//! ```json
//! { "bots": [ { "name": "main", "api": "http://127.0.0.1:9091", "tokenEnv": "TURU_AGENT_TOKEN" },
//!             { "name": "alt",  "api": "http://127.0.0.1:9092", "tokenEnv": "TURU_AGENT_TOKEN_ALT" } ] }
//! ```
//!
//! Tokens are read from the environment, never from the file, so the file can be shared. Fields
//! of later milestones (`allow`, `reloginServer`, `waitCap`) are read when they're used; unknown
//! ones are ignored.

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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub bots: Vec<BotEntry>,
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
