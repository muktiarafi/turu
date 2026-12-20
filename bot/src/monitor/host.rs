//! Host-level orchestration hooks for Monitor & Control (M5): saved accounts launcher,
//! Army Queue state and controls, and tab lifecycle (focus / close).
//!
//! `turu_bot` has no dependency on `turu_shell` or `turu_frontend`, so a host (the desktop
//! shell, or a fake in tests and `monitor_demo`) registers a [`HostControl`] on [`super::Hub`].
//! Hosts without one (such as a headless server with no keychain or window) advertise
//! `false` in [`HostCapabilities`] and the web page hides unsupported actions.

use super::hub::confined_script_path;
use crate::accounts::{Account, Accounts, LaunchMode};
use crate::army::queue::{Presets, QueueConfig, QueueLauncher, QueueRunner};
use crate::paths::Paths;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
pub use serde_json::Value;
use serde_json::json;
use std::sync::Arc;

/// HTTP status code and JSON body returned by a host action.
pub type HostReply = (u16, Value);

/// Builds an error [`HostReply`].
pub fn error_reply(status: u16, message: impl AsRef<str>) -> HostReply {
    (status, json!({ "error": message.as_ref() }))
}

/// Builds a `200 OK` [`HostReply`] with a single key/value pair.
pub fn ok_field(key: &str, value: impl Serialize) -> HostReply {
    (200, json!({ key: value }))
}

/// Builds a `200 OK` [`HostReply`] for `POST /api/host/accounts/launch`.
pub fn launch_reply(
    launched: &[String],
    skipped: &[String],
    failed: &[(String, String)],
) -> HostReply {
    let failed: Vec<Value> = failed
        .iter()
        .map(|(username, error)| json!({ "username": username, "error": error }))
        .collect();
    (
        200,
        json!({
            "launched": launched,
            "skipped": skipped,
            "failed": failed,
        }),
    )
}

/// Which host-level orchestration features this Turu supports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HostCapabilities {
    /// Can read `accounts.json` and launch saved accounts or groups.
    pub can_launch_accounts: bool,
    /// Can bring a tab (and its desktop window) to the front.
    pub can_focus_tabs: bool,
    /// Can close a tab of the desktop shell.
    pub can_close_tabs: bool,
    /// Can read and run the host's Army Queue.
    pub has_army_queue: bool,
}

/// Host hooks registered on [`super::Hub`] by the desktop shell (or a test/demo host).
pub trait HostControl: Send + Sync {
    /// What host-level capabilities are available here.
    fn capabilities(&self) -> HostCapabilities;

    /// Saved accounts and groups (never passwords), with `online` computed against `online_names`
    /// (lowercased character / account names currently live in the hub).
    fn accounts(&self, online_names: &[String]) -> Value {
        let _ = online_names;
        json!({ "available": false, "accounts": [], "groups": [] })
    }

    /// Launches a saved account (`{ "username": "..." }`) or group (`{ "group": "..." }`).
    fn launch_accounts(&self, _body: &[u8], _online_names: &[String]) -> HostReply {
        (
            409,
            json!({ "error": "This host can't launch saved accounts." }),
        )
    }

    /// Brings desktop tab `tab_id` (and the window) to the front.
    fn focus_tab(&self, _tab_id: u32) -> HostReply {
        (409, json!({ "error": "This host can't focus tabs." }))
    }

    /// Closes desktop tab `tab_id` (refusing the last remaining tab).
    fn close_tab(&self, _tab_id: u32) -> HostReply {
        (409, json!({ "error": "This host can't close tabs." }))
    }

    /// Active Army Queue config, presets list and runner status.
    fn army_queue(&self) -> Value {
        json!({ "available": false })
    }

    /// Runs an Army Queue action: `start`, `pause`, `resume`, `stop`, `preset`, or `step-script`.
    fn army_queue_action(&self, _action: &str, _body: &[u8]) -> HostReply {
        (409, json!({ "error": "This host doesn't run Army Queue." }))
    }

    /// Optional host-level Search Scripts (`GET /api/host/scripts/search`) so Army Queue can
    /// choose scripts even when zero bots are running.
    fn scripts_search(&self, _query: &str) -> Option<HostReply> {
        None
    }

