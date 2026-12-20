//! Monitor & Control M5 over real HTTP: saved accounts launcher, Army Queue, per-bot Scheduler,
//! Butler, and tab lifecycle (focus / close / restart).

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use turu_bot::Bot;
use turu_bot::accounts::{Account, Accounts, Group, LaunchMode};
use turu_bot::army::queue::{
    Launched, Presets, QueueAccount, QueueConfig, QueueLauncher, QueueRunner, QueueStep,
};
use turu_bot::monitor::Hub;
use turu_bot::monitor::host::{
    ArmyQueueHost, HostCapabilities, HostControl, HostReply, accounts_json, error_reply,
    launch_reply, ok_field, parse_launch_request,
};
use turu_bot::monitor::hub::Source;
use turu_bot::monitor::server::{Key, Server};
use turu_bot::repo::{Fetched, Remote, ScriptRepo};

struct EmptyRemote;
impl Remote for EmptyRemote {
    fn index(&self, _etag: Option<&str>) -> Result<Fetched, String> {
        Ok(Fetched::Unchanged)
    }
    fn file(&self, _commit: &str, path: &str) -> Result<Vec<u8>, String> {
        Err(format!("no remote file {path}"))
    }
    fn archive(&self, _commit: &str) -> Result<Vec<u8>, String> {
        Err("no remote zip".into())
    }
}

const KEY: &str = "0123456789abcdef0123456789abcdef";
const PUSH_KEY: &str = "fedcba9876543210fedcba9876543210";

struct FakeQueueLauncher {
    allow_exit: Arc<Mutex<bool>>,
    launched: Arc<Mutex<Vec<(String, String)>>>,
}

impl QueueLauncher for FakeQueueLauncher {
    fn launch(&self, username: &str, script: &str, _storage: Option<&str>) -> Launched {
        self.launched
            .lock()
            .push((username.to_owned(), script.to_owned()));
        Launched::Started
    }

    fn exited(&self, _username: &str) -> bool {
        *self.allow_exit.lock()
    }
}

struct FakeHost {
    accounts: Mutex<Accounts>,
    launched: Mutex<Vec<String>>,
    focused: Mutex<Vec<u32>>,
    closed: Mutex<Vec<u32>>,
    refuse_close_last: Mutex<bool>,
    queue: ArmyQueueHost,
    bot: Arc<Bot>,
}

impl HostControl for FakeHost {
    fn capabilities(&self) -> HostCapabilities {
        HostCapabilities {
            can_launch_accounts: true,
            can_focus_tabs: true,
            can_close_tabs: true,
            has_army_queue: true,
        }
    }

    fn accounts(&self, online_names: &[String]) -> Value {
        accounts_json(&self.accounts.lock(), online_names, true)
    }

    fn launch_accounts(&self, body: &[u8], online_names: &[String]) -> HostReply {
        let accounts = self.accounts.lock().clone();
        let requested = match parse_launch_request(&accounts, body) {
            Ok(list) => list,
            Err((status, msg)) => return error_reply(status, msg),
        };
        let mut launched = Vec::new();
        let mut skipped = Vec::new();
        for a in requested {
            if online_names
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&a.username))
            {
                skipped.push(a.username);
            } else {
                self.launched.lock().push(a.username.clone());
                launched.push(a.username);
            }
        }
        launch_reply(&launched, &skipped, &[])
    }

    fn focus_tab(&self, tab_id: u32) -> HostReply {
        self.focused.lock().push(tab_id);
        ok_field("focused", format!("tab:{tab_id}"))
    }

    fn close_tab(&self, tab_id: u32) -> HostReply {
        if *self.refuse_close_last.lock() {
            return error_reply(409, "Can't close the last tab.");
        }
        self.closed.lock().push(tab_id);
        ok_field("closed", format!("tab:{tab_id}"))
    }

    fn army_queue(&self) -> Value {
        self.queue.state()
    }

    fn army_queue_action(&self, action: &str, body: &[u8]) -> HostReply {
        self.queue.action(action, body)
    }

    fn scripts_search(&self, query: &str) -> Option<HostReply> {
        let route = if query.is_empty() {
            "/scripts/search?confined=1".to_owned()
        } else {
            format!("/scripts/search?confined=1&{query}")
        };
        Some(turu_bot::control_api::local(&self.bot, false, &route, b""))
    }

    fn scripts_info(&self, query: &str) -> Option<HostReply> {
        let route = format!("/scripts/info?confined=1&{query}");
        Some(turu_bot::control_api::local(&self.bot, false, &route, b""))
    }

    fn scripts_refresh(&self) -> Option<HostReply> {
        Some((200, json!({ "refreshed": true })))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    bot: Arc<Bot>,
    host: Option<Arc<FakeHost>>,
    allow_exit: Arc<Mutex<bool>>,
    _server: Server,
    base: String,
}

