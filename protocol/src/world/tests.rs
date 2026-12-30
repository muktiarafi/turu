use super::*;

#[test]
fn stasis_stone_aura_blocks_can_use_skill_until_expiry_or_removal() {
    let mut w = WorldState::new();
    w.username = "Tester".into();
    w.uid = 42;
    w.uo_tree.insert(
        "tester".into(),
        json!({ "entID": 42, "strUsername": "Tester" }),
    );
    w.mon_tree
        .insert(1, json!({ "intHP": 1000, "intState": 2 }));
    w.target_mon_map_id = Some(1);
    w.active_skills = vec![
        json!({ "ref": "aa", "tgt": "h", "cd": 2000, "ts": 0, "isOK": true }),
        json!({ "ref": "a1", "tgt": "f", "cd": 4000, "ts": 0, "isOK": true }),
    ];

    assert!(w.can_use_skill(1, 10_000));

    // Apply Ultra Speaker's 6 s Stasis (`cat: "stone"`).
    let stasis = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [{
                        "cmd": "aura+",
                        "tInf": "p:42",
                        "cInf": "m:1",
                        "auras": [{ "nam": "Stasis", "dur": 6, "t": "s", "cat": "stone" }]
                    }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&stasis, 10_000);

    // Locked while Stasis is active (and use_skill refuses to stamp cooldown).
    assert!(!w.can_use_skill(1, 10_500));
    assert!(w.use_skill(1, 10_500).is_none());
    assert!(!w.can_use_skill(1, 15_999));

    // Unlocks as soon as Stasis expires at 16_000 ms.
    assert!(w.can_use_skill(1, 16_000));

    // Re-apply and verify early `aura-` removes the lock immediately.
    w.on_packet(&stasis, 20_000);
    assert!(!w.can_use_skill(1, 21_000));
    let remove = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [{
                        "cmd": "aura-",
                        "tInf": "p:42",
                        "aura": { "nam": "Stasis" }
                    }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&remove, 21_500);
    assert!(w.can_use_skill(1, 21_500));
}

#[test]
fn rejects_nan_haste_huge_aura_dur_and_unbounded_tgt_max() {
    let mut w = WorldState::new();
    w.username = "Questwalker".into();
    w.uid = 42;
    w.uo_tree.insert(
        "questwalker".into(),
        json!({ "entID": 42, "strUsername": "Questwalker", "strFrame": "Enter", "intState": 1 }),
    );
    // Non-finite `$tha` string must not poison haste_multiplier.
    let stu = wire::parse(
        &json!({
            "t": "xt",
            "b": { "r": -1, "o": { "cmd": "stu", "sta": { "$tha": "NaN" } } }
        })
        .to_string(),
    );
    w.on_packet(&stu, 1_000);
    assert!(w.haste_multiplier().is_finite());

    // Huge aura duration must saturate rather than overflow/wrap negative.
    let huge_aura = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [{
                        "cmd": "aura+",
                        "tInf": "p:42",
                        "auras": [{ "nam": "Stasis", "dur": 1e30, "cat": "stone" }]
                    }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&huge_aura, 10_000);
    assert!(w.has_any_active_aura("Self", "Stasis", 20_000));
    assert!(w.is_player_stunned(20_000));

    // Huge `tgtMax` must not panic with Vec capacity overflow.
    w.player_auras.clear();
    w.active_skills = vec![json!({
        "ref": "a1", "tgt": "f", "tgtMax": 999_999_999_999i64, "cd": 0, "ts": i64::MIN, "isOK": true
    })];
    assert!(w.use_skill(0, 30_000).is_some());
    assert!(!w.aura_snapshots("Self", -1_000).is_empty());
}

#[test]
fn malformed_player_aura_target_does_not_match_uid_zero() {
    let mut w = WorldState::new();
    w.username = "Questwalker".into();
    w.uid = 0;
    let bad = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [{
                        "cmd": "aura+",
                        "tInf": "p:notanumber",
                        "auras": [{ "nam": "Stasis", "dur": 6, "cat": "stone" }]
                    }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&bad, 1_000);
    assert!(!w.has_any_active_aura("Self", "Stasis", 1_000));
}

#[test]
fn debug_redacts_password_and_login_tokens() {
    let mut w = WorldState::new();
    w.set_login(
        "Questwalker",
        "hunter2-secret",
        json!({ "sToken": "tok-secret-123", "unm": "Questwalker" }),
        Vec::new(),
    );
    let dbg = format!("{w:?}");
    assert!(!dbg.contains("hunter2-secret"));
    assert!(!dbg.contains("tok-secret-123"));
    assert!(dbg.contains("<redacted>"));
}

#[test]
fn slow_down_backs_off_gcd_and_auto_attack_while_refunding_skill_cd() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 42;
    w.target_mon_map_id = Some(28);
    w.mon_tree
        .insert(28, json!({ "intHP": 1000, "intState": 2 }));
    w.active_skills = vec![
        json!({ "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "ts": 0, "isOK": true }),
        json!({ "ref": "a1", "tgt": "h", "cd": 6000, "ts": 0, "isOK": true }),
    ];

    assert!(w.use_skill(0, 10_000).is_some());
    assert!(w.use_skill(1, 10_500).is_some());
    assert!(!w.can_use_skill(1, 10_600));

    // Server warns "Please slow down" 500 ms later: skills and auto-attack must back off from
    // the warning timestamp (11_000) instead of clearing GCD to 0 and immediately re-spamming.
    let warn = wire::parse("%xt%warning%-1%Please slow down. Last action was too soon!%");
    w.on_packet(&warn, 11_000);

    // 85 ms later (the next Skill Timer tick): still blocked from 11_000 (1500 ms).
    assert!(!w.can_use_skill(1, 11_085));
    assert!(!w.can_use_skill(1, 12_499));
    // Once the full 1500 ms from 11_000 elapse, slot 1 is ready (its 6000 ms cd was refunded).
    assert!(w.can_use_skill(1, 12_500));

    // Auto-attack also backs off for its full 2000 ms swing from 11_000.
    assert!(!w.can_use_skill(0, 12_999));
    assert!(w.can_use_skill(0, 13_000));

    // A second slow-down with no new skill cast still backs off skills and any auto-attack slot.
    w.active_skills.push(json!({
        "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "ts": 0, "isOK": true
    }));
    w.on_packet(&warn, 14_000);
    assert!(!w.can_use_skill(1, 15_499));
    assert!(w.can_use_skill(1, 15_500));
    assert!(!w.can_use_skill(2, 15_999));
    assert!(w.can_use_skill(2, 16_000));

    // Class swap (`sAct`) between a cast and a late slow-down must not stamp the old skill's
    // `prev_ts` onto the new class's skill in that slot.
    assert!(w.use_skill(1, 20_000).is_some());
    let sact = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": 1,
                "o": {
                    "cmd": "sAct",
                    "actions": {
                        "active": [
                            {"ref": "aa", "nam": "Auto Attack", "tgt": "h", "cd": 2000, "isOK": true},
                            {"ref": "a1", "nam": "New Class Skill", "tgt": "h", "cd": 6000, "isOK": true}
                        ],
                        "passive": []
                    }
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&sact, 20_100);
    assert_eq!(val_i64(w.active_skills[1].get("ts")), 0);
    w.on_packet(&warn, 20_200);
    assert_eq!(val_i64(w.active_skills[1].get("ts")), 0);

    // Disconnect clears GCD and last-skill bookkeeping so a reconnect never inherits stale ts.
    w.on_disconnected("closed");
    assert_eq!(w.gcd_ts, 0);
    assert_eq!(w.slow_down_ts, 0);
    assert_eq!(w.last_skill_slot, None);
    assert_eq!(w.last_skill_prev_ts, None);
}

#[test]
fn disconnect_clears_accepted_quests_and_session_state() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 42;
    w.cur_room = 100;
    w.area_id = 100;
    w.avatar_x = 480;
    w.avatar_y = 320;
    w.popup_label = "Bank".into();
    w.base_haste = 0.3;
    w.action_id = 17;
    w.last_class_name = "Scarlet Sorceress".into();
    w.bank_items.push(json!({ "ItemID": 1 }));
    w.bank_loaded = true;
    w.factions.push(json!({ "FactionID": 12, "iRep": 1600 }));
    w.hair_shop_info = Some(json!({ "ShopID": 1 }));
    w.party_members.push("Questwalker".into());
    w.party_owner = "Questwalker".into();

    // Exercise the real outgoing acceptQuest path (records both accepted_quests and lock ts).
    w.on_outgoing("%xt%zm%acceptQuest%100%802%", 10_000);
    let accept = wire::parse(
        &json!({
            "t": "xt",
            "b": { "r": -1, "o": { "cmd": "acceptQuest", "QuestID": 802, "bSuccess": 1 } }
        })
        .to_string(),
    );
    w.on_packet(&accept, 10_000);
    assert!(w.accepted_quests.contains(&802));
    assert_eq!(w.locks.get("acceptQuest").unwrap().ts, 10_000);

    w.on_disconnected("reset");
    assert!(w.accepted_quests.is_empty());
    assert!(w.bank_items.is_empty());
    assert!(!w.bank_loaded);
    assert!(w.factions.is_empty());
    assert!(w.hair_shop_info.is_none());
    assert!(w.party_members.is_empty());
    assert!(w.party_owner.is_empty());
    assert!(w.popup_label.is_empty());
    assert!(w.last_class_name.is_empty());
    assert_eq!(w.uid, 0);
    assert_eq!(w.cur_room, 1);
    assert_eq!(w.area_id, 1);
    assert_eq!(w.avatar_x, 0);
    assert_eq!(w.avatar_y, 0);
    assert_eq!(w.base_haste, 0.0);
    assert_eq!(w.action_id, 0);
    assert!(w.locks.values().all(|l| l.ts == 0));

    // Reloading quest 802 in the new session must not carry a stale `"status": "p"` stamp.
    let get_quests = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "getQuests",
                    "quests": {
                        "802": { "QuestID": 802, "sName": "Experiment 107: Elder's Blood Potion" }
                    }
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&get_quests, 20_000);
    assert!(w.quest_tree["802"].get("status").is_none());
    assert!(!w.is_quest_in_progress(802));
}

#[test]
fn on_disconnected_preserves_lost_phrase_for_watchdogs() {
    let mut w = WorldState::new();
    w.on_disconnected("");
    assert_eq!(w.conn_detail_text, "Connection has been lost.");

    w.on_disconnected("read error: Connection reset by peer (os error 104)");
    assert!(w.conn_detail_text.contains("has been lost"));
    assert!(
        w.conn_detail_text
            .contains("read error: Connection reset by peer (os error 104)")
    );

    // Server-full and ban notices must not gain "lost" ahead of `full_message` / ban checks.
    w.on_disconnected("server full: Server is full. Try another server.");
    assert_eq!(
        w.conn_detail_text,
        "server full: Server is full. Try another server."
    );
    assert!(!w.conn_detail_text.contains("lost"));

    w.on_disconnected("Account banned");
    assert_eq!(w.conn_detail_text, "Account banned");
}

#[test]
fn aura_star_is_immune_noop_and_clear_auras_keeps_persistent_self_and_monster_auras() {
    let mut w = WorldState::new();
    w.username = "Questwalker".into();
    w.uid = 42;
    w.uo_tree.insert(
        "questwalker".into(),
        json!({ "entID": 42, "strUsername": "Questwalker" }),
    );
    w.target_mon_map_id = Some(1);

    let apply = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [
                        {
                            "cmd": "aura+",
                            "tInf": "p:42",
                            "auras": [
                                { "nam": "Tonic", "dur": 900, "persist": true, "stk": 1 },
                                { "nam": "Seared", "dur": 12, "stk": 5 }
                            ]
                        },
                        {
                            "cmd": "aura+",
                            "tInf": "m:1",
                            "auras": [{ "nam": "Focus", "dur": 6 }]
                        }
                    ]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&apply, 10_000);

    // `aura*` (`* IMMUNE *`) must not mutate or remove any aura on self or target.
    let immune = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [
                        { "cmd": "aura*", "tInf": "m:1" },
                        { "cmd": "aura*", "tInf": "p:42", "aura": { "nam": "Seared", "dur": 12 } }
                    ]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&immune, 11_000);
    assert!(w.has_any_active_aura("Target", "Focus", 11_000));
    let self_snaps = w.aura_snapshots("Self", 11_000);
    let seared = self_snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
    assert_eq!(seared["n"], 5);

    // Partial-stack `aura-` lowers stacks without deleting; `aura=` updates stacks only.
    let dec = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "aura-",
                    "tInf": "p:42",
                    "aura": { "nam": "Seared", "stk": 3, "dur": 12 }
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&dec, 12_000);
    let self_snaps = w.aura_snapshots("Self", 13_000);
    let seared = self_snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
    assert_eq!(seared["n"], 3);
    assert_eq!(seared["remaining"], 11.0);

    let sync = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "aura=",
                    "tInf": "p:42",
                    "aura": { "nam": "Seared", "stk": 2 }
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&sync, 13_000);
    let self_snaps = w.aura_snapshots("Self", 13_000);
    let seared = self_snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
    assert_eq!(seared["n"], 2);
    assert_eq!(seared["remaining"], 11.0);

    // Bare standalone `clearAuras` (no `tInf`) drops non-persistent self auras only.
    let clear = wire::parse(
        &json!({
            "t": "xt",
            "b": { "r": -1, "o": { "cmd": "clearAuras" } }
        })
        .to_string(),
    );
    w.on_packet(&clear, 14_000);
    assert!(!w.has_any_active_aura("Self", "Seared", 14_000));
    assert!(w.has_any_active_aura("Self", "Tonic", 14_000));
    assert!(w.has_any_active_aura("Target", "Focus", 14_000));
    let self_snaps = w.aura_snapshots("Self", 14_000);
    assert_eq!(self_snaps.len(), 1);
    assert_eq!(self_snaps[0]["nam"], "Tonic");
    assert_eq!(self_snaps[0]["persist"], true);
    assert_eq!(self_snaps[0]["remaining"], 896.0);
}

