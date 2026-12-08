//! Callback parity, state-machine unit tests, and tape-driven parity checks for `ProtocolHost`.

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use turu_bot::host::{FlashArg, FlashHost};
use turu_bot::tape::{self, Line};
use turu_protocol::ManualClock;
use turu_protocol::bridge::{CALLBACKS, ProtocolHost, RecordingSink};
use turu_protocol::wire;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("protocol/ sits inside workspace root")
        .to_path_buf()
}

fn exposed_as3_callbacks() -> BTreeSet<String> {
    let dir = repo_root().join("host/as3/turu/host");
    let mut out = BTreeSet::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("as") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("expose(\"")
                && let Some(end) = rest.find('"')
            {
                out.insert(rest[..end].to_owned());
            }
        }
    }
    out
}

#[test]
fn protocol_host_exposes_every_turu_swf_callback_exactly() {
    let as3 = exposed_as3_callbacks();
    let proto: BTreeSet<String> = CALLBACKS.iter().map(|&s| s.to_owned()).collect();
    assert_eq!(
        proto.len(),
        CALLBACKS.len(),
        "duplicate entries in bridge::CALLBACKS"
    );
    let missing: Vec<&String> = as3.difference(&proto).collect();
    let extra: Vec<&String> = proto.difference(&as3).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "ProtocolHost callbacks out of sync with host/as3/turu/host/*.as:\nmissing: {missing:?}\nextra: {extra:?}"
    );

    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);
    let raw = host.call("hostInfo", vec![]).unwrap();
    let info: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(info["name"], "turu-protocol");
    assert_eq!(info["callbacks"].as_array().unwrap().len(), as3.len());
    assert!(host.player_packets());
}

#[test]
fn combat_skills_haste_cap_dual_auras_and_cooldown_refund() {
    let clock = Arc::new(ManualClock::new(100_000));
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::with_clock(sink.clone(), clock.clone());

    host.apply_packet(&wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 7,
                    "areaName": "ultradrago-1001",
                    "strMapName": "ultradrago",
                    "strMapFileName": "ultradrago.swf",
                    "monmap": [{"MonMapID": 1, "MonID": 99, "strFrame": "r2"}],
                    "mondef": [{"MonID": 99, "strMonName": "King Drago", "intLevel": 100, "intHP": 500000, "intHPMax": 500000}],
                    "uoBranch": [{"entID": 42, "strUsername": "Questwalker", "intHP": 4000, "intHPMax": 4000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "r2", "strPad": "Left"}]
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "initUserData",
                    "uid": 42,
                    "data": {"strUsername": "Questwalker", "strClassName": "Lord Of Order", "iCP": 302500, "strGender": "M", "iBagSlots": 50, "iHouseSlots": 20, "strQuests": "005"}
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 7, "o": {"cmd": "stu", "sta": {"$tha": 0.30}}}
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "sAct",
                    "actions": {
                        "active": [
                            {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "isOK": true},
                            {"ref": "a1", "nam": "Skill 1", "cd": 4000, "isOK": true},
                            {"ref": "i1", "nam": "Scroll of Enrage", "cd": 6000, "isOK": true}
                        ],
                        "passive": []
                    }
                }
            }
        })
        .to_string(),
    ));

    // Target boss and verify availableMonsters / getTargetMonster.
    assert_eq!(
        host.call("attackMonsterName", vec!["Drago".into()])
            .unwrap(),
        "true"
    );
    let target: Value =
        serde_json::from_str(&host.call("getTargetMonster", vec![]).unwrap()).unwrap();
    assert_eq!(target["strMonName"], "King Drago");

    // Apply self haste aura (+0.30, already included in $tha) + stacking Feeding aura + target Focus aura.
    // Also test AoE comma-separated tInf (`m:1`) and string-encoded `val`.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "ct",
                    "a": [
                        {"cmd": "aura+", "tInf": "p:42", "aura": {"nam": "Feeding", "val": "1", "dur": 10}},
                        {"cmd": "aura*", "tInf": "p:42", "aura": {"nam": "Feeding", "val": "1", "dur": 10}},
                        {"cmd": "aura+", "tInf": "m:1,m:999", "aura": {"nam": "Focus", "val": 1, "dur": 6}}
                    ]
                }
            }
        })
        .to_string(),
    ));

    // Verify dual aura models: hudAuras stacks (n == 2) and raw target aura Focus with ts/dur.
    let snaps: Value =
        serde_json::from_str(&host.call("GetAuraSnapshots", vec!["Self".into()]).unwrap()).unwrap();
    let feeding = snaps
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["nam"] == "Feeding")
        .expect("Feeding in hudAuras");
    assert_eq!(feeding["n"], 2);
    assert_eq!(
        host.call("HasAnyActiveAura", vec!["Target".into(), "Focus".into()])
            .unwrap(),
        "true"
    );

    // Cast skill 1 (base CD 4000 ms * 0.50 cap = 2000 ms) and check GCD + haste CD.
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%7%1%a1>m:1%wvz%")
    );
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");

    // Server "Please slow down" refunds the skill cooldown immediately.
    host.apply_packet(&wire::parse("%xt%warning%-1%Please slow down.%"));
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "true");

    // Cast scroll (slot 5) -> i1>m:1.
    assert_eq!(host.call("useSkill", vec![5.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%7%2%i1>m:1%wvz%")
    );

    // Advance past Focus & Feeding duration (10 s + 2 s grace) -> Focus expires and re-applying
    // Feeding starts back at stack 1 (not 3).
    clock.advance(13_000);
    assert_eq!(
        host.call("HasAnyActiveAura", vec!["Target".into(), "Focus".into()])
            .unwrap(),
        "false"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 7, "o": {"cmd": "ct", "a": [
                {"cmd": "aura*", "tInf": "p:42", "aura": {"nam": "feeding", "val": 1, "dur": 10}}
            ]}}
        })
        .to_string(),
    ));
    let snaps2: Value =
        serde_json::from_str(&host.call("GetAuraSnapshots", vec!["Self".into()]).unwrap()).unwrap();
    let feeding2 = snaps2
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["nam"].as_str().unwrap().eq_ignore_ascii_case("feeding"))
        .unwrap();
    assert_eq!(feeding2["n"], 1);

    // Self (`tgt: "s"`) skill casts without a monster target and targets `p:42`.
    host.call("callGameFunction", vec!["world.cancelTarget".into()])
        .unwrap();
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 7, "o": {"cmd": "sAct", "actions": {"active": [
                {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "tgt": "h", "isOK": true},
                {"ref": "a1", "nam": "Self Buff", "cd": 4000, "tgt": "s", "isOK": true}
            ], "passive": []}}}
        })
        .to_string(),
    ));
    assert_eq!(host.call("canUseSkill", vec![0.into()]).unwrap(), "false");
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%7%3%a1>p:42%wvz%")
    );

    // Negative haste clamps down to -1.0 (2.0x CD), not -0.5.
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 7, "o": {"cmd": "stu", "sta": {"$tha": -1.0}}}}).to_string(),
    ));
    assert!((host.world().read().haste_multiplier() - 2.0).abs() < 1e-6);
}

