//! Calls to a Turu's control API with its agent token.

use crate::config::BotEntry;
use serde::de::DeserializeOwned;
use std::time::Duration;
use turu_api_types::ApiError;

/// One request's limit: a whole tool call's (`server::TOOL_DEADLINE`), which ends it sooner when
/// it makes several.
const TIMEOUT: Duration = Duration::from_secs(150);

/// Why a call didn't answer what was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The bot's agent token isn't in the environment.
    NoToken { env: String },
    /// Nothing answered at the address (Turu isn't running with `--api`, or another port).
    Unreachable { api: String, error: String },
    /// Turu answered with an error: its `code` says what to do.
    Refused { status: u16, error: ApiError },
    /// The answer wasn't what this version of `turu-mcp` reads.
    Unreadable(String),
}

impl Failure {
    /// For the agent (and the person reading over its shoulder).
    pub fn message(&self) -> String {
        match self {
            Self::NoToken { env } => format!(
                "{env} isn't set: give turu-mcp the agent token of Turu's --api (its data folder's \
                 agent-token, or TURU_AGENT_TOKEN as Turu was started with)"
            ),
            Self::Unreachable { api, error } => {
                format!(
                    "Turu's control API didn't answer at {api} (is it running with --api?): {error}"
                )
            }
            Self::Refused { status, error } => {
                let retry = error
                    .retry_after
                    .map(|s| format!(" Try again in {s} s."))
                    .unwrap_or_default();
                format!(
                    "Turu refused ({status} {}): {}.{retry}",
                    error.code, error.error
                )
            }
            Self::Unreadable(e) => format!("Turu's answer couldn't be read: {e}"),
        }
    }

    /// The control API's error code, if it answered one.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Refused { error, .. } => Some(&error.code),
            _ => None,
        }
    }
}

/// An HTTP client for the control APIs.
#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
}

impl Default for Api {
    fn default() -> Self {
        Self::new()
    }
}

impl Api {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(concat!("turu-mcp/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self { http }
    }

    /// `GET <api><path>?<query>` as `T`. Empty query values are left out.
    pub async fn get<T: DeserializeOwned>(
        &self,
        bot: &BotEntry,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, Failure> {
        self.request(bot, reqwest::Method::GET, path, query, None)
            .await
    }

    /// `POST <api><path>?<query>` with `body` as JSON (none when `None`), as `T`.
    pub async fn post<T: DeserializeOwned>(
        &self,
        bot: &BotEntry,
        path: &str,
        query: &[(&str, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<T, Failure> {
        self.request(bot, reqwest::Method::POST, path, query, body)
            .await
    }

    /// `GET <api><path>?<query>` left open, for a stream (`/events`): the response once its
    /// headers came, read until `timeout` from now.
    pub async fn open(
        &self,
        bot: &BotEntry,
        path: &str,
        query: &[(&str, String)],
        timeout: Duration,
    ) -> Result<reqwest::Response, Failure> {
        self.send(bot, reqwest::Method::GET, path, query, None, Some(timeout))
            .await
    }

    async fn request<T: DeserializeOwned>(
        &self,
        bot: &BotEntry,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<T, Failure> {
        let response = self.send(bot, method, path, query, body, None).await?;
        let body = response
            .bytes()
            .await
            .map_err(|e| Failure::Unreadable(e.to_string()))?;
        serde_json::from_slice(&body).map_err(|e| Failure::Unreadable(e.to_string()))
    }

    /// The request, answered with a 2xx (any other status is a [`Failure::Refused`]).
    async fn send(
        &self,
        bot: &BotEntry,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&serde_json::Value>,
        timeout: Option<Duration>,
    ) -> Result<reqwest::Response, Failure> {
        let token = std::env::var(&bot.token_env)
            .ok()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| Failure::NoToken {
                env: bot.token_env.clone(),
            })?;
        let base = bot.api.trim_end_matches('/');
        let mut url =
            reqwest::Url::parse(&format!("{base}{path}")).map_err(|e| Failure::Unreachable {
                api: bot.api.clone(),
                error: e.to_string(),
            })?;
        {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query.iter().filter(|(_, v)| !v.is_empty()) {
                pairs.append_pair(name, value);
            }
        }
        let url = match url.query() {
            Some("") => {
                let mut url = url;
                url.set_query(None);
                url
            }
            _ => url,
        };
        let mut request = self.http.request(method, url).bearer_auth(token);
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }
        let response = request.send().await.map_err(|e| Failure::Unreachable {
            api: bot.api.clone(),
            error: e.to_string(),
        })?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(response);
        }
        let body = response
            .bytes()
            .await
            .map_err(|e| Failure::Unreadable(e.to_string()))?;
        let error = serde_json::from_slice::<ApiError>(&body).unwrap_or_else(|_| ApiError {
            error: String::from_utf8_lossy(&body).chars().take(300).collect(),
            code: "http".into(),
            retry_after: None,
        });
        Err(Failure::Refused { status, error })
    }
}