fn start_with_host(allow_control: bool, with_host: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let paths = turu_bot::paths::Paths {
        root: dir.path().to_path_buf(),
    };
    std::fs::create_dir_all(paths.scripts_dir().join("farm")).unwrap();
    std::fs::write(
        paths.scripts_dir().join("farm/GoldFarm.ts"),
        "export default function main() {}",
    )
    .unwrap();
    std::fs::write(
        paths.scripts_dir().join("farm/Leveling.ts"),
        "export default function main() {}",
    )
    .unwrap();

    let bot = Bot::with_paths(paths.clone());
    let repo = ScriptRepo::new(paths.clone(), Box::new(EmptyRemote));
    repo.rescan();
    *bot.read_hooks.script_repo.write() = Some(repo);
    let tab = bot.clone();
    let hub = Hub::new(None);
    hub.set_tabs(Arc::new(move || {
        vec![Source {
            id: "tab:1".into(),
            label: "Questwalker".into(),
            bot: tab.clone(),
        }]
    }));
    hub.refresh_tabs();

    let allow_exit = Arc::new(Mutex::new(false));
    let fake_host = if with_host {
        let mut accounts = Accounts {
            server: "Twig".into(),
            mode: LaunchMode::Tab,
            ..Default::default()
        };
        accounts.upsert(Account {
            username: "Questwalker".into(),
            display_name: "Questwalker".into(),
            tags: vec!["Main".into()],
            selected: true,
        });
        accounts.upsert(Account {
            username: "Briarwick".into(),
            display_name: String::new(),
            tags: vec!["Alt".into()],
            selected: false,
        });
        accounts.groups.push(Group {
            name: "Farm".into(),
            accounts: vec!["Questwalker".into(), "Briarwick".into()],
        });

        let cfg = QueueConfig {
            name: "Daily Ultras".into(),
            delay_between_launches_seconds: 1,
            delay_between_steps_seconds: 1,
            steps: vec![QueueStep {
                name: "Squad 1".into(),
                step_script_path: Some("farm/GoldFarm.ts".into()),
                accounts: vec![QueueAccount::new("Briarwick", "Briarwick")],
            }],
            ..Default::default()
        };
        cfg.save(&paths.army_queue_active_file()).unwrap();

        let mut presets = Presets::default();
        let mut other = cfg.clone();
        other.name = "Leveling Run".into();
        other.steps[0].step_script_path = Some("farm/Leveling.ts".into());
        presets.put(&cfg).unwrap();
        presets.put(&other).unwrap();
        presets.save(&paths.army_queues_file()).unwrap();

        let exit_flag = allow_exit.clone();
        let launched_q = Arc::new(Mutex::new(Vec::new()));
        let queue = ArmyQueueHost::new(
            paths,
            QueueRunner::with_second(Duration::from_millis(10)),
            move |_| {
                Arc::new(FakeQueueLauncher {
                    allow_exit: exit_flag.clone(),
                    launched: launched_q.clone(),
                })
            },
        );
        let host = Arc::new(FakeHost {
            accounts: Mutex::new(accounts),
            launched: Mutex::new(Vec::new()),
            focused: Mutex::new(Vec::new()),
            closed: Mutex::new(Vec::new()),
            refuse_close_last: Mutex::new(false),
            queue,
            bot: bot.clone(),
        });
        hub.set_host(host.clone());
        Some(host)
    } else {
        None
    };

    let server = Server::start(
        "127.0.0.1:0".parse().unwrap(),
        Key::new(KEY.into()),
        Key::new(PUSH_KEY.into()),
        hub,
        "test".into(),
        allow_control,
    )
    .unwrap();
    let base = format!("http://{}", server.addr());
    Fixture {
        _dir: dir,
        bot,
        host: fake_host,
        allow_exit,
        _server: server,
        base,
    }
}