#[test]
fn inventory_pools_quests_shops_party_and_synthetic_ui() {
    let clock = Arc::new(ManualClock::new(50_000));
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::with_clock(sink.clone(), clock);

    host.world().write().set_login(
        "Questwalker",
        "pw",
        json!({"iUpgDays": -1}),
        vec![json!({"sName": "Twig", "sIP": "127.0.0.1", "iPort": 5588})],
    );
    assert_eq!(
        host.call("getGameObject", vec!["mcLogin.visible".into()])
            .unwrap(),
        "true"
    );
    assert_eq!(
        host.call("getGameObject", vec!["mcLogin.sl.iList.numChildren".into()])
            .unwrap(),
        "1"
    );
    assert_eq!(
        host.call("getGameObjectS", vec!["objLogin.iUpgDays".into()])
            .unwrap(),
        "-1"
    );

    host.apply_packet(&wire::parse("%xt%loginResponse%-1%true%10%Questwalker%"));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 5,
                "o": {
                    "cmd": "initUserData",
                    "uid": 10,
                    "data": {"strUsername": "Questwalker", "iBagSlots": 10, "iHouseSlots": 5, "strQuests": "003", "iRank": 10}
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 5,
                "o": {
                    "cmd": "loadInventoryBig",
                    "iMiscSlots": 20,
                    "items": [
                        {"ItemID": 1, "sName": "Blade &amp; Shield", "sType": "Sword", "sES": "Weapon", "bEquip": 1, "iQty": 1, "iStk": 1},
                        {"ItemID": 2, "sName": "Rogue", "sType": "Class", "sES": "ar", "bEquip": 1, "iQty": 302500, "iStk": 1},
                        {"ItemID": 3, "sName": "Essence", "sType": "Item", "iQty": 5, "iStk": 100}
                    ],
                    "hitems": []
                }
            }
        })
        .to_string(),
    ));

    // Only Sword counts toward bag slots (Class is free, Item is misc).
    assert_eq!(host.call("inventoryBagUsedSlots", vec![]).unwrap(), "1");

    // selectArrayObjectsWhere with HTML-entity loose matching.
    let mut filter = BTreeMap::new();
    filter.insert("sName".into(), FlashArg::String("blade & shield".into()));
    filter.insert("bEquip".into(), FlashArg::Bool(true));
    let matched: Value = serde_json::from_str(
        &host
            .call(
                "selectArrayObjectsWhere",
                vec!["world.myAvatar.items".into(), FlashArg::Object(filter)],
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(matched.as_array().unwrap().len(), 1);
    assert_eq!(matched[0]["ItemID"], 1);

    // Shop requirements & buyItemByID.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 5,
                "o": {
                    "cmd": "loadShop",
                    "shopinfo": {
                        "ShopID": 99,
                        "items": [{
                            "ItemID": 50,
                            "ShopItemID": 500,
                            "sName": "Epic Blade",
                            "iQty": 1,
                            "iQSindex": 2,
                            "iQSvalue": 4,
                            "turnin": [{"ItemID": 3, "sName": "Essence", "iQty": 10}]
                        }]
                    }
                }
            }
        })
        .to_string(),
    ));
    let unmet: Value = serde_json::from_str(
        &host
            .call(
                "getUnmetPurchaseRequirements",
                vec![50.into(), 500.into(), 1.into()],
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(unmet.as_array().unwrap().len(), 2);

    // world.toggleMonsters flips ui.monsterIcon.redX.visible.
    assert_eq!(
        host.call("getGameObject", vec!["ui.monsterIcon.redX.visible".into()])
            .unwrap(),
        "false"
    );
    host.call("callGameFunction", vec!["world.toggleMonsters".into()])
        .unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["ui.monsterIcon.redX.visible".into()])
            .unwrap(),
        "true"
    );

    // Party packets.
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 5, "o": {"cmd": "pi", "owner": "Questwalker", "ul": ["Questwalker", "Ally"]}}})
            .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.partyOwner".into()])
            .unwrap(),
        "\"Questwalker\""
    );
    let members: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.partyMembers".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(members, json!(["Questwalker", "Ally"]));

    // Bank load sets ui.mcPopup.currentLabel = "Bank".
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 5, "o": {"cmd": "loadBank", "items": []}}}).to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["ui.mcPopup.currentLabel".into()])
            .unwrap(),
        "\"Bank\""
    );

    // dropItem + getDrop adds picked-up item to inventory.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 5, "o": {"cmd": "dropItem", "items": {
                "777": {"ItemID": 777, "sName": "Relic", "sType": "Item", "iQty": 1, "iStk": 50}
            }}}
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 5, "o": {"cmd": "getDrop", "bSuccess": 1, "ItemID": 777, "CharItemID": 9001, "iQty": 1, "iQtyNow": 1}}
        })
        .to_string(),
    ));
    assert!(
        host.world()
            .read()
            .items
            .iter()
            .any(|it| it["ItemID"] == 777 && it["sName"] == "Relic")
    );

    // Cross-player equipItem (different uid) must NOT unequip our weapon; our equipItem with strES works.
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 5, "o": {"cmd": "equipItem", "uid": 999, "ItemID": 888, "strES": "Weapon"}}})
            .to_string(),
    ));
    assert_eq!(host.world().read().items[0]["bEquip"], 1);

    // updateQuest updates strQuests base-36 progress.
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 5, "o": {"cmd": "updateQuest", "iIndex": 2, "iValue": 10}}})
            .to_string(),
    ));
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getQuestValue".into(), 2.into()]
        )
        .unwrap(),
        "10"
    );

    // getGameObjectKey with dotted key and empty key; isNull on Value::Null.
    host.apply_packet(&wire::parse("%xt%uotls%-1%mr.smith%intHP:100%"));
    assert_ne!(
        host.call(
            "getGameObjectKey",
            vec!["world.uoTree".into(), "mr.smith".into()]
        )
        .unwrap(),
        "null"
    );
    assert_eq!(
        host.call("getGameObjectKey", vec!["world.uoTree".into(), "".into()])
            .unwrap(),
        "null"
    );
    assert_eq!(
        host.call("isNull", vec!["world.actions.active.5".into()])
            .unwrap(),
        "true"
    );

    // jumpCorrectRoom with clientOnly=true updates local cell without sending moveToCell.
    let sent_before = sink.sent.lock().len();
    host.call(
        "jumpCorrectRoom",
        vec!["r9".into(), "Left".into(), false.into(), true.into()],
    )
    .unwrap();
    assert_eq!(sink.sent.lock().len(), sent_before);
    assert_eq!(
        host.call("getGameObject", vec!["world.strFrame".into()])
            .unwrap(),
        "\"r9\""
    );

    // connectTo(ip, port) sets serverIP and server info.
    host.call(
        "callGameFunction",
        vec!["connectTo".into(), "127.0.0.1".into(), 5589.into()],
    )
    .unwrap();
    assert_eq!(
        host.call("getGameObjectS", vec!["serverIP".into()])
            .unwrap(),
        "\"127.0.0.1\""
    );

    // Disconnect clears stale world/avatar state and invalidates ReadCache.
    host.apply_disconnected("lost");
    let snap: Value =
        serde_json::from_str(&host.call("snapshot", vec![false.into()]).unwrap()).unwrap();
    assert_eq!(snap["loggedIn"], false);
    assert_eq!(snap["world"], false);
    assert_eq!(snap["avatar"], false);
    assert_eq!(
        host.call("isNull", vec!["world.myAvatar".into()]).unwrap(),
        "true"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
        "null"
    );
}

