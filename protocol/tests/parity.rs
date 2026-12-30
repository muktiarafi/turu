//! Callback parity, state-machine unit tests, and tape-driven parity checks for `ProtocolHost`.

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use turu_bot::host::{FlashArg, FlashHost};
use turu_bot::tape::{self, Line};
use turu_protocol::bridge::{CALLBACKS, ProtocolHost, RecordingSink};
use turu_protocol::wire;
use turu_protocol::{Clock, ManualClock};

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
                        {"cmd": "aura++", "tInf": "p:42", "aura": {"nam": "Feeding", "val": "1", "dur": 10, "stk": 2}},
                        {"cmd": "aura+", "tInf": "m:1,m:999", "aura": {"nam": "Focus", "val": 1, "dur": 6}},
                        {"cmd": "aura*", "tInf": "m:1"}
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
        Some("%xt%zm%gar%1%0%a1>m:1%wvz%")
    );
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");

    // Server "Please slow down" refunds skill 1's 2800 ms per-skill cooldown while backing off
    // skills for a full unscaled GCD (1500 ms) so the client doesn't immediately re-spam.
    host.apply_packet(&wire::parse("%xt%warning%-1%Please slow down.%"));
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");
    clock.advance(1499);
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");
    clock.advance(1);
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "true");

    // Cast scroll (slot 5) -> i1>m:1.
    assert_eq!(host.call("useSkill", vec![5.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%1%1%i1>m:1%wvz%")
    );

    // Advance past Focus & Feeding duration (10 s + 2 s grace) -> Focus expires and re-applying
    // Feeding without `stk` starts back at stack 1 (not 3), and a second `aura++` without `stk`
    // stays at stack 1 with `val == 1.0` (`++` is only the `forceShow` flag).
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
                {"cmd": "aura++", "tInf": "p:42", "aura": {"nam": "feeding", "val": 1, "dur": 10}}
            ]}}
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 7, "o": {"cmd": "ct", "a": [
                {"cmd": "aura++", "tInf": "p:42", "aura": {"nam": "feeding", "val": 1, "dur": 10}}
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
    assert_eq!(
        host.call("GetAurasValue", vec!["Self".into(), "feeding".into()])
            .unwrap(),
        "1"
    );

    // Self (`tgt: "s"`) skill: `canUseSkill` requires a live target (matching `Combat.as`),
    // while direct `useSkill` still casts without a target (`attackWithoutTarget`) and targets `p:42`.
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
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%1%2%a1>p:42%wvz%")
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

    // Party packets: an invite changes nothing, joining does; `partyMembers` leaves you out.
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 5, "o": {"cmd": "pi", "owner": "Stranger", "pid": 3}}})
            .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.partyID".into()])
            .unwrap(),
        "-1"
    );
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 5, "o": {"cmd": "pa", "owner": "Questwalker", "pid": 7, "ul": ["Questwalker", "Ally"]}}})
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
    assert_eq!(members, json!(["ally"]));
    assert_eq!(
        host.call("getGameObject", vec!["world.partyID".into()])
            .unwrap(),
        "7"
    );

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

#[test]
fn live_protocol_fixes_parity() {
    let clock = Arc::new(ManualClock::new(200_000));
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::with_clock(sink.clone(), clock.clone());

    host.apply_packet(&wire::parse("%xt%loginResponse%-1%true%10%Questwalker%"));

    // 1. moveToArea with outer envelope r: -1 must adopt data.areaId (4201).
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 4201,
                    "areaName": "championdrakath-1001",
                    "strMapName": "championdrakath",
                    "strMapFileName": "championdrakath.swf",
                    "monmap": [{"MonMapID": 1, "MonID": 99, "strFrame": "r2"}],
                    "mondef": [{"MonID": 99, "strMonName": "Champion Drakath", "intLevel": 100, "intHP": 20_000_000, "intHPMax": 20_000_000}],
                    "uoBranch": [
                        {"entID": 10, "strUsername": "Questwalker", "intHP": 4000, "intHPMax": 4000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "r2", "strPad": "Left"},
                        {"entID": 11, "strUsername": "AllyOne", "intHP": 4000, "intHPMax": 4000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "r2", "strPad": "Left"},
                        {"entID": 12, "strUsername": "AllyTwo", "intHP": 0, "intHPMax": 4000, "intMP": 100, "intMPMax": 100, "intState": 0, "strFrame": "r2", "strPad": "Left"},
                        {"entID": 13, "strUsername": "AllyThree", "intHP": 4000, "intHPMax": 4000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "Enter", "strPad": "Spawn"}
                    ]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.curRoom".into()])
            .unwrap(),
        "4201"
    );

    // 2. JSON uotls updates uo_tree and strFrame/strPad.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "uotls",
                    "unm": "Questwalker",
                    "o": {"intHP": 3500, "intState": 1, "strFrame": "r2", "strPad": "Left"}
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.dataLeaf.intHP".into()]
        )
        .unwrap(),
        "3500"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.strFrame".into()])
            .unwrap(),
        "\"r2\""
    );

    // 3. JSON mtls updates monster HP and clears stale auras on intState 0 or 1.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "m": {"1": {"intHP": 12_000_000, "intState": 2}},
                    "a": [{"cmd": "aura+", "tInf": "m:1", "aura": {"nam": "Focus", "val": 1, "dur": 6}}]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("attackMonsterID", vec![1.into()]).unwrap(),
        "true"
    );
    assert_eq!(
        host.call("HasAnyActiveAura", vec!["Target".into(), "Focus".into()])
            .unwrap(),
        "true"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "mtls",
                    "id": 1,
                    "o": {"intHP": 20_000_000, "intState": 1}
                }
            }
        })
        .to_string(),
    ));
    let target: Value =
        serde_json::from_str(&host.call("getTargetMonster", vec![]).unwrap()).unwrap();
    assert_eq!(target["intHP"], 20_000_000);
    assert_eq!(
        host.call("HasAnyActiveAura", vec!["Target".into(), "Focus".into()])
            .unwrap(),
        "false"
    );

    // 4. Friendly AoE skill expands to alive same-cell players up to tgtMax (Questwalker + AllyOne,
    // excluding dead AllyTwo and other-cell AllyThree).
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 4201, "o": {"cmd": "stu", "sta": {"$tha": 0.50}}}
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "sAct",
                    "actions": {
                        "active": [
                            {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "tgt": "h", "isOK": true},
                            {"ref": "a1", "nam": "Party Heal", "cd": 4000, "tgt": "f", "tgtMax": 4, "isOK": true}
                        ],
                        "passive": []
                    }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%1%0%a1>p:10,a1>p:11%wvz%")
    );

    // 5. Auto-attack (slot 0) is exempt from GCD, while GCD itself scales by haste (750 ms at 50%).
    assert_eq!(host.call("canUseSkill", vec![0.into()]).unwrap(), "true");
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");

    // 6. Consumables: world.equipUseableItem sends geia, seia populates slot 5 with sArg1,
    // and useSkill(5) includes sArg1 in gar.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "loadInventoryBig",
                    "iMiscSlots": 20,
                    "items": [
                        {"ItemID": 1749, "sName": "Scroll of Enrage", "sType": "Item", "sES": "None", "sLink": "enrage", "sMeta": "123", "bEquip": 0, "iQty": 50, "iStk": 100}
                    ],
                    "hitems": [],
                    "factions": [
                        {"FactionID": 44, "sName": "SpellCrafting", "iRep": 25_000}
                    ]
                }
            }
        })
        .to_string(),
    ));
    // 7. Faction rank is computed from iRep (25,000 rep -> rank 5).
    let factions: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.factions".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(factions[0]["iRank"], 5);

    let mut item_arg = BTreeMap::new();
    item_arg.insert("ItemID".into(), 1749.into());
    item_arg.insert("sLink".into(), FlashArg::String("enrage".into()));
    item_arg.insert("sMeta".into(), FlashArg::String("123".into()));
    host.call(
        "callGameFunction",
        vec!["world.equipUseableItem".into(), FlashArg::Object(item_arg)],
    )
    .unwrap();
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%geia%4201%enrage%123%1749%")
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "seia",
                    "iRes": 1,
                    "o": {"ref": "i1", "nam": "Scroll of Enrage", "cd": 6000, "tgt": "h", "isOK": true}
                }
            }
        })
        .to_string(),
    ));
    // Haste-scaled GCD boundary: 1500 ms * 0.5 = 750 ms -> still on GCD at +700 ms, ready at +800 ms.
    clock.advance(700);
    assert_eq!(host.call("canUseSkill", vec![5.into()]).unwrap(), "false");
    clock.advance(100);
    assert_eq!(host.call("canUseSkill", vec![5.into()]).unwrap(), "true");
    // Re-applying sAct with i1 must preserve sArg1 on slot 5.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "sAct",
                    "actions": {
                        "active": [
                            {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "tgt": "h", "isOK": true},
                            {"ref": "a1", "nam": "Single Heal", "cd": 4000, "tgt": "f", "tgtMax": 1, "isOK": true},
                            {"ref": "i1", "nam": "Scroll of Enrage", "cd": 6000, "tgt": "h", "isOK": true}
                        ],
                        "passive": []
                    }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.call("useSkill", vec![5.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%1%1%i1>m:1%1749%wvz%")
    );

    // Friendly tgtMax == 1 with explicit target_player_uid must emit at most 1 target.
    clock.advance(4_000);
    host.world().write().target_player_uid = Some(11);
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%gar%1%2%a1>p:11%wvz%")
    );

    // addFaction updates existing FactionID instead of duplicating.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "addFaction",
                    "faction": {"FactionID": 44, "sName": "SpellCrafting", "iRep": 302_500}
                }
            }
        })
        .to_string(),
    ));
    let factions2: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.factions".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(factions2.as_array().unwrap().len(), 1);
    assert_eq!(factions2[0]["iRank"], 10);

    // 8. world.showQuests splits CSV quest IDs into getQuests args.
    host.call(
        "callGameFunction",
        vec!["world.showQuests".into(), "8297,8298".into(), "q".into()],
    )
    .unwrap();
    assert_eq!(
        sink.sent.lock().last().map(String::as_str),
        Some("%xt%zm%getQuests%4201%8297%8298%")
    );

    // 9. loaderInfo.applicationDomain.getDefinition("InvCat") exposes MISC_SLOTS and MISC_TYPES.
    let inv_cat: Value = serde_json::from_str(
        &host
            .call(
                "callGameFunction",
                vec![
                    "loaderInfo.applicationDomain.getDefinition".into(),
                    "InvCat".into(),
                ],
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(inv_cat["MISC_SLOTS"], 20);
    assert!(
        inv_cat["MISC_TYPES"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "Note")
    );

    // 10. world.getQuestValue and updateQuest span strQuests, strQuests2, ..., strQuestsN (100 slots each).
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "initUserData",
                    "uid": 10,
                    "data": {"strUsername": "Questwalker", "strQuests": "005", "strQuests2": "0a", "strQuests3": "00z"}
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getQuestValue".into(), 2.into()]
        )
        .unwrap(),
        "5"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getQuestValue".into(), 101.into()]
        )
        .unwrap(),
        "10"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getQuestValue".into(), 202.into()]
        )
        .unwrap(),
        "35"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 4201, "o": {"cmd": "updateQuest", "iIndex": 150, "iValue": 12}}
        })
        .to_string(),
    ));
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getQuestValue".into(), 150.into()]
        )
        .unwrap(),
        "12"
    );

    // 11. enhanceItemShop updates EnhID/EnhLvl/EnhPatternID/ProcID on the target item.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "enhanceItemShop",
                    "bSuccess": 1,
                    "ItemID": 1749,
                    "iCost": 5000,
                    "enh": {
                        "ItemID": 29112,
                        "EnhPatternID": 9,
                        "iLvl": 100,
                        "iDPS": 100,
                        "iRty": 10,
                        "ProcID": 3
                    }
                }
            }
        })
        .to_string(),
    ));
    let items: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    let enhanced = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["ItemID"] == 1749)
        .unwrap();
    assert_eq!(enhanced["EnhID"], 29112);
    assert_eq!(enhanced["EnhLvl"], 100);
    assert_eq!(enhanced["EnhPatternID"], 9);
    assert_eq!(enhanced["ProcID"], 3);

    // 12. Client auto-attack loop (`tick_auto_attack`) casts `aa` on haste-scaled CD and stops on
    // `world.cancelAutoAttack`.
    assert_eq!(
        host.call("attackMonsterID", vec![1.into()]).unwrap(),
        "true"
    );
    let aa1 = host.world().write().tick_auto_attack(clock.now_ms());
    assert_eq!(aa1.as_deref(), Some("%xt%zm%gar%1%3%aa>m:1%wvz%"));
    // Still on 1000 ms haste-scaled CD (2000 * 0.5).
    clock.advance(500);
    assert_eq!(host.world().write().tick_auto_attack(clock.now_ms()), None);
    clock.advance(600);
    let aa2 = host.world().write().tick_auto_attack(clock.now_ms());
    assert_eq!(aa2.as_deref(), Some("%xt%zm%gar%1%4%aa>m:1%wvz%"));
    // world.cancelAutoAttack stops further auto-attacks until a hostile class skill resumes them.
    host.call("callGameFunction", vec!["world.cancelAutoAttack".into()])
        .unwrap();
    clock.advance(2_000);
    assert_eq!(host.world().write().tick_auto_attack(clock.now_ms()), None);
    // Casting a hostile class skill (`aa`, slot 0) re-enables auto-attacking.
    assert_eq!(host.call("useSkill", vec![0.into()]).unwrap(), "true");
    clock.advance(1_100);
    assert!(
        host.world()
            .write()
            .tick_auto_attack(clock.now_ms())
            .is_some()
    );

    // 13. Quest status transitions "p" -> "c" when temp/bag turn-in requirements are met,
    // and back to "p" after turnIn deduction.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "getQuests",
                    "quests": {
                        "3992": {
                            "QuestID": 3992,
                            "sName": "Level 61-75",
                            "turnin": [{"ItemID": 23199, "iQty": 10}]
                        }
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 4201, "o": {"cmd": "acceptQuest", "QuestID": 3992, "bSuccess": 1}}
        })
        .to_string(),
    ));
    let qs1: Value = serde_json::from_str(
        &host
            .call("questStates", vec![FlashArg::from(json!([3992]))])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(qs1["3992"]["inProgress"], true);
    assert_eq!(qs1["3992"]["quest"]["status"], "p");

    // First temp-item drop carries bTemp: true; subsequent drops omit bTemp and must still stack
    // into temp_items (not regular bag items).
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "23199": {"ItemID": 23199, "sName": "Battleground E Opponent Defeated", "bTemp": true, "iQty": 1, "iStk": 10}
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "23199": {"ItemID": "23199", "iQty": 9}
                    }
                }
            }
        })
        .to_string(),
    ));
    let qs2: Value = serde_json::from_str(
        &host
            .call("questStates", vec![FlashArg::from(json!([3992]))])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(qs2["3992"]["inProgress"], true);
    assert_eq!(qs2["3992"]["quest"]["status"], "c");

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": 4201, "o": {"cmd": "turnIn", "sItems": "23199:10"}}
        })
        .to_string(),
    ));
    let qs3: Value = serde_json::from_str(
        &host
            .call("questStates", vec![FlashArg::from(json!([3992]))])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(qs3["3992"]["quest"]["status"], "p");
}