#[test]
fn partial_aura_minus_keeps_raw_and_hud_in_sync_and_dead_monster_drops_auras() {
    let mut w = WorldState::new();
    w.username = "Questwalker".into();
    w.uid = 42;
    w.uo_tree.insert(
        "questwalker".into(),
        json!({ "entID": 42, "strUsername": "Questwalker" }),
    );
    w.mon_tree.insert(
        1,
        json!({ "MonMapID": 1, "intHP": 1000, "intHPMax": 1000, "intState": 2 }),
    );
    w.target_mon_map_id = Some(1);

    // Apply Seared (12 s, 5 stacks) and a numerically-encoded persistent Elixir (`persist: 1`).
    let apply = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [{
                        "cmd": "aura+",
                        "tInf": "p:42",
                        "auras": [
                            { "nam": "Seared", "dur": 12, "stk": 5 },
                            { "nam": "Elixir", "dur": 900, "persist": 1 }
                        ]
                    }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&apply, 10_000);

    // Partial-stack `aura-` with float-string `stk: "3.0"` refreshes both HUD and raw `ts`/`dur`.
    let dec = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "aura-",
                    "tInf": "p:42",
                    "aura": { "nam": "Seared", "stk": "3.0", "dur": 12 }
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&dec, 20_000);
    // At t=25 s (past the original 10+12+2=24 s raw expiry), both HUD and raw queries agree.
    assert!(w.has_any_active_aura("Self", "Seared", 25_000));
    let snaps = w.aura_snapshots("Self", 25_000);
    let seared = snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
    assert_eq!(seared["n"], 3);
    assert_eq!(seared["remaining"], 7.0);

    // Malformed `aura=` (`stk: null` / `"bad"`), `intState: null` / `"bad"`, and float-string
    // `intHP: "500.0"` must not clobber state or falsely kill a live monster.
    let malformed = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "m": { "1": { "intState": null } },
                    "a": [
                        { "cmd": "aura=", "tInf": "p:42", "aura": { "nam": "Seared", "stk": null } },
                        { "cmd": "aura=", "tInf": "p:42", "aura": { "nam": "Seared", "stk": "bad" } },
                        { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Focus", "dur": 6 }] }
                    ]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&malformed, 25_000);
    let malformed_mon = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "m": { "1": { "intState": "bad", "intHP": "500.0" } }
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&malformed_mon, 25_500);
    assert_eq!(w.target_mon_map_id, Some(1));
    assert_eq!(w.mon_tree[&1]["intHP"], 500);
    assert_eq!(w.mon_tree[&1]["intState"], 2);
    let snaps = w.aura_snapshots("Self", 25_500);
    assert_eq!(snaps.iter().find(|a| a["nam"] == "Seared").unwrap()["n"], 3);
    assert!(w.has_any_active_aura("Target", "Focus", 25_500));

    // `clearAuras` inside `ct.a` preserves `persist: 1` Elixir and leaves monster Focus intact.
    let ct_clear = wire::parse(
        &json!({
            "t": "xt",
            "b": { "r": -1, "o": { "cmd": "ct", "a": [{ "cmd": "clearAuras" }] } }
        })
        .to_string(),
    );
    w.on_packet(&ct_clear, 26_000);
    assert!(!w.has_any_active_aura("Self", "Seared", 26_000));
    assert!(w.has_any_active_aura("Self", "Elixir", 26_000));
    assert!(w.has_any_active_aura("Target", "Focus", 26_000));

    // Killing blow (`intHP: 0, intState: 0`) plus a trailing aura in the same `ct` must be
    // ignored immediately by the dead-monster guard (verified BEFORE `respawnMon`).
    let kill_tick = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "m": { "1": { "intHP": 0, "intState": 0 } },
                    "a": [{ "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Stale", "dur": 10 }] }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&kill_tick, 27_000);
    assert!(w.monster_auras_by_id(1, 27_000).is_empty());
    assert!(!w.mon_hud_auras.contains_key(&1));

    // `respawnMon` independently clears any active auras still on the monster.
    w.mon_tree.insert(
        1,
        json!({ "MonMapID": 1, "intHP": 500, "intHPMax": 1000, "intState": 2 }),
    );
    w.target_mon_map_id = Some(1);
    w.on_packet(
        &wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Stale", "dur": 10 }] } }
            })
            .to_string(),
        ),
        27_500,
    );
    assert!(w.has_any_active_aura("Target", "Stale", 27_500));
    w.on_packet(&wire::parse("%xt%respawnMon%-1%1%"), 28_000);
    assert!(w.monster_auras_by_id(1, 28_000).is_empty());
    assert!(!w.mon_hud_auras.contains_key(&1));
    assert!(!w.has_any_active_aura("Target", "Stale", 28_000));
    assert!(w.aura_snapshots("Target", 28_000).is_empty());

    // `spcs` (phase swap) independently clears active monster auras.
    w.mon_tree.insert(
        1,
        json!({ "MonMapID": 1, "intHP": 500, "intHPMax": 1000, "intState": 2 }),
    );
    w.target_mon_map_id = Some(1);
    w.on_packet(
        &wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "PhaseDebuff", "dur": 10 }] } }
            })
            .to_string(),
        ),
        28_500,
    );
    assert!(w.has_any_active_aura("Target", "PhaseDebuff", 28_500));
    w.on_packet(&wire::parse("%xt%spcs%-1%1%99%"), 28_750);
    assert!(w.monster_auras_by_id(1, 28_750).is_empty());
    assert!(!w.mon_hud_auras.contains_key(&1));

    // `intHP: 0` without `intState` also clears monster auras.
    w.mon_tree.insert(
        1,
        json!({ "MonMapID": 1, "intHP": 500, "intHPMax": 1000, "intState": 2 }),
    );
    w.target_mon_map_id = Some(1);
    w.on_packet(
        &wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Focus", "dur": 6 }] } }
            })
            .to_string(),
        ),
        29_000,
    );
    assert!(w.has_any_active_aura("Target", "Focus", 29_000));
    w.on_packet(
        &wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "ct", "m": { "1": { "intHP": 0 } } } }
            })
            .to_string(),
        ),
        29_500,
    );
    w.target_mon_map_id = Some(1);
    assert!(!w.has_any_active_aura("Target", "Focus", 29_500));
}

#[test]
fn aura_plus_plus_without_stk_does_not_climb_and_aura_plus_p_is_ignored() {
    let mut w = WorldState::new();
    w.username = "Questwalker".into();
    w.uid = 42;
    w.uo_tree.insert(
        "questwalker".into(),
        json!({ "entID": 42, "strUsername": "Questwalker" }),
    );
    w.mon_tree.insert(
        1,
        json!({ "MonMapID": 1, "intHP": 1000, "intHPMax": 1000, "intState": 2 }),
    );
    w.target_mon_map_id = Some(1);

    // Live Ultra Speaker pattern: `aura++` refreshes Scintillation without `stk`.
    // Neither `hudAuras` stack count nor raw `val` may climb across refreshes.
    let refresh = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [{
                        "cmd": "aura++",
                        "tInf": "m:1",
                        "auras": [{ "nam": "Scintillation", "dur": 24, "t": "s" }]
                    }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&refresh, 10_000);
    w.on_packet(&refresh, 15_000);
    w.on_packet(&refresh, 20_000);

    let target_snaps = w.aura_snapshots("Target", 21_000);
    let scint = target_snaps
        .iter()
        .find(|a| a["nam"] == "Scintillation")
        .expect("Scintillation in target hudAuras");
    assert_eq!(scint["n"], 1);
    assert_eq!(scint["remaining"], 23.0);
    let raw_scint = w
        .monster_auras_by_id(1, 21_000)
        .into_iter()
        .find(|a| a["nam"] == "Scintillation")
        .expect("Scintillation in raw monster auras");
    assert_eq!(raw_scint["val"], 1.0);

    // Standalone and combat `aura+p` (class passives) must NOT populate `player_auras`
    // or `player_hud_auras`.
    let standalone_passive = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "aura+p",
                    "tInf": "p:42",
                    "auras": [{ "nam": "Class Passive", "dur": 0 }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&standalone_passive, 21_000);
    let ct_passive = wire::parse(
        &json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "ct",
                    "a": [{
                        "cmd": "aura+p",
                        "tInf": "p:42",
                        "auras": [{ "nam": "Combat Passive", "dur": 0 }]
                    }]
                }
            }
        })
        .to_string(),
    );
    w.on_packet(&ct_passive, 21_500);
    assert!(w.aura_snapshots("Self", 21_500).is_empty());
    assert!(w.player_auras_live("Questwalker", 21_500).is_empty());
    assert!(!w.has_any_active_aura("Self", "Class Passive", 21_500));
    assert!(!w.has_any_active_aura("Self", "Combat Passive", 21_500));
}

#[test]
fn goto_enforces_tfer_lock_combat_and_map_load_guards() {
    let mut w = WorldState::new();
    w.connected = true;
    w.username = "Butler".into();
    w.cur_room = 12;
    w.uo_tree.insert(
        "butler".into(),
        json!({ "entID": 7, "strUsername": "Butler", "intState": 1 }),
    );

    // Self / empty / whitespace targets are rejected without stamping tfer.
    assert!(w.prepare_goto("", 10_000).is_none());
    assert!(w.prepare_goto("   ", 10_000).is_none());
    assert!(w.prepare_goto("butler", 10_000).is_none());
    assert_eq!(w.locks.get("tfer").unwrap().ts, 0);

    // In-combat goto is refused without stamping tfer.
    w.uo_tree
        .get_mut("butler")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("intState".into(), json!(2));
    assert!(w.prepare_goto("Master", 10_000).is_none());
    assert_eq!(w.locks.get("tfer").unwrap().ts, 0);

    // Out of combat, but map load in progress -> refused.
    w.uo_tree
        .get_mut("butler")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("intState".into(), json!(1));
    w.map_load_in_progress = true;
    assert!(w.prepare_goto("Master", 10_000).is_none());
    w.map_load_in_progress = false;

    // First goto succeeds and stamps World.lock["tfer"].
    assert_eq!(
        w.prepare_goto("Master", 10_000).as_deref(),
        Some("%xt%zm%cmd%12%goto%Master%")
    );
    assert_eq!(w.locks.get("tfer").unwrap().ts, 10_000);

    // Repeated butler gotos at +500 ms and +2999 ms are dropped by the 3000 ms tfer lock.
    assert!(w.prepare_goto("Master", 10_500).is_none());
    assert!(w.prepare_goto("Master", 12_999).is_none());

    // Allowed again once 3000 ms has elapsed.
    assert_eq!(
        w.prepare_goto("Master", 13_000).as_deref(),
        Some("%xt%zm%cmd%12%goto%Master%")
    );

    // Outgoing `house` packet also stamps tfer and blocks goto for 3000 ms.
    w.on_outgoing("%xt%zm%house%1%Master%", 20_000);
    assert_eq!(w.locks.get("tfer").unwrap().ts, 20_000);
    assert!(w.prepare_goto("Master", 22_000).is_none());
    assert!(w.prepare_goto("Master", 23_000).is_some());
}