    /// Optional host-level script info (`GET /api/host/scripts/info?path=`).
    fn scripts_info(&self, _query: &str) -> Option<HostReply> {
        None
    }

    /// Optional host-level script index refresh (`POST /api/host/scripts/refresh`).
    fn scripts_refresh(&self) -> Option<HostReply> {
        None
    }

    /// Optional override for `GET /api/state`'s `update` field (used by tests and `monitor_demo`).
    fn update_status(&self) -> Option<Value> {
        None
    }

    /// Optional override for `POST /api/host/update` (used by tests and `monitor_demo`).
    fn install_update(&self, _stop_running: bool) -> Option<HostReply> {
        None
    }
}

/// Serializes saved accounts and groups for `GET /api/host/accounts`. Passwords are never read
/// or included.
pub fn accounts_json(accounts: &Accounts, online_names: &[String], available: bool) -> Value {
    let is_online = |username: &str, label: &str| {
        online_names
            .iter()
            .any(|n| n.eq_ignore_ascii_case(username) || n.eq_ignore_ascii_case(label))
    };
    let list: Vec<Value> = accounts
        .accounts
        .iter()
        .filter(|a| !a.username.trim().is_empty())
        .map(|a| {
            let label = a.label();
            let groups: Vec<&str> = accounts.groups_of(&a.username);
            json!({
                "username": a.username,
                "displayName": a.display_name,
                "label": label,
                "tags": a.tags,
                "groups": groups,
                "online": is_online(&a.username, label),
            })
        })
        .collect();
    let groups: Vec<Value> = accounts
        .groups
        .iter()
        .filter(|g| !g.name.trim().is_empty())
        .map(|g| {
            let members: Vec<&Account> =
                g.accounts.iter().filter_map(|u| accounts.find(u)).collect();
            let online_count = members
                .iter()
                .filter(|a| is_online(&a.username, a.label()))
                .count();
            json!({
                "name": g.name,
                "accounts": members.iter().map(|a| &a.username).collect::<Vec<_>>(),
                "onlineCount": online_count,
                "totalCount": members.len(),
            })
        })
        .collect();
    let mode = match accounts.mode {
        LaunchMode::Tab => "tab",
        LaunchMode::Window => "window",
        LaunchMode::Headless => "headless",
    };
    let script = accounts
        .script
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    json!({
        "available": available,
        "accounts": list,
        "groups": groups,
        "server": accounts.server,
        "mode": mode,
        "autoStart": accounts.auto_start,
        "script": script,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LaunchRequest {
    username: Option<String>,
    group: Option<String>,
}

/// Validates a `POST /api/host/accounts/launch` body and resolves the matching accounts.
pub fn parse_launch_request(
    accounts: &Accounts,
    body: &[u8],
) -> Result<Vec<Account>, (u16, String)> {
    let req: LaunchRequest = serde_json::from_slice(body).map_err(|_| {
        (
            400,
            "Send JSON with either \"username\" or \"group\".".into(),
        )
    })?;
    let user = req
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let group = req
        .group
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (user, group) {
        (Some(username), None) => {
            let Some(account) = accounts.find(username) else {
                return Err((404, format!("No saved account named \"{username}\".")));
            };
            Ok(vec![account.clone()])
        }
        (None, Some(group_name)) => {
            let Some(group) = accounts
                .groups
                .iter()
                .find(|g| g.name.eq_ignore_ascii_case(group_name))
            else {
                return Err((404, format!("No saved group named \"{group_name}\".")));
            };
            let members: Vec<Account> = group
                .accounts
                .iter()
                .filter_map(|u| accounts.find(u).cloned())
                .collect();
            if members.is_empty() {
                return Err((
                    409,
                    format!("Group \"{}\" has no saved accounts.", group.name),
                ));
            }
            Ok(members)
        }
        _ => Err((400, "Specify either \"username\" or \"group\".".into())),
    }
}

type LauncherFactory = Box<dyn Fn(&QueueConfig) -> Arc<dyn QueueLauncher> + Send + Sync>;
type ScriptDownloader = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Reusable Army Queue controller for a host (`shell/src/desktop.rs` or tests): owns a
/// [`QueueRunner`], persists edits to `ArmyQueueActive.json`, and loads presets from
/// `ArmyQueues.json`.
pub struct ArmyQueueHost {
    paths: Paths,
    runner: Arc<QueueRunner>,
    running_config: Mutex<Option<QueueConfig>>,
    start_lock: Mutex<()>,
    launcher: LauncherFactory,
    downloader: Option<ScriptDownloader>,
}

impl ArmyQueueHost {
    /// Creates a new Army Queue controller backed by `paths` and a launcher factory.
    pub fn new(
        paths: Paths,
        runner: Arc<QueueRunner>,
        launcher: impl Fn(&QueueConfig) -> Arc<dyn QueueLauncher> + Send + Sync + 'static,
    ) -> Self {
        Self {
            paths,
            runner,
            running_config: Mutex::new(None),
            start_lock: Mutex::new(()),
            launcher: Box::new(launcher),
            downloader: None,
        }
    }

    /// Installs an optional script downloader used when `step-script` is called with
    /// `"download": true` for a repository script not yet on disk.
    pub fn with_downloader(
        mut self,
        downloader: impl Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.downloader = Some(Box::new(downloader));
        self
    }

    /// Current queue config, preset names, and live runner status as JSON.
    pub fn state(&self) -> Value {
        let status = self.runner.status();
        let active = {
            let mut running = self.running_config.lock();
            if status.running {
                running.clone()
            } else {
                *running = None;
                None
            }
        };
        // Never hold `running_config`'s lock across disk I/O.
        let config = active.unwrap_or_else(|| self.load_active());
        let presets = Presets::load(&self.paths.army_queues_file()).names();
        queue_state_json(&config, &presets, &status)
    }

    /// Handles `start`, `pause`, `resume`, `stop`, `preset`, and `step-script`.
    pub fn action(&self, action: &str, body: &[u8]) -> HostReply {
        match action {
            "start" => {
                // Serialize concurrent start attempts so a failing second caller can never clear
                // the running config of an active run.
                let _guard = self.start_lock.lock();
                if self.runner.is_running() {
                    return (409, json!({ "error": "The queue is running already." }));
                }
                let config = self.load_active();
                if !config.has_accounts() {
                    return (
                        409,
                        json!({ "error": "Add at least one squad with accounts to the queue first." }),
                    );
                }
                let launcher = (self.launcher)(&config);
                *self.running_config.lock() = Some(config.clone());
                if let Err(e) = self.runner.start(config, launcher) {
                    *self.running_config.lock() = None;
                    return (409, json!({ "error": e }));
                }
                drop(_guard);
                (200, self.state())
            }
            "pause" => {
                self.runner.pause();
                (200, self.state())
            }
            "resume" => {
                self.runner.resume();
                (200, self.state())
            }
            "stop" => {
                self.runner.stop();
                (200, self.state())
            }
            "preset" => self.load_preset(body),
            "step-script" => self.set_step_script(body),
            _ => (404, json!({ "error": "no such Army Queue action" })),
        }
    }

    fn load_active(&self) -> QueueConfig {
        QueueConfig::load_active(&self.paths.army_queue_active_file())
    }

    fn load_preset(&self, body: &[u8]) -> HostReply {
        if self.runner.is_running() {
            return (
                409,
                json!({ "error": "Stop the queue before switching presets." }),
            );
        }
        #[derive(Deserialize)]
        struct Req {
            name: String,
        }
        let Ok(req) = serde_json::from_slice::<Req>(body) else {
            return (400, json!({ "error": "Preset name is missing." }));
        };
        let name = req.name.trim();
        if name.is_empty() {
            return (400, json!({ "error": "Preset name is missing." }));
        }
        let _guard = self.start_lock.lock();
        if self.runner.is_running() {
            return (
                409,
                json!({ "error": "Stop the queue before switching presets." }),
            );
        }
        let presets = Presets::load(&self.paths.army_queues_file());
        let Some(config) = presets.load_preset(name) else {
            return (
                404,
                json!({ "error": format!("No preset named \"{name}\".") }),
            );
        };
        if let Err(e) = config.save(&self.paths.army_queue_active_file()) {
            return (
                500,
                json!({ "error": format!("Couldn't save the active queue: {e}") }),
            );
        }
        drop(_guard);
        (200, self.state())
    }

    fn set_step_script(&self, body: &[u8]) -> HostReply {
        if self.runner.is_running() {
            return (
                409,
                json!({ "error": "Stop the queue before changing a squad's script." }),
            );
        }
        #[derive(Deserialize)]
        struct Req {
            step: usize,
            #[serde(default)]
            member: Option<usize>,
            path: String,
            #[serde(default)]
            download: bool,
        }
        let Ok(req) = serde_json::from_slice::<Req>(body) else {
            return (
                400,
                json!({ "error": "Send JSON with \"step\" and \"path\"." }),
            );
        };
        let trimmed = req.path.trim();
        if !trimmed.is_empty()
            && let Err(reason) = confined_script_path(&self.paths.scripts_dir(), trimmed)
        {
            return (
                400,
                json!({ "error": format!("The script path must be inside the scripts folder ({reason}).") }),
            );
        }
        {
            let check = self.load_active();
            let Some(step) = check.steps.get(req.step) else {
                return (404, json!({ "error": "No such squad step." }));
            };
            if let Some(member_index) = req.member
                && member_index >= step.accounts.len()
            {
                return (404, json!({ "error": "No such account in that squad." }));
            }
        }
        if !trimmed.is_empty()
            && req.download
            && let Some(download) = &self.downloader
        {
            if let Err(e) = download(trimmed) {
                return (
                    502,
                    json!({ "error": format!("Couldn't download {trimmed}: {e}") }),
                );
            }
            // Re-check confinement after download in case anything resolved outside scripts/.
            if let Err(reason) = confined_script_path(&self.paths.scripts_dir(), trimmed) {
                return (
                    400,
                    json!({ "error": format!("The script path must be inside the scripts folder ({reason}).") }),
                );
            }
        }
        // Synchronize the final read-modify-write with `start` and `load_preset` so a download
        // never clobbers a concurrent edit or writes after the queue starts.
        let _guard = self.start_lock.lock();
        if self.runner.is_running() {
            return (
                409,
                json!({ "error": "Stop the queue before changing a squad's script." }),
            );
        }
        let mut config = self.load_active();
        let Some(step) = config.steps.get_mut(req.step) else {
            return (404, json!({ "error": "No such squad step." }));
        };
        let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        if let Some(member_index) = req.member {
            let Some(member) = step.accounts.get_mut(member_index) else {
                return (404, json!({ "error": "No such account in that squad." }));
            };
            member.script_path = next;
        } else {
            step.step_script_path = next;
        }
        if let Err(e) = config.save(&self.paths.army_queue_active_file()) {
            return (
                500,
                json!({ "error": format!("Couldn't save the queue: {e}") }),
            );
        }
        drop(_guard);
        (200, self.state())
    }
}

/// Serializes an Army Queue's config, presets, and live runner status for `GET /api/host/army-queue`.
pub fn queue_state_json(
    config: &QueueConfig,
    presets: &[String],
    status: &crate::army::queue::QueueStatus,
) -> Value {
    let steps: Vec<Value> = config
        .steps
        .iter()
        .enumerate()
        .map(|(i, step)| {
            let step_status = status.steps.get(i).map_or("Pending", |s| s.label());
            let accounts: Vec<Value> = step
                .accounts
                .iter()
                .enumerate()
                .map(|(j, account)| {
                    json!({
                        "username": account.username,
                        "displayName": account.display_name,
                        "label": account.label(),
                        "scriptPath": account.script_path,
                        "scriptLabel": account.script_label(),
                        "status": status.member(i, j).label(),
                    })
                })
                .collect();
            json!({
                "name": step.name,
                "scriptPath": step.step_script_path,
                "status": step_status,
                "accounts": accounts,
            })
        })
        .collect();
    json!({
        "available": true,
        "config": {
            "name": config.name,
            "delayBetweenStepsSeconds": config.delay_between_steps_seconds,
            "delayBetweenLaunchesSeconds": config.delay_between_launches_seconds,
            "timeoutMinutes": config.timeout_minutes,
            "steps": steps,
        },
        "presets": presets,
        "status": {
            "running": status.running,
            "paused": status.paused,
            "canPause": status.can_pause(),
            "canResume": status.can_resume(),
            "text": status.text,
            "activeStep": status.active_step,
            "progress": status.progress,
        },
    })
}