#[test]
fn add_items_map_key_itemid_and_bank_toggle_parity() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink.clone());

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "loadInventoryBig",
                    "items": [
                        {"ItemID": 11683, "CharItemID": 9001, "sName": "Fate Tonic", "sType": "Item", "sES": "None", "iQty": 67, "iStk": 300}
                    ],
                    "hitems": [],
                    "factions": []
                }
            }
        })
        .to_string(),
    ));

    // Follow-up addItems grant where ItemID is only in the map key (e.g. Alchemy alchDone reward).
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "11683": {"CharItemID": 9001, "bBank": 0, "iQty": 8, "iQtyNow": 75}
                    },
                    "msg": ""
                }
            }
        })
        .to_string(),
    ));
    let inv: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(inv[0]["ItemID"], 11683);
    assert_eq!(inv[0]["iQty"], 75);

    // dropItem where ItemID is only in the map key, followed by getDrop.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "dropItem",
                    "items": {
                        "11684": {"sName": "Unstable Fate Tonic", "sType": "Item", "sES": "None", "iQty": 2, "iStk": 300}
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "getDrop",
                    "ItemID": 11684,
                    "CharItemID": 9002,
                    "bSuccess": 1,
                    "iQty": 2,
                    "iQtyNow": 2
                }
            }
        })
        .to_string(),
    ));
    let inv2: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(inv2.as_array().unwrap().len(), 2);
    assert_eq!(inv2[1]["sName"], "Unstable Fate Tonic");
    assert_eq!(inv2[1]["iQty"], 2);

    // world.toggleBank before bank is loaded sets popup_label = "Init" (not "Bank") and does not
    // send a duplicate loadBank packet.
    sink.sent.lock().clear();
    host.call("callGameFunction0", vec!["world.toggleBank".into()])
        .unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["ui.mcPopup.currentLabel".into()])
            .unwrap(),
        "\"Init\""
    );
    assert!(sink.sent.lock().is_empty());

    // Receiving loadBank populates bank items and flips popup_label to "Bank".
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadBank",
                    "items": [
                        {"ItemID": 7132, "CharItemID": 8001, "sName": "Dragon Runestone", "iQty": 5}
                    ]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["ui.mcPopup.currentLabel".into()])
            .unwrap(),
        "\"Bank\""
    );
    let bank: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.bankinfo.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bank.as_array().unwrap().len(), 1);
    assert_eq!(bank[0]["sName"], "Dragon Runestone");
}

#[test]
fn class_points_sync_equipped_item_and_level_up_resets_exp() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": {
                        "strUsername": "Questwalker",
                        "intLevel": 1,
                        "intExp": 0,
                        "intExpToLevel": 1000,
                        "strClassName": "Rogue",
                        "iCP": 0
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "loadInventoryBig",
                    "items": [
                        {"ItemID": 15652, "CharItemID": 9002, "sName": "Rogue", "sType": "Class", "sES": "ar", "bEquip": 1, "iQty": 0, "iStk": 1}
                    ],
                    "hitems": [],
                    "factions": []
                }
            }
        })
        .to_string(),
    ));

    // Initial derived CP fields for Rank 1 (0 / 900).
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.objData.iRank".into()])
            .unwrap(),
        "1"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCurCP".into()]
        )
        .unwrap(),
        "0"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCPToRank".into()]
        )
        .unwrap(),
        "900"
    );

    // Gaining XP and CP updates iRank, iCurCP, iCPToRank, and the equipped Class item's iQty.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "addGoldExp",
                    "intExp": 1250,
                    "iCP": 1500
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.objData.iRank".into()])
            .unwrap(),
        "2"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCurCP".into()]
        )
        .unwrap(),
        "600"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCPToRank".into()]
        )
        .unwrap(),
        "2700"
    );
    let inv: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(inv[0]["iQty"], 1500);

    // levelUp updates intExp from server `xp` when present.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "levelUp",
                    "xp": 35,
                    "intLevel": 2,
                    "intExpToLevel": 2000
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.intExp".into()]
        )
        .unwrap(),
        "35"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.intExpToLevel".into()]
        )
        .unwrap(),
        "2000"
    );

    // enhanceItemShop sends `ItemIDs` (array) and `EnhPID`; both must update the item.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "enhanceItemShop",
                    "ItemIDs": [15652],
                    "EnhID": 3707,
                    "EnhPID": 9,
                    "EnhLvl": 10,
                    "EnhRty": 1,
                    "EnhDPS": 100,
                    "EnhRng": 10,
                    "iCost": 460,
                    "bSuccess": 1
                }
            }
        })
        .to_string(),
    ));
    let inv_enh: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(inv_enh[0]["EnhLvl"], 10);
    assert_eq!(inv_enh[0]["EnhPatternID"], 9);
    assert_eq!(inv_enh[0]["EnhID"], 3707);

    // Class points cap at 302_500 (Rank 10) with iCurCP = 0, iCPToRank = 0.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 4201,
                "o": {
                    "cmd": "addGoldExp",
                    "iCP": 400_000
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.objData.iRank".into()])
            .unwrap(),
        "10"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCurCP".into()]
        )
        .unwrap(),
        "0"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCPToRank".into()]
        )
        .unwrap(),
        "0"
    );
    let inv_max: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(inv_max[0]["iQty"], 302_500);

    // AQW sends `updateClass` for the newly equipped class ~180 ms BEFORE `equipItem` flips
    // `bEquip`. Updating CP by `strClassName` first must not clobber the previously equipped class.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "15653": {"ItemID": 15653, "CharItemID": 9003, "sName": "Mage", "sType": "Class", "sES": "ar", "bEquip": 0, "iQty": 1, "iStk": 1}
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "updateClass",
                    "uid": 1001,
                    "sClassName": "Mage",
                    "iCP": 1
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "equipItem",
                    "uid": 1001,
                    "strES": "ar",
                    "ItemID": 15653
                }
            }
        })
        .to_string(),
    ));
    let inv_after_swap: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(inv_after_swap[0]["sName"], "Rogue");
    assert_eq!(inv_after_swap[0]["iQty"], 302_500);
    assert_eq!(inv_after_swap[1]["sName"], "Mage");
    assert_eq!(inv_after_swap[1]["iQty"], 1);
}

