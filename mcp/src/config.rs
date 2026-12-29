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
//!              "sendPacket": false, "flashCall": false, "snippet": false, "runGoal": false,
//!              "army": false, "chat": false, "sendChat": false } }
//! ```
//!
//! A tool turned on here is listed, and each call asks the user to confirm it (but `chat`, a read); Turu still refuses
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
    /// `army`: one action on several bots at once.
    pub army: bool,
    /// `chat`: the game's chat, text anyone can write. Listed only when on, and not confirmed
    /// each call (a read): turning it on is the confirmation.
    pub chat: bool,
    /// `send_chat`: say something in the game as this character. Apart from `chat`, which only
    /// reads.
    pub send_chat: bool,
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
            "army" => self.army,
            "chat" => self.chat,
            "send_chat" => self.send_chat,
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
        Self {
            bots: vec![BotEntry {
                name: "main".into(),
                api,
                token_env: default_token_env(),
            }],
            allow: Allow::default(),
        }
        .checked()
        .map_err(|e| format!("TURU_API_URL: {e}"))
    }

    /// The file's bots, checked: at least one, names unique, each API an `http://` URL.
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        config.checked()
    }

    /// Checked, and each API written one way (`http://host:port`, no trailing `/`):
    /// * a name is what `tab` takes whole: not empty, no `/` (that names a tab), not only digits
    ///   (a bare number is a tab), no spaces around it, no control characters;
    /// * an API is a plain `http://` address of a Turu, with no path, query or fragment: a
    ///   desktop's tabs are reached with `tab`, not by a path here.
    fn checked(mut self) -> Result<Self, String> {
        if self.bots.is_empty() {
            return Err("list at least one bot in \"bots\"".into());
        }
        for i in 0..self.bots.len() {
            let bot = &self.bots[i];
            let name = bot.name.as_str();
            if name.is_empty()
                || name.trim() != name
                || name.contains('/')
                || name.bytes().all(|b| b.is_ascii_digit())
                || name.chars().any(char::is_control)
            {
                return Err(format!(
                    "the bot name {name:?} must be a word: not empty, no '/', not only digits, \
                     no spaces around it"
                ));
            }
            if self.bots[..i]
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case(name))
            {
                return Err(format!("two bots are named {name}"));
            }
            let api = match reqwest::Url::parse(bot.api.trim()) {
                Ok(url)
                    if url.scheme() == "http"
                        && url.has_host()
                        && matches!(url.path(), "" | "/")
                        && url.query().is_none()
                        && url.fragment().is_none()
                        && url.username().is_empty()
                        && url.password().is_none() =>
                {
                    url.as_str().trim_end_matches('/').to_owned()
                }
                _ => {
                    return Err(format!(
                        "{name}: the API is a plain http://host:port, with no path (use an SSH \
                         tunnel to reach another machine, and `tab` for a desktop's tabs)"
                    ));
                }
            };
            self.bots[i].api = api;
        }
        Ok(self)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The bot a tool's `tab` names, or the first:
    ///
    /// * a bot's name (ignoring case): that bot;
    /// * `<name>/<n>`: tab `n` of that bot, a desktop with tabs (its `/tabs/<n>/` routes);
    /// * `<n>`, a number (no bot's name is one): tab `n` of the first bot.
    ///
    /// A tab's entry is named `<name>/<n>` (what a confirmation shows) and its `api` is the
    /// tab's, `<api>/tabs/<n>`, so every route of it reaches that tab. A tab is a number only:
    /// nothing else can change the path.
    pub fn bot(&self, tab: Option<&str>) -> Result<BotEntry, String> {
        let Some(tab) = tab.map(str::trim).filter(|t| !t.is_empty()) else {
            return self
                .bots
                .first()
                .cloned()
                .ok_or_else(|| "no bot configured".into());
        };
        let named = |name: &str| {
            self.bots
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(name.trim()))
        };
        if let Some(bot) = named(tab) {
            return Ok(bot.clone());
        }
        let (bot, id) = match tab.rsplit_once('/') {
            Some((name, id)) => (named(name), id.trim()),
            None => (self.bots.first(), tab),
        };
        let is_tab = is_tab_id(id);
        match bot {
            Some(bot) if is_tab => Ok(BotEntry {
                name: format!("{}/{id}", bot.name),
                api: format!("{}/tabs/{id}", bot.api),
                token_env: bot.token_env.clone(),
            }),
            _ => {
                let names: Vec<&str> = self.bots.iter().map(|b| b.name.as_str()).collect();
                Err(format!(
                    "no bot named {tab}: {} (or <name>/<tab number> for a desktop's tab)",
                    names.join(", ")
                ))
            }
        }
    }
}

/// A tab's id as a desktop's shell makes them: a number (at most 10 digits).
pub fn is_tab_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 10 && id.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn a_tab_is_reached_under_its_bots_api() {
        let config = Config::parse(
            r#"{ "bots": [ { "name": "desk", "api": "http://127.0.0.1:9091/" },
                          { "name": "alt", "api": "http://127.0.0.1:9092", "tokenEnv": "ALT" } ] }"#,
        )
        .unwrap();
        let tab = config.bot(Some("alt/3")).unwrap();
        assert_eq!(
            (tab.name.as_str(), tab.api.as_str(), tab.token_env.as_str()),
            ("alt/3", "http://127.0.0.1:9092/tabs/3", "ALT")
        );
        // A bare number is the first bot's tab.
        assert_eq!(
            config.bot(Some(" 2 ")).unwrap().api,
            "http://127.0.0.1:9091/tabs/2"
        );
        // Nothing but a number can follow: no other path, query or encoding.
        for tab in [
            "alt/../status",
            "alt/2/x",
            "alt/2?x=1",
            "alt/%32",
            "alt/2#",
            "alt/",
            "nobody/2",
            "alt/-1",
            "alt/12345678901",
        ] {
            assert!(config.bot(Some(tab)).is_err(), "{tab}");
        }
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
        // Reading the chat doesn't let the agent speak in it.
        let config = Config::parse(
            r#"{ "bots": [ { "name": "main", "api": "http://127.0.0.1:9091" } ],
                 "allow": { "chat": true } }"#,
        )
        .unwrap();
        assert!(config.allow.tool("chat") && !config.allow.tool("send_chat"));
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
        for (name, api) in [
            ("desk/2", "http://127.0.0.1:9091"),
            ("", "http://127.0.0.1:9091"),
            (" main ", "http://127.0.0.1:9091"),
            ("42", "http://127.0.0.1:9091"),
            ("main", "http://127.0.0.1:9091/tabs/1"),
            ("main", "http://127.0.0.1:9091/?x=1"),
            ("main", "http://127.0.0.1:9091/#x"),
            ("main", "http://user:pw@127.0.0.1:9091"),
            ("main", "127.0.0.1:9091"),
        ] {
            let text = json!({ "bots": [{ "name": name, "api": api }] }).to_string();
            assert!(Config::parse(&text).is_err(), "{name:?} {api:?}");
        }
        // One way of writing an address, so a trailing slash or space makes no second bot.
        let config = Config::parse(
            r#"{ "bots": [ { "name": "main", "api": " http://127.0.0.1:9091/ " } ] }"#,
        )
        .unwrap();
        assert_eq!(config.bots[0].api, "http://127.0.0.1:9091");
    }
}