#[test]
fn gcd_scales_with_haste_like_the_games_client() {
    let mut w = WorldState::new();
    w.connected = true;
    w.mon_tree
        .insert(1, json!({ "intHP": 5000, "intState": 2 }));
    w.target_mon_map_id = Some(1);
    w.active_skills = vec![
        json!({ "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "ts": 0, "isOK": true }),
        json!({ "ref": "a1", "tgt": "h", "cd": 4000, "ts": 0, "isOK": true }),
        json!({ "ref": "a2", "tgt": "h", "cd": 4000, "ts": 0, "isOK": true }),
    ];
    let mut now = 100_000;
    // `$tha` -> `round((1 - clamp($tha, -1, 0.5)) * 1500)`.
    for (tha, gcd) in [
        (0.0, 1500),
        (0.2, 1200),
        (0.125, 1313),
        (0.3332, 1000),
        (0.374, 939),
        (0.375, 938),
        (0.42, 870),
        (0.5, 750),
        (1.113, 750),
        (-0.25, 1875),
        (-1.5, 3000),
    ] {
        let stu = wire::parse(
            &json!({ "t": "xt", "b": { "r": 1, "o": { "cmd": "stu", "sta": { "$tha": tha } } } })
                .to_string(),
        );
        w.on_packet(&stu, now);
        assert!(w.use_skill(1, now).is_some(), "$tha {tha}");
        assert!(!w.can_use_skill(2, now + gcd - 1), "$tha {tha}");
        assert!(w.can_use_skill(2, now + gcd), "$tha {tha}");
        now += 20_000;
    }

    // Haste that changes during the cooldown applies to the cooldown already running.
    w.base_haste = 0.5;
    assert!(w.use_skill(1, now).is_some());
    w.base_haste = 0.0;
    assert!(!w.can_use_skill(2, now + 1499));
    assert!(w.can_use_skill(2, now + 1500));
    w.base_haste = 0.5;
    assert!(w.can_use_skill(2, now + 750));

    // "Please slow down" holds skills for a full 1500 ms even at the haste cap, and a wall
    // clock set back doesn't stretch that hold.
    now += 20_000;
    w.base_haste = 0.5;
    assert!(w.use_skill(1, now).is_some());
    let warn = wire::parse("%xt%warning%-1%Please slow down. Last action was too soon!%");
    w.on_packet(&warn, now + 100);
    assert!(!w.can_use_skill(2, now + 1599));
    assert!(w.can_use_skill(2, now + 1600));
    assert!(w.can_use_skill(2, now - 1000));

    // A warning after the clock went back holds from its own time, and leaves no hold behind
    // for when the clock catches up with the first warning.
    w.on_packet(&warn, now - 10_000);
    assert!(!w.can_use_skill(2, now - 8501));
    assert!(!w.can_use_skill(0, now - 9001));
    assert!(w.can_use_skill(2, now - 8500));
    assert!(w.can_use_skill(0, now - 9000));
    w.gcd_ts = 0;
    assert!(w.can_use_skill(2, now + 200));

    // Negative haste makes the hold longer: 3000 ms at -100%.
    w.base_haste = -1.0;
    w.on_packet(&warn, now + 20_000);
    assert!(!w.can_use_skill(2, now + 22_999));
    assert!(w.can_use_skill(2, now + 23_000));
}

#[test]
fn no_skill_is_cast_while_the_connection_is_down() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 42;
    w.username = "Support".into();
    w.uo_tree.insert(
        "support".into(),
        json!({ "entID": 42, "strUsername": "Support", "intHP": 3000, "intMP": 100, "intState": 1 }),
    );
    w.active_skills = vec![
        Value::Null,
        json!({ "ref": "a1", "tgt": "s", "cd": 2000, "mp": 0, "ts": 0, "isOK": true }),
    ];
    let mut resume = crate::resume::Resume::default();
    resume.control("~h0123456789abcdef,60000", 10_000);
    resume.dropped(10_000).unwrap();
    w.link.sync(&resume, 10_000);
    assert!(w.use_skill(1, 10_000).is_none());

    resume.dial(10_000).unwrap();
    resume.connected();
    resume.control("~R0", 10_100);
    w.link.sync(&resume, 10_100);
    assert!(w.use_skill(1, 10_100).is_some());
}

#[test]
fn a_potion_waits_for_an_answer_the_connection_held_up() {
    let mut w = WorldState::new();
    w.lock_potion(10_000);
    assert!(w.is_potion_locked(15_000));
    assert!(!w.is_potion_locked(15_001));

    let mut resume = crate::resume::Resume::default();
    resume.control("~h0123456789abcdef,60000", 10_000);
    resume.dropped(11_000).unwrap();
    w.link.sync(&resume, 11_000);
    assert!(w.is_potion_locked(40_000));
    resume.dial(40_000).unwrap();
    resume.connected();
    resume.control("~R0", 40_000);
    w.link.sync(&resume, 40_000);
    assert!(w.is_potion_locked(43_000));
    assert!(!w.is_potion_locked(43_001));
}

#[test]
fn can_use_skill_requires_target_mana_and_haste_scaled_gcd() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 42;
    w.username = "Support".into();
    w.base_haste = 0.50;
    w.uo_tree.insert(
        "support".into(),
        json!({ "entID": 42, "strUsername": "Support", "intHP": 3000, "intMP": 100, "intState": 1, "strFrame": "r2" }),
    );
    w.str_frame = "r2".into();
    w.active_skills = vec![
        json!({ "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "mp": 0, "ts": 0, "isOK": true }),
        json!({ "ref": "a1", "tgt": "f", "cd": 4000, "mp": 30, "ts": 0, "isOK": true }),
        json!({ "ref": "a2", "tgt": "s", "cd": 6000, "mp": 20, "ts": 0, "isOK": true }),
    ];

    // Without a live target: `can_use_skill` returns false even for friendly/self skills
    // (matching `Combat.as`), while `use_skill` still permits direct self/friendly casts.
    assert!(!w.can_use_skill(1, 10_000));
    assert!(!w.can_use_skill(2, 10_000));
    assert!(w.use_skill(1, 10_000).is_some());

    // With a live target: at 50% haste the GCD is 750 ms.
    w.mon_tree
        .insert(1, json!({ "intHP": 5000, "intState": 2 }));
    w.target_mon_map_id = Some(1);
    assert!(!w.can_use_skill(2, 10_749));
    assert!(w.can_use_skill(2, 10_750));

    // Out of mana blocks both `can_use_skill` and `use_skill`.
    w.uo_tree
        .get_mut("support")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("intMP".into(), json!(15));
    assert!(!w.can_use_skill(2, 11_500));
    assert!(w.use_skill(2, 11_500).is_none());

    // `$cmc: 0.5` halves mana cost (20 -> 10), making 15 MP enough again.
    let stu = wire::parse(
        &json!({ "t": "xt", "b": { "r": 1, "o": { "cmd": "stu", "sta": { "$cmc": 0.5 } } } })
            .to_string(),
    );
    w.on_packet(&stu, 11_500);
    assert!(w.can_use_skill(2, 11_500));
    assert!(w.use_skill(2, 11_500).is_some());

    // Backward wall-clock jump must not stick GCD or per-skill cooldowns.
    assert!(w.can_use_skill(2, 9_000));

    // Disconnect resets mana_cost_multiplier to 1.0.
    w.on_disconnected("closed");
    assert_eq!(w.mana_cost_multiplier, 1.0);
}

#[test]
fn balance_load_prefs_and_equip_item_sync_state() {
    let mut w = WorldState::new();
    w.uid = 17903;
    w.username = "Questwalker".into();
    w.items.push(json!({
        "ItemID": 20664,
        "sES": "he",
        "sName": "Hood",
        "sFile": "items/helms/BOHood.swf",
        "sLink": "BOHood",
        "sType": "Helm",
        "sMeta": "Damage:1.15",
        "bEquip": 0,
    }));
    w.avatars.insert(
        99999,
        json!({ "entID": 99999, "strUsername": "Ally", "eqp": {} }),
    );

    // 1. balance
    let bal = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"balance","intGold":40351,"intExp":13355,"intCoins":200,"iUpgDays":-1}}}"#,
    );
    w.on_packet(&bal, 1000);
    assert_eq!(w.my_obj_data.get("intGold"), Some(&json!(40351)));
    assert_eq!(w.my_obj_data.get("intExp"), Some(&json!(13355)));
    assert_eq!(w.my_obj_data.get("intCoins"), Some(&json!(200)));
    assert_eq!(w.my_obj_data.get("iUpgDays"), Some(&json!(-1)));

    // 2. loadPrefs with result.prefs and fallback data
    let prefs = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadPrefs","success":true,"result":{"costumes":{},"loadouts":{},"prefs":{"bCloak":false,"bHelm":true}}}}}"#,
    );
    w.on_packet(&prefs, 1100);
    assert_eq!(w.uo_pref.get("bCloak"), Some(&json!(false)));
    assert_eq!(w.uo_pref.get("bHelm"), Some(&json!(true)));
    let legacy_prefs =
        wire::parse(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadPrefs","data":{"bPet":false}}}}"#);
    w.on_packet(&legacy_prefs, 1200);
    assert_eq!(w.uo_pref.get("bPet"), Some(&json!(false)));

    // 3. equipItem / unequipItem for self and another player
    let equip_self = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"equipItem","uid":17903,"strES":"he","ItemID":20664,"sFile":"items/helms/BOHood.swf","sLink":"BOHood","sType":"Helm"}}}"#,
    );
    w.on_packet(&equip_self, 1300);
    assert_eq!(
        path::resolve_path(&w, "world.myAvatar.objData.eqp.he.ItemID"),
        Some(json!(20664))
    );
    assert_eq!(
        path::resolve_path(&w, "world.myAvatar.objData.eqp.he.sMeta"),
        Some(json!("Damage:1.15"))
    );

    let equip_ally = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"equipItem","uid":99999,"strES":"Weapon","ItemID":555,"sFile":"items/swords/Blade.swf","sLink":"Blade","sType":"Sword"}}}"#,
    );
    w.on_packet(&equip_ally, 1400);
    assert_eq!(
        path::resolve_path(&w, "world.avatars.99999.eqp.Weapon.ItemID"),
        Some(json!(555))
    );

    let unequip_self = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"unequipItem","uid":17903,"strES":"he","ItemID":20664}}}"#,
    );
    w.on_packet(&unequip_self, 1500);
    assert_eq!(
        path::resolve_path(&w, "world.myAvatar.objData.eqp.he"),
        None
    );

    let unequip_ally = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"unequipItem","uid":99999,"strES":"Weapon","ItemID":555}}}"#,
    );
    w.on_packet(&unequip_ally, 1600);
    assert_eq!(
        path::resolve_path(&w, "world.avatars.99999.eqp.Weapon"),
        None
    );
}

#[test]
fn quest_status_recomputes_after_deductions_bank_moves_and_house_turnins() {
    let mut w = WorldState::new();
    w.accepted_quests.insert(700);
    w.quest_tree.insert(
        "700".into(),
        json!({
            "QuestID": 700,
            "status": "p",
            "turnin": [{ "ItemID": 100, "iQty": 5 }],
        }),
    );
    w.items.push(json!({
        "ItemID": 100,
        "CharItemID": 9001,
        "sType": "Resource",
        "iQty": 5,
        "iStk": 50,
    }));
    w.refresh_quest_statuses();
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("c"))
    );

    // 1. bankFromInv moves required item out -> status drops to "p" and rev_quests bumps.
    let rev_before = w.rev_quests;
    let bank_from = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankFromInv","bSuccess":1,"ItemID":100}}}"#,
    );
    w.on_packet(&bank_from, 1000);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("p"))
    );
    assert!(w.rev_quests > rev_before);

    // 2. bankToInv brings required item back -> status returns to "c".
    let bank_to =
        wire::parse(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankToInv","bSuccess":1,"ItemID":100}}}"#);
    w.on_packet(&bank_to, 1100);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("c"))
    );

    // 3. bankSwapInv swaps required item to bank -> "p", and swapping it back -> "c".
    w.bank_items.push(json!({
        "ItemID": 200,
        "CharItemID": 9002,
        "sType": "Sword",
        "iQty": 1,
        "iStk": 1,
    }));
    let swap_out = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankSwapInv","bSuccess":1,"invItemID":100,"bankItemID":200}}}"#,
    );
    w.on_packet(&swap_out, 1200);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("p"))
    );
    let swap_back = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankSwapInv","bSuccess":1,"invItemID":200,"bankItemID":100}}}"#,
    );
    w.on_packet(&swap_back, 1300);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("c"))
    );

    // 4. sellItem reduces qty below required -> "p".
    let sell = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"sellItem","CharItemID":9001,"iQtyNow":4,"intAmount":10,"bCoins":0}}}"#,
    );
    w.on_packet(&sell, 1400);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("p"))
    );

    // Restore qty to 5, then removeItem -> "p".
    w.items[0]
        .as_object_mut()
        .unwrap()
        .insert("iQty".into(), json!(5));
    w.refresh_quest_statuses();
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("c"))
    );
    let remove =
        wire::parse(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"removeItem","ItemID":100,"iQtyNow":2}}}"#);
    w.on_packet(&remove, 1500);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("p"))
    );

    // 5. A merge purchase's `turnIn` deducts the required material -> "p".
    w.items[0]
        .as_object_mut()
        .unwrap()
        .insert("iQty".into(), json!(5));
    w.refresh_quest_statuses();
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("c"))
    );
    w.shop_info = Some(json!({
        "items": [{
            "ShopItemID": 55,
            "ItemID": 300,
            "sType": "Sword",
            "iQty": 1,
            "iStk": 1,
            "turnin": [{ "ItemID": 100, "iQty": 3 }],
        }]
    }));
    let buy = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"buyItem","bitSuccess":1,"CharItemID":9003,"iQty":1,"ItemID":300,"bBank":0}}}"#,
    );
    w.on_packet(
        &wire::parse(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"turnIn","sItems":"100:3"}}}"#),
        1600,
    );
    w.on_packet(&buy, 1600);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("p"))
    );

    // 6. loadHouseInventory and maximum_quest_turn_ins keep house_items in sync.
    w.accepted_quests.insert(701);
    w.quest_tree.insert(
        "701".into(),
        json!({
            "QuestID": 701,
            "status": "p",
            "turnin": [{ "ItemID": 400, "iQty": 2 }],
        }),
    );
    let load_house = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadHouseInventory","hitems":[{"ItemID":400,"sType":"Wall Item","bHouse":1,"iQty":6,"iStk":10}]}}}"#,
    );
    w.on_packet(&load_house, 1700);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.701.status"),
        Some(json!("c"))
    );
    assert_eq!(w.maximum_quest_turn_ins(701), 3);

    // 7. loadInventoryBig replacing items recomputes active quest status.
    let load_inv = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadInventoryBig","items":[{"ItemID":100,"sType":"Resource","iQty":5,"iStk":50}],"hitems":[]}}}"#,
    );
    w.on_packet(&load_inv, 1800);
    assert_eq!(
        path::resolve_path(&w, "world.questTree.700.status"),
        Some(json!("c"))
    );
    assert_eq!(
        path::resolve_path(&w, "world.questTree.701.status"),
        Some(json!("p"))
    );
}