#[test]
fn achievements_get_and_set_including_tape_replay() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": {
                        "strUsername": "Questwalker",
                        "ia0": 5,
                        "ia1": -2147483648_i64
                    }
                }
            }
        })
        .to_string(),
    ));

    // Bit reads on ia0 (5 = 0b101) and bit 31 on signed-negative ia1.
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getAchievement".into(), "ia0".into(), 0.into()]
        )
        .unwrap(),
        "1"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getAchievement".into(), "ia0".into(), 1.into()]
        )
        .unwrap(),
        "0"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getAchievement".into(), "ia0".into(), 2.into()]
        )
        .unwrap(),
        "1"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getAchievement".into(), "ia1".into(), 31.into()]
        )
        .unwrap(),
        "1"
    );

    // Out-of-range indices, missing index, and empty/unknown fields return 0.
    for args in [
        vec!["world.getAchievement".into(), "ia0".into(), (-1).into()],
        vec!["world.getAchievement".into(), "ia0".into(), 32.into()],
        vec!["world.getAchievement".into(), "ia0".into()],
        vec!["world.getAchievement".into(), "".into(), 0.into()],
        vec!["world.getAchievement".into(), "id0".into(), 0.into()],
    ] {
        assert_eq!(host.call("callGameFunction", args).unwrap(), "0");
    }

    // Inbound `setAchievement` sets and clears bits, and ignores malformed index.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": -1, "o": {"cmd": "setAchievement", "field": "ia0", "index": 1, "value": 1}}
        })
        .to_string(),
    ));
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getAchievement".into(), "ia0".into(), 1.into()]
        )
        .unwrap(),
        "1"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": -1, "o": {"cmd": "setAchievement", "field": "ia1", "index": 31, "value": 0}}
        })
        .to_string(),
    ));
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getAchievement".into(), "ia1".into(), 31.into()]
        )
        .unwrap(),
        "0"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {"r": -1, "o": {"cmd": "setAchievement", "field": "ia0", "index": null, "value": 0}}
        })
        .to_string(),
    ));
    // Bit 0 of ia0 must remain untouched after null index.
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.getAchievement".into(), "ia0".into(), 0.into()]
        )
        .unwrap(),
        "1"
    );

    // Replay real `kill_farm.tape.jsonl.gz` packets: server sets `ia1` bits 7, 8, 9, 10, 13 to 1
    // (lines n=134..=278) and later clears them back to 0 (n=1378..=1556), while preserving the
    // initial `ia1 = 1179648` bits (17 and 20) from `initUserData`.
    let tape_path = repo_root().join("bot/tests/tapes/kill_farm.tape.jsonl.gz");
    let tape = tape::read(&tape_path).expect("read kill_farm tape");
    let tape_host = ProtocolHost::new(Arc::new(RecordingSink::default()));
    let mut checked_midpoint = false;
    for line in tape.lines {
        if let Line::Received { n, text, .. } = line {
            tape_host.apply_packet(&wire::parse(&text));
            if n == 278 {
                for bit in [7_i64, 8, 9, 10, 13, 17, 20] {
                    assert_eq!(
                        tape_host
                            .call(
                                "callGameFunction",
                                vec!["world.getAchievement".into(), "ia1".into(), bit.into()]
                            )
                            .unwrap(),
                        "1",
                        "expected ia1 bit {bit} set at kill_farm n=278"
                    );
                }
                checked_midpoint = true;
            }
        }
    }
    assert!(checked_midpoint, "kill_farm tape should reach n=278");
    for bit in [7_i64, 8, 9, 10, 13] {
        assert_eq!(
            tape_host
                .call(
                    "callGameFunction",
                    vec!["world.getAchievement".into(), "ia1".into(), bit.into()]
                )
                .unwrap(),
            "0",
            "expected ia1 bit {bit} cleared by end of kill_farm tape"
        );
    }
    for bit in [17_i64, 20] {
        assert_eq!(
            tape_host
                .call(
                    "callGameFunction",
                    vec!["world.getAchievement".into(), "ia1".into(), bit.into()]
                )
                .unwrap(),
            "1",
            "expected initial ia1 bit {bit} preserved after kill_farm tape"
        );
    }
}

#[test]
fn avatar_cp_rep_email_and_add_item_functions() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": {
                        "strUsername": "Questwalker",
                        "intActivationFlag": 3
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadInventoryBig",
                    "items": [
                        {"ItemID": 15651, "sName": "Healer", "sType": "Class", "bEquip": 1, "iQty": 77811, "iStk": 1}
                    ],
                    "hitems": [],
                    "factions": [
                        {"FactionID": 10, "sName": "Good", "iRep": 25000}
                    ]
                }
            }
        })
        .to_string(),
    ));

    // getCPByID
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.myAvatar.getCPByID".into(), 15651.into()]
        )
        .unwrap(),
        "77811"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.myAvatar.getCPByID".into(), 99999.into()]
        )
        .unwrap(),
        "0"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.myAvatar.getCPByID".into(), 0.into()]
        )
        .unwrap(),
        "0"
    );

    // getRep
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.myAvatar.getRep".into(), 10.into()]
        )
        .unwrap(),
        "25000"
    );
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.myAvatar.getRep".into(), 42.into()]
        )
        .unwrap(),
        "0"
    );

    // isEmailVerified: false when intActivationFlag != 5, true when == 5.
    assert_eq!(
        host.call(
            "callGameFunction0",
            vec!["world.myAvatar.isEmailVerified".into()]
        )
        .unwrap(),
        "false"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": { "intActivationFlag": 5 }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call(
            "callGameFunction",
            vec!["world.myAvatar.isEmailVerified".into()]
        )
        .unwrap(),
        "true"
    );

    // Prime ReadCache for `world.myAvatar.items`, then call `world.myAvatar.addItem`.
    let before: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(before.as_array().unwrap().len(), 1);

    let mut ghost_fields = BTreeMap::new();
    ghost_fields.insert("ItemID".into(), FlashArg::Number(55555.0));
    ghost_fields.insert("sName".into(), FlashArg::String("Ghost Blade".into()));
    ghost_fields.insert("sType".into(), FlashArg::String("Sword".into()));
    ghost_fields.insert("iQty".into(), FlashArg::Number(1.0));
    ghost_fields.insert("iStk".into(), FlashArg::Number(1.0));
    assert_eq!(
        host.call(
            "callGameFunction",
            vec![
                "world.myAvatar.addItem".into(),
                FlashArg::Object(ghost_fields)
            ]
        )
        .unwrap(),
        "null"
    );
    let after: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(after.as_array().unwrap().len(), 2);
    assert_eq!(after[1]["ItemID"], 55555);
    assert_eq!(after[1]["sName"], "Ghost Blade");
}

#[test]
fn test_action_load_house_inventory_and_load_map_functions() {
    let clock = Arc::new(ManualClock::new(200_000));
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::with_clock(sink.clone(), clock);

    // Disconnected `world.loadHouseInventory` sends nothing.
    host.call("callGameFunction0", vec!["world.loadHouseInventory".into()])
        .unwrap();
    assert!(sink.sent.lock().is_empty());

    // Log in, join a room, load a monster and skills, equip a potion.
    host.apply_packet(&wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 7,
                    "areaName": "mobius-1",
                    "strMapName": "mobius",
                    "strMapFileName": "ChiralValley/town-Mobius-old.swf",
                    "monmap": [{"MonMapID": 3, "MonID": 99, "strFrame": "Enter"}],
                    "mondef": [{"MonID": 99, "strMonName": "Slugfit", "intLevel": 10, "intHP": 1000, "intHPMax": 1000}],
                    "uoBranch": [{"entID": 42, "strUsername": "Questwalker", "intHP": 1000, "intHPMax": 1000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "Enter", "strPad": "Spawn"}]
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
                    "cmd": "sAct",
                    "actions": {
                        "active": [
                            {"ref": "aa", "cd": 2000, "mp": 0, "tgt": "h", "isOK": true, "auto": true},
                            {"ref": "a1", "cd": 3000, "mp": 10, "tgt": "h", "isOK": true}
                        ],
                        "passive": []
                    }
                }
            }
        })
        .to_string(),
    ));

    // Connected `world.loadHouseInventory` sends `retrieveInventory`.
    sink.sent.lock().clear();
    host.call("callGameFunction0", vec!["world.loadHouseInventory".into()])
        .unwrap();
    assert_eq!(
        sink.sent.lock().as_slice(),
        &["%xt%zm%retrieveInventory%7%42%"]
    );

    // Equip a consumable into slot 5 (`i1`) and trigger it via `world.testAction`.
    sink.sent.lock().clear();
    let mut potion = BTreeMap::new();
    potion.insert("ItemID".into(), FlashArg::Number(1749.0));
    potion.insert("sName".into(), FlashArg::String("Fate Tonic".into()));
    potion.insert("sLink".into(), FlashArg::String("pot_fate".into()));
    potion.insert("sMeta".into(), FlashArg::String("".into()));
    host.call(
        "callGameFunction",
        vec!["world.equipUseableItem".into(), FlashArg::Object(potion)],
    )
    .unwrap();
    sink.sent.lock().clear();

    // The potion waits for the server to say what it does.
    let locked = || {
        host.call("getGameObject", vec!["world.lockdownPots".into()])
            .unwrap()
    };
    assert_eq!(locked(), "true");
    assert_eq!(host.call("useSkill", vec![5.into()]).unwrap(), "false");
    assert!(sink.sent.lock().is_empty());
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": 1, "o": {"cmd": "seia", "iRes": 1, "o": {"cd": 6000, "tgt": "s"}}}})
            .to_string(),
    ));
    assert_eq!(locked(), "false");

    let raw_potion = host
        .call(
            "getArrayObject",
            vec!["world.actions.active".into(), 5.into()],
        )
        .unwrap();
    host.call(
        "callGameFunction",
        vec!["world.testAction".into(), FlashArg::String(raw_potion)],
    )
    .unwrap();
    {
        let sent = sink.sent.lock();
        assert_eq!(sent.len(), 1, "expected potion cast packet, got {sent:?}");
        assert!(
            sent[0].starts_with("%xt%zm%gar%1%") && sent[0].contains("%i1>p:42%1749%wvz%"),
            "unexpected potion packet: {}",
            sent[0]
        );
    }

    // `world.loadMap` validates the SWF path, clears stale labels, bumps rev_map, and invokes sink.
    {
        let mut w = host.world().write();
        w.map_labels = vec!["Enter".into(), "OldCell".into()];
    }
    let rev_before = host.world().read().rev_map;
    host.call(
        "callGameFunction",
        vec![
            "world.loadMap".into(),
            "ChiralValley/town-Mobius-21Feb14.swf".into(),
        ],
    )
    .unwrap();
    {
        let w = host.world().read();
        assert_eq!(w.str_map_file_name, "ChiralValley/town-Mobius-21Feb14.swf");
        assert!(w.map_labels.is_empty());
        assert_ne!(w.rev_map, rev_before);
    }
    assert_eq!(
        sink.loaded_maps.lock().as_slice(),
        &[(
            "mobius".to_owned(),
            "ChiralValley/town-Mobius-21Feb14.swf".to_owned()
        )]
    );
    assert_eq!(
        sink.waited_maps.lock().as_slice(),
        &["ChiralValley/town-Mobius-21Feb14.swf".to_owned()]
    );

    // Invalid paths (traversal / URL / empty) are ignored.
    sink.loaded_maps.lock().clear();
    sink.waited_maps.lock().clear();
    for bad in ["", "../escape.swf", "https://evil.example/a.swf"] {
        host.call("callGameFunction", vec!["world.loadMap".into(), bad.into()])
            .unwrap();
    }
    assert!(sink.loaded_maps.lock().is_empty());
    assert!(sink.waited_maps.lock().is_empty());
    assert_eq!(
        host.world().read().str_map_file_name,
        "ChiralValley/town-Mobius-21Feb14.swf"
    );
}

