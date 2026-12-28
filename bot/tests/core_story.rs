//! Runs `scripts/core/CoreStory.ts` against a fake game.

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::script;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// Answers "null" to everything, like a game with nothing loaded, and records the calls.
#[derive(Default)]
struct RecordingGame {
    calls: Mutex<Vec<(String, Vec<FlashArg>)>>,
    /// The quests load once the game was asked for quests more than this often: the server
    /// dropped the requests before. None: they never load.
    drops: Option<usize>,
}

impl RecordingGame {
    /// The IDs of each `world.showQuests`.
    fn shown(&self) -> Vec<String> {
        self.calls
            .lock()
            .iter()
            .filter(|(name, args)| {
                name == "callGameFunction"
                    && args.first() == Some(&FlashArg::String("world.showQuests".into()))
            })
            .filter_map(|(_, args)| match args.get(1) {
                Some(FlashArg::String(ids)) => Some(ids.clone()),
                _ => None,
            })
            .collect()
    }
}

impl FlashHost for RecordingGame {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let answer = match args.first() {
            Some(FlashArg::String(path))
                if name == "getGameObject"
                    && self.drops.is_some_and(|drops| self.shown().len() > drops) =>
            {
                path.strip_prefix("world.questTree.")
                    .map(|id| format!(r#"{{"QuestID":{id},"sName":"Quest {id}"}}"#))
            }
            _ => None,
        };
        self.calls.lock().push((name.to_owned(), args));
        Ok(answer.unwrap_or_else(|| "null".into()))
    }
}

fn run(name: &str, source: &str) -> (Arc<Bot>, Arc<RecordingGame>) {
    run_in(name, RecordingGame::default(), source)
}

fn run_in(name: &str, game: RecordingGame, source: &str) -> (Arc<Bot>, Arc<RecordingGame>) {
    let dir = std::env::temp_dir().join(format!("turu-test-story-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::common::data_dir();
    // The repo's scripts/core, imported by absolute path.
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scripts/core")
        .canonicalize()
        .unwrap();
    let source = source.replace("CORE", &core.to_string_lossy());
    std::fs::write(dir.join("main.ts"), source).unwrap();

    let game = Arc::new(game);
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    bot.scripts.load(&dir.join("main.ts"));
    script::start(&bot).unwrap();
    let start = Instant::now();
    while bot.scripts.is_running() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "script didn't finish: {}",
            bot.logs.script.text()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    (bot, game)
}

#[test]
fn preload_loads_the_quests_a_story_function_uses() {
    let (bot, game) = run(
        "preload",
        r#"import { bot } from "turu";
import { CoreStory } from "CORE/CoreStory";
import { Core } from "CORE/CoreBots";
const Story = new CoreStory();

function storyLine(): void {
    Story.preLoad(storyLine);
    Story.mapItemQuest(3907, "frozentower", 3022);
    Story.killQuest(3908, "frozentower", "Polar Elemental");
    if (!Story.questProgression(3911)) {
        Core.ensureAccept(3911);
    }
    Story.killQuest(6593, "stalagbite", ["Balboa", "Kuro"], { getReward: false });
    bot.log("not a quest 1234");
}

export default function main(): void {
    Core.actionDelay = 0;
    Story.preLoad(storyLine);
}
"#,
    );
    let log = bot.logs.script.text();
    assert!(log.contains("Loading 4 Quests."), "{log}");
    assert_eq!(game.shown(), ["3907,3908,3911,6593"], "{log}");
}

/// A server that drops the first requests ("Please slow down") doesn't stop the script: C# reads
/// QuestData.json after 2 s, which Turu doesn't have, so it keeps asking.
#[test]
fn ensure_load_asks_again_for_quests_the_server_dropped() {
    let source = |call: &str| {
        format!(
            r#"import {{ bot }} from "turu";
import {{ Core }} from "CORE/CoreBots";

export default function main(): void {{
    Core.actionDelay = 0;
    bot.log("loaded " + {call});
}}
"#
        )
    };
    let game = || RecordingGame {
        drops: Some(3),
        ..Default::default()
    };
    let (one, many) = std::thread::scope(|scope| {
        let one =
            scope.spawn(|| run_in("ensure-load", game(), &source("Core.ensureLoad(710).name")));
        let many = scope.spawn(|| {
            run_in(
                "ensure-load-many",
                game(),
                &source("Core.ensureLoadMany(710, 3172).map((q) => q.name).join()"),
            )
        });
        (one.join().unwrap(), many.join().unwrap())
    });
    let log = one.0.logs.script.text();
    assert!(log.contains("loaded Quest 710"), "{log}");
    assert_eq!(one.1.shown(), ["710"; 4], "{log}");
    let log = many.0.logs.script.text();
    assert!(log.contains("loaded Quest 710,Quest 3172"), "{log}");
    assert_eq!(many.1.shown(), ["710,3172"; 4], "{log}");
}