#[test]
fn tape_replay_parity_against_committed_tapes() {
    let tapes_dir = repo_root().join("bot/tests/tapes");
    let mut tape_files: Vec<PathBuf> = fs::read_dir(&tapes_dir)
        .expect("read bot/tests/tapes")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".tape.jsonl.gz"))
        .collect();
    tape_files.sort();
    assert!(
        tape_files.len() >= 7,
        "expected >= 7 committed tapes, got {}",
        tape_files.len()
    );

    let mut total_checked = 0usize;
    let mut total_matched = 0usize;

    for tape_path in tape_files {
        let tape =
            tape::read(&tape_path).unwrap_or_else(|e| panic!("read {}: {e}", tape_path.display()));
        let base_ms = i64::try_from(tape.header.started_unix_ms).unwrap_or(0);
        let clock = Arc::new(ManualClock::new(base_ms));
        let sink = Arc::new(RecordingSink::default());
        let host = ProtocolHost::with_clock(sink, clock.clone());

        if tape.header.from_world {
            let mut w = host.world().write();
            w.connected = true;
            w.username = "Questwalker".into();
        }

        let mut saw_area = false;
        for line in &tape.lines {
            match line {
                Line::Received { t, text, .. } => {
                    clock.set(base_ms + i64::try_from(*t).unwrap_or(0));
                    let pkt = wire::parse(text);
                    if matches!(&pkt, wire::Packet::Json { cmd: Some(c), .. } if c == "moveToArea")
                    {
                        saw_area = true;
                    }
                    host.apply_packet(&pkt);
                }
                Line::Sent { t, text, .. } => {
                    clock.set(base_ms + i64::try_from(*t).unwrap_or(0));
                    host.apply_outgoing(text);
                }
                Line::Call {
                    t,
                    name,
                    args,
                    answer: Some(expected),
                    ..
                } if saw_area => {
                    clock.set(base_ms + i64::try_from(*t).unwrap_or(0));
                    // Verify core packet-derived reads match the recorded Ruffle answers.
                    let is_checked = match name.as_str() {
                        "isLoggedIn" => true,
                        "getGameObject" => args.first().and_then(Value::as_str).is_some_and(|p| {
                            matches!(
                                p,
                                "world.strMapName"
                                    | "world.strFrame"
                                    | "world.curRoom"
                                    | "world.strAreaName"
                                    | "world.myAvatar.dataLeaf.intHP"
                                    | "world.myAvatar.dataLeaf.intMP"
                                    | "world.myAvatar.dataLeaf.intState"
                            )
                        }),
                        _ => false,
                    };
                    if is_checked {
                        let flash_args: Vec<FlashArg> =
                            args.iter().cloned().map(FlashArg::from).collect();
                        let actual = host.call(name, flash_args).unwrap();
                        total_checked += 1;
                        if actual == *expected {
                            total_matched += 1;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    assert!(
        total_checked > 50,
        "expected > 50 tape-parity checks across committed tapes, got {total_checked}"
    );
    // Allow minor in-flight timing skew where Call.n was logged before its packet arrived;
    // require >= 95% exact match across all 7 tapes.
    let ratio = (total_matched as f64) / (total_checked as f64);
    assert!(
        ratio >= 0.95,
        "tape parity too low: {total_matched}/{total_checked} ({:.1}%)",
        ratio * 100.0
    );
}