#[test]
fn non_ac_bank_count_tracks_load_moves_swaps_and_tape_replay() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    // `initUserData` can seed `iBankCount`; `loadInventoryBig.bankCount` updates it before `loadBank`.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": { "strUsername": "Questwalker", "iBankCount": 4, "iBankSlots": 20 }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.iBankCount".into()])
            .unwrap(),
        "4"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.bankinfo.Count".into()])
            .unwrap(),
        "4"
    );

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadInventoryBig",
                    "bankCount": 7,
                    "items": [
                        {"ItemID": 201, "sName": "AC Sword", "sType": "Sword", "bCoins": 1, "iQty": 1},
                        {"ItemID": 202, "sName": "Non-AC Helm", "sType": "Helm", "bCoins": 0, "iQty": 1},
                        {"ItemID": 102, "sName": "Non-AC Reagent", "sType": "Resource", "bCoins": 0, "iQty": 3},
                        {"ItemID": 203, "sName": "Non-AC Cape", "sType": "Cape", "bCoins": false, "iQty": 1}
                    ],
                    "hitems": []
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.iBankCount".into()])
            .unwrap(),
        "7"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.bankinfo.Count".into()])
            .unwrap(),
        "7"
    );

    // `loadBank` recomputes `bank_count` strictly from non-AC items (3 AC + 2 non-AC -> 2).
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadBank",
                    "items": [
                        {"ItemID": 101, "sName": "AC Armor 1", "sType": "Armor", "bCoins": 1, "iQty": 1},
                        {"ItemID": 102, "sName": "Non-AC Reagent", "sType": "Resource", "bCoins": 0, "iQty": 5},
                        {"ItemID": 103, "sName": "AC Armor 2", "sType": "Armor", "bCoins": true, "iQty": 1},
                        {"ItemID": 104, "sName": "AC Armor 3", "sType": "Armor", "bCoins": "1", "iQty": 1},
                        {"ItemID": 105, "sName": "Non-AC Pet", "sType": "Pet", "bCoins": false, "iQty": 1}
                    ]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.world().read().bank_items.len(), 5);
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.iBankCount".into()])
            .unwrap(),
        "2"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.bankinfo.Count".into()])
            .unwrap(),
        "2"
    );

    // `bankFromInv`: AC item -> 0 delta; non-AC item -> +1; merging into existing stack -> 0 delta.
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankFromInv", "ItemID": 201 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 2);

    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankFromInv", "ItemID": 202 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);

    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankFromInv", "ItemID": 102 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);
    let merged_qty = host
        .world()
        .read()
        .bank_items
        .iter()
        .find(|it| it["ItemID"] == 102)
        .unwrap()["iQty"]
        .as_i64()
        .unwrap();
    assert_eq!(merged_qty, 8);

    // `bankToInv`: AC item -> 0 delta; non-AC item -> -1.
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "ItemID": 201 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);

    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "ItemID": 202 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 2);

    // `bankSwapInv`:
    // 1. Non-AC inv (203) <-> AC bank (101) => +1 (2 -> 3)
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankSwapInv", "invItemID": 203, "bankItemID": 101 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);

    // 2. AC inv (101) <-> Non-AC bank (203) => -1 (3 -> 2)
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankSwapInv", "invItemID": 101, "bankItemID": 203 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 2);

    // 3. Non-AC inv (203) <-> Non-AC bank (105) => 0 (2 -> 2)
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankSwapInv", "invItemID": 203, "bankItemID": 105 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 2);

    // 4. AC inv (201) <-> AC bank (101) => 0 (2 -> 2)
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankSwapInv", "invItemID": 201, "bankItemID": 101 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 2);

    // `addItems` with `bBank: 1`: non-AC increments bank_count; AC does not;
    // merging into an existing bank stack does not double-count; `bTemp: 1` + `bBank: 1` routes
    // to `temp_items` and must not increment `bank_count`.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "301": {"ItemID": 301, "sName": "Direct Bank Non-AC", "sType": "Sword", "bBank": 1, "bCoins": 0.0, "iQty": 1},
                        "302": {"ItemID": 302, "sName": "Direct Bank AC", "sType": "Sword", "bBank": 1, "bCoins": "TRUE", "iQty": 1},
                        "303": {"ItemID": 303, "sName": "Direct Bank AC Float", "sType": "Sword", "bBank": 1, "bCoins": 1.0, "iQty": 1},
                        "304": {"ItemID": 304, "sName": "Direct Bank AC Lower", "sType": "Sword", "bBank": 1, "bCoins": "true", "iQty": 1},
                        "305": {"ItemID": 305, "sName": "Temp Collision", "sType": "Item", "bTemp": 1, "bBank": 1, "bCoins": 0, "iQty": 1}
                    }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);

    // Re-granting existing bank item 301 updates its stack without incrementing bank_count.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "301": {"ItemID": 301, "sName": "Direct Bank Non-AC", "sType": "Sword", "bBank": 1, "bCoins": 0, "iQty": 1, "iQtyNow": 2}
                    }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);

    // `null` / non-numeric `iBankCount` and `bankCount` preserve existing `bank_count`; negative clamps to 0.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": { "iBankCount": null }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadInventoryBig",
                    "bankCount": "bad"
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);

    // Failure packets (`bSuccess: 0`, `bitSuccess: 0`) and `ItemID <= 0` are no-ops.
    for pkt in [
        json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankFromInv", "bSuccess": 0, "ItemID": 202 } } }),
        json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "bitSuccess": 0, "ItemID": 301 } } }),
        json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankSwapInv", "bSuccess": 0, "invItemID": 202, "bankItemID": 301 } } }),
        json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankFromInv", "ItemID": 0 } } }),
        json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "ItemID": -5 } } }),
    ] {
        host.apply_packet(&wire::parse(&pkt.to_string()));
    }
    assert_eq!(host.world().read().bank_count, 3);

    // House item moves & swaps route through `house_items` and update `bank_count`.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "401": {"ItemID": 401, "sName": "Non-AC House", "sType": "House", "bHouse": 1, "bCoins": 0, "iQty": 1}
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankFromInv", "ItemID": 401 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 4);
    assert!(host.world().read().house_items.is_empty());
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "ItemID": 401 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 3);
    assert_eq!(host.world().read().house_items.len(), 1);

    // `bankToInv` merges back into an existing partial stack in `items`.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "102": {"ItemID": 102, "sName": "Non-AC Reagent", "sType": "Resource", "bCoins": 0, "iQty": 2}
                    }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "ItemID": 102 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 2);
    let inv_reagent_qty = host
        .world()
        .read()
        .items
        .iter()
        .find(|it| it["ItemID"] == 102)
        .unwrap()["iQty"]
        .as_i64()
        .unwrap();
    assert_eq!(inv_reagent_qty, 10);

    // Negative `bankCount` and underflowing `bankToInv` clamp cleanly at 0.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": { "r": -1, "o": { "cmd": "loadInventoryBig", "bankCount": -5 } }
        })
        .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 0);
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "ItemID": 301 } } })
            .to_string(),
    ));
    assert_eq!(host.world().read().bank_count, 0);

    // Disconnect resets `bank_count`.
    host.world().write().bank_count = 5;
    host.apply_disconnected("disconnected");
    assert_eq!(host.world().read().bank_count, 0);

    // Replay real `bank_moves.tape.jsonl.gz`: AC item (`Gear of Doom`, `bCoins: true`) keeps
    // `iBankCount == 0` throughout.
    let tape_path = repo_root().join("bot/tests/tapes/bank_moves.tape.jsonl.gz");
    let tape = tape::read(&tape_path).expect("read bank_moves tape");
    let tape_host = ProtocolHost::new(Arc::new(RecordingSink::default()));
    for line in tape.lines {
        if let Line::Received { text, .. } = line {
            tape_host.apply_packet(&wire::parse(&text));
        }
    }
    assert_eq!(
        tape_host
            .call("getGameObject", vec!["world.myAvatar.iBankCount".into()])
            .unwrap(),
        "0"
    );
    assert_eq!(
        tape_host
            .call("getGameObject", vec!["world.bankinfo.Count".into()])
            .unwrap(),
        "0"
    );
}