fn json_packet(o: Value) -> Packet {
    wire::parse(&json!({ "t": "xt", "b": { "r": -1, "o": o } }).to_string())
}

#[test]
fn turn_in_bumps_only_the_bags_it_deducts_from() {
    let mut w = WorldState::new();
    w.temp_items
        .push(json!({ "ItemID": 500, "sName": "Temp Essence", "bTemp": 1, "iQty": 5 }));
    w.items
        .push(json!({ "ItemID": 501, "sName": "Bag Token", "sType": "Resource", "iQty": 4 }));

    let (items, temp) = (w.rev_items, w.rev_temp);
    w.apply_turnin_deductions("500:2");
    assert_eq!(w.temp_items[0]["iQty"], 3);
    assert!(w.rev_temp > temp);
    assert_eq!(w.rev_items, items);

    let temp = w.rev_temp;
    w.apply_turnin_deductions("500:3");
    assert!(w.temp_items.is_empty());
    assert!(w.rev_temp > temp);

    let temp = w.rev_temp;
    w.apply_turnin_deductions("501:2");
    assert_eq!(w.items[0]["iQty"], 2);
    assert_eq!(w.rev_temp, temp);
    assert!(w.rev_items > items);
}

#[test]
fn a_turn_in_reply_refreshes_only_what_it_changed() {
    let mut w = WorldState::new();
    w.temp_items
        .push(json!({ "ItemID": 500, "sName": "Temp Essence", "bTemp": 1, "iQty": 5 }));
    w.items
        .push(json!({ "ItemID": 501, "sName": "Bag Token", "sType": "Resource", "iQty": 4 }));
    w.accepted_quests.insert(7);
    w.quest_tree.insert(
        "7".into(),
        json!({ "QuestID": 7, "status": "c", "turnin": [{ "ItemID": 500, "iQty": 3 }] }),
    );
    let revs = |w: &WorldState| (w.rev_items, w.rev_temp, w.rev_quests);
    let turn_in = |items: &str| json_packet(json!({ "cmd": "turnIn", "sItems": items }));

    // Still enough left for another turn-in: only the temp items changed.
    let (items, temp, quests) = revs(&w);
    w.on_packet(&turn_in("500:2"), 1_000);
    assert_eq!(w.temp_items[0]["iQty"], 3);
    assert_eq!(revs(&w), (items, temp + 1, quests));

    // Too few left: the quest goes back to in progress.
    w.on_packet(&turn_in("500:1"), 2_000);
    assert_eq!(w.quest_tree["7"]["status"], "p");
    assert_eq!(revs(&w), (items, temp + 2, quests + 1));

    w.on_packet(&turn_in("501:1"), 3_000);
    assert_eq!(revs(&w), (items + 1, temp + 2, quests + 1));

    // Nothing you own was taken.
    w.on_packet(&turn_in("999:1"), 4_000);
    assert_eq!(revs(&w), (items + 1, temp + 2, quests + 1));
}

/// As the client's `Avatar.removeItemByID`: from your bags, or from the house's when they don't
/// have it.
#[test]
fn a_turn_in_takes_house_items_too() {
    let mut w = WorldState::new();
    let cottage =
        json!({ "ItemID": 700, "sName": "Cottage", "sType": "House", "bHouse": 1, "iQty": 1 });
    let chairs = json!({ "ItemID": 701, "sName": "Spooky Chair", "sType": "Floor Item", "bHouse": 1, "iQty": 5 });
    w.house_items.extend([cottage, chairs]);
    w.items
        .push(json!({ "ItemID": 501, "sName": "Bag Token", "sType": "Resource", "iQty": 4 }));
    w.accepted_quests.insert(7);
    w.quest_tree.insert(
        "7".into(),
        json!({ "QuestID": 7, "status": "c", "turnin": [{ "ItemID": 700, "iQty": 1 }] }),
    );
    let revs = |w: &WorldState| (w.rev_items, w.rev_house);
    let (items, house) = revs(&w);

    w.on_packet(
        &json_packet(json!({ "cmd": "turnIn", "sItems": "700:1,701:2" })),
        1_000,
    );
    assert_eq!(w.house_items.len(), 1);
    assert_eq!(w.house_items[0]["ItemID"], 701);
    assert_eq!(w.house_items[0]["iQty"], 3);
    assert_eq!(w.quest_tree["7"]["status"], "p");
    assert_eq!(revs(&w), (items, house + 1));

    // One your bags have is taken from there only.
    w.house_items
        .push(json!({ "ItemID": 501, "sName": "Bag Token", "iQty": 4 }));
    w.on_packet(
        &json_packet(json!({ "cmd": "turnIn", "sItems": "501:1" })),
        2_000,
    );
    assert_eq!(w.items[0]["iQty"], 3);
    assert_eq!(w.house_items[1]["iQty"], 4);
    assert_eq!(revs(&w), (items + 1, house + 1));
}

/// As the client's `Avatar.removeItem`.
#[test]
fn sold_and_removed_house_items_leave_the_house() {
    let chair = |qty: i64| json!({ "ItemID": 701, "CharItemID": 9701, "sName": "Spooky Chair", "sType": "Floor Item", "bHouse": 1, "iQty": qty });
    let token = json!({ "ItemID": 501, "CharItemID": 9501, "sName": "Bag Token", "iQty": 4 });
    for cmd in ["sellItem", "removeItem"] {
        let mut w = WorldState::new();
        w.house_items.push(chair(5));
        w.items.push(token.clone());
        let (items, house) = (w.rev_items, w.rev_house);
        let left = |item: i64, qty: i64, now: i64| {
            json_packet(
                json!({ "cmd": cmd, "ItemID": item, "CharItemID": item + 9_000, "iQty": qty, "iQtyNow": now }),
            )
        };

        w.on_packet(&left(701, 2, 3), 1_000);
        assert_eq!(w.house_items, [chair(3)], "{cmd}");
        w.on_packet(&left(701, 3, 0), 2_000);
        assert!(w.house_items.is_empty(), "{cmd}");
        assert_eq!(w.items.first(), Some(&token), "{cmd}");
        assert_eq!((w.rev_items, w.rev_house), (items, house + 2), "{cmd}");

        // Your bags' items still leave your bags.
        w.on_packet(&left(501, 1, 3), 3_000);
        assert_eq!(w.items[0]["iQty"], 3, "{cmd}");
        w.on_packet(&left(501, 3, 0), 4_000);
        assert!(w.items.is_empty(), "{cmd}");
        assert_eq!((w.rev_items, w.rev_house), (items + 2, house + 2), "{cmd}");
    }
}

#[test]
fn sales_and_enhancements_change_the_right_balance() {
    let mut w = WorldState::new();
    w.my_obj_data.insert("intGold".into(), json!(1_000));
    w.my_obj_data.insert("intCoins".into(), json!(50));
    let mut balance_after = |o: Value| {
        w.on_packet(&json_packet(o), 1_000);
        let of = |key: &str| w.my_obj_data[key].as_i64().unwrap();
        (of("intGold"), of("intCoins"))
    };
    let sell = |amount: i64, coins: i64| json!({ "cmd": "sellItem", "CharItemID": 1, "intAmount": amount, "bCoins": coins });
    let enhance = |ok: i64, cost: i64, coins: i64| json!({ "cmd": "enhanceItemShop", "bSuccess": ok, "ItemID": 1, "iCost": cost, "bCoins": coins });

    assert_eq!(balance_after(sell(200, 0)), (1_200, 50));
    assert_eq!(balance_after(sell(5, 1)), (1_200, 55));
    assert_eq!(balance_after(enhance(1, 300, 0)), (900, 55));
    assert_eq!(balance_after(enhance(1, 15, 1)), (900, 40));
    assert_eq!(balance_after(enhance(0, 300, 0)), (900, 40), "refused");
    for cmd in ["enhanceItemShop", "enhanceItemLocal"] {
        let refused = json!({ "cmd": cmd, "bitSuccess": 0, "ItemID": 1, "iCost": 300 });
        assert_eq!(balance_after(refused), (900, 40), "{cmd}");
    }
    assert_eq!(
        balance_after(enhance(1, 5_000, 0)),
        (0, 40),
        "never below 0"
    );
}

#[test]
fn a_refused_bank_move_changes_nothing() {
    for refusal in ["bSuccess", "bitSuccess"] {
        let mut w = WorldState::new();
        w.items
            .push(json!({ "ItemID": 1, "sName": "Bag Token", "iQty": 1 }));
        w.bank_items
            .push(json!({ "ItemID": 2, "sName": "Bank Token", "iQty": 1 }));
        w.bank_count = 1;
        let state = |w: &WorldState| {
            let revs = (w.rev_items, w.rev_house, w.rev_bank);
            (w.items.clone(), w.bank_items.clone(), w.bank_count, revs)
        };
        let before = state(&w);
        for mut packet in [
            json!({ "cmd": "bankFromInv", "ItemID": 1 }),
            json!({ "cmd": "bankToInv", "ItemID": 2 }),
            json!({ "cmd": "bankSwapInv", "invItemID": 1, "bankItemID": 2 }),
        ] {
            packet[refusal] = json!(0);
            w.on_packet(&json_packet(packet), 1_000);
            assert_eq!(state(&w), before, "{refusal}");
        }
        // A reply that says neither went through.
        w.on_packet(
            &json_packet(json!({ "cmd": "bankFromInv", "ItemID": 1 })),
            2_000,
        );
        assert_eq!(w.bank_items.len(), 2, "{refusal}");
    }
}

#[test]
fn a_drop_is_pending_until_it_is_taken() {
    let mut w = WorldState::new();
    w.on_packet(
        &json_packet(json!({ "cmd": "dropItem", "items": {
            "600": { "ItemID": 600, "sName": "Rusty Coin", "sType": "Item", "iQty": 1, "iStk": 99 },
            "601": { "ItemID": 601, "sName": "Old Map", "sType": "Item", "iQty": 1, "iStk": 1 },
        } })),
        1_000,
    );
    let take = |ok: i64, now: i64| {
        json_packet(
            json!({ "cmd": "getDrop", "bSuccess": ok, "ItemID": 600, "iQty": 1, "iQtyNow": now }),
        )
    };

    // A refused pickup leaves it on offer.
    w.on_packet(&take(0, 0), 2_000);
    assert!(w.pending_drops.contains_key(&600));
    assert!(w.items.is_empty());

    w.on_packet(&take(1, 1), 3_000);
    assert_eq!(w.pending_drops.keys().copied().collect::<Vec<_>>(), [601]);
    assert_eq!(w.items[0]["sName"], "Rusty Coin");

    // A second one taken after it still adds to the stack.
    w.on_packet(&take(1, 2), 4_000);
    assert_eq!(w.items.len(), 1);
    assert_eq!(w.items[0]["iQty"], 2);
    assert_eq!(w.items[0]["sName"], "Rusty Coin");
}

/// The reply doesn't say it is a house item, so a further one must find the stack.
#[test]
fn a_further_reply_for_a_house_drop_adds_to_the_house_stack() {
    let mut w = WorldState::new();
    w.on_packet(
        &json_packet(json!({ "cmd": "dropItem", "items": {
            "610": { "ItemID": 610, "sName": "Spooky Chair", "sType": "Floor Item", "bHouse": 1, "iQty": 1, "iStk": 10 },
        } })),
        1_000,
    );
    for now in [1, 2] {
        w.on_packet(
            &json_packet(json!({ "cmd": "getDrop", "bSuccess": 1, "ItemID": 610, "iQty": 1, "iQtyNow": now })),
            2_000,
        );
        assert!(w.items.is_empty());
        assert_eq!(w.house_items.len(), 1);
        assert_eq!(w.house_items[0]["iQty"], now);
    }
}

