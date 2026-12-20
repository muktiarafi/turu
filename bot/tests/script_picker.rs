//! The web monitor's Search Scripts over real HTTP (docs/MONITOR_CONTROL_PROPOSAL.md, M1): a
//! made-up repository searched, and its scripts downloaded, loaded and started, on this
//! computer's tab and on a machine that reports here.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::monitor::Hub;
use turu_bot::monitor::hub::Source;
use turu_bot::monitor::push::{ReportTo, Reporter};
use turu_bot::monitor::server::{Key, Server};
use turu_bot::paths::Paths;
use turu_bot::repo::{self, Index, Remote, ScriptInfo, ScriptRepo};

const PUSH_KEY: &str = "fedcba9876543210fedcba9876543210";

const CORE: &str = "export const said = \"gold\";\n";
const GOLD: &str = "// name: Gold Farm\nimport { bot, defineScriptOptions, option } from \"turu\";\nimport { said } from \"../core/Said\";\nexport const scriptOptions = defineScriptOptions(\"GoldFarm\", [option.int(\"amount\", \"Gold\", \"How much\", 1000)]);\nexport default function main(): void { bot.log(`farming ${said}`); }\n";
const WAIT: &str = "// name: Waits\nimport { bot } from \"turu\";\nexport default function main(): void { bot.log(\"waiting\"); while (!bot.shouldExit) bot.sleep(20); }\n";

/// The made-up repository: what it publishes, and how often it was asked.
#[derive(Default)]
struct Published {
    index: Mutex<Index>,
    files: Mutex<HashMap<String, String>>,
    fetches: AtomicUsize,
    downloads: AtomicUsize,
    offline: std::sync::atomic::AtomicBool,
}

impl Published {
    /// Publishes `files` (path, name, updated, source, imports).
    fn publish(&self, commit: &str, files: &[(&str, &str, &str, &str, &[&str])]) {
        *self.files.lock() = files
            .iter()
            .map(|(path, _, _, source, _)| ((*path).into(), (*source).into()))
            .collect();
        let script = |(path, name, updated, source, deps): &(&str, &str, &str, &str, &[&str])| {
            Arc::new(ScriptInfo {
                path: (*path).into(),
                name: (*name).into(),
                description: format!("{name}, for the tests"),
                updated: (*updated).into(),
                library: path.starts_with("core/"),
                deps: deps.iter().map(|d| (*d).into()).collect(),
                sha256: repo::sha256(source.as_bytes()),
                size: source.len() as u64,
                ..ScriptInfo::default()
            })
        };
        *self.index.lock() = Index {
            version: repo::INDEX_VERSION,
            commit: commit.into(),
            generated: "2026-12-01T00:00:00Z".into(),
            scripts: files.iter().map(script).collect(),
        };
    }
}

struct Shared(Arc<Published>);

impl Remote for Shared {
    fn index(&self, etag: Option<&str>) -> Result<repo::Fetched, String> {
        self.0.fetches.fetch_add(1, Ordering::SeqCst);
        if self.0.offline.load(Ordering::SeqCst) {
            return Err("couldn't reach the repository".into());
        }
        let index = self.0.index.lock().clone();
        if etag == Some(index.commit.as_str()) {
            return Ok(repo::Fetched::Unchanged);
        }
        Ok(repo::Fetched::Index {
            body: serde_json::to_vec(&index).unwrap(),
            etag: Some(index.commit),
        })
    }

    fn file(&self, _commit: &str, path: &str) -> Result<Vec<u8>, String> {
        // Scripts alone: the editors' tsconfig.json isn't published here, and is asked for again.
        if path.ends_with(".ts") {
            self.0.downloads.fetch_add(1, Ordering::SeqCst);
        }
        // Long enough that loads sent together overlap.
        std::thread::sleep(Duration::from_millis(30));
        let files = self.0.files.lock();
        let found = files.get(path).ok_or("404")?;
        Ok(found.as_bytes().to_vec())
    }

    fn archive(&self, _commit: &str) -> Result<Vec<u8>, String> {
        Err("no archive".into())
    }
}