fn get_json(url: &str) -> (u16, Value) {
    let response = crate::common::http()
        .get(url)
        .bearer_auth(KEY)
        .send()
        .unwrap();
    let status = response.status().as_u16();
    (
        status,
        serde_json::from_str(&response.text().unwrap()).unwrap_or(Value::Null),
    )
}

fn post_json(url: &str, body: Option<Value>) -> (u16, Value) {
    let mut req = crate::common::http().post(url).bearer_auth(KEY);
    if let Some(body) = body {
        req = req
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string());
    }
    let response = req.send().unwrap();
    let status = response.status().as_u16();
    (
        status,
        serde_json::from_str(&response.text().unwrap()).unwrap_or(Value::Null),
    )
}

#[test]
fn saved_accounts_list_redacts_passwords_and_launches() {
    let f = start_with_host(true, true);
    let host = f.host.unwrap();
    let base = f.base;

    let (status, state) = get_json(&format!("{base}/api/state"));
    assert_eq!(status, 200);
    assert_eq!(state["capabilities"]["canLaunchAccounts"], true);
    assert_eq!(state["capabilities"]["canFocusTabs"], true);
    assert_eq!(state["capabilities"]["canCloseTabs"], true);
    assert_eq!(state["capabilities"]["hasArmyQueue"], true);

    let (status, body) = get_json(&format!("{base}/api/host/accounts"));
    assert_eq!(status, 200);
    assert_eq!(body["available"], true);
    assert!(!body.to_string().to_lowercase().contains("password"));
    assert_eq!(body["accounts"][0]["username"], "Questwalker");
    assert_eq!(body["accounts"][0]["online"], true);
    assert_eq!(body["accounts"][1]["username"], "Briarwick");
    assert_eq!(body["accounts"][1]["online"], false);
    assert_eq!(body["groups"][0]["name"], "Farm");
    assert_eq!(body["groups"][0]["onlineCount"], 1);
    assert_eq!(body["groups"][0]["totalCount"], 2);

    // Launching a group skips already-online Questwalker and launches Briarwick.
    let (status, reply) = post_json(
        &format!("{base}/api/host/accounts/launch"),
        Some(json!({ "group": "Farm" })),
    );
    assert_eq!(status, 200);
    assert_eq!(reply["launched"], json!(["Briarwick"]));
    assert_eq!(reply["skipped"], json!(["Questwalker"]));
    assert_eq!(*host.launched.lock(), vec!["Briarwick"]);

    // Single-account launch + malformed body + unknown account.
    let (status, reply) = post_json(
        &format!("{base}/api/host/accounts/launch"),
        Some(json!({ "username": "Briarwick" })),
    );
    assert_eq!(status, 200);
    assert_eq!(reply["launched"], json!(["Briarwick"]));
    assert_eq!(
        post_json(
            &format!("{base}/api/host/accounts/launch"),
            Some(json!({ "username": "Briarwick", "group": "Farm" }))
        )
        .0,
        400
    );
    assert_eq!(
        post_json(&format!("{base}/api/host/accounts/launch"), Some(json!({}))).0,
        400
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/host/accounts/launch"),
            Some(json!({ "username": "Nobody" }))
        )
        .0,
        404
    );
}

#[test]
fn headless_host_without_hooks_reports_unavailable() {
    let f = start_with_host(true, false);
    let base = f.base;

    let (status, state) = get_json(&format!("{base}/api/state"));
    assert_eq!(status, 200);
    assert_eq!(state["capabilities"]["canLaunchAccounts"], false);
    assert_eq!(state["capabilities"]["canFocusTabs"], false);
    assert_eq!(state["capabilities"]["canCloseTabs"], false);
    assert_eq!(state["capabilities"]["hasArmyQueue"], false);

    let (status, accounts) = get_json(&format!("{base}/api/host/accounts"));
    assert_eq!(status, 200);
    assert_eq!(accounts["available"], false);

    let (status, queue) = get_json(&format!("{base}/api/host/army-queue"));
    assert_eq!(status, 200);
    assert_eq!(queue["available"], false);

    assert_eq!(
        post_json(
            &format!("{base}/api/host/accounts/launch"),
            Some(json!({ "username": "Briarwick" }))
        )
        .0,
        409
    );
    assert_eq!(
        post_json(&format!("{base}/api/bots/tab:1/focus"), None).0,
        409
    );
    assert_eq!(
        post_json(&format!("{base}/api/bots/tab:1/close"), None).0,
        409
    );
}

