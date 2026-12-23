//! turu.swf's batched reads (docs/HOST_SWF_PROPOSAL.md M4): the skill timer's one `snapshot` a
//! tick, `getMany` and `selectArrayObjectsWhere`, against a fake game.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// A logged-in, loaded player fighting a monster. Records the engine's calls by name and first
/// argument; a batched read is answered from the single reads, which aren't recorded.
#[derive(Default)]
struct FakeGame {
    calls: Mutex<Vec<String>>,
    /// The target is dead.
    target_dead: AtomicBool,
    /// Override `MonMapID` for the targeted monster (0 uses default 9).
    target_map_id: AtomicI64,
    /// Skill slots passed to `useSkill`.
    used_skills: Mutex<Vec<i64>>,
    /// A skill slot a monster has locked (0: none).
    locked_skill: AtomicI64,
    /// A skill slot on a cooldown that doesn't end (0: none).
    cooling_skill: AtomicI64,
    /// Whether quest 555 is currently in progress.
    quest_in_progress: AtomicBool,
    /// Packets sent via `sfc.sendString`.
    sent_packets: Mutex<Vec<String>>,
}

impl FlashHost for FakeGame {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        let first = match args.first() {
            Some(FlashArg::String(s)) => s.clone(),
            Some(FlashArg::Bool(b)) => b.to_string(),
            _ => String::new(),
        };
        if name == "useSkill"
            && let Some(FlashArg::Number(slot)) = args.first()
        {
            self.used_skills.lock().push(*slot as i64);
        }
        self.calls
            .lock()
            .push(format!("{name} {first}").trim().to_owned());
        if let Some(answer) = turu_bot::testing::batched(name, &args, |n, a| self.single(n, a)) {
            return Ok(answer);
        }
        Ok(self.single(name, args))
    }
}

impl FakeGame {
    fn single(&self, name: &str, args: Vec<FlashArg>) -> String {
        let path = match args.first() {
            Some(FlashArg::String(s)) => s.as_str(),
            _ => "",
        };
        let locked = self.locked_skill.load(Ordering::SeqCst);
        if name == "canUseSkill"
            && let Some(FlashArg::Number(slot)) = args.first()
        {
            let slot = *slot as i64;
            let cooling = self.cooling_skill.load(Ordering::SeqCst);
            return (slot != locked && slot != cooling).to_string();
        }
        if name == "getGameObject"
            && let Some(slot) = path
                .strip_prefix("world.actions.active.")
                .and_then(|p| p.strip_suffix(".skillLock"))
        {
            return (slot == locked.to_string()).to_string();
        }
        match (name, path) {
            ("isLoggedIn", _) => "true".into(),
            ("isNull", _) => "false".into(),
            ("getTargetMonster", _) => {
                let hp = if self.target_dead.load(Ordering::SeqCst) {
                    0
                } else {
                    10
                };
                let map_id = match self.target_map_id.load(Ordering::SeqCst) {
                    0 => 9,
                    id => id,
                };
                json!({
                    "MonID": 1,
                    "MonMapID": map_id,
                    "strMonName": "Frogzard",
                    "intHP": hp,
                    "intState": 1,
                    "sFile": "frogzard.swf",
                    "iDPS": 99
                })
                .to_string()
            }
            ("callGameFunction", "world.isQuestInProgress") => {
                self.quest_in_progress.load(Ordering::SeqCst).to_string()
            }
            ("callGameFunction", "world.maximumQuestTurnIns") => "1".into(),
            ("callGameFunction", "sfc.sendString") => {
                if let Some(FlashArg::String(pkt)) = args.get(1) {
                    if pkt.contains("%tryQuestComplete%") {
                        self.quest_in_progress.store(false, Ordering::SeqCst);
                    }
                    self.sent_packets.lock().push(pkt.clone());
                }
                "null".into()
            }
            ("getGameObject", "world.questTree.555") => json!({
                "QuestID": 555,
                "sName": "  Slim Summary Quest  ",
                "status": "c",
                "bOnce": false,
                "sField": "",
                "sDesc": "A very long quest description that should not cross questStates.",
                "sEndText": "A very long completion dialogue.",
                "oItems": { "101": { "ItemID": 101, "sName": "Temp Drop", "iQty": 5 } },
                "oRewards": { "itemsS": { "202": { "ItemID": 202, "sName": "Reward", "iQty": 1 } } }
            })
            .to_string(),
            ("getGameObject", "world.lock.tryQuestComplete") => {
                json!({ "ts": 0, "cd": 0 }).to_string()
            }
            ("getGameObject", "world.curRoom") => "42".into(),
            ("getGameObject", "litePreference.data.bReaccept") => "true".into(),
            ("getGameObject", "world.myAvatar.dataLeaf.intState") => "2".into(),
            ("getGameObject", "world.myAvatar.dataLeaf.intHP") => "800".into(),
            ("getGameObject", "world.myAvatar.dataLeaf.intHPMax") => "1000".into(),
            ("getGameObject", "world.myAvatar.dataLeaf.intMP") => "30".into(),
            ("getGameObject", "world.myAvatar.dataLeaf.intMPMax") => "100".into(),
            ("getGameObject", "world.myAvatar.items.length") => "3".into(),
            ("getGameObject", "world.mapLoadInProgress") => "false".into(),
            ("getGameObject", "world.myAvatar.objData.iRank") => "10".into(),
            ("getGameObject", "world.myAvatar.objData.intGold") => "1200".into(),
            ("getGameObject", "world.strFrame") => "\"Enter\"".into(),
            ("getGameObject", "world.myAvatar.items") => json!([
                { "ItemID": 1, "sName": "Gold Voucher 100k", "iQty": 2, "sType": "Item" },
                { "ItemID": 2, "sName": "Rogue", "iQty": 1, "sType": "Class", "bEquip": 1 },
                { "ItemID": 3, "sName": "Warrior", "iQty": 1, "sType": "Class", "bEquip": 0 }
            ])
            .to_string(),
            ("callGameFunction0", "world.myAvatar.pMC.artLoaded") => "true".into(),
            _ => "null".into(),
        }
    }