/// Packet shapes and order as in `merge_buy.tape.jsonl.gz`: the server's `turnIn` takes the
/// materials, and the `buyItem` reply has no price.
#[test]
fn purchases_take_materials_once_and_charge_the_shop_price() {
    let mut w = WorldState::new();
    w.my_obj_data.insert("intGold".into(), json!(5_000));
    w.my_obj_data.insert("intCoins".into(), json!(300));
    w.items
        .push(json!({ "ItemID": 100, "sName": "Souvenir", "sType": "Item", "iQty": 3 }));
    w.on_packet(
        &json_packet(
            json!({ "cmd": "loadShop", "shopinfo": { "ShopID": 9, "items": [
            { "ItemID": 200, "ShopItemID": 1, "iCost": 1000, "bCoins": false, "sType": "Sword",
              "iQty": 1, "iStk": 1, "turnin": [{ "ItemID": 100, "iQty": 1 }] },
            { "ItemID": 201, "ShopItemID": 2, "iCost": 50, "bCoins": 0, "sType": "Item",
              "iQty": 1, "iStk": 100 },
            { "ItemID": 201, "ShopItemID": 3, "iCost": 20, "bCoins": true, "sType": "Item",
              "iQty": 1, "iStk": 100 },
        ] } }),
        ),
        1_000,
    );
    let bought = |id: i64, qty: i64| {
        json_packet(
            json!({ "cmd": "buyItem", "bitSuccess": 1, "CharItemID": id + 9_000,
            "iQty": qty, "ItemID": id, "bBank": 0 }),
        )
    };
    let qty = |w: &WorldState, id: i64| {
        inv_cat::owned(&w.items, id).map_or(0, |it| val_i64(it.get("iQty")))
    };

    // Merge: one material of three, and the entry's gold.
    w.on_outgoing("%xt%zm%buyItem%7%200%9%1%1%", 2_000);
    w.on_packet(
        &json_packet(json!({ "cmd": "turnIn", "sItems": "100:1" })),
        2_100,
    );
    w.on_packet(&bought(200, 1), 2_100);
    assert_eq!((qty(&w, 100), qty(&w, 200)), (2, 1));
    assert_eq!(w.my_obj_data["intGold"], 4_000);

    // The same item sold for ACs under another ShopItemID: the entry that was asked for.
    w.on_outgoing("%xt%zm%buyItem%7%201%9%3%4%", 4_000);
    w.on_packet(&bought(201, 4), 4_100);
    assert_eq!(qty(&w, 201), 4);
    assert_eq!(w.my_obj_data["intCoins"], 220);
    assert_eq!(w.my_obj_data["intGold"], 4_000);

    // A refused purchase takes nothing.
    w.on_outgoing("%xt%zm%buyItem%7%201%9%2%1%", 6_000);
    w.on_packet(
        &json_packet(json!({ "cmd": "buyItem", "bitSuccess": 0, "strMessage": "No" })),
        6_100,
    );
    assert_eq!(w.my_obj_data["intGold"], 4_000);
    assert_eq!(qty(&w, 201), 4);

    // Nor does it leave its entry for a reply nothing was sent for: that takes the shop's
    // first entry of the item (50 gold), not the refused one (20 ACs).
    w.on_outgoing("%xt%zm%buyItem%7%201%9%3%1%", 8_000);
    w.on_packet(
        &json_packet(json!({ "cmd": "buyItem", "bitSuccess": 0, "strMessage": "No" })),
        8_100,
    );
    w.on_packet(&bought(201, 1), 9_000);
    assert_eq!(w.my_obj_data["intGold"], 3_950);
    assert_eq!(w.my_obj_data["intCoins"], 220);

    // Another shop's entry of the same item: the item comes, at a price this shop can't tell.
    for (i, packet) in ["%xt%zm%buyItem%7%201%10%99%1%", "%xt%zm%buyItem%7%201%10%"]
        .into_iter()
        .enumerate()
    {
        w.on_outgoing(packet, 10_000);
        w.on_packet(&bought(201, 1), 10_100);
        assert_eq!(qty(&w, 201), 6 + i as i64, "{packet}");
        assert_eq!(w.my_obj_data["intGold"], 3_950, "{packet}");
        assert_eq!(w.my_obj_data["intCoins"], 220, "{packet}");
    }
}

#[test]
fn partial_stu_keeps_the_other_stats_and_a_new_map_keeps_them_all() {
    let mut w = WorldState::new();
    w.username = "Questwalker".into();
    w.uid = 42;
    let sta = |w: &WorldState| w.uo_tree["questwalker"]["sta"].clone();
    let stu = |sta: Value| json_packet(json!({ "cmd": "stu", "sta": sta }));

    w.on_packet(
        &stu(json!({ "$tha": 0.2, "$cmc": 0.5, "$tcr": 0.1 })),
        1_000,
    );
    w.on_packet(&stu(json!({ "$tcr": 0.4 })), 2_000);
    let merged = json!({ "$tha": 0.2, "$cmc": 0.5, "$tcr": 0.4 });
    assert_eq!(sta(&w), merged);

    w.on_packet(
        &json_packet(
            json!({ "cmd": "moveToArea", "areaId": 7, "strMapName": "yulgar",
            "uoBranch": [
                { "entID": 42, "strUsername": "Questwalker", "intHP": 900, "intState": 1 },
                { "entID": 43, "strUsername": "Duskwarden", "intHP": 800, "intState": 1 },
            ] }),
        ),
        3_000,
    );
    assert_eq!(sta(&w), merged);
    assert_eq!(w.uo_tree["questwalker"]["intHP"], 900);
    assert!(w.uo_tree["duskwarden"].get("sta").is_none());

    // Another login starts afresh, also without a disconnect in between.
    w.on_packet(
        &wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"),
        4_000,
    );
    w.on_packet(
        &json_packet(
            json!({ "cmd": "moveToArea", "areaId": 8, "strMapName": "battleon",
            "uoBranch": [{ "entID": 42, "strUsername": "Questwalker", "intHP": 900 }] }),
        ),
        5_000,
    );
    assert!(w.uo_tree["questwalker"].get("sta").is_none());
}

#[test]
fn boost_packets_start_and_end_the_boost_counters() {
    let mut w = WorldState::new();
    for (cmd, counter) in [
        ("xpboost", "iBoostXP"),
        ("gboost", "iBoostG"),
        ("repboost", "iBoostRep"),
        ("cpboost", "iBoostCP"),
    ] {
        w.my_obj_data.insert(counter.into(), json!(0));
        let on = json!({ "cmd": cmd, "op": "+", "iSecsLeft": 967, "bShowShop": false });
        w.on_packet(&json_packet(on), 1_000);
        assert_eq!(w.my_obj_data[counter], 967, "{cmd}");
        w.on_packet(&json_packet(json!({ "cmd": cmd, "op": "-" })), 2_000);
        assert!(!w.my_obj_data.contains_key(counter), "{cmd}");
    }
}

/// Questwalker (uid 42) on a map, in `Enter`.
fn in_game() -> WorldState {
    let mut w = WorldState::new();
    w.username = "Questwalker".into();
    w.uid = 42;
    w.connected = true;
    w.on_packet(&join(json!([me_leaf()])), 1_000);
    w
}

fn me_leaf() -> Value {
    json!({ "entID": 42, "strUsername": "Questwalker", "strFrame": "Enter",
        "strPad": "Spawn", "intHP": 900, "intMP": 100, "intState": 1 })
}

fn join(users: Value) -> Packet {
    json_packet(json!({
        "cmd": "moveToArea", "areaId": 7, "strMapName": "battleon", "uoBranch": users,
        "mondef": [{ "MonID": 1, "strMonName": "Slime", "intHPMax": 500 }],
        "monmap": [{ "MonID": 1, "MonMapID": 1, "strFrame": "r2" }],
        "monBranch": [{ "MonMapID": 1, "intHP": 500, "intState": 1,
            "au": [["Rage", "ied1", 8, 2, 0, 10]] }],
    }))
}

fn cell(w: &WorldState) -> (&str, &str) {
    (&w.str_frame, &w.str_pad)
}

#[test]
fn a_revive_goes_to_the_spawn_point_and_a_new_map_resets_it() {
    let mut w = in_game();
    let revive = wire::parse("%xt%resTimed%-1%");
    w.on_outgoing("%xt%zm%moveToCell%7%r2%Left%", 2_000);
    // The usual case: nothing set a spawn point.
    let events = w.on_packet(&revive, 3_000);
    assert_eq!(cell(&w), ("Enter", "Spawn"));
    assert_eq!(
        events,
        [WorldEvent::CellChanged {
            cell: "Enter".into()
        }]
    );
    assert!(w.on_packet(&revive, 3_000).is_empty(), "already there");

    w.spawn_point = ("r2".into(), "Left".into());
    w.on_packet(&revive, 4_000);
    assert_eq!(cell(&w), ("r2", "Left"));
    assert_eq!(w.uo_tree["questwalker"]["strFrame"], "r2");
    // A cell the server names comes first.
    w.on_packet(&wire::parse("%xt%resTimed%-1%r5%Down%"), 5_000);
    assert_eq!(cell(&w), ("r5", "Down"));

    w.on_packet(&join(json!([me_leaf()])), 6_000);
    w.on_outgoing("%xt%zm%moveToCell%7%r2%Left%", 6_500);
    w.on_packet(&revive, 7_000);
    assert_eq!(cell(&w), ("Enter", "Spawn"));
}

#[test]
fn moving_to_a_cell_lets_go_of_the_target() {
    let aimed = || {
        let mut w = in_game();
        w.target_mon_map_id = Some(1);
        w.auto_attacking = true;
        w
    };
    let let_go = |w: &WorldState| w.target_mon_map_id.is_none() && !w.auto_attacking;

    // Also to the cell you are in.
    for to in ["r3%Left", "Enter%Spawn"] {
        let mut w = aimed();
        w.on_outgoing(&format!("%xt%zm%moveToCell%7%{to}%"), 2_000);
        assert!(let_go(&w), "{to}");
    }
    for packet in [
        "%xt%gtc%-1%r3%Left%",
        "%xt%dungeonMTC%-1%true%r3,Left%",
        "%xt%resTimed%-1%",
        "%xt%uotls%-1%questwalker%strFrame:r3,strPad:Left%",
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"uotls","unm":"questwalker","o":{"strFrame":"r3"}}}}"#,
    ] {
        let mut w = aimed();
        w.on_packet(&wire::parse(packet), 2_000);
        assert!(let_go(&w), "{packet}");
    }
    // Not for a walk within the cell.
    let mut w = aimed();
    w.on_packet(
        &wire::parse("%xt%uotls%-1%questwalker%strFrame:Enter,tx:100,ty:200%"),
        2_000,
    );
    assert!(!let_go(&w));

    // A targeted player is let go of when they leave the cell, not when they walk in it.
    let ally = json!({ "entID": 43, "strUsername": "Ally", "strFrame": "Enter",
        "intHP": 800, "intState": 1 });
    w.on_packet(&join(json!([me_leaf(), ally])), 3_000);
    w.target_player_uid = Some(43);
    w.on_packet(&wire::parse("%xt%uotls%-1%ally%tx:100,ty:200%"), 3_100);
    assert_eq!(w.target_player_uid, Some(43));
    w.on_packet(
        &wire::parse("%xt%uotls%-1%ally%strFrame:r2,strPad:Left%"),
        3_200,
    );
    assert_eq!(w.target_player_uid, None);
}

#[test]
fn auras_already_on_show_in_the_hud_and_yours_stay_across_maps() {
    let mut w = in_game();
    let hud = |w: &WorldState, name: &str, now| {
        w.player_hud_auras
            .get(name)
            .into_iter()
            .flat_map(BTreeMap::values)
            .map(|a| (a.name.clone(), a.stacks, a.dur, a.end_ms - now, a.persist))
            .collect::<Vec<_>>()
    };
    w.on_packet(
        &json_packet(json!({ "cmd": "aura+", "tInf": "p:42",
            "auras": [{ "nam": "Sage Tonic", "val": 3 }] })),
        1_500,
    );
    // Monsters on the map, and you.
    let mut me = me_leaf();
    me["au"] = json!([
        ["Fate", "ict", 26.5, 1, 1, 900],
        ["Endless", "ice", 0, 3, 0],
        ["bad"]
    ]);
    let ally = json!({ "entID": 43, "strUsername": "Ally", "strFrame": "Enter" });
    w.on_packet(&join(json!([me, ally])), 2_000);
    assert_eq!(
        hud(&w, "questwalker", 2_000),
        [
            ("Endless".into(), 3, 0.0, -2_000, false),
            ("Fate".into(), 1, 900.0, 26_500, true),
        ]
    );
    assert_eq!(w.mon_hud_auras[&1]["rage"].stacks, 2);
    assert!(w.uo_tree["questwalker"].get("au").is_none());
    assert!(w.mon_tree[&1].get("au").is_none());
    // `leaf.auras` keeps yours and gets nothing from `au`.
    assert_eq!(w.aura_value("Self", "Sage Tonic", 2_000), 3.0);
    assert!(!w.has_any_active_aura("Self", "Fate", 2_000));

    // Someone coming into view; it replaces what was known of them.
    for (au, stacks) in [(4, 4), (5, 5)] {
        w.on_packet(
            &json_packet(json!({ "cmd": "auSnap", "unm": "Ally",
                "au": [["Temporal Rift", "i", 6.5, au, 0, 30]] })),
            3_000,
        );
        assert_eq!(
            hud(&w, "ally", 3_000),
            [("Temporal Rift".into(), stacks, 30.0, 6_500, false)]
        );
    }
    w.on_packet(
        &json_packet(json!({ "cmd": "auSnap", "unm": "ally", "au": [] })),
        3_500,
    );
    assert!(hud(&w, "ally", 3_500).is_empty());
    w.on_packet(
        &json_packet(json!({ "cmd": "auSnap", "unm": "Stranger", "au": [] })),
        3_600,
    );
    assert!(!w.player_hud_auras.contains_key("stranger"));

    // Another login doesn't take them over.
    w.on_packet(
        &wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"),
        4_000,
    );
    w.on_packet(&join(json!([me_leaf()])), 5_000);
    assert_eq!(w.aura_value("Self", "Sage Tonic", 5_000), 0.0);
}