#[test]
fn live_aggro_tracks_cells_maps_deaths_cap_and_mod_toggles() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink.clone());

    // Enabling AggroMonsters before login/monsters activates aggro polling without targets yet.
    host.call("modEnable", vec!["AggroMonsters".into()])
        .unwrap();
    assert_eq!(sink.aggro_enabled.lock().as_slice(), &[true]);
    assert_eq!(host.world().read().live_aggro_targets(), None);

    // Log in and join room 7 with monsters across `Enter` (1, 2) and `r2` (3, 4).
    host.apply_packet(&wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 7,
                    "areaName": "battleundera-1",
                    "strMapName": "battleundera",
                    "strMapFileName": "battleundera.swf",
                    "monmap": [
                        {"MonMapID": 1, "MonID": 10, "strFrame": "Enter"},
                        {"MonMapID": 2, "MonID": 10, "strFrame": "Enter"},
                        {"MonMapID": 3, "MonID": 11, "strFrame": "r2"},
                        {"MonMapID": 4, "MonID": 11, "strFrame": "r2"}
                    ],
                    "mondef": [
                        {"MonID": 10, "strMonName": "Skeleton", "intLevel": 10, "intHP": 500, "intHPMax": 500},
                        {"MonID": 11, "strMonName": "Bone Terror", "intLevel": 15, "intHP": 900, "intHPMax": 900}
                    ],
                    "uoBranch": [
                        {"entID": 42, "strUsername": "Questwalker", "intHP": 1000, "intHPMax": 1000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "Enter", "strPad": "Spawn"}
                    ]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.world().read().live_aggro_targets(),
        Some((7, vec![1, 2]))
    );

    // Jumping cells updates live targets automatically without re-calling `modEnable`.
    host.call(
        "callGameFunction",
        vec!["world.moveToCell".into(), "r2".into(), "Left".into()],
    )
    .unwrap();
    assert_eq!(
        host.world().read().live_aggro_targets(),
        Some((7, vec![3, 4]))
    );

    // Empty cell yields no targets under `AggroMonsters`, but `AggroAllMonsters` targets all.
    host.call(
        "callGameFunction",
        vec!["world.moveToCell".into(), "Empty".into(), "Spawn".into()],
    )
    .unwrap();
    assert_eq!(host.world().read().live_aggro_targets(), None);

    host.call("modEnable", vec!["AggroAllMonsters".into()])
        .unwrap();
    assert_eq!(
        host.world().read().live_aggro_targets(),
        Some((7, vec![1, 2, 3, 4]))
    );

    // Player death (`intState == 0`) suppresses aggro; respawn (`intState == 1`) resumes it.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": { "r": 7, "o": { "cmd": "uotls", "unm": "Questwalker", "o": { "intHP": 0, "intState": 0 } } }
        })
        .to_string(),
    ));
    assert_eq!(host.world().read().live_aggro_targets(), None);

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": { "r": 7, "o": { "cmd": "uotls", "unm": "Questwalker", "o": { "intHP": 1000, "intState": 1 } } }
        })
        .to_string(),
    ));
    assert_eq!(
        host.world().read().live_aggro_targets(),
        Some((7, vec![1, 2, 3, 4]))
    );

    // Map load in progress suppresses aggro.
    host.world().write().map_load_in_progress = true;
    assert_eq!(host.world().read().live_aggro_targets(), None);
    host.world().write().map_load_in_progress = false;

    // New map with > MAX_AGGRO_TARGETS monsters (plus duplicates & non-positive IDs) caps at 30.
    let mut big_monmap = vec![
        json!({"MonMapID": 0, "MonID": 10, "strFrame": "Enter"}),
        json!({"MonMapID": -2, "MonID": 10, "strFrame": "Enter"}),
        json!({"MonMapID": 1, "MonID": 10, "strFrame": "Enter"}),
        json!({"MonMapID": 1, "MonID": 10, "strFrame": "Enter"}),
    ];
    for id in 2..=35_i64 {
        big_monmap.push(json!({"MonMapID": id, "MonID": 10, "strFrame": "r2"}));
    }
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 19,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 19,
                    "areaName": "crowded-1",
                    "strMapName": "crowded",
                    "strMapFileName": "crowded.swf",
                    "monmap": big_monmap,
                    "mondef": [{"MonID": 10, "strMonName": "Slime", "intLevel": 1, "intHP": 100, "intHPMax": 100}],
                    "uoBranch": [{"entID": 42, "strUsername": "Questwalker", "intHP": 1000, "intHPMax": 1000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "Enter", "strPad": "Spawn"}]
                }
            }
        })
        .to_string(),
    ));
    let (room, ids) = host
        .world()
        .read()
        .live_aggro_targets()
        .expect("expected capped aggro targets");
    assert_eq!(room, 19);
    assert_eq!(ids.len(), turu_protocol::world::MAX_AGGRO_TARGETS);
    assert_eq!(ids, (1..=30_i64).collect::<Vec<_>>());

    // Disabling `AggroAllMonsters` while `AggroMonsters` is still enabled keeps aggro active
    // and falls back to current-cell monsters (`Enter` -> `[1]`).
    sink.aggro_enabled.lock().clear();
    host.call("modDisable", vec!["AggroAllMonsters".into()])
        .unwrap();
    assert_eq!(sink.aggro_enabled.lock().as_slice(), &[true]);
    assert_eq!(
        host.world().read().live_aggro_targets(),
        Some((19, vec![1]))
    );

    // Disconnect suppresses aggro while keeping `enabled_mods` across reconnect.
    host.apply_disconnected("disconnected");
    assert_eq!(host.world().read().live_aggro_targets(), None);
    assert!(host.world().read().is_aggro_enabled());

    // Disabling the remaining aggro mod turns polling off.
    sink.aggro_enabled.lock().clear();
    host.call("modDisable", vec!["AggroMonsters".into()])
        .unwrap();
    assert_eq!(sink.aggro_enabled.lock().as_slice(), &[false]);
    assert!(!host.world().read().is_aggro_enabled());
}

#[test]
fn infinite_range_applies_to_passives_and_persists_across_sact_seia_and_equip() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    let sact_pkt = |active_range: i64, passive_range: i64| {
        wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": 7,
                    "o": {
                        "cmd": "sAct",
                        "actions": {
                            "active": [
                                {"ref": "aa", "nam": "Auto Attack", "range": active_range, "cd": 2000, "mp": 0, "tgt": "h"},
                                {"ref": "a1", "nam": "Strike", "range": active_range, "cd": 3000, "mp": 10, "tgt": "h"}
                            ],
                            "passive": [
                                {"ref": "p1", "nam": "Passive One", "range": passive_range}
                            ]
                        }
                    }
                }
            })
            .to_string(),
        )
    };

    // Initial skills have normal ranges.
    host.apply_packet(&sact_pkt(301, 400));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.range".into()])
            .unwrap(),
        "301"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "400"
    );

    // One-shot `infiniteRange` updates both active and passive skills, without persisting on `sAct`.
    host.call("infiniteRange", vec![]).unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.range".into()])
            .unwrap(),
        "20000"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "20000"
    );
    host.apply_packet(&sact_pkt(305, 405));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.range".into()])
            .unwrap(),
        "305"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "405"
    );

    // `modEnable("InfiniteRange")` applies immediately and re-applies on `sAct`, `equipUseableItem`,
    // `seia`, and after reconnect.
    host.call("modEnable", vec!["InfiniteRange".into()])
        .unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.1.range".into()])
            .unwrap(),
        "20000"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "20000"
    );

    // Class switch (`sAct`) keeps `range == 20000` on active and passive skills.
    host.apply_packet(&sact_pkt(301, 500));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.range".into()])
            .unwrap(),
        "20000"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "20000"
    );

    // `world.equipUseableItem` and inbound `seia` keep slot 5 at `range == 20000`.
    let mut scroll = BTreeMap::new();
    scroll.insert("ItemID".into(), FlashArg::Number(5949.0));
    scroll.insert("sName".into(), FlashArg::String("Scroll of Enrage".into()));
    scroll.insert("sLink".into(), FlashArg::String("enrage".into()));
    scroll.insert("range".into(), FlashArg::Number(301.0));
    host.call(
        "callGameFunction",
        vec!["world.equipUseableItem".into(), FlashArg::Object(scroll)],
    )
    .unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.5.range".into()])
            .unwrap(),
        "20000"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "seia",
                    "iRes": 1,
                    "o": { "range": 301, "cd": 6000, "tgt": "h" }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.5.range".into()])
            .unwrap(),
        "20000"
    );

    // Persists across disconnect + reconnect `sAct`.
    host.apply_disconnected("disconnected");
    host.apply_packet(&sact_pkt(301, 500));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.range".into()])
            .unwrap(),
        "20000"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "20000"
    );

    // `modDisable("InfiniteRange")` gives the ranges back at once, and `sAct` and `seia` set the
    // server's again.
    host.call("modDisable", vec!["InfiniteRange".into()])
        .unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.range".into()])
            .unwrap(),
        "301"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "500"
    );
    host.apply_packet(&sact_pkt(301, 500));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.range".into()])
            .unwrap(),
        "301"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.actions.passive.0.range".into()]
        )
        .unwrap(),
        "500"
    );
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "seia",
                    "iRes": 1,
                    "o": { "range": 301, "cd": 6000, "tgt": "h" }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.5.range".into()])
            .unwrap(),
        "301"
    );
}

#[test]
fn infinite_range_off_gives_each_skill_its_own_range_back() {
    let host = ProtocolHost::new(Arc::new(RecordingSink::default()));
    let sact = |skills: serde_json::Value| {
        wire::parse(
            &json!({ "t": "xt", "b": { "r": 7, "o": {
                "cmd": "sAct", "actions": { "active": skills, "passive": [] }
            } } })
            .to_string(),
        )
    };
    let seia = |range: i64| {
        wire::parse(
            &json!({ "t": "xt", "b": { "r": 7, "o": {
                "cmd": "seia", "iRes": 1, "o": { "range": range, "cd": 6000, "tgt": "h" }
            } } })
            .to_string(),
        )
    };
    let switch = |on: bool| {
        let callback = if on { "modEnable" } else { "modDisable" };
        host.call(callback, vec!["InfiniteRange".into()]).unwrap();
    };
    let range = |slot: usize| {
        host.world().read().active_skills[slot]
            .get("range")
            .cloned()
    };

    // Skills of different ranges, and one that has none.
    host.apply_packet(&sact(json!([
        { "ref": "aa", "nam": "Auto Attack", "range": 301 },
        { "ref": "a1", "nam": "Bolt", "range": 650 },
        { "ref": "a2", "nam": "Heal" }
    ])));
    host.apply_packet(&seia(400));
    // Twice on: the ranges remembered are still the skills' own.
    switch(true);
    switch(true);
    for slot in [0, 1, 2, 5] {
        assert_eq!(range(slot), Some(json!(20_000)), "slot {slot}");
    }
    switch(false);
    assert_eq!(range(0), Some(json!(301)));
    assert_eq!(range(1), Some(json!(650)));
    assert_eq!(range(2), None);
    assert_eq!(range(5), Some(json!(400)));

    // A new class and a new potion effect while it's on: theirs come back, not the old ones.
    switch(true);
    host.apply_packet(&sact(json!([
        { "ref": "aa", "nam": "Auto Attack", "range": 310 },
        { "ref": "a1", "nam": "Reach", "range": 20_000 }
    ])));
    host.apply_packet(&seia(500));
    switch(false);
    assert_eq!(range(0), Some(json!(310)));
    assert_eq!(range(1), Some(json!(20_000)), "its own range");
    assert_eq!(range(5), Some(json!(500)));

    // A new class keeps the potion, and with it the potion's own range.
    let auto_attack =
        |range: i64| sact(json!([{ "ref": "aa", "nam": "Auto Attack", "range": range }]));
    switch(true);
    host.apply_packet(&auto_attack(320));
    switch(false);
    assert_eq!(range(0), Some(json!(320)));
    assert_eq!(range(5), Some(json!(500)));

    // A potion effect whose own range is 20000 keeps it, not the potion's before.
    switch(true);
    host.apply_packet(&seia(20_000));
    switch(false);
    assert_eq!(range(5), Some(json!(20_000)));

    // The same after equipping an item, which has no range until its effect comes.
    let equip = || {
        let item = BTreeMap::from([
            ("ItemID".to_owned(), FlashArg::Number(5949.0)),
            (
                "sName".to_owned(),
                FlashArg::String("Scroll of Enrage".into()),
            ),
        ]);
        host.call(
            "callGameFunction",
            vec!["world.equipUseableItem".into(), FlashArg::Object(item)],
        )
        .unwrap();
    };
    switch(true);
    equip();
    host.apply_packet(&seia(20_000));
    switch(false);
    assert_eq!(range(5), Some(json!(20_000)));
    switch(true);
    equip();
    switch(false);
    assert_eq!(range(5), None);

    // It stays on through a relogin, and is turned off only in game: the new login's ranges.
    switch(true);
    host.apply_disconnected("disconnected");
    host.apply_packet(&auto_attack(330));
    switch(false);
    assert_eq!(range(0), Some(json!(330)));

    // Off while logged out: nothing to give back.
    switch(true);
    host.apply_disconnected("disconnected");
    switch(false);
    assert!(host.world().read().active_skills.is_empty());

    // The one-shot call remembers nothing.
    host.apply_packet(&auto_attack(340));
    host.call("infiniteRange", vec![]).unwrap();
    switch(true);
    switch(false);
    assert_eq!(range(0), Some(json!(20_000)));
}