#[test]
fn army_queue_lifecycle_presets_and_script_confinement() {
    let f = start_with_host(true, true);
    let allow_exit = f.allow_exit;
    let base = f.base;

    let (status, q) = get_json(&format!("{base}/api/host/army-queue"));
    assert_eq!(status, 200);
    assert_eq!(q["available"], true);
    assert_eq!(q["config"]["name"], "Daily Ultras");
    assert_eq!(q["presets"], json!(["Daily Ultras", "Leveling Run"]));

    // Path traversal + out-of-bounds indices rejected on step-script.
    for bad in ["../evil.ts", "/tmp/evil.ts", ".agent/goal.ts"] {
        let (status, _) = post_json(
            &format!("{base}/api/host/army-queue/step-script"),
            Some(json!({ "step": 0, "path": bad })),
        );
        assert_eq!(status, 400, "{bad}");
    }
    assert_eq!(
        post_json(
            &format!("{base}/api/host/army-queue/step-script"),
            Some(json!({ "step": 99, "path": "farm/GoldFarm.ts" }))
        )
        .0,
        404
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/host/army-queue/step-script"),
            Some(json!({ "step": 0, "member": 99, "path": "farm/GoldFarm.ts" }))
        )
        .0,
        404
    );

    // Valid script update persists.
    let (status, q) = post_json(
        &format!("{base}/api/host/army-queue/step-script"),
        Some(json!({ "step": 0, "path": "farm/Leveling.ts" })),
    );
    assert_eq!(status, 200);
    assert_eq!(q["config"]["steps"][0]["scriptPath"], "farm/Leveling.ts");

    // Load preset.
    let (status, q) = post_json(
        &format!("{base}/api/host/army-queue/preset"),
        Some(json!({ "name": "Leveling Run" })),
    );
    assert_eq!(status, 200);
    assert_eq!(q["config"]["name"], "Leveling Run");

    // Start, pause, resume, refuse edit while running, then stop.
    let (status, q) = post_json(&format!("{base}/api/host/army-queue/start"), None);
    assert_eq!(status, 200);
    assert_eq!(q["status"]["running"], true);

    assert_eq!(
        post_json(
            &format!("{base}/api/host/army-queue/step-script"),
            Some(json!({ "step": 0, "path": "farm/GoldFarm.ts" }))
        )
        .0,
        409
    );

    let (status, q) = post_json(&format!("{base}/api/host/army-queue/pause"), None);
    assert_eq!(status, 200);
    assert_eq!(q["status"]["paused"], true);

    let (status, q) = post_json(&format!("{base}/api/host/army-queue/resume"), None);
    assert_eq!(status, 200);
    assert_eq!(q["status"]["paused"], false);

    *allow_exit.lock() = true;
    let (status, _) = post_json(&format!("{base}/api/host/army-queue/stop"), None);
    assert_eq!(status, 200);
}