#[test]
fn skills_take_the_one_aimed_at_then_the_lowest_hp() {
    let ally = |uid: i64, hp: i64, frame: &str, state: i64| {
        json!({ "entID": uid, "strUsername": format!("Ally{uid}"), "strFrame": frame,
            "intHP": hp, "intState": state })
    };
    let mut w = in_game();
    w.on_packet(
        &join(json!([
            me_leaf(),
            ally(50, 700, "Enter", 1),
            ally(51, 300, "Enter", 2),
            ally(52, 100, "r2", 1),
            ally(53, 0, "Enter", 0),
            ally(54, 500, "Enter", 1),
        ])),
        1_000,
    );
    let mut cast = |target: Option<i64>, skill: Value| {
        w.active_skills = vec![Value::Null, skill];
        w.gcd_ts = 0;
        w.target_player_uid = target;
        let packet = w.use_skill(1, 1_000_000).expect("cast");
        packet
            .split('%')
            .nth(6)
            .unwrap_or_default()
            .replace("a1>p:", "")
    };
    let heal = |max: Value| json!({ "ref": "a1", "tgt": "f", "cd": 0, "tgtMax": max });
    assert_eq!(cast(None, heal(json!(7))), "42,51,54,50");
    assert_eq!(cast(None, heal(json!(3))), "42,51,54");
    assert_eq!(cast(Some(50), heal(json!(3))), "50,51,54");
    // A dead or absent target doesn't count.
    assert_eq!(cast(Some(53), heal(json!(2))), "42,51");
    assert_eq!(cast(Some(52), heal(json!(2))), "42,51");
    // One target without `tgtMax`.
    assert_eq!(cast(None, heal(Value::Null)), "42");
    assert_eq!(
        cast(None, json!({ "ref": "a1", "tgt": "f", "cd": 0 })),
        "42"
    );

    // `toggleAoe` counts while you have its aura.
    let toggled = json!({ "ref": "a1", "tgt": "f", "cd": 0, "tgtMax": 1,
        "toggleAoe": "Radiance", "toggleAoeLimit": 2 });
    assert_eq!(cast(None, toggled.clone()), "42");
    w.player_auras
        .insert("questwalker".into(), vec![json!({ "nam": "Radiance" })]);
    w.active_skills = vec![Value::Null, toggled];
    w.gcd_ts = 0;
    assert!(
        w.use_skill(1, 1_000_000)
            .is_some_and(|p| p.contains("a1>p:42,a1>p:51%"))
    );
}

#[test]
fn stuns_and_mana_block_skills_as_in_the_client() {
    let mut w = in_game();
    w.active_skills = vec![json!({ "ref": "a1", "tgt": "s", "cd": 0, "mp": 15 })];
    for (cat, blocks) in [
        ("stun", true),
        ("stone", true),
        ("paralyze", true),
        ("Disable", true),
        ("dis abled", true),
        ("d", false),
    ] {
        w.player_auras.insert(
            "questwalker".into(),
            vec![json!({ "nam": "X", "cat": cat })],
        );
        assert_eq!(w.skill_usable(0, 5_000), !blocks, "{cat}");
    }
    w.player_auras.clear();
    // 15 * 0.9 = 13.5 costs 14; 15 * 0.95 = 14.25 costs 14.
    for (cmc, mp, enough) in [(0.9, 13, false), (0.9, 14, true), (0.95, 14, true)] {
        w.mana_cost_multiplier = cmc;
        w.uo_tree.get_mut("questwalker").unwrap()["intMP"] = json!(mp);
        assert_eq!(w.skill_usable(0, 5_000), enough, "{cmc} {mp}");
    }
}

#[test]
fn another_potion_waits_for_the_last_ones_cooldown() {
    let mut w = in_game();
    w.active_skills = vec![Value::Null; 6];
    w.active_skills[5] = json!({ "ref": "i1", "tgt": "s", "cd": 10_000, "sArg1": "1749", "ts": 0 });
    assert!(w.use_skill(5, 100_000).is_some());
    let seia = json_packet(json!({ "cmd": "seia", "iRes": 1,
        "o": { "cd": 30_000, "tgt": "h", "range": 301 } }));
    w.on_packet(&seia, 104_000);
    // Ten seconds from the cast, as the potion used, not thirty as the one equipped.
    assert_eq!(w.active_skills[5]["cd"], 30_000);
    assert!(!w.skill_usable(5, 109_999));
    assert!(w.skill_usable(5, 110_000));
    // Equipped off cooldown, it is ready at once.
    w.on_packet(&seia, 120_000);
    assert!(w.skill_usable(5, 120_001));
    // Then its own cooldown counts.
    w.target_mon_map_id = Some(1);
    assert!(w.use_skill(5, 121_000).is_some());
    assert!(!w.skill_usable(5, 150_999));

    // A new class keeps the potion, ready, and not the class's empty slot.
    let class = json!({ "ref": "aa", "nam": "Auto Attack", "tgt": "h", "cd": 2000 });
    let slot = json!({ "ref": "i1", "nam": "Potions", "tgt": "f", "cd": 0 });
    for active in [json!([class, slot]), json!([class])] {
        w.active_skills[5]["ts"] = json!(121_000);
        w.on_packet(
            &json_packet(json!({ "cmd": "sAct", "actions": { "active": active } })),
            122_000,
        );
        assert_eq!(w.active_skills[5]["tgt"], "h");
        assert_eq!(w.active_skills[5]["sArg1"], "1749");
        assert!(w.skill_usable(5, 123_000));
    }

    // Nor does another login start with it, or with a party.
    w.party_id = 9;
    w.on_packet(
        &wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"),
        130_000,
    );
    assert!(w.active_skills.is_empty());
    assert_eq!(w.party_id, -1);
}

#[test]
fn an_equipped_potion_waits_for_the_server() {
    let equipped = || {
        let mut w = in_game();
        w.active_skills = vec![Value::Null; 6];
        w.active_skills[0] = json!({ "ref": "aa", "tgt": "s", "cd": 0 });
        w.active_skills[5] = json!({ "ref": "i1", "tgt": "s", "cd": 2_000, "ts": 0 });
        w.lock_potion(100_000);
        assert!(!w.skill_usable(5, 100_000));
        assert!(w.use_skill(5, 100_500).is_none());
        assert!(w.skill_usable(0, 100_500), "only the potion waits");
        w
    };
    // Without a reply it waits five seconds.
    let mut w = equipped();
    assert!(!w.skill_usable(5, 105_000));
    assert!(w.skill_usable(5, 105_001));
    assert!(w.potion_locked());
    assert!(w.use_skill(5, 105_001).is_some());
    assert!(!w.potion_locked());
    // The reply ends the wait, a refusal too, and so does a new class.
    for reply in [
        json!({ "cmd": "seia", "iRes": 1, "o": { "cd": 20_000, "tgt": "s" } }),
        json!({ "cmd": "seia", "iRes": 0 }),
        json!({ "cmd": "sAct", "actions": { "active": [] } }),
    ] {
        let mut w = equipped();
        w.on_packet(&json_packet(reply.clone()), 100_600);
        assert!(w.skill_usable(5, 100_601), "{reply}");
    }
    // Another login doesn't wait for the last one's.
    let mut w = equipped();
    w.on_disconnected("");
    assert!(!w.potion_locked());
    let mut w = equipped();
    let login = wire::parse("%xt%loginResponse%-1%true%42%Questwalker%");
    w.on_packet(&login, 100_700);
    assert!(!w.potion_locked());
}

#[test]
fn a_refused_cast_never_starts_the_next_potions_cooldown() {
    let seia = json_packet(json!({ "cmd": "seia", "iRes": 1, "o": { "cd": 30_000 } }));
    let refuse = |w: &mut WorldState, slow_down: bool, now: i64| {
        if slow_down {
            w.refund_last_skill(now);
        } else {
            let act = w.action_id - 1;
            w.on_packet(
                &json_packet(json!({ "cmd": "sars", "cInf": "p:42", "a": [],
                    "actID": act, "iRes": 0 })),
                now,
            );
        }
        // Past the wait after a slow-down, well within thirty seconds.
        assert!(w.skill_usable(5, now + 2_000), "slow down: {slow_down}");
    };
    for slow_down in [false, true] {
        let start = || {
            let mut w = in_game();
            w.active_skills = vec![Value::Null; 6];
            w.active_skills[5] = json!({ "ref": "i1", "tgt": "s", "cd": 2_000, "ts": 0 });
            assert!(w.use_skill(5, 100_000).is_some());
            w
        };
        // The first potion's second cast, refused after the next one was equipped.
        let mut w = start();
        assert!(w.use_skill(5, 103_000).is_some());
        w.on_packet(&seia, 103_100);
        refuse(&mut w, slow_down, 103_200);
        // The next potion's first cast.
        let mut w = start();
        w.on_packet(&seia, 101_000);
        assert!(w.use_skill(5, 103_000).is_some());
        refuse(&mut w, slow_down, 103_100);
    }
}

#[test]
fn party_follows_joins_promotions_and_leaving() {
    let mut w = in_game();
    let party = |w: &WorldState| (w.party_owner.clone(), w.party_id, w.party_members.join(","));
    let none = (String::new(), -1, String::new());
    let mut on = |o: Value| {
        w.on_packet(&json_packet(o), 2_000);
        party(&w)
    };
    // Being invited or summoned joins nothing.
    assert_eq!(on(json!({ "cmd": "pi", "owner": "Ally", "pid": 9 })), none);
    assert_eq!(on(json!({ "cmd": "ps", "unm": "Ally" })), none);
    let joined = |owner: &str, members: &str| (owner.into(), 9, members.into());
    let pa = |owner: &str, ul: Value| json!({ "cmd": "pa", "owner": owner, "pid": 9, "ul": ul });
    assert_eq!(
        on(pa("Ally", json!(["Ally", "Questwalker"]))),
        joined("Ally", "ally")
    );
    // Later joins add to the party.
    assert_eq!(
        on(pa("Ally", json!(["Friend", "Ally"]))),
        joined("Ally", "ally,friend")
    );
    assert_eq!(
        on(json!({ "cmd": "ps", "unm": "Friend" })),
        joined("Ally", "ally,friend")
    );
    assert_eq!(
        on(json!({ "cmd": "pp", "owner": "Friend" })),
        joined("Friend", "ally,friend")
    );
    assert_eq!(
        on(json!({ "cmd": "pr", "owner": "Ally", "unm": "Friend", "typ": "l" })),
        joined("Ally", "ally")
    );
    assert_eq!(on(json!({ "cmd": "pc" })), none);
    on(pa("Ally", json!(["Ally"])));
    assert_eq!(
        on(json!({ "cmd": "pr", "owner": "Ally", "unm": "QUESTWALKER", "typ": "k" })),
        none
    );
}

#[test]
fn turn_ins_stop_at_250_and_at_equipped_items() {
    let mut w = in_game();
    w.quest_tree.insert(
        "9".into(),
        json!({ "turnin": [{ "ItemID": 100, "iQty": 2 }] }),
    );
    for (owned, equipped, turn_ins) in [(1, 0, 0), (7, 0, 3), (900, 0, 250), (900, 1, 0)] {
        w.items = vec![json!({ "ItemID": 100, "iQty": owned, "bEquip": equipped })];
        assert_eq!(w.maximum_quest_turn_ins(9), turn_ins, "{owned} {equipped}");
    }
}

#[test]
fn world_event_flash_call_args_match_events_as_json_contract() {
    let cases: &[(WorldEvent, &str, Value)] = &[
        (
            WorldEvent::MapLoaded {
                map: "battleon".into(),
            },
            "mapLoaded",
            json!({ "map": "battleon" }),
        ),
        (
            WorldEvent::CellChanged { cell: "r2".into() },
            "cellChanged",
            json!({ "cell": "r2" }),
        ),
        (
            WorldEvent::Arrived { x: 250, y: 310 },
            "arrived",
            json!({ "x": 250, "y": 310 }),
        ),
        (
            WorldEvent::World { present: true },
            "world",
            json!({ "present": true }),
        ),
        (
            WorldEvent::Loading { shown: false },
            "loading",
            json!({ "shown": false }),
        ),
        (
            WorldEvent::Kicked { shown: true },
            "kicked",
            json!({ "shown": true }),
        ),
    ];
    for (ev, expected_name, expected_json) in cases {
        let (name, detail) = ev.flash_call_args();
        assert_eq!(name, *expected_name);
        let parsed: Value = serde_json::from_str(&detail).expect("valid JSON detail");
        assert_eq!(parsed, *expected_json);
    }

    // Verify packet transitions populate the matching event payloads.
    let mut w = WorldState::new();
    let login = wire::parse("%xt%loginResponse%-1%true%101%Questwalker%");
    assert_eq!(
        w.on_packet(&login, 1000),
        vec![WorldEvent::World { present: true }]
    );
    let area = wire::parse(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","areaId":42,"strMapName":"battleon","areaName":"battleon-1"}}}"#,
    );
    assert_eq!(
        w.on_packet(&area, 1100),
        vec![
            WorldEvent::MapLoaded {
                map: "battleon".into()
            },
            WorldEvent::Loading { shown: false },
        ]
    );
    let gtc = wire::parse("%xt%gtc%42%r3%Left%");
    assert_eq!(
        w.on_packet(&gtc, 1200),
        vec![WorldEvent::CellChanged { cell: "r3".into() }]
    );
    let kicked = wire::parse("%xt%multiLoginWarning%-1%");
    assert_eq!(
        w.on_packet(&kicked, 1300),
        vec![WorldEvent::Kicked { shown: true }]
    );
    assert_eq!(
        w.on_disconnected("Connection has been lost."),
        vec![
            WorldEvent::Loading { shown: true },
            WorldEvent::World { present: false },
        ]
    );
}