#[test]
fn inv_tree_and_ienh_parity_including_enhance_equipped_tape() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadInventoryBig",
                    "items": [
                        {"ItemID": 15651, "sName": "Healer", "sType": "Class", "EnhID": 1959, "iQty": 1},
                        {"ItemID": 20664, "sName": "Battle Oracle Hood", "sType": "Helm", "EnhID": 3649, "iQty": 1},
                        {"ItemID": 30001, "sName": "Plain Sword", "sType": "Sword", "EnhID": 0, "iQty": 1}
                    ],
                    "hitems": [
                        {"ItemID": 40001, "sName": "Basic House", "sType": "House", "bHouse": 1, "iQty": 1}
                    ]
                }
            }
        })
        .to_string(),
    ));

    // Unenhanced Class item keeps `iEnh` null; non-Class item mirrors `EnhID` -> `iEnh`; EnhID 0 stays null.
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.15651.iEnh".into()])
            .unwrap(),
        "null"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.20664.iEnh".into()])
            .unwrap(),
        "3649"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.30001.iEnh".into()])
            .unwrap(),
        "null"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.40001.sName".into()])
            .unwrap(),
        "\"Basic House\""
    );
    for bad in [
        "world.invTree.99999.iEnh",
        "world.invTree.0.iEnh",
        "world.invTree.-1.iEnh",
        "world.invTree.abc.iEnh",
        "world.invTree.+20664.iEnh",
        "world.invTree.020664.iEnh",
    ] {
        assert_eq!(
            host.call("getGameObject", vec![bad.into()]).unwrap(),
            "null"
        );
    }

    // `loadBank` + `bankToInv` mirror `EnhID` -> `iEnh` both while banked and once unbanked.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadBank",
                    "items": [
                        {"ItemID": 50001, "sName": "Banked Cape", "sType": "Cape", "EnhID": 4100, "iQty": 1}
                    ]
                }
            }
        })
        .to_string(),
    ));
    let bank_items: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.bankinfo.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bank_items[0]["iEnh"], 4100);
    host.apply_packet(&wire::parse(
        &json!({ "t": "xt", "b": { "r": -1, "o": { "cmd": "bankToInv", "ItemID": 50001 } } })
            .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.50001.iEnh".into()])
            .unwrap(),
        "4100"
    );

    // `addItems` mirrors `EnhID` -> `iEnh` on non-Class items.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "addItems",
                    "items": {
                        "50002": {"ItemID": 50002, "sName": "Dropped Blade", "sType": "Sword", "EnhID": 4200, "iQty": 1}
                    }
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.50002.iEnh".into()])
            .unwrap(),
        "4200"
    );

    // Prime `ReadCache` for `world.myAvatar.items`, then verify `enhanceItemShop` invalidates it.
    let cached_items_before: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert!(cached_items_before[0]["iEnh"].is_null());

    // `getGameObjectKey("world.invTree", "20664")` and full `world.invTree` map work.
    let via_key: Value = serde_json::from_str(
        &host
            .call(
                "getGameObjectKey",
                vec!["world.invTree".into(), "20664".into()],
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(via_key["iEnh"], 3649);
    let full_tree: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.invTree".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(full_tree["20664"]["iEnh"], 3649);
    assert_eq!(full_tree["40001"]["sName"], "Basic House");

    // `enhanceItemShop` updates both `EnhID` and `iEnh`, including on Class items, and invalidates ReadCache.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "enhanceItemShop",
                    "ItemIDs": [15651],
                    "EnhID": 3711,
                    "EnhLvl": 14,
                    "bSuccess": 1
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.15651.iEnh".into()])
            .unwrap(),
        "3711"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.15651.EnhID".into()])
            .unwrap(),
        "3711"
    );
    let cached_items_after: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["world.myAvatar.items".into()])
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cached_items_after[0]["iEnh"], 3711);

    // Flat `enhanceItemLocal` without `EnhID` must NOT copy target `ItemID` into `EnhID`/`iEnh`.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "enhanceItemLocal",
                    "ItemID": 30001,
                    "EnhLvl": 20,
                    "bSuccess": 1
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.30001.iEnh".into()])
            .unwrap(),
        "null"
    );
    // Nested `enh.ItemID` in `enhanceItemLocal` DOES update both `EnhID` and `iEnh`.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "enhanceItemLocal",
                    "ItemID": 30001,
                    "enh": { "ItemID": 4300, "iLvl": 25 },
                    "bSuccess": 1
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.invTree.30001.iEnh".into()])
            .unwrap(),
        "4300"
    );

    // Replay real `enhance_equipped.tape.jsonl.gz` and verify exact `world.invTree.*.iEnh` answers.
    let tape_path = repo_root().join("bot/tests/tapes/enhance_equipped.tape.jsonl.gz");
    let tape = tape::read(&tape_path).expect("read enhance_equipped tape");
    let tape_host = ProtocolHost::new(Arc::new(RecordingSink::default()));
    let mut checked_calls = 0_usize;
    for line in tape.lines {
        match line {
            Line::Received { text, .. } => {
                tape_host.apply_packet(&wire::parse(&text));
            }
            Line::Call {
                name,
                args,
                answer: Some(answer),
                ..
            } if name == "getGameObject"
                && args
                    .first()
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.starts_with("world.invTree.")) =>
            {
                let path = args[0].as_str().unwrap();
                let got = tape_host.call("getGameObject", vec![path.into()]).unwrap();
                assert_eq!(got, answer, "mismatch on tape call {path}");
                checked_calls += 1;
            }
            _ => {}
        }
    }
    assert!(
        checked_calls >= 4,
        "expected >= 4 world.invTree.* calls in enhance_equipped tape, saw {checked_calls}"
    );
    // After all `enhanceItemShop` packets in the tape, all 4 items carry the new `iEnh`.
    for (item_id, expected_enh) in [
        (15651, "3711"),
        (20664, "3653"),
        (20665, "3620"),
        (20666, "3682"),
    ] {
        assert_eq!(
            tape_host
                .call(
                    "getGameObject",
                    vec![format!("world.invTree.{item_id}.iEnh").into()]
                )
                .unwrap(),
            expected_enh
        );
    }
}

#[test]
fn lite_preference_doptions_path_and_key_operations() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    // Initial `litePreference.data.dOptions` exists as an empty object.
    assert_eq!(
        host.call("getGameObject", vec!["litePreference.data.dOptions".into()])
            .unwrap(),
        "{}"
    );
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "disRed".into()]
        )
        .unwrap(),
        "null"
    );

    // `setGameObjectKey` + `getGameObjectKey` + `getGameObject` dotted path.
    host.call(
        "setGameObjectKey",
        vec![
            "litePreference.data.dOptions".into(),
            "disRed".into(),
            true.into(),
        ],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "disRed".into()]
        )
        .unwrap(),
        "true"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["litePreference.data.dOptions.disRed".into()]
        )
        .unwrap(),
        "true"
    );

    // `setGameObject` on dotted `litePreference.data.dOptions.<key>` writes into dOptions (not a
    // literal `"dOptions.termsAgree"` key on `litePreference.data`).
    host.call(
        "setGameObject",
        vec![
            "litePreference.data.dOptions.termsAgree".into(),
            true.into(),
        ],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "termsAgree".into()]
        )
        .unwrap(),
        "true"
    );
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data".into(), "dOptions.termsAgree".into()]
        )
        .unwrap(),
        "null"
    );

    // `deleteGameObjectKey` removes a single key from `dOptions` without affecting siblings.
    host.call(
        "deleteGameObjectKey",
        vec!["litePreference.data.dOptions".into(), "disRed".into()],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "disRed".into()]
        )
        .unwrap(),
        "null"
    );
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "termsAgree".into()]
        )
        .unwrap(),
        "true"
    );

    // Deleting `"dOptions"` from `litePreference.data` and writing again re-initializes the object.
    host.call(
        "deleteGameObjectKey",
        vec!["litePreference.data".into(), "dOptions".into()],
    )
    .unwrap();
    host.call(
        "setGameObjectKey",
        vec![
            "litePreference.data.dOptions".into(),
            "cDrops".into(),
            false.into(),
        ],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "cDrops".into()]
        )
        .unwrap(),
        "false"
    );

    // Empty key is ignored, and dotted/empty `setGameObject` paths do not create stray keys.
    host.call(
        "setGameObjectKey",
        vec![
            "litePreference.data.dOptions".into(),
            "".into(),
            true.into(),
        ],
    )
    .unwrap();
    host.call(
        "setGameObjectKey",
        vec!["litePreference.data".into(), "".into(), true.into()],
    )
    .unwrap();
    host.call(
        "setGameObject",
        vec!["litePreference.data.dOptions.".into(), true.into()],
    )
    .unwrap();
    host.call(
        "setGameObject",
        vec!["litePreference.data.dOptions.a.b".into(), true.into()],
    )
    .unwrap();
    host.call(
        "setGameObject",
        vec!["litePreference.data..dOptions.disRed".into(), true.into()],
    )
    .unwrap();
    let obj: Value = serde_json::from_str(
        &host
            .call("getGameObject", vec!["litePreference.data.dOptions".into()])
            .unwrap(),
    )
    .unwrap();
    assert!(obj.get("").is_none());
    assert!(obj.get("a.b").is_none());

    // Literal dotted keys work through `setGameObjectKey` / `getGameObjectKey` / `deleteGameObjectKey`.
    host.call(
        "setGameObjectKey",
        vec![
            "litePreference.data.dOptions".into(),
            "custom.key".into(),
            true.into(),
        ],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "custom.key".into()]
        )
        .unwrap(),
        "true"
    );
    host.call(
        "deleteGameObjectKey",
        vec!["litePreference.data.dOptions".into(), "custom.key".into()],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "custom.key".into()]
        )
        .unwrap(),
        "null"
    );

    // Non-object overwrites of `dOptions` are rejected by both `setGameObject` and `setGameObjectKey`;
    // object replacement succeeds.
    host.call(
        "setGameObject",
        vec!["litePreference.data.dOptions".into(), false.into()],
    )
    .unwrap();
    host.call(
        "setGameObjectKey",
        vec![
            "litePreference.data".into(),
            "dOptions".into(),
            false.into(),
        ],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "cDrops".into()]
        )
        .unwrap(),
        "false"
    );
    let mut replacement = BTreeMap::new();
    replacement.insert("disRed".into(), FlashArg::Bool(true));
    host.call(
        "setGameObject",
        vec![
            "litePreference.data.dOptions".into(),
            FlashArg::Object(replacement),
        ],
    )
    .unwrap();
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "disRed".into()]
        )
        .unwrap(),
        "true"
    );
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "cDrops".into()]
        )
        .unwrap(),
        "null"
    );

    // Persists across disconnect.
    host.apply_disconnected("disconnected");
    assert_eq!(
        host.call(
            "getGameObjectKey",
            vec!["litePreference.data.dOptions".into(), "disRed".into()]
        )
        .unwrap(),
        "true"
    );

    // Deleting a key from `dOptions` when `dOptions` itself was deleted is a clean no-op without
    // re-initializing `dOptions`.
    host.call(
        "deleteGameObjectKey",
        vec!["litePreference.data".into(), "dOptions".into()],
    )
    .unwrap();
    host.call(
        "deleteGameObjectKey",
        vec!["litePreference.data.dOptions".into(), "disRed".into()],
    )
    .unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["litePreference.data.dOptions".into()])
            .unwrap(),
        "null"
    );
}