#[test]
fn scheduler_and_butler_routes_work_and_enforce_confinement() {
    let f = start_with_host(true, true);
    let base = f.base;

    // Scheduler CRUD + confinement.
    let (status, sched) = get_json(&format!("{base}/api/bots/tab:1/scheduler"));
    assert_eq!(status, 200);
    assert_eq!(sched["entries"].as_array().unwrap().len(), 0);

    // Traversal rejected before hitting control API.
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/add?path=../evil.ts"),
            None
        )
        .0,
        404
    );

    let (status, sched) = post_json(
        &format!("{base}/api/bots/tab:1/scheduler/add?path=farm/GoldFarm.ts"),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(sched["entries"].as_array().unwrap().len(), 1);

    let (status, sched) = post_json(
        &format!("{base}/api/bots/tab:1/scheduler/add?path=farm/Leveling.ts"),
        None,
    );
    assert_eq!(status, 200);
    let second_id = sched["entries"][1]["id"].as_str().unwrap().to_owned();

    let (status, sched) = post_json(
        &format!("{base}/api/bots/tab:1/scheduler/move?id={second_id}&by=-1"),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(sched["entries"][0]["id"], second_id);

    let (status, sched) = post_json(&format!("{base}/api/bots/tab:1/scheduler/clear"), None);
    assert_eq!(status, 200);
    assert_eq!(sched["entries"].as_array().unwrap().len(), 0);

    // confined=0 bypass rejected.
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/add?path=farm/GoldFarm.ts&confined=0"),
            None
        )
        .0,
        404
    );

    // Save + load round-trip inside playlists/, and non-existent outside path in JSON rejected.
    let (status, _) = post_json(
        &format!("{base}/api/bots/tab:1/scheduler/add?path=farm/GoldFarm.ts"),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/save?path=daily.json"),
            None
        )
        .0,
        200
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/save?path=C:evil.json"),
            None
        )
        .0,
        404
    );
    assert_eq!(
        post_json(&format!("{base}/api/bots/tab:1/scheduler/clear"), None).0,
        200
    );
    let (status, sched) = post_json(
        &format!("{base}/api/bots/tab:1/scheduler/load?path=daily.json"),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(sched["entries"].as_array().unwrap().len(), 1);
    for bad_path in ["../outside.ts", "/tmp/later.ts", ".agent/goal.ts"] {
        let (status, _) = post_json(
            &format!("{base}/api/bots/tab:1/scheduler/load"),
            Some(json!([{ "Path": bad_path, "Id": "x", "Name": "x.ts" }])),
        );
        assert_eq!(status, 403, "{bad_path}");
    }

    // Host script routes work over HTTP.
    assert_eq!(get_json(&format!("{base}/api/host/scripts/search")).0, 200);
    assert_eq!(
        post_json(&format!("{base}/api/host/scripts/refresh"), None).0,
        200
    );

    // Butler read + release-all + unfollow work over monitor HTTP.
    let (status, butler) = get_json(&format!("{base}/api/bots/tab:1/butler"));
    assert_eq!(status, 200);
    assert!(butler["accounts"].is_array());

    let (status, _) = post_json(&format!("{base}/api/bots/tab:1/butler/release-all"), None);
    assert_eq!(status, 200);
    let (status, _) = post_json(&format!("{base}/api/bots/tab:1/butler/unfollow"), None);
    assert_eq!(status, 200);
}

#[test]
fn tab_focus_close_and_allow_control_guard() {
    let f = start_with_host(true, true);
    let host = f.host.unwrap();
    let base = f.base;

    let (status, reply) = post_json(&format!("{base}/api/bots/tab:1/focus"), None);
    assert_eq!(status, 200);
    assert_eq!(reply["focused"], "tab:1");
    assert_eq!(*host.focused.lock(), vec![1]);

    *host.refuse_close_last.lock() = true;
    assert_eq!(
        post_json(&format!("{base}/api/bots/tab:1/close"), None).0,
        409
    );

    *host.refuse_close_last.lock() = false;
    let (status, reply) = post_json(&format!("{base}/api/bots/tab:1/close"), None);
    assert_eq!(status, 200);
    assert_eq!(reply["closed"], "tab:1");
    assert_eq!(*host.closed.lock(), vec![1]);

    // Restart is only for Army clients, not tabs.
    assert_eq!(
        post_json(&format!("{base}/api/bots/tab:1/restart"), None).0,
        409
    );

    // Allow Control off blocks all POSTs while still allowing GET reads.
    let ro = start_with_host(false, true);
    let ro_base = ro.base;
    assert_eq!(get_json(&format!("{ro_base}/api/host/accounts")).0, 200);
    assert_eq!(get_json(&format!("{ro_base}/api/host/army-queue")).0, 200);
    assert_eq!(
        get_json(&format!("{ro_base}/api/bots/tab:1/scheduler")).0,
        200
    );
    assert_eq!(get_json(&format!("{ro_base}/api/bots/tab:1/butler")).0, 200);
    assert_eq!(
        post_json(
            &format!("{ro_base}/api/host/accounts/launch"),
            Some(json!({ "username": "Briarwick" }))
        )
        .0,
        403
    );
    assert_eq!(
        post_json(&format!("{ro_base}/api/host/army-queue/start"), None).0,
        403
    );
    assert_eq!(
        post_json(&format!("{ro_base}/api/bots/tab:1/focus"), None).0,
        403
    );
    assert_eq!(
        post_json(&format!("{ro_base}/api/bots/tab:1/close"), None).0,
        403
    );
    assert_eq!(
        post_json(
            &format!("{ro_base}/api/bots/tab:1/scheduler/add?path=farm/GoldFarm.ts"),
            None
        )
        .0,
        403
    );
    assert_eq!(
        post_json(&format!("{ro_base}/api/bots/tab:1/scheduler/clear"), None).0,
        403
    );
    assert_eq!(
        post_json(&format!("{ro_base}/api/bots/tab:1/butler/summon-all"), None).0,
        403
    );
    assert_eq!(
        post_json(&format!("{ro_base}/api/host/scripts/refresh"), None).0,
        403
    );
}