#[test]
fn exit_area_clears_target_player_uid_and_cross_cleans_maps() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 10;
    w.username = "Questwalker".into();

    // Case 1: full exitArea (uid + name) clears target_player_uid and auto_attacking.
    w.avatars
        .insert(20, json!({ "entID": 20, "strUsername": "Rival" }));
    w.uo_tree.insert(
        "rival".into(),
        json!({ "entID": 20, "strUsername": "Rival", "intHP": 1000 }),
    );
    w.target_player_uid = Some(20);
    w.auto_attacking = true;
    w.on_packet(&wire::parse("%xt%exitArea%-1%20%Rival%"), 1000);
    assert_eq!(w.target_player_uid, None);
    assert!(!w.auto_attacking);
    assert_eq!(path::resolve_path(&w, "world.myAvatar.target"), None);

    // If Rival later re-enters the map, target must stay cleared.
    w.avatars
        .insert(20, json!({ "entID": 20, "strUsername": "Rival" }));
    w.uo_tree.insert(
        "rival".into(),
        json!({ "entID": 20, "strUsername": "Rival", "intHP": 1000 }),
    );
    assert_eq!(path::resolve_path(&w, "world.myAvatar.target"), None);

    // Case 2: uid-only exitArea still removes uo_tree and clears target.
    w.target_player_uid = Some(20);
    w.auto_attacking = true;
    w.on_packet(&wire::parse("%xt%exitArea%-1%20%"), 1100);
    assert!(!w.avatars.contains_key(&20));
    assert!(!w.uo_tree.contains_key("rival"));
    assert_eq!(w.target_player_uid, None);
    assert!(!w.auto_attacking);

    // Case 3: name-only exitArea (uid 0) still removes avatars and clears target.
    w.avatars
        .insert(21, json!({ "entID": 21, "strUsername": "Duelist" }));
    w.uo_tree.insert(
        "duelist".into(),
        json!({ "entID": 21, "strUsername": "Duelist", "intHP": 900 }),
    );
    w.target_player_uid = Some(21);
    w.auto_attacking = true;
    w.on_packet(&wire::parse("%xt%exitArea%-1%0%Duelist%"), 1200);
    assert!(!w.avatars.contains_key(&21));
    assert!(!w.uo_tree.contains_key("duelist"));
    assert_eq!(w.target_player_uid, None);
    assert!(!w.auto_attacking);
}

/// Binky's and Mechabinky's `Skill Locked`: the skill in `val`, not the one in the message.
#[test]
fn a_skill_locked_aura_bars_the_skill_it_names_until_it_is_taken_off() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 42;
    w.username = "Questwalker".into();
    w.uo_tree.insert(
        "questwalker".into(),
        json!({ "entID": 42, "strUsername": "Questwalker", "intHP": 3000, "intState": 1 }),
    );
    w.uo_tree.insert(
        "moonfarer".into(),
        json!({ "entID": 43, "strUsername": "Moonfarer", "intHP": 3000, "intState": 1 }),
    );
    w.mon_tree
        .insert(9, json!({ "intHP": 1000, "intState": 2 }));
    w.target_mon_map_id = Some(9);
    let class = json!({ "active": [
        { "ref": "aa", "nam": "Auto Attack", "auto": true, "tgt": "h", "cd": 2000 },
        { "ref": "a1", "nam": "Soul Fracture", "tgt": "h", "cd": 1500 },
        { "ref": "a2", "nam": "Doom Spikes", "tgt": "h", "cd": 1500 },
    ] });
    let sact = json_packet(json!({ "cmd": "sAct", "actions": class }));
    w.on_packet(&sact, 1_000);
    let lock = |uid: i64, val: &str, msg: &str| {
        json_packet(json!({ "cmd": "ct", "a": [{
            "cmd": "aura+", "tInf": format!("p:{uid}"), "cInf": "m:9",
            "auras": [{ "nam": "Skill Locked", "dur": 45, "t": "s", "val": val,
                "msgOn": format!("@{msg} has been locked!") }]
        }] }))
    };
    let unlock = |uid: i64, val: &str| {
        json_packet(json!({ "cmd": "ct", "a": [{
            "cmd": "aura-", "tInf": format!("p:{uid}"),
            "aura": { "nam": "Skill Locked", "val": val, "msgOff": "" }
        }] }))
    };
    let usable = |w: &WorldState, now| [1, 2].map(|slot| w.can_use_skill(slot, now));

    // Someone else's lock, on a skill of the same name.
    w.on_packet(&lock(43, "Doom Spikes", "Doom Spikes"), 10_000);
    assert_eq!(usable(&w, 10_000), [true, true]);

    // Yours, set off by another skill.
    w.on_packet(&lock(42, "Doom Spikes", "Soul Fracture"), 11_000);
    assert_eq!(usable(&w, 11_000), [true, false]);
    assert_eq!(
        path::resolve_path(&w, "world.actions.active.2.skillLock"),
        Some(json!(true))
    );

    // It lasts across maps, and someone else's end isn't yours.
    let join = json!({ "cmd": "moveToArea", "areaId": 7, "strMapName": "grimchallenge",
        "monmap": [{ "MonMapID": 1, "MonID": 5, "strFrame": "Enter" }],
        "mondef": [{ "MonID": 5, "strMonName": "Raxborg" }],
        "monBranch": [{ "MonMapID": 1, "MonID": 5, "intHP": 1000, "intHPMax": 1000, "intState": 1 }],
        "uoBranch": [{ "entID": 42, "strUsername": "Questwalker", "uoName": "questwalker",
            "intHP": 3000, "intState": 1, "strFrame": "Enter" }] });
    w.on_packet(&json_packet(join), 20_000);
    w.target_mon_map_id = Some(1);
    w.on_packet(&unlock(43, "Doom Spikes"), 20_500);
    assert_eq!(usable(&w, 21_000), [true, false]);

    // The server takes it off.
    w.on_packet(&unlock(42, "Doom Spikes"), 56_000);
    assert_eq!(usable(&w, 56_000), [true, true]);

    // A weapon special is locked: none of your skills is.
    w.on_packet(&lock(42, "Mana Vampire", "Soul Fracture"), 60_000);
    assert_eq!(usable(&w, 60_000), [true, true]);

    // A class change clears the auras, without an `aura-`.
    w.on_packet(&lock(42, "Soul Fracture", "Soul Fracture"), 61_000);
    assert_eq!(usable(&w, 61_000), [false, true]);
    w.on_packet(&json_packet(json!({ "cmd": "clearAuras" })), 62_000);
    assert_eq!(usable(&w, 62_000), [true, true]);
}

/// The guild's helpers stood at Binky after a wipe: no `aura-` had unlocked the skill they were to
/// cast on him, and `use_skill` refused it for good.
#[test]
fn a_skill_lock_ends_with_its_aura_and_never_stops_a_cast() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 42;
    w.username = "Questwalker".into();
    w.uo_tree.insert(
        "questwalker".into(),
        json!({ "entID": 42, "strUsername": "Questwalker", "intHP": 3000, "intState": 1 }),
    );
    w.mon_tree
        .insert(9, json!({ "intHP": 1000, "intState": 2 }));
    w.target_mon_map_id = Some(9);
    let class = json!({ "active": [
        { "ref": "aa", "nam": "Auto Attack", "auto": true, "tgt": "h", "cd": 2000 },
        { "ref": "a1", "nam": "Doom Spikes", "tgt": "h", "cd": 1500 },
    ] });
    let sact = json_packet(json!({ "cmd": "sAct", "actions": class }));
    w.on_packet(&sact, 1_000);
    let lock = json_packet(json!({ "cmd": "ct", "a": [{
        "cmd": "aura+", "tInf": "p:42", "cInf": "m:9",
        "auras": [{ "nam": "Skill Locked", "dur": 45, "t": "s", "val": "Doom Spikes" }]
    }] }));
    let locked = |w: &WorldState| {
        path::resolve_path(w, "world.actions.active.1.skillLock") == Some(json!(true))
    };

    // As in the game, only the server refuses the cast.
    w.on_packet(&lock, 10_000);
    assert!(locked(&w));
    assert!(!w.can_use_skill(1, 10_000));
    assert!(w.use_skill(1, 10_000).is_some());
    w.auto_attacking = false;

    // A later hit renews it: 45 s from then, and 2 s for the server to end it itself.
    w.on_packet(&lock, 30_000);
    w.tick_auto_attack(77_000);
    assert!(locked(&w));
    assert!(!w.can_use_skill(1, 77_000));
    assert!(w.can_use_skill(1, 77_001));
    w.tick_auto_attack(77_001);
    assert!(!locked(&w));

    // Any message ends it as well, and one that locks it again counts from then.
    w.on_packet(&lock, 100_000);
    w.on_packet(&json_packet(json!({ "cmd": "ct" })), 147_001);
    assert!(!locked(&w));
    w.on_packet(&lock, 150_000);
    w.on_packet(&lock, 197_001);
    w.tick_auto_attack(244_001);
    assert!(locked(&w));
    w.tick_auto_attack(244_002);
    assert!(!locked(&w));

    // The same class' skills again don't unlock it, and it still ends.
    w.on_packet(&lock, 300_000);
    w.on_packet(&sact, 310_000);
    assert!(locked(&w));
    assert!(!w.can_use_skill(1, 310_000));
    w.tick_auto_attack(347_001);
    assert!(!locked(&w));

    // An aura that doesn't say how long it lasts ends as well.
    let no_dur = json_packet(json!({ "cmd": "ct", "a": [{
        "cmd": "aura+", "tInf": "p:42", "cInf": "m:9",
        "auras": [{ "nam": "Skill Locked", "val": "Doom Spikes" }]
    }] }));
    w.on_packet(&no_dur, 400_000);
    assert!(locked(&w));
    w.tick_auto_attack(447_001);
    assert!(!locked(&w));
}

#[test]
fn your_own_death_ends_a_skill_lock() {
    let mut w = WorldState::new();
    w.connected = true;
    w.uid = 42;
    w.username = "Questwalker".into();
    w.uo_tree.insert(
        "questwalker".into(),
        json!({ "entID": 42, "strUsername": "Questwalker", "intHP": 3000, "intState": 2 }),
    );
    w.uo_tree.insert(
        "moonfarer".into(),
        json!({ "entID": 43, "strUsername": "Moonfarer", "intHP": 3000, "intState": 2 }),
    );
    w.mon_tree
        .insert(9, json!({ "intHP": 1000, "intState": 2 }));
    w.target_mon_map_id = Some(9);
    let sact = json_packet(json!({ "cmd": "sAct", "actions": { "active": [
        { "ref": "aa", "nam": "Auto Attack", "auto": true, "tgt": "h", "cd": 2000 },
        { "ref": "a1", "nam": "Doom Spikes", "tgt": "h", "cd": 1500 },
    ] } }));
    w.on_packet(&sact, 1_000);
    let aura = json!({
        "cmd": "aura+", "tInf": "p:42", "cInf": "m:9",
        "auras": [{ "nam": "Skill Locked", "dur": 45, "t": "s", "val": "Doom Spikes" }]
    });
    let lock = json_packet(json!({ "cmd": "ct", "a": [aura] }));
    let uotls = |unm: &str, o: Value| json_packet(json!({ "cmd": "uotls", "unm": unm, "o": o }));
    let revive = uotls(
        "Questwalker",
        json!({ "intHP": 3000, "intMP": 100, "intState": 1 }),
    );
    let locked = |w: &WorldState| {
        path::resolve_path(w, "world.actions.active.1.skillLock") == Some(json!(true))
    };

    // Another player's death leaves it, and so does a hit on you.
    w.on_packet(&lock, 10_000);
    w.on_packet(
        &uotls("Moonfarer", json!({ "intHP": 0, "intState": 0 })),
        11_000,
    );
    w.on_packet(&uotls("Questwalker", json!({ "intHP": 900 })), 11_500);
    assert!(locked(&w));

    // Yours ends it with no `aura-`, and you can use the skill once you're up.
    w.on_packet(
        &uotls("Questwalker", json!({ "intHP": 0, "intState": 0 })),
        12_000,
    );
    assert!(!locked(&w));
    w.on_packet(&revive, 22_000);
    assert!(w.can_use_skill(1, 22_000));

    // A death told by a `ct`, with the lock's last renewal in it.
    w.on_packet(&lock, 30_000);
    assert!(locked(&w));
    w.on_packet(
        &json_packet(json!({
            "cmd": "ct",
            "p": { "Questwalker": { "intHP": 0, "intState": 0 } },
            "a": [aura],
        })),
        31_000,
    );
    assert!(!locked(&w));

    // A lock got after that stays.
    w.on_packet(&revive, 41_000);
    w.on_packet(&lock, 42_000);
    assert!(locked(&w));
}