    fn count(&self, call: &str) -> usize {
        self.calls.lock().iter().filter(|c| *c == call).count()
    }
}

fn bot() -> (Arc<Bot>, Arc<FakeGame>) {
    crate::common::data_dir();
    let game = Arc::new(FakeGame::default());
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    (bot, game)
}

fn call(bot: &Arc<Bot>, method: &str, args: Value) -> Value {
    let args = args.as_array().cloned().unwrap_or_default();
    turu_bot::api::dispatch(bot, method, &args).unwrap_or_else(|e| panic!("{method}: {e}"))
}

#[test]
fn the_skill_timer_reads_one_snapshot_a_tick() {
    let (bot, game) = bot();
    call(
        &bot,
        "skills.startSkills",
        json!(["1 | 2", 10, "UseIfAvailable"]),
    );
    std::thread::sleep(Duration::from_millis(1000));
    call(&bot, "skills.stop", json!([]));
    let snapshots = game.count("snapshot true");
    assert!(
        (5..=12).contains(&snapshots),
        "{snapshots} snapshots in a second"
    );
    // It fought: the snapshot said alive, loaded, logged in and a living target.
    assert!(game.count("useSkill") >= 5, "{:?}", game.calls.lock());
    // None of the reads the snapshot replaces.
    let calls = game.calls.lock();
    for single in [
        "isLoggedIn",
        "isNull world.myAvatar",
        "getTargetMonster",
        "getGameObject world.myAvatar.dataLeaf.intState",
        "getGameObject world.myAvatar.items.length",
        "getGameObject world.mapLoadInProgress",
        "callGameFunction0 world.myAvatar.pMC.artLoaded",
        "getGameObject world.myAvatar.objData.iRank",
    ] {
        assert!(!calls.iter().any(|c| c == single), "{single} in {calls:?}");
    }
}

/// The slots a "Wait for Cooldown" rotation of `1 | 1 | 2` uses in a second, set up by `with`.
fn waiting_rotation(with: impl Fn(&FakeGame)) -> Vec<i64> {
    let (bot, game) = bot();
    with(&game);
    call(
        &bot,
        "skills.startSkills",
        json!(["1 | 1 | 2", 100, "WaitForCooldown"]),
    );
    std::thread::sleep(Duration::from_millis(1000));
    call(&bot, "skills.stop", json!([]));
    game.used_skills.lock().clone()
}

/// Binky's "Skill Locked" (45 s) held the rotation up for the skill's whole timeout.
#[test]
fn a_waiting_rotation_skips_a_locked_skill() {
    let used = waiting_rotation(|game| game.locked_skill.store(1, Ordering::SeqCst));
    assert!(!used.is_empty(), "the rotation waited for the locked skill");
    assert!(used.iter().all(|slot| *slot == 2), "{used:?}");
}

/// The lock lands while the rotation already waits for that skill's cooldown.
#[test]
fn a_skill_locked_during_the_wait_ends_it() {
    let (bot, game) = bot();
    game.cooling_skill.store(1, Ordering::SeqCst);
    call(
        &bot,
        "skills.startSkills",
        json!(["1 | 2", 100, "WaitForCooldown"]),
    );
    std::thread::sleep(Duration::from_millis(400));
    let before = game.used_skills.lock().clone();
    game.locked_skill.store(1, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(600));
    call(&bot, "skills.stop", json!([]));
    assert_eq!(before, Vec::<i64>::new());
    assert!(game.used_skills.lock().contains(&2));
}