#[test]
fn sars_and_ct_sarsa_refund_rejected_skill_cooldowns() {
    let clock = Arc::new(ManualClock::new(100_000));
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::with_clock(sink.clone(), clock.clone());

    host.apply_packet(&wire::parse("%xt%loginResponse%-1%true%18416%Questwalker%"));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 7,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 7,
                    "areaName": "mobius-1",
                    "strMapName": "mobius",
                    "strMapFileName": "mobius.swf",
                    "monmap": [{"MonMapID": 5, "MonID": 99, "strFrame": "Enter"}],
                    "mondef": [{"MonID": 99, "strMonName": "Slugfit", "intLevel": 10, "intHP": 5000, "intHPMax": 5000}],
                    "uoBranch": [{"entID": 18416, "strUsername": "Questwalker", "intHP": 1000, "intHPMax": 1000, "intMP": 100, "intMPMax": 100, "intState": 1, "strFrame": "Enter", "strPad": "Spawn"}]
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
                    "cmd": "sAct",
                    "actions": {
                        "active": [
                            {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "mp": 0, "tgt": "h", "isOK": true, "auto": true},
                            {"ref": "a1", "nam": "Big Nuke", "cd": 12000, "mp": 10, "tgt": "h", "isOK": true},
                            {"ref": "a2", "nam": "Second Skill", "cd": 10000, "mp": 10, "tgt": "h", "isOK": true}
                        ],
                        "passive": []
                    }
                }
            }
        })
        .to_string(),
    ));
    host.call("attackMonsterID", vec![5.into()]).unwrap();

    // Cast slot 1 (actID = 0): ts becomes 100_000, actID recorded on skill, cannot recast after 2s.
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.1.actID".into()])
            .unwrap(),
        "0"
    );
    clock.advance(2_000);
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");

    // Rejected `sars` for another player (`p:99999`) or wrong `actID` must NOT refund our slot 1.
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:99999", "a": [], "actID": 0, "iRes": 0}}})
            .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 99, "iRes": 0}}})
            .to_string(),
    ));
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");

    // Standalone `sars` with `iRes: 0` for `p:18416` and `actID: 0` restores previous `ts` (0).
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 0, "iRes": 0}}})
            .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.1.ts".into()])
            .unwrap(),
        "0"
    );
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "true");

    // Cast slot 2 (`actID: 1`) and reject it inside `ct.sarsa` with `iRes: 0`.
    assert_eq!(host.call("useSkill", vec![2.into()]).unwrap(), "true");
    clock.advance(2_000);
    assert_eq!(host.call("canUseSkill", vec![2.into()]).unwrap(), "false");
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "sarsa": [{"cInf": "p:18416", "a": [], "actID": 1, "iRes": 0}]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(host.call("canUseSkill", vec![2.into()]).unwrap(), "true");

    // Auto-attack (`slot 0`, `actID: 2`) is NOT refunded on `sars` `iRes: 0`.
    assert_eq!(host.call("useSkill", vec![0.into()]).unwrap(), "true");
    let aa_ts_before = host
        .call("getGameObject", vec!["world.actions.active.0.ts".into()])
        .unwrap();
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 2, "iRes": 0}}})
            .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.0.ts".into()])
            .unwrap(),
        aa_ts_before
    );

    // Accepted cast (`iRes: 1`) clears both `skill_act_ids` and `last_skill_slot` so neither a
    // later `iRes: 0` with the same `actID` nor an unrelated `refund_last_skill` can refund it.
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 3, "iRes": 1}}})
            .to_string(),
    ));
    clock.advance(2_000);
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 3, "iRes": 0}}})
            .to_string(),
    ));
    host.world().write().refund_last_skill(clock.now_ms());
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");

    // Non-zero `prev_ts` is restored accurately, malformed `sars` entries (missing/null `iRes`,
    // missing/null `actID`, monster `cInf`) are ignored, and embedded aura events in `sars.a` apply.
    clock.advance(12_000);
    let expected_prev_ts = host
        .call("getGameObject", vec!["world.actions.active.1.ts".into()])
        .unwrap();
    assert_ne!(expected_prev_ts, "0");
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true"); // actID = 4
    for malformed in [
        json!({"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 4}),
        json!({"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 4, "iRes": null}),
        json!({"cmd": "sars", "cInf": "p:18416", "a": [], "actID": null, "iRes": 0}),
        json!({"cmd": "sars", "cInf": "m:5", "a": [], "actID": 4, "iRes": 0}),
    ] {
        host.apply_packet(&wire::parse(
            &json!({"t": "xt", "b": {"r": -1, "o": malformed}}).to_string(),
        ));
    }
    clock.advance(2_000);
    assert_eq!(host.call("canUseSkill", vec![1.into()]).unwrap(), "false");
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "sars",
                    "cInf": "p:18416",
                    "a": [{"cmd": "aura+", "tInf": "p:18416", "auras": [{"nam": "Focus", "dur": 10}]}],
                    "actID": 4,
                    "iRes": 0
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.1.ts".into()])
            .unwrap(),
        expected_prev_ts
    );
    assert_eq!(
        host.call("HasAnyActiveAura", vec!["self".into(), "Focus".into()])
            .unwrap(),
        "true"
    );

    // `action_id` wraparound (`250 -> 0`): unacknowledged slot 1 at `actID: 250` must not steal a
    // rejection for slot 2 once the IDs have come round to `actID: 250` again.
    clock.advance(15_000);
    host.world().write().action_id = 250;
    assert_eq!(host.call("useSkill", vec![1.into()]).unwrap(), "true");
    assert_eq!(host.world().read().action_id, 0, "the IDs start again");
    let slot1_ts = host
        .call("getGameObject", vec!["world.actions.active.1.ts".into()])
        .unwrap();
    clock.advance(2_000);
    host.world().write().action_id = 250;
    assert_eq!(host.call("useSkill", vec![2.into()]).unwrap(), "true");
    clock.advance(2_000);
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 250, "iRes": 0}}})
            .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.1.ts".into()])
            .unwrap(),
        slot1_ts,
        "slot 1 must not be refunded when actID=250 now belongs to slot 2"
    );
    assert_eq!(host.call("canUseSkill", vec![2.into()]).unwrap(), "true");

    // Equipping consumable B while A's cooldown runs keeps that cooldown, and a late `sars` that
    // rejects A frees the slot.
    let mut pot_a = BTreeMap::new();
    pot_a.insert("ItemID".into(), FlashArg::Number(1749.0));
    pot_a.insert("sName".into(), FlashArg::String("Fate Tonic".into()));
    pot_a.insert("sLink".into(), FlashArg::String("pot_fate".into()));
    host.call(
        "callGameFunction",
        vec!["world.equipUseableItem".into(), FlashArg::Object(pot_a)],
    )
    .unwrap();
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "seia", "iRes": 1, "o": {"cd": 2000, "tgt": "s"}}}})
            .to_string(),
    ));
    clock.advance(2_000);
    assert_eq!(host.call("useSkill", vec![5.into()]).unwrap(), "true");
    let pot_a_act = host
        .call("getGameObject", vec!["world.actions.active.5.actID".into()])
        .unwrap()
        .parse::<i64>()
        .unwrap();
    // Cast again after the cooldown, then swap to pot B.
    clock.advance(3_000);
    assert_eq!(host.call("useSkill", vec![5.into()]).unwrap(), "true");
    let pot_a_act2 = host
        .call("getGameObject", vec!["world.actions.active.5.actID".into()])
        .unwrap()
        .parse::<i64>()
        .unwrap();
    assert_ne!(pot_a_act, pot_a_act2);
    let mut pot_b = BTreeMap::new();
    pot_b.insert("ItemID".into(), FlashArg::Number(1750.0));
    pot_b.insert("sName".into(), FlashArg::String("Sage Tonic".into()));
    pot_b.insert("sLink".into(), FlashArg::String("pot_sage".into()));
    host.call(
        "callGameFunction",
        vec!["world.equipUseableItem".into(), FlashArg::Object(pot_b)],
    )
    .unwrap();
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.5.ts".into()])
            .unwrap(),
        clock.now_ms().to_string()
    );
    host.apply_packet(&wire::parse(
        &json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "sars", "cInf": "p:18416", "a": [], "actID": pot_a_act2, "iRes": 0}}})
            .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.actions.active.5.ts".into()])
            .unwrap(),
        "0"
    );
}

#[test]
fn load_inventory_big_seeds_initial_class_points_including_core_story_tape() {
    let sink = Arc::new(RecordingSink::default());
    let host = ProtocolHost::new(sink);

    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": { "strUsername": "Questwalker", "iCP": 0 }
                }
            }
        })
        .to_string(),
    ));
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "loadInventoryBig",
                    "items": [
                        {"ItemID": 15652, "sName": "Rogue", "sType": "Class", "bEquip": false, "iQty": 105301},
                        {"ItemID": 15651, "sName": "Healer", "sType": "Class", "bEquip": true, "iQty": 77811}
                    ],
                    "hitems": []
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.objData.iCP".into()])
            .unwrap(),
        "77811"
    );
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.objData.iRank".into()])
            .unwrap(),
        "6"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCurCP".into()]
        )
        .unwrap(),
        "33711"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.iCPToRank".into()]
        )
        .unwrap(),
        "34300"
    );
    assert_eq!(
        host.call(
            "getGameObject",
            vec!["world.myAvatar.objData.strClassName".into()]
        )
        .unwrap(),
        "\"Healer\""
    );

    // When `iCP` is already non-zero, a subsequent `initInventory` does not overwrite it.
    host.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initInventory",
                    "items": [
                        {"ItemID": 15651, "sName": "Healer", "sType": "Class", "bEquip": 1, "iQty": 100}
                    ]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host.call("getGameObject", vec!["world.myAvatar.objData.iCP".into()])
            .unwrap(),
        "77811"
    );

    // `initInventory` seeds CP when `iCP == 0` and preserves a non-empty `strClassName`.
    let host2 = ProtocolHost::new(Arc::new(RecordingSink::default()));
    host2.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initUserData",
                    "uid": 1001,
                    "data": { "strUsername": "Questwalker", "strClassName": "Custom Name", "iCP": 0 }
                }
            }
        })
        .to_string(),
    ));
    host2.apply_packet(&wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "initInventory",
                    "items": [
                        {"ItemID": 15651, "sName": "Healer", "sType": "Class", "bEquip": 1, "iQty": 302500}
                    ]
                }
            }
        })
        .to_string(),
    ));
    assert_eq!(
        host2
            .call("getGameObject", vec!["world.myAvatar.objData.iRank".into()])
            .unwrap(),
        "10"
    );
    assert_eq!(
        host2
            .call(
                "getGameObject",
                vec!["world.myAvatar.objData.strClassName".into()]
            )
            .unwrap(),
        "\"Custom Name\""
    );

    // Replay `core_story.tape.jsonl.gz` up to the first `loadInventoryBig` (before any
    // `updateClass`) and verify initial rank/CP values match `Game*.swf`.
    let tape_path = repo_root().join("bot/tests/tapes/core_story.tape.jsonl.gz");
    let tape = tape::read(&tape_path).expect("read core_story tape");
    let tape_host = ProtocolHost::new(Arc::new(RecordingSink::default()));
    let mut saw_load_inv = false;
    for line in tape.lines {
        if let Line::Received { text, .. } = line {
            tape_host.apply_packet(&wire::parse(&text));
            if text.contains("\"loadInventoryBig\"") {
                saw_load_inv = true;
                break;
            }
        }
    }
    assert!(
        saw_load_inv,
        "core_story tape should contain loadInventoryBig"
    );
    assert_eq!(
        tape_host
            .call("getGameObject", vec!["world.myAvatar.objData.iRank".into()])
            .unwrap(),
        "6"
    );
    assert_eq!(
        tape_host
            .call(
                "getGameObject",
                vec!["world.myAvatar.objData.iCurCP".into()]
            )
            .unwrap(),
        "33711"
    );
    assert_eq!(
        tape_host
            .call(
                "getGameObject",
                vec!["world.myAvatar.objData.iCPToRank".into()]
            )
            .unwrap(),
        "34300"
    );
}