#[test]
fn a_cast_s_action_id_runs_from_0_to_250_and_starts_again() {
    let mut w = in_game();
    w.active_skills = vec![Value::Null, json!({ "ref": "a1", "tgt": "s", "cd": 0 })];
    let mut cast = |now: i64| w.use_skill(1, now).expect("ready");
    assert_eq!(cast(10_000), "%xt%zm%gar%1%0%a1>p:42%wvz%");
    assert_eq!(cast(20_000), "%xt%zm%gar%1%1%a1>p:42%wvz%");
    for n in 2..250 {
        cast(10_000 * (n + 1));
    }
    assert_eq!(cast(3_000_000), "%xt%zm%gar%1%250%a1>p:42%wvz%");
    assert_eq!(cast(3_010_000), "%xt%zm%gar%1%0%a1>p:42%wvz%");
}

#[test]
fn a_rest_goes_to_room_1_with_its_emote_and_only_when_idle() {
    let mut w = in_game();
    let packets = ["%xt%zm%restRequest%1%%", "%xt%zm%emotea%1%rest%"].map(String::from);
    assert_eq!(w.prepare_rest(10_000), Some(packets.clone()));
    // The game's rest timer runs two seconds. Scripts wait for the lock: it ends with it.
    assert_eq!(w.prepare_rest(11_999), None);
    assert!(w.is_action_locked("rest", 11_999) && !w.is_action_locked("rest", 12_000));
    assert_eq!(w.prepare_rest(12_000), Some(packets));
    for state in [0, 2] {
        w.uo_tree.get_mut("questwalker").unwrap()["intState"] = json!(state);
        assert_eq!(w.prepare_rest(20_000), None, "intState {state}");
    }
}

#[test]
fn bought_slots_are_added_and_paid_for() {
    let mut w = in_game();
    for (key, value) in [
        ("iBagSlots", 40),
        ("iBankSlots", 10),
        ("iHouseSlots", 20),
        ("iLoadoutSlots", 1),
        ("intCoins", 5_000),
    ] {
        w.my_obj_data.insert(key.into(), json!(value));
    }
    let mut reply = |cmd: &str, ok: i64, slots: Value| {
        let packet = json_packet(json!({ "cmd": cmd, "bitSuccess": ok, "iSlots": slots }));
        w.on_packet(&packet, 1_000);
    };
    reply("buyBagSlots", 1, json!(5));
    reply("buyBankSlots", 1, json!("2"));
    reply("buyHouseSlots", 1, json!(1));
    reply("buyLoadoutSlots", 1, json!(1));
    reply("buyBagSlots", 0, json!(5));
    assert_eq!(w.my_obj_data["iBagSlots"], 45);
    assert_eq!(w.my_obj_data["iBankSlots"], 12);
    assert_eq!(w.my_obj_data["iHouseSlots"], 21);
    assert_eq!(w.my_obj_data["iLoadoutSlots"], 2);
    assert_eq!(w.my_obj_data["intCoins"], 5_000 - 9 * 200);
}

#[test]
fn wheel_gem_and_forced_items_reach_your_bags() {
    let mut w = in_game();
    w.items = vec![json!({ "ItemID": 19189, "sName": "Treasure Potion", "iQty": 3, "iStk": 100 })];
    w.bank_items = vec![json!({ "ItemID": 700, "sName": "Banked Gem", "iQty": 2, "bCoins": 1 })];
    let qty =
        |items: &[Value], id: i64| inv_cat::owned(items, id).map(|item| val_i64(item.get("iQty")));

    // A spin: two sure items, one held already, and a prize. `bBank` counts for neither new one.
    let spin = json_packet(json!({
        "cmd": "Wheel", "charItem1": 901, "charItem2": 902, "CharItemID": 903, "dropQty": 4,
        "dropItems": {
            "18927": { "ItemID": 18927, "sName": "Spin Ticket", "bBank": 1, "iQty": 9 },
            "19189": { "ItemID": 19189, "sName": "Treasure Potion", "iQty": 9 }
        },
        "Item": { "ItemID": 555, "sName": "Epic Prize", "bBank": 1, "iQty": 9 }
    }));
    w.on_packet(&spin, 1_000);
    assert_eq!(qty(&w.items, 18927), Some(4));
    assert_eq!(qty(&w.items, 19189), Some(4));
    assert_eq!(qty(&w.items, 555), Some(1));
    assert_eq!(inv_cat::owned(&w.items, 555).unwrap()["CharItemID"], 903);
    // Nothing won, and no quantity told.
    let spin = json_packet(json!({
        "cmd": "Wheel", "dropQty": null, "Item": null,
        "dropItems": { "18927": { "ItemID": 18927 }, "19189": { "ItemID": 19189 } }
    }));
    w.on_packet(&spin, 2_000);
    assert_eq!(qty(&w.items, 18927), Some(5));
    assert_eq!(w.items.len(), 3);

    // Gems go where the item is.
    let gems = json_packet(json!({ "cmd": "powerGem", "items": {
        "700": { "iQty": 5 }, "701": { "sName": "New Gem", "iQty": 1 }
    } }));
    w.on_packet(&gems, 3_000);
    assert_eq!(qty(&w.bank_items, 700), Some(7));
    assert_eq!(qty(&w.items, 700), None);
    assert_eq!(qty(&w.items, 701), Some(1));

    for items in [
        json!({ "701": { "ItemID": 701, "iQty": 2 } }),
        json!([{ "ItemID": 701, "iQty": 2 }]),
    ] {
        let packet = json_packet(json!({ "cmd": "forceAddItem", "items": items }));
        w.on_packet(&packet, 4_000);
    }
    assert_eq!(qty(&w.items, 701), Some(5));
}

#[test]
fn an_ad_a_gender_swap_and_a_guild_change_your_data() {
    let mut w = in_game();
    w.my_obj_data.insert("intCoins".into(), json!(1_500));
    w.my_obj_data.insert("intGold".into(), json!(10));
    let ad = json_packet(json!({ "cmd": "getAdReward", "iGold": 500, "iCoins": 2 }));
    w.on_packet(&ad, 1_000);
    assert_eq!(w.my_obj_data["intGold"], 510);
    assert_eq!(w.my_obj_data["iDailyAds"], 1);

    let swap = |uid: i64| {
        json_packet(
            json!({ "cmd": "genderSwap", "bitSuccess": 1, "uid": uid, "gender": "F",
            "intCoins": 1_000, "HairID": 7, "strHairName": "Braid" }),
        )
    };
    w.avatars.insert(43, json!({ "strGender": "M" }));
    w.on_packet(&swap(43), 2_000);
    assert_eq!(w.avatars[&43]["strGender"], "F");
    assert_eq!(w.my_obj_data["intCoins"], 1_502);
    w.on_packet(&swap(42), 3_000);
    assert_eq!(w.my_obj_data["strGender"], "F");
    assert_eq!(w.my_obj_data["intCoins"], 502);

    let guild = |guild: Value| json_packet(json!({ "cmd": "updateGuild", "guild": guild }));
    w.on_packet(&guild(json!({ "Name": "Test Guild" })), 4_000);
    assert_eq!(
        path::resolve_path(&w, "world.myAvatar.objData.guild.Name"),
        Some(json!("Test Guild"))
    );
    w.on_packet(&guild(Value::Null), 5_000);
    assert!(!w.my_obj_data.contains_key("guild"));
}

#[test]
fn your_guild_and_rank_follow_every_guild_message() {
    let mut w = in_game();
    let guild = |rank: i64| {
        json!({ "Name": "Test Guild", "ul": [
            { "userName": "Moonfarer", "Rank": 3 }, { "userName": "questwalker", "Rank": rank }
        ] })
    };
    let mine = |w: &WorldState| {
        (
            path::resolve_path(w, "world.myAvatar.objData.guild.Name"),
            val_i64(w.my_obj_data.get("guildRank")),
        )
    };
    let named = Some(json!("Test Guild"));
    // Told before your own data, which has none.
    w.art_loaded = false;
    w.my_obj_data.clear();
    let tell = |w: &mut WorldState, message: Value| w.on_packet(&json_packet(message), 1_000);
    tell(&mut w, json!({ "cmd": "updateGuild", "guild": guild(1) }));
    let own = json!({ "cmd": "initUserData", "uid": 42,
        "data": { "strUsername": "Questwalker", "guild": null, "guildRank": 0 } });
    tell(&mut w, own.clone());
    assert_eq!(mine(&w), (named.clone(), 1));
    // Data asked for again is the server's last word.
    tell(&mut w, own);
    assert_eq!(mine(&w).0, None);

    tell(
        &mut w,
        json!({ "cmd": "loadInventoryBig", "guild": guild(2) }),
    );
    assert_eq!(mine(&w), (named.clone(), 2));
    // Someone joins your guild, then someone else another.
    tell(
        &mut w,
        json!({ "cmd": "ga", "unm": "Dawnrider", "guild": guild(4) }),
    );
    assert_eq!(mine(&w), (named.clone(), 4));
    let other = json!({ "Name": "Other Guild" });
    tell(
        &mut w,
        json!({ "cmd": "ga", "unm": "Moonfarer", "guild": other.clone() }),
    );
    tell(&mut w, json!({ "cmd": "gr", "unm": "Moonfarer" }));
    tell(&mut w, json!({ "cmd": "gMOTD", "MOTD": ["Hello"] }));
    assert_eq!(mine(&w), (named.clone(), 4));
    assert_eq!(w.my_obj_data["guild"]["MOTD"], "Hello");
    w.on_packet(&wire::parse("%xt%gMOTD%-1%Hello again%"), 1_000);
    assert_eq!(w.my_obj_data["guild"]["MOTD"], "Hello again");
    // Nobody named: nobody's guild changes.
    tell(&mut w, json!({ "cmd": "gr" }));
    assert_eq!(mine(&w).0, named);
    for cmd in ["gr", "guildDelete"] {
        tell(
            &mut w,
            json!({ "cmd": "ga", "unm": "Questwalker", "guild": guild(1) }),
        );
        assert_eq!(mine(&w), (named.clone(), 1));
        tell(&mut w, json!({ "cmd": cmd, "unm": "Questwalker" }));
        assert_eq!(mine(&w), (None, 0), "{cmd}");
    }
    tell(&mut w, json!({ "cmd": "gc", "uid": 43, "guild": other }));
    assert_eq!(mine(&w).0, None);
    tell(&mut w, json!({ "cmd": "gc", "uid": 42, "guild": guild(0) }));
    assert_eq!(mine(&w).0, named);
}

#[test]
fn a_bank_grant_takes_what_you_hold_to_the_bank() {
    let mut w = in_game();
    w.items = vec![
        json!({ "ItemID": 700, "sName": "Test Gem", "iQty": 3 }),
        json!({ "ItemID": 800, "sName": "Test Class", "sES": "ar", "sType": "Class", "iQty": 1 }),
    ];
    w.bank_items.clear();
    w.bank_count = 0;
    let grant = |id: i64| {
        json_packet(json!({ "cmd": "forceAddItem",
            "items": { id.to_string(): { "ItemID": id, "iQty": 2, "bBank": 1 } } }))
    };
    w.on_packet(&grant(700), 1_000);
    assert!(inv_cat::owned(&w.items, 700).is_none());
    assert_eq!(w.bank_items.len(), 1);
    assert_eq!(w.bank_items[0]["iQty"], 5);
    assert_eq!(w.bank_count, 1);
    // A class never does.
    w.on_packet(&grant(800), 2_000);
    assert_eq!(w.bank_items.len(), 1);
    assert_eq!(inv_cat::owned(&w.items, 800).unwrap()["iQty"], 3);
}

#[test]
fn your_avatar_is_your_data_with_how_you_fare_now() {
    let mut w = in_game();
    w.avatars.clear();
    for (key, value) in [("intHPMax", 1_000), ("intState", 1), ("intGold", 5)] {
        w.my_obj_data.insert(key.into(), json!(value));
    }
    let leaf = w.uo_tree.get_mut("questwalker").unwrap();
    leaf["intHPMax"] = json!(2_500);
    leaf["intState"] = json!(2);
    w.my_obj_data.insert("intGold".into(), json!(6));
    let read = |path: &str| path::resolve_path(&w, path);
    for (field, value) in [("intHPMax", 2_500), ("intState", 2), ("intGold", 6)] {
        assert_eq!(
            read(&format!("world.avatars.42.{field}")),
            Some(json!(value))
        );
    }
    assert_eq!(read("world.avatars").unwrap()["42"]["intGold"], 6);
}