fn published() -> Arc<Published> {
    let repo = Arc::new(Published::default());
    repo.publish(
        "c1",
        &[
            ("core/Said.ts", "Said", "2026-01-01T00:00:00Z", CORE, &[]),
            (
                "farm/GoldFarm.ts",
                "Gold Farm",
                "2026-02-01T00:00:00Z",
                GOLD,
                &["core/Said.ts"],
            ),
            ("farm/Waits.ts", "Waits", "2026-03-01T00:00:00Z", WAIT, &[]),
            (
                "nation/apples.ts",
                "apples",
                "2026-01-15T00:00:00Z",
                "export default function main(): void {}\n",
                &[],
            ),
        ],
    );
    repo
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A data folder of its own.
fn folder() -> PathBuf {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-picker-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    dir
}

/// `count` tabs on one data folder and one repository handle, as a window has them.
fn tabs(dir: &std::path::Path, published: &Arc<Published>, count: usize) -> Vec<Arc<Bot>> {
    let paths = Paths { root: dir.into() };
    let repo = ScriptRepo::new(paths.clone(), Box::new(Shared(published.clone())));
    (0..count)
        .map(|_| {
            let bot = Bot::with_paths(paths.clone());
            *bot.read_hooks.script_repo.write() = Some(repo.clone());
            bot
        })
        .collect()
}

fn hub_of(bots: &[Arc<Bot>]) -> Arc<Hub> {
    let bots = bots.to_vec();
    let hub = Hub::new(None);
    hub.set_tabs(Arc::new(move || {
        bots.iter()
            .enumerate()
            .map(|(i, bot)| Source {
                id: format!("tab:{i}"),
                label: format!("Tab {}", i + 1),
                bot: bot.clone(),
            })
            .collect()
    }));
    hub.refresh_tabs();
    hub.start();
    hub
}

fn serve(bots: &[Arc<Bot>]) -> (Server, String) {
    let server = Server::start(
        "127.0.0.1:0".parse().unwrap(),
        Key::new("0123456789abcdef0123456789abcdef".into()),
        Key::new(PUSH_KEY.into()),
        hub_of(bots),
        "test".into(),
        true,
    )
    .unwrap();
    let base = format!("http://{}", server.addr());
    (server, base)
}

/// One tab, its monitor and the page's address.
fn start() -> (Arc<Bot>, Arc<Published>, Server, String) {
    let published = published();
    let bot = tabs(&folder(), &published, 1).remove(0);
    let (server, base) = serve(std::slice::from_ref(&bot));
    (bot, published, server, base)
}

/// The page's request for a bot.
fn ask(base: &str, bot: &str, post: bool, route: &str, body: &str) -> (u16, Value) {
    let id = bot.replace(':', "%3A").replace(' ', "%20");
    let url = format!("{base}/api/bots/{id}{route}");
    let request = if post {
        crate::common::http()
            .post(url)
            .header(reqwest::header::ORIGIN, base)
            .body(body.to_owned())
    } else {
        crate::common::http().get(url)
    };
    let response = request.timeout(Duration::from_secs(60)).send().unwrap();
    let status = response.status().as_u16();
    let text = response.text().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn logged(bot: &Bot, text: &str) -> bool {
    let (lines, _) = bot.logs.get(turu_bot::log::LogKind::Script).since(0);
    lines.iter().any(|line| line.text == text)
}

fn names(reply: &Value) -> Vec<&str> {
    let rows = reply["scripts"].as_array().unwrap();
    rows.iter().map(|r| r["name"].as_str().unwrap()).collect()
}

#[test]
fn searches_by_status_order_and_page() {
    let (bot, _published, _server, base) = start();
    let search = |query: &str| {
        let (status, reply) = ask(
            &base,
            "tab:0",
            false,
            &format!("/scripts/search{query}"),
            "",
        );
        assert_eq!(status, 200, "{query}: {reply}");
        reply
    };
    let all = search("?details=1");
    assert_eq!(names(&all), ["apples", "Gold Farm", "Waits"]);
    assert_eq!(all["categories"], json!(["farm", "nation"]));
    assert_eq!(all["scripts"][1]["size"], GOLD.len());
    assert_eq!(all["scripts"][1]["updated"], "2026-02-01T00:00:00Z");
    // Only a picker asks for those.
    let plain = search("");
    assert!(plain.get("categories").is_none(), "{plain}");
    assert!(plain["scripts"][0].get("size").is_none(), "{plain}");

    assert_eq!(
        names(&search("?sort=updated")),
        ["Waits", "Gold Farm", "apples"]
    );
    assert_eq!(
        names(&search("?sort=size")),
        ["Gold Farm", "Waits", "apples"]
    );
    let page = search("?limit=1&offset=1");
    assert_eq!(
        (names(&page), &page["matched"]),
        (vec!["Gold Farm"], &json!(3))
    );
    assert_eq!(names(&search("?offset=9")), Vec::<&str>::new());

    // One of each: downloaded and current, downloaded and since changed, the user's own.
    let scripts = bot.paths.scripts_dir();
    std::fs::write(
        scripts.join("mine.ts"),
        "/*\nname: Mine\n*/\nexport default function main(): void {}\n",
    )
    .unwrap();
    let load = "/script/load?path=farm/Waits.ts&download=1";
    assert_eq!(ask(&base, "tab:0", true, load, "").0, 200);
    assert_eq!(names(&search("?status=downloaded")), ["Mine", "Waits"]);
    assert_eq!(names(&search("?status=local")), ["Mine"]);
    assert_eq!(names(&search("?status=outdated")), Vec::<&str>::new());

    for bad in ["status=old", "sort=best", "offset=-1", "details=maybe"] {
        let (status, reply) = ask(&base, "tab:0", false, &format!("/scripts/search?{bad}"), "");
        assert_eq!(
            (status, reply["code"].as_str()),
            (400, Some("invalid_parameter")),
            "{bad}"
        );
    }
}

#[test]
fn a_refresh_finds_what_changed() {
    let (_bot, published, _server, base) = start();
    let load = "/script/load?path=farm/Waits.ts&download=1";
    assert_eq!(ask(&base, "tab:0", true, load, "").0, 200);
    let newer = WAIT.replace("waiting", "still waiting");
    published.publish(
        "c2",
        &[(
            "farm/Waits.ts",
            "Waits",
            "2026-04-01T00:00:00Z",
            &newer,
            &[],
        )],
    );
    // Fetched moments ago, so a search doesn't ask again: a refresh does.
    let outdated = || ask(&base, "tab:0", false, "/scripts/search?status=outdated", "").1;
    assert_eq!(outdated()["matched"], 0);
    let (status, reply) = ask(&base, "tab:0", true, "/scripts/refresh", "");
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["commit"], "c2");
    assert_eq!(outdated()["matched"], 1);
    // Loading it again brings the newer one.
    assert_eq!(ask(&base, "tab:0", true, load, "").0, 200);
    assert_eq!(outdated()["matched"], 0);

    published.offline.store(true, Ordering::SeqCst);
    let (status, reply) = ask(&base, "tab:0", true, "/scripts/refresh", "");
    assert_eq!(
        (status, reply["code"].as_str()),
        (502, Some("fetch_failed"))
    );
}

#[test]
fn loads_and_starts_on_this_computer() {
    let (bot, published, _server, base) = start();
    let (status, info) = ask(
        &base,
        "tab:0",
        false,
        "/scripts/info?path=farm/GoldFarm.ts",
        "",
    );
    assert_eq!((status, &info["status"]), (200, &json!("not_downloaded")));
    assert_eq!(published.downloads.load(Ordering::SeqCst), 0);

    // Not there yet, and not asked for: nothing is loaded.
    let (status, reply) = ask(
        &base,
        "tab:0",
        true,
        "/script/load?path=farm/GoldFarm.ts",
        "",
    );
    assert_eq!((status, reply["code"].as_str()), (404, Some("no_script")));
    assert!(bot.scripts.loaded().is_none());

    let (status, reply) = ask(
        &base,
        "tab:0",
        true,
        "/script/load?path=farm/GoldFarm.ts&download=1",
        "",
    );
    assert_eq!(status, 200, "{reply}");
    assert!(reply["path"].as_str().unwrap().ends_with("GoldFarm.ts"));
    assert!(bot.paths.scripts_dir().join("core/Said.ts").is_file());
    let options = ask(&base, "tab:0", false, "/script/options", "").1;
    assert_eq!(options["categories"][0]["options"][0]["name"], "amount");

    let body = json!({ "path": "farm/GoldFarm.ts", "download": true, "options": { "amount": 5 } });
    let (status, reply) = ask(&base, "tab:0", true, "/script/start", &body.to_string());
    assert_eq!(status, 200, "{reply}");
    eventually("gold farmed", || logged(&bot, "farming gold"));
    let options = ask(&base, "tab:0", false, "/script/options", "").1;
    assert_eq!(options["categories"][0]["options"][0]["value"], 5);
}

#[test]
fn a_running_script_is_stopped_only_when_asked_and_only_for_one_that_is_there() {
    let (bot, published, _server, base) = start();
    let start = |query: &str, path: &str| {
        let body = json!({ "path": path, "download": true }).to_string();
        ask(
            &base,
            "tab:0",
            true,
            &format!("/script/start{query}"),
            &body,
        )
    };
    assert_eq!(start("", "farm/Waits.ts").0, 200);
    eventually("the script's wait", || logged(&bot, "waiting"));

    // Refused as it is, with nothing downloaded for it.
    let before = published.downloads.load(Ordering::SeqCst);
    for (status, reply) in [
        start("", "farm/GoldFarm.ts"),
        ask(
            &base,
            "tab:0",
            true,
            "/script/load?path=farm/GoldFarm.ts&download=1",
            "",
        ),
    ] {
        assert_eq!(
            (status, reply["code"].as_str()),
            (409, Some("script_running"))
        );
    }
    assert_eq!(published.downloads.load(Ordering::SeqCst), before);
    // Asked to stop, but the new one can't be had: what runs goes on.
    assert_eq!(start("?stop=1", "farm/Nothing.ts").0, 404);
    let load = "/script/load?path=farm/Nothing.ts&download=1&stop=1";
    assert_eq!(ask(&base, "tab:0", true, load, "").0, 404);
    let bad = json!({ "path": "farm/GoldFarm.ts", "download": true, "options": { "no": 1 } });
    let (status, _) = ask(
        &base,
        "tab:0",
        true,
        "/script/start?stop=1",
        &bad.to_string(),
    );
    assert_eq!(status, 400);
    assert!(bot.scripts.is_running());
    assert!(bot.scripts.loaded().unwrap().ends_with("farm/Waits.ts"));

    // A load leaves the new one loaded, not started.
    let load = "/script/load?path=farm/GoldFarm.ts&download=1&stop=1";
    let (status, reply) = ask(&base, "tab:0", true, load, "");
    assert_eq!((status, &reply["running"]), (200, &json!(false)), "{reply}");
    assert!(bot.scripts.loaded().unwrap().ends_with("farm/GoldFarm.ts"));

    // A start runs it.
    assert_eq!(start("", "farm/Waits.ts").0, 200);
    eventually("the second wait", || bot.scripts.is_running());
    let (status, reply) = start("?stop=1", "farm/GoldFarm.ts");
    assert_eq!(status, 200, "{reply}");
    eventually("gold farmed", || logged(&bot, "farming gold"));
}

/// Nothing the page names is run or loaded from outside the scripts folder, however it's named.
#[test]
fn only_the_scripts_folder_is_reached() {
    let (bot, _published, _server, base) = start();
    let outside = bot.paths.root.join("outside.ts");
    let evil = "export default function main(): void {}\n";
    std::fs::write(&outside, evil).unwrap();
    let scripts = bot.paths.scripts_dir();
    std::fs::create_dir_all(scripts.join(".agent")).unwrap();
    std::fs::write(scripts.join(".agent/left.ts"), evil).unwrap();
    let absolute = outside.display().to_string();
    for path in [
        absolute.as_str(),
        "../outside.ts",
        "farm/../../outside.ts",
        ".agent/left.ts",
        "./.agent/left.ts",
    ] {
        let query = path.replace('/', "%2F");
        for route in [
            format!("/script/load?path={query}"),
            format!("/script/load?%70ath={query}"),
            format!("/script/load?path=farm/Waits.ts&path={query}"),
            format!("/script/load?path={query}&download=1"),
            format!("/script/load?confined=0&path={query}"),
            format!("/script/start?path={query}"),
            format!("/script/start?%70ath={query}"),
        ] {
            let (status, _) = ask(&base, "tab:0", true, &route, "");
            assert_eq!(status, 404, "{route}");
        }
        let body = json!({ "path": path }).to_string();
        let (status, _) = ask(&base, "tab:0", true, "/script/start", &body);
        assert_eq!(status, 404, "{path}");
        let info = format!("/scripts/info?path={query}");
        assert_eq!(ask(&base, "tab:0", false, &info, "").0, 404, "{info}");
    }
    let info = "/scripts/info?path=farm/Waits.ts&download=1";
    assert_eq!(ask(&base, "tab:0", false, info, "").0, 404);
    assert!(!scripts.join("farm/Waits.ts").exists());

    // A link out of the folder is written as a script of it: only the bot's machine can tell.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, scripts.join("link.ts")).unwrap();
        std::fs::write(scripts.join("mine.ts"), evil).unwrap();
        let repo = bot.read_hooks.script_repo.read().clone().unwrap();
        repo.rescan();
        let found = ask(&base, "tab:0", false, "/scripts/search?status=local", "").1;
        assert_eq!(names(&found), ["mine"]);
        // Nor does the agent see it, who can't load it either; the user does.
        let seen = |scope| {
            let route = "/scripts/search?status=local";
            let (_, found) = turu_bot::control_api::local_as(&bot, scope, false, route, b"");
            names(&found).join(" ")
        };
        assert_eq!(seen(turu_bot::agent::Scope::Agent), "mine");
        assert_eq!(seen(turu_bot::agent::Scope::User), "link mine");
        let body = json!({ "path": "link.ts" }).to_string();
        for (route, body) in [
            ("/script/load?path=link.ts", ""),
            ("/script/start", body.as_str()),
        ] {
            let (status, reply) = ask(&base, "tab:0", true, route, body);
            assert_eq!(
                (status, reply["code"].as_str()),
                (403, Some("not_allowed")),
                "{route}"
            );
        }
    }
    // Neither is a name that isn't in the folder looked for where Turu was started.
    assert!(std::path::Path::new("tests/main.rs").is_file());
    /// Gone with the test, also when it fails.
    struct Here(String);
    impl Drop for Here {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let here = Here(format!("turu-test-picker-{}.ts", std::process::id()));
    std::fs::write(&here.0, evil).unwrap();
    let load = format!("/script/load?path={}", here.0);
    let (status, reply) = ask(&base, "tab:0", true, &load, "");
    assert_eq!((status, reply["code"].as_str()), (403, Some("not_allowed")));
    assert!(bot.scripts.loaded().is_none());
}

/// A bulk load: the bots of one data folder take turns, and the script is downloaded once.
#[test]
fn bots_sent_together_all_load() {
    let published = published();
    let dir = folder();
    let bots = tabs(&dir, &published, 4);
    let (_server, base) = serve(&bots);
    std::thread::scope(|scope| {
        for i in 0..bots.len() {
            let base = &base;
            scope.spawn(move || {
                let load = "/script/load?path=farm/GoldFarm.ts&download=1";
                let (status, reply) = ask(base, &format!("tab:{i}"), true, load, "");
                assert_eq!(status, 200, "tab {i}: {reply}");
            });
        }
    });
    for bot in &bots {
        assert!(bot.scripts.loaded().unwrap().ends_with("farm/GoldFarm.ts"));
    }
    // The script and what it imports.
    assert_eq!(published.downloads.load(Ordering::SeqCst), 2);
    assert_eq!(published.fetches.load(Ordering::SeqCst), 1);
}

/// Two processes on one data folder: what one found and downloaded, the other knows of.
#[test]
fn tabs_in_other_processes_share_the_list() {
    let published = published();
    let dir = folder();
    let mut bots = tabs(&dir, &published, 1);
    bots.extend(tabs(&dir, &published, 1));
    let (_server, base) = serve(&bots);
    let search = |tab: &str, query: &str| ask(&base, tab, false, query, "").1;
    assert_eq!(search("tab:0", "/scripts/search")["matched"], 3);
    let load = "/script/load?path=farm/Waits.ts&download=1";
    assert_eq!(ask(&base, "tab:0", true, load, "").0, 200);
    // The other process had no list when it started, and asks the repository for none.
    let found = search("tab:1", "/scripts/search?status=downloaded");
    assert_eq!(names(&found), ["Waits"]);
    assert_eq!(published.fetches.load(Ordering::SeqCst), 1);
    // Its own download keeps the first one's note of what it downloaded.
    let load = "/script/load?path=nation/apples.ts&download=1";
    assert_eq!(ask(&base, "tab:1", true, load, "").0, 200);
    published.publish(
        "c2",
        &[("farm/Waits.ts", "Waits", "2026-04-01T00:00:00Z", GOLD, &[])],
    );
    assert_eq!(ask(&base, "tab:1", true, "/scripts/refresh", "").0, 200);
    let found = search("tab:1", "/scripts/search?status=outdated");
    assert_eq!(names(&found), ["Waits"]);
}

/// What a script is called comes from the list, and another process may be the one that fetched it.
#[test]
fn a_list_another_process_fetched_counts_at_once() {
    let published = published();
    let dir = folder();
    std::fs::create_dir_all(dir.join("scripts/farm")).unwrap();
    std::fs::write(dir.join("scripts/farm/Waits.ts"), "// old\n").unwrap();
    std::fs::write(
        dir.join("scripts-manifest.json"),
        json!({ "files": { "farm/Waits.ts": repo::sha256(b"// old\n") } }).to_string(),
    )
    .unwrap();
    let mut bots = tabs(&dir, &published, 1);
    bots.extend(tabs(&dir, &published, 1));
    let (_server, base) = serve(&bots);
    assert_eq!(ask(&base, "tab:0", true, "/scripts/refresh", "").0, 200);
    let info = "/scripts/info?path=farm/Waits.ts";
    assert_eq!(
        ask(&base, "tab:1", false, info, "").1["status"],
        json!("outdated")
    );
    // Both behind again, and a load brings the newer one.
    published.publish(
        "c2",
        &[("farm/Waits.ts", "Waits", "2026-04-01T00:00:00Z", WAIT, &[])],
    );
    assert_eq!(ask(&base, "tab:0", true, "/scripts/refresh", "").0, 200);
    let load = "/script/load?path=farm/Waits.ts&download=1";
    assert_eq!(ask(&base, "tab:1", true, load, "").0, 200);
    let local = std::fs::read_to_string(dir.join("scripts/farm/Waits.ts")).unwrap();
    assert_eq!(local, WAIT);
}

/// The same from a machine that reports here: through its next report, with its own list and
/// folder, and not when it doesn't accept commands.
#[test]
fn loads_and_starts_on_another_machine() {
    let (_bot, here, _server, base) = start();
    for accept in [true, false] {
        let there = published();
        let bot = tabs(&folder(), &there, 1).remove(0);
        let machine = if accept { "vps-1" } else { "vps-2" };
        let _reporter = Reporter::start(
            hub_of(std::slice::from_ref(&bot)),
            ReportTo {
                url: base.clone(),
                push_key: PUSH_KEY.into(),
                machine: machine.into(),
                accept_commands: accept,
                allow_raw_packets: false,
                version: "test".into(),
            },
        )
        .unwrap();
        let id = format!(
            "remote:{machine}:{}:tab:0",
            turu_bot::monitor::push::instance()
        );
        eventually("the remote tab", || ask(&base, &id, false, "", "").0 == 200);
        let features = ask(&base, &id, false, "", "").1["capabilities"]["features"].clone();
        assert!(features.as_array().unwrap().contains(&json!("scriptLoad")));

        // Reading its list is no command.
        let (status, found) = ask(&base, &id, false, "/scripts/search?q=gold", "");
        assert_eq!((status, names(&found)), (200, vec!["Gold Farm"]));
        let load = "/script/load?path=farm/GoldFarm.ts&download=1";
        let body = json!({ "path": "farm/GoldFarm.ts", "download": true }).to_string();
        if !accept {
            let info = "/scripts/info?path=farm/GoldFarm.ts&download=1";
            assert_eq!(ask(&base, &id, false, info, "").0, 404);
            for (route, body) in [
                (load, ""),
                ("/scripts/refresh", ""),
                ("/script/start", &body),
            ] {
                assert_eq!(ask(&base, &id, true, route, body).0, 403, "{route}");
            }
            assert_eq!(there.downloads.load(Ordering::SeqCst), 0);
            continue;
        }
        let (status, reply) = ask(&base, &id, true, load, "");
        assert_eq!(status, 200, "{reply}");
        assert!(bot.scripts.loaded().unwrap().ends_with("farm/GoldFarm.ts"));
        #[cfg(unix)]
        {
            let outside = bot.paths.root.join("outside.ts");
            std::fs::write(&outside, WAIT).unwrap();
            let link = bot.paths.scripts_dir().join("link.ts");
            std::os::unix::fs::symlink(&outside, link).unwrap();
            let (status, reply) = ask(&base, &id, true, "/script/load?path=link.ts", "");
            assert_eq!(status, 403, "{reply}");
        }
        let (status, reply) = ask(&base, &id, true, "/script/start", &body);
        assert_eq!(status, 200, "{reply}");
        eventually("gold farmed there", || logged(&bot, "farming gold"));
    }
    assert_eq!(here.downloads.load(Ordering::SeqCst), 0);
}