/// The web monitor's Control section (`turu_bot::by_hand` and the control API's routes) works
/// without Flash: each command sends what AQW's client would, and a refusal says why.
#[test]
fn the_monitors_controls_work_without_flash() {
    let dir = tempfile::tempdir().unwrap();
    let bot = turu_bot::Bot::with_paths(turu_bot::paths::Paths {
        root: dir.path().to_owned(),
    });
    bot.options.write().action_delay = 0;
    let clock = Arc::new(ManualClock::new(100_000));
    let sink = Arc::new(RecordingSink::default());
    let host = Arc::new(ProtocolHost::with_clock(sink.clone(), clock.clone()));
    bot.set_host(Some(host.clone()));
    let ask = |post: bool, route: &str| turu_bot::control_api::local(&bot, post, route, b"");
    let post = |route: &str| {
        let (status, reply) = ask(true, route);
        assert_eq!(status, 200, "{route}: {reply}");
        reply
    };
    let sent = || std::mem::take(&mut *sink.sent.lock());
    assert_eq!(ask(false, "/skills/bar").0, 409);

    host.apply_packet(&wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"));
    for packet in [
        json!({
            "cmd": "moveToArea",
            "areaId": 7,
            "areaName": "battleon-1001",
            "strMapName": "battleon",
            "strMapFileName": "battleon.swf",
            "monmap": [
                {"MonMapID": 1, "MonID": 99, "strFrame": "r2"},
                {"MonMapID": 2, "MonID": 1, "strFrame": "Enter"}
            ],
            "mondef": [
                {"MonID": 99, "strMonName": "Frogzard", "intLevel": 5, "intHP": 500, "intHPMax": 500},
                {"MonID": 1, "strMonName": "Slime", "intLevel": 1, "intHP": 90, "intHPMax": 100}
            ],
            "uoBranch": [{"entID": 42, "strUsername": "Questwalker", "intHP": 4000, "intHPMax": 4000, "intMP": 50, "intMPMax": 100, "intState": 1, "strFrame": "Enter", "strPad": "Spawn"}]
        }),
        json!({
            "cmd": "initUserData",
            "uid": 42,
            "data": {"strUsername": "Questwalker", "strClassName": "Dawn Warden", "iCP": 302_500, "strGender": "M", "strQuests": "005"}
        }),
        json!({
            "cmd": "sAct",
            "actions": { "active": [
                {"ref": "aa", "nam": "Auto Attack", "tgt": "h", "mp": -15, "cd": 2000, "isOK": true},
                {"ref": "a1", "nam": "Dawn Strike", "tgt": "h", "mp": 10, "cd": 6000, "isOK": true},
                {"ref": "a2", "nam": "Radiant Guard", "tgt": "s", "mp": 5, "cd": 6000, "isOK": true},
                {"ref": "a3", "nam": "Sunfall", "tgt": "h", "mp": 90, "cd": 6000, "isOK": true},
                {"ref": "a4", "nam": "Last Light", "tgt": "h", "mp": 90, "cd": 6000, "isOK": true},
                {"ref": "i1", "nam": "Potions", "tgt": "f", "mp": 0, "cd": 60_000, "isOK": true}
            ], "passive": [] }
        }),
    ] {
        host.apply_packet(&wire::parse(
            &json!({ "t": "xt", "b": { "r": 7, "o": packet } }).to_string(),
        ));
    }
    std::thread::sleep(std::time::Duration::from_millis(150));
    sent();

    let bar = ask(false, "/skills/bar").1;
    assert_eq!(bar["slots"][1]["name"], "Radiant Guard");
    assert_eq!(bar["slots"][4]["empty"], true);

    // A skill for a monster needs one, also with Attack Without Target on.
    assert_eq!(post("/skills/use?index=1")["reason"], "no_target");
    bot.options.write().attack_without_target = true;
    assert_eq!(post("/skills/use?index=1")["reason"], "no_target");
    bot.options.write().attack_without_target = false;
    assert!(sent().is_empty());
    assert_eq!(post("/skills/use?index=2")["used"], true);
    assert_eq!(sent(), ["%xt%zm%gar%1%0%a2>p:42%wvz%"]);

    // Map ID 1 is in another cell, though this cell's Slime has monster ID 1.
    assert_eq!(post("/combat/attack?monster=1")["reason"], "no_monster");
    for monster in ["*", "slime", "2"] {
        let reply = post(&format!("/combat/attack?monster={monster}"));
        assert_eq!(reply["target"]["name"], "Slime", "{reply}");
    }
    assert_eq!(host.world().read().target_mon_map_id, Some(2));
    // The global cooldown, then the mana.
    assert_eq!(post("/skills/use?index=1")["reason"], "not_ready");
    clock.advance(2_000);
    assert_eq!(post("/skills/use?index=1")["used"], true);
    assert_eq!(sent(), ["%xt%zm%gar%1%1%a1>m:2%wvz%"]);
    clock.advance(2_000);
    assert_eq!(post("/skills/use?index=3")["reason"], "no_mana");
    // The class halves its costs: 45 of the 50 there are.
    let halved =
        json!({ "t": "xt", "b": { "r": 7, "o": { "cmd": "stu", "sta": { "$cmc": 0.5 } } } });
    host.apply_packet(&wire::parse(&halved.to_string()));
    assert_eq!(post("/skills/use?index=3")["used"], true);

    assert_eq!(post("/combat/cancel-target")["target"], Value::Null);
    assert_eq!(host.world().read().target_mon_map_id, None);
    assert!(!host.world().read().auto_attacking);
    sent();

    assert_eq!(post("/player/rest")["cell"], "Enter");
    assert_eq!(sent(), ["%xt%zm%restRequest%1%%", "%xt%zm%emotea%1%rest%"]);
    let there = json!({ "map": "battleon", "cell": "r2", "pad": "Left" });
    assert_eq!(post("/map/jump?cell=r2"), there);
    assert_eq!(sent(), ["%xt%zm%moveToCell%7%r2%Left%"]);
    post("/player/goto?name=Duskwarden");
    assert_eq!(sent(), ["%xt%zm%cmd%7%goto%Duskwarden%"]);

    // Leaving a fight jumps in place.
    host.world().write().uo_tree.get_mut("questwalker").unwrap()["intState"] = json!(2);
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(post("/combat/attack")["target"]["name"], "Frogzard");
    assert_eq!(post("/combat/exit")["cell"], "r2");
    assert_eq!(sent(), ["%xt%zm%moveToCell%7%r2%Left%"; 2]);
    assert_eq!(host.world().read().target_mon_map_id, None);
    let map = ask(false, "/map").1;
    assert_eq!(map["monsters"][0]["monsters"][0]["name"], "Frogzard");
}

/// `merge_buy`: the shop's price is charged, and the partial `stu`s after the full one leave every
/// stat in place. (It held exactly the one material it spent, so it can't show a second deduction:
/// `purchases_take_materials_once_and_charge_the_shop_price` does.)
#[test]
fn merge_buy_tape_charges_gold_and_keeps_every_stat() {
    let tape = tape::read(&repo_root().join("bot/tests/tapes/merge_buy.tape.jsonl.gz"))
        .expect("read merge_buy tape");
    let host = ProtocolHost::new(Arc::new(RecordingSink::default()));
    let mut before = None;
    let mut most_stats = 0;
    for line in &tape.lines {
        match line {
            Line::Received { text, .. } => {
                let buys = text.contains(r#""cmd":"buyItem""#);
                if buys {
                    before = host.world().read().my_obj_data["intGold"].as_i64();
                }
                host.apply_packet(&wire::parse(text));
                let w = host.world().read();
                if buys {
                    let gold = w.my_obj_data["intGold"].as_i64();
                    assert_eq!(gold, before.map(|g| g - 1_000));
                }
                let stats = w
                    .uo_tree
                    .get(&w.me_key())
                    .and_then(|leaf| leaf["sta"].as_object())
                    .map_or(0, |sta| sta.len());
                assert!(stats >= most_stats, "lost stats: {stats} of {most_stats}");
                most_stats = stats;
            }
            Line::Sent { text, .. } => host.apply_outgoing(text),
            _ => {}
        }
    }
    assert!(before.is_some(), "the tape has a purchase");
    assert!(most_stats >= 30, "{most_stats}");
}

/// Every skill AQW's client cast at several monsters, cast by `use_skill` from the same state,
/// names the same ones in the same order.
#[test]
fn taped_skills_hit_the_same_monsters_as_the_client() {
    assert_eq!(skills_at_several_monsters("kill_farm"), 7);
    assert_eq!(skills_at_several_monsters("merge_buy"), 6);
}

fn skills_at_several_monsters(name: &str) -> usize {
    let tape = tape::read(&repo_root().join(format!("bot/tests/tapes/{name}.tape.jsonl.gz")))
        .expect("read the tape");
    let host = ProtocolHost::new(Arc::new(RecordingSink::default()));
    let mut compared = 0;
    for line in &tape.lines {
        match line {
            Line::Received { text, .. } => host.apply_packet(&wire::parse(text)),
            Line::Sent { text, .. } => {
                host.apply_outgoing(text);
                let parts: Vec<&str> = text.split('%').collect();
                if parts.get(3) != Some(&"gar") || !parts[6].contains(",") {
                    continue;
                }
                let (skill, aimed) = parts[6]
                    .split(',')
                    .next()
                    .and_then(|first| first.split_once(">m:"))
                    .expect("a skill aimed at a monster");
                let mut w = host.world().write();
                let slot = w
                    .active_skills
                    .iter()
                    .position(|s| s["ref"] == skill)
                    .expect("a skill of the class");
                for s in &mut w.active_skills {
                    if let Some(s) = s.as_object_mut() {
                        s.insert("ts".into(), json!(0));
                    }
                }
                w.target_mon_map_id = aimed.parse().ok();
                w.gcd_ts = 0;
                w.connected = true;
                let ours = w.use_skill(slot, 1_000_000).expect("cast");
                assert_eq!(ours.split('%').nth(6), Some(parts[6]), "{name}");
                compared += 1;
            }
            _ => {}
        }
    }
    compared
}