/// A skill that is only on cooldown is still waited for: the rotation keeps its order.
#[test]
fn a_waiting_rotation_waits_for_a_cooldown() {
    let used = waiting_rotation(|game| game.cooling_skill.store(1, Ordering::SeqCst));
    assert_eq!(used, Vec::<i64>::new());
}

/// Starts the skill timer on `skills` for half a second; how many skills it used.
fn skills_used(skills: &str) -> (usize, Arc<FakeGame>) {
    let (bot, game) = bot();
    call(
        &bot,
        "skills.startSkills",
        json!([skills, 10, "UseIfAvailable"]),
    );
    std::thread::sleep(Duration::from_millis(500));
    call(&bot, "skills.stop", json!([]));
    (game.count("useSkill"), game)
}

#[test]
fn health_and_mana_rules_read_four_figures_in_one_call() {
    // 80% HP and 30 MP: the rules hold.
    let (used, game) = skills_used("1 H>50% M<50#");
    assert!(used > 0, "{:?}", game.calls.lock());
    assert!(game.count("getMany") > 0);
    let calls = game.calls.lock();
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("getGameObject world.myAvatar.dataLeaf")),
        "{calls:?}"
    );
    drop(calls);
    // They don't.
    for skills in ["1 H<50%", "1 M>50#"] {
        let (used, game) = skills_used(skills);
        assert_eq!(used, 0, "{skills}: {:?}", game.calls.lock());
    }
}

#[test]
fn the_skill_timer_without_a_living_target_doesnt_attack() {
    let (bot, game) = bot();
    game.target_dead.store(true, Ordering::SeqCst);
    call(
        &bot,
        "skills.startSkills",
        json!(["1 | 2", 10, "UseIfAvailable"]),
    );
    std::thread::sleep(Duration::from_millis(500));
    call(&bot, "skills.stop", json!([]));
    assert!(game.count("snapshot true") > 0);
    assert_eq!(game.count("useSkill"), 0, "{:?}", game.calls.lock());
}

#[test]
fn attacking_without_a_target_leaves_the_target_alone() {
    let (bot, game) = bot();
    bot.options.write().attack_without_target = true;
    call(
        &bot,
        "skills.startSkills",
        json!(["1 | 2", 10, "UseIfAvailable"]),
    );
    std::thread::sleep(Duration::from_millis(500));
    call(&bot, "skills.stop", json!([]));
    assert!(game.count("snapshot false") > 0, "{:?}", game.calls.lock());
    assert_eq!(game.count("snapshot true"), 0);
    assert!(game.count("useSkill") > 0);
}

#[test]
fn scripts_read_several_values_with_get_many() {
    let (bot, game) = bot();
    let values = call(
        &bot,
        "flash.getMany",
        json!([{ "gold": "world.myAvatar.objData.intGold", "cell": "world.strFrame", "nothing": "world.noSuch" }]),
    );
    assert_eq!(
        values,
        json!({ "gold": 1200, "cell": "Enter", "nothing": null })
    );
    assert_eq!(*game.calls.lock(), ["getMany"]);
    let error =
        turu_bot::api::dispatch(&bot, "flash.getMany", &[json!({ "gold": 1 })]).unwrap_err();
    assert!(error.to_string().contains("gold"), "{error}");
}

#[test]
fn item_checks_send_a_filter_and_check_its_answer() {
    let (bot, game) = bot();
    assert_eq!(
        call(
            &bot,
            "inventory.getQuantity",
            json!(["  gold voucher 100K "])
        ),
        json!(2)
    );
    assert_eq!(
        call(&bot, "inventory.getItem", json!([3]))["name"],
        json!("Warrior")
    );
    // The equipped class: `bEquip` true and `sType` Class (Warrior is a class, not worn).
    assert_eq!(call(&bot, "player.currentClass", json!([])), json!("Rogue"));
    // (`currentClass` first asks whether you're logged in.)
    // What you wear: only the items with `bEquip` set.
    let worn = call(&bot, "inventory.equippedItems", json!([]));
    assert_eq!(worn.as_array().map(Vec::len), Some(1), "{worn}");
    assert_eq!(worn[0]["name"], json!("Rogue"));
    let calls = game.calls.lock();
    assert!(
        calls
            .iter()
            .filter(|c| !c.starts_with("snapshot"))
            .all(|c| c == "selectArrayObjectsWhere world.myAvatar.items"),
        "{calls:?}"
    );
}