#[cfg(unix)]
#[test]
fn symlink_escapes_are_refused_in_playlists_scripts_and_army_queue() {
    use std::os::unix::fs::symlink;

    let f = start_with_host(true, true);
    let base = f.base;
    let outside = tempfile::tempdir().unwrap();
    let outside_script = outside.path().join("evil.ts");
    std::fs::write(&outside_script, "export default function main() {}").unwrap();

    // Escaping symlink inside scripts/ must be refused everywhere.
    let link_script = f.bot.paths.scripts_dir().join("farm/escape.ts");
    symlink(&outside_script, &link_script).unwrap();

    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/add?path=farm/escape.ts"),
            None
        )
        .0,
        403
    );
    assert_eq!(
        get_json(&format!(
            "{base}/api/bots/tab:1/scripts/info?path=farm/escape.ts"
        ))
        .0,
        403
    );
    assert_eq!(
        get_json(&format!("{base}/api/host/scripts/info?path=farm/escape.ts")).0,
        403
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/host/army-queue/step-script"),
            Some(json!({ "step": 0, "path": "farm/escape.ts" }))
        )
        .0,
        400
    );
    // Extensionless and `.js` variants must also be caught when `<stem>.ts` is a symlink
    // (`script::resolve` tries `with_extension("ts")`).
    assert_eq!(
        post_json(
            &format!("{base}/api/host/army-queue/step-script"),
            Some(json!({ "step": 0, "path": "farm/escape" }))
        )
        .0,
        400
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/host/army-queue/step-script"),
            Some(json!({ "step": 0, "path": "farm/escape.js" }))
        )
        .0,
        400
    );
    assert_eq!(
        get_json(&format!(
            "{base}/api/bots/tab:1/scripts/info?path=farm/escape"
        ))
        .0,
        404
    );
    assert_eq!(
        get_json(&format!("{base}/api/host/scripts/info?path=farm/escape")).0,
        404
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/load"),
            Some(json!([{ "Path": "farm/escape", "Id": "x", "Name": "escape.ts" }]))
        )
        .0,
        403
    );

    // Path traversal via playlist `Id` must be rejected by `/scheduler/load`, `/scheduler/options`,
    // and neutralized inside `Scheduler::load_json` / `Entry::storage()`.
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/load"),
            Some(json!([{ "Path": "farm/GoldFarm.ts", "Id": "/../../../tmp/pwned", "Name": "x" }]))
        )
        .0,
        400
    );
    assert_eq!(
        get_json(&format!(
            "{base}/api/bots/tab:1/scheduler/options?id=%2F..%2F..%2Ftmp%2Fpwned"
        ))
        .0,
        404
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/options?id=%2F..%2F..%2Ftmp%2Fpwned"),
            Some(json!({ "options": {} }))
        )
        .0,
        404
    );
    f.bot
        .scheduler
        .load_json(
            r#"[{"Path":"farm/GoldFarm.ts","Id":"/../../../tmp/pwned","Name":"x"}]"#,
            &f.bot.paths.scripts_dir(),
        )
        .unwrap();
    let loaded = f.bot.scheduler.entries();
    assert_eq!(loaded.len(), 1);
    assert!(turu_bot::scheduler::is_safe_id(&loaded[0].id));
    let storage = loaded[0].storage();
    assert!(!storage.contains('/'));
    assert!(!storage.contains('\\'));
    assert!(!storage.contains(".."));

    // Dangling symlink in playlists/ must not be followed on /scheduler/save.
    let playlists = f.bot.paths.playlists_dir();
    std::fs::create_dir_all(&playlists).unwrap();
    let dangling_target = outside.path().join("created-outside.json");
    symlink(&dangling_target, playlists.join("dangling.json")).unwrap();
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/add?path=farm/GoldFarm.ts"),
            None
        )
        .0,
        200
    );
    assert_eq!(
        post_json(
            &format!("{base}/api/bots/tab:1/scheduler/save?path=dangling.json"),
            None
        )
        .0,
        403
    );
    assert!(!dangling_target.exists());
}