#[test]
fn reset_on_target_reuses_snapshot_without_calling_get_target_monster() {
    let dir = tempfile::tempdir().unwrap();
    let paths = turu_bot::paths::Paths {
        root: dir.path().to_owned(),
    };
    let game = Arc::new(FakeGame::default());
    let bot = Bot::with_paths(paths);
    bot.set_host(Some(game.clone()));

    // Verify `snapshot(true)` projects `target` to `Monster`'s 9 fields, omitting extra `objData`.
    let raw_snap = turu_bot::testing::batched("snapshot", &[FlashArg::Bool(true)], |n, a| {
        game.single(n, a)
    })
    .unwrap();
    let snap_json: Value = serde_json::from_str(&raw_snap).unwrap();
    let target_obj = snap_json["target"].as_object().unwrap();
    assert_eq!(target_obj.get("MonMapID"), Some(&json!(9)));
    assert!(!target_obj.contains_key("sFile"));
    assert!(!target_obj.contains_key("iDPS"));

    let set = turu_bot::skills::AdvancedSkill {
        class_name: "ResetClass".into(),
        mode: "Base".into(),
        skills: "1 | 2 | 3 | 4 | 5".into(),
        skill_timeout: 10,
        skill_use_mode: turu_bot::skills::SkillUseMode::UseIfAvailable,
        reset_on_target: true,
    };
    turu_bot::skills::save_advanced_skills(&bot.paths, &[set]).unwrap();
    bot.skills
        .start_advanced(&bot, Some("ResetClass"), false, "Base")
        .unwrap();

    // Wait for at least two casts on target 9 (slots 1, 2).
    let mut waited = 0;
    while game.used_skills.lock().len() < 2 && waited < 1000 {
        std::thread::sleep(Duration::from_millis(20));
        waited += 20;
    }
    let at_switch = game.used_skills.lock().len();
    assert!(at_switch >= 2, "used_skills: {:?}", game.used_skills.lock());

    // Switch target to MonMapID 10 and wait for two more casts; combo must reset to slot 1.
    game.target_map_id.store(10, Ordering::SeqCst);
    waited = 0;
    while game.used_skills.lock().len() < at_switch + 2 && waited < 1000 {
        std::thread::sleep(Duration::from_millis(20));
        waited += 20;
    }
    bot.skills.stop();

    assert_eq!(
        game.count("getTargetMonster"),
        0,
        "reset_on_target must reuse snapshot(true): {:?}",
        game.calls.lock()
    );
    assert!(game.count("snapshot true") > 0);
    let used = game.used_skills.lock().clone();
    assert!(
        used[at_switch..].contains(&1),
        "expected combo reset to slot 1 after target switch: {used:?} (switch at {at_switch})"
    );
}

#[test]
fn quest_states_projects_slim_summary_and_turns_in_registered_quest() {
    let (bot, game) = bot();
    game.quest_in_progress.store(true, Ordering::SeqCst);

    // Verify `testing::batched("questStates", ...)` projects down to the 5 summary keys.
    let raw = turu_bot::testing::batched(
        "questStates",
        &[FlashArg::List(vec![555i64.into()])],
        |n, a| game.single(n, a),
    )
    .unwrap();
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    let entry = &parsed["555"];
    assert_eq!(entry["inProgress"], json!(true));
    let summary = entry["quest"].as_object().unwrap();
    assert_eq!(summary.get("QuestID"), Some(&json!(555)));
    assert_eq!(summary.get("sName"), Some(&json!("  Slim Summary Quest  ")));
    assert_eq!(summary.get("status"), Some(&json!("c")));
    assert_eq!(summary.get("bOnce"), Some(&json!(false)));
    assert_eq!(summary.get("sField"), Some(&json!("")));
    for omitted in ["sDesc", "sEndText", "oItems", "oRewards"] {
        assert!(
            !summary.contains_key(omitted),
            "unexpected heavy field {omitted} in {summary:?}"
        );
    }

    // Register quest 555 and verify the Quest Thread turns it in cleanly via the slim summary.
    bot.quests.register(&bot, &[(555, -1)]);
    let mut waited = 0;
    while game.sent_packets.lock().is_empty() && waited < 2000 {
        std::thread::sleep(Duration::from_millis(20));
        waited += 20;
    }
    bot.quests.unregister_all();
    bot.drops.stop();

    assert!(game.count("questStates") > 0, "{:?}", game.calls.lock());
    let packets = game.sent_packets.lock().clone();
    assert!(
        packets
            .iter()
            .any(|p| p == "%xt%zm%tryQuestComplete%42%555%-1%false%1%wvz%"),
        "expected tryQuestComplete packet, got {packets:?}"
    );
}
