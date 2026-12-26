//! `quests.accept` / `quests.ensureAccept` / `quests.complete` / `quests.ensureComplete` against
//! a fake game whose client marks a quest in progress optimistically as soon as
//! `world.acceptQuest` runs, even when the server drops or refuses the packet.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};
use turu_bot::player_packets::Direction;
use turu_bot::{Bot, FlashArg, FlashHost, HostError, api, reads};

const QUEST: i64 = 8543;

#[derive(Default)]
struct State {
    /// What `world.isQuestInProgress` reports (set optimistically by `world.acceptQuest`).
    client_in_progress: bool,
    /// Whether `world.questTree.<id>` reports `"status": "c"` (items already owned).
    client_completable: bool,
    /// Whether the server actually acknowledged the accept.
    server_accepted: bool,
    /// How many `world.acceptQuest` calls to drop before acknowledging.
    drop_remaining: usize,
    /// How many `world.acceptQuest` calls to refuse with `bSuccess: 0` (leaving client active).
    refuse_remaining: usize,
    /// Omit `bSuccess` in accepted replies (testing `bSuccess` absent == accepted).
    omit_b_success: bool,
    /// Delay before delivering the server reply on a real clock.
    reply_delay: Option<Duration>,
    /// Clear `client_in_progress` when replying `bSuccess: 0`, matching `ProtocolHost`'s
    /// `WorldState::on_accept_quest`.
    clear_client_on_refuse: bool,
    /// Simulate `player_packets() == true` (Ruffle socket observer / `turu_protocol`).
    player_packets: bool,
    /// Simulate `turu_protocol`: `async_outgoing_packets() == true` and `Direction::Sent` isn't
    /// emitted synchronously inside `world.acceptQuest`.
    async_outbox: bool,
    /// Whether `isLoggedIn` reports true.
    logged_in: bool,
}

impl State {
    fn online() -> Self {
        Self {
            logged_in: true,
            ..Default::default()
        }
    }
}

struct FakeGame {
    bot: OnceLock<Weak<Bot>>,
    state: Arc<Mutex<State>>,
    calls: Mutex<Vec<String>>,
}

impl Default for FakeGame {
    fn default() -> Self {
        Self {
            bot: OnceLock::new(),
            state: Arc::new(Mutex::new(State::online())),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl FakeGame {
    fn bot(&self) -> Arc<Bot> {
        self.bot.get().and_then(Weak::upgrade).expect("bot")
    }

    fn emit_sent(&self, id: i64) {
        let packet = format!("%xt%zm%acceptQuest%5%{id}%");
        let bot = self.bot();
        if self.state.lock().async_outbox {
            bot.on_socket(1, Direction::Sent, format!("{packet}\0").as_bytes());
        } else {
            bot.on_flash_call("packet", vec![Value::String(packet)]);
        }
    }

    fn emit_reply(&self, id: i64, accepted: bool, omit_b_success: bool) {
        let reply = if accepted && omit_b_success {
            json!({ "cmd": "acceptQuest", "QuestID": id, "msg": "success" })
        } else if accepted {
            json!({ "cmd": "acceptQuest", "QuestID": id, "bSuccess": 1, "msg": "success" })
        } else {
            json!({ "cmd": "acceptQuest", "QuestID": id, "bSuccess": 0, "msg": "Requirements not met" })
        };
        let bot = self.bot();
        if self.state.lock().async_outbox {
            let msg = json!({ "t": "xt", "b": { "r": -1, "o": reply } });
            bot.on_socket(1, Direction::Received, format!("{msg}\0").as_bytes());
        } else {
            let pext = json!({ "params": { "type": "json", "dataObj": reply } });
            bot.on_flash_call("pext", vec![Value::String(pext.to_string())]);
        }
    }

    fn emit_ccqr(&self, id: i64) {
        let reply = json!({ "cmd": "ccqr", "QuestID": id, "bSuccess": 1 });
        let bot = self.bot();
        if self.state.lock().async_outbox {
            let msg = json!({ "t": "xt", "b": { "r": -1, "o": reply } });
            bot.on_socket(1, Direction::Received, format!("{msg}\0").as_bytes());
        } else {
            let pext = json!({ "params": { "type": "json", "dataObj": reply } });
            bot.on_flash_call("pext", vec![Value::String(pext.to_string())]);
        }
    }

    fn quest_json(&self, id: i64) -> Value {
        let st = self.state.lock();
        let status = if !st.client_in_progress {
            Value::Null
        } else if st.client_completable {
            Value::String("c".into())
        } else {
            Value::String("p".into())
        };
        json!({
            "QuestID": id,
            "sName": "Questwalker's Test Quest",
            "status": status,
            "bOnce": false,
            "bUpg": false,
            "iLvl": 1,
            "iSlot": -1,
            "iValue": 0,
            "sField": "",
            "iIndex": -1,
            "turnin": [],
            "oItems": {},
            "oReqd": {},
            "oRewards": {},
        })
    }
}

impl FlashHost for FakeGame {
    fn player_packets(&self) -> bool {
        let st = self.state.lock();
        st.player_packets || st.async_outbox
    }

    fn async_outgoing_packets(&self) -> bool {
        self.state.lock().async_outbox
    }

    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let arg = |i: usize| match args.get(i) {
            Some(FlashArg::String(s)) => s.clone(),
            Some(FlashArg::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        match (name, arg(0).as_str()) {
            ("isLoggedIn", _) => return Ok(self.state.lock().logged_in.to_string()),
            ("isNull", "world" | "world.myAvatar") => return Ok("false".into()),
            ("getGameObject", "world.myAvatar.dataLeaf.intState") => return Ok("1".into()),
            ("getGameObject", "world.myAvatar.dataLeaf.intLevel") => return Ok("100".into()),
            ("getGameObject", "world.myAvatar.objData.iUpgDays") => return Ok("-1".into()),
            ("getGameObject", "world.myAvatar.items" | "world.myAvatar.tempitems") => {
                return Ok("[]".into());
            }
            ("getGameObject", "world.questTree") => {
                return Ok(json!({ QUEST.to_string(): self.quest_json(QUEST) }).to_string());
            }
            ("getGameObject", path) if path == format!("world.questTree.{QUEST}") => {
                return Ok(self.quest_json(QUEST).to_string());
            }
            ("getGameObject", path) if path.starts_with("world.lock.") => {
                return Ok(r#"{"ts":0,"cd":0}"#.into());
            }
            ("callGameFunction", _) => {}
            _ => return Ok("null".into()),
        }
        let function = arg(0);
        if function.starts_with("world.") && function != "world.isQuestInProgress" {
            self.calls.lock().push(function.clone());
        }
        let answer = match function.as_str() {
            "world.isQuestInProgress" => self.state.lock().client_in_progress.to_string(),
            "world.abandonQuest" => {
                let mut st = self.state.lock();
                st.client_in_progress = false;
                st.server_accepted = false;
                "null".into()
            }
            "world.tryQuestComplete" => {
                let id: i64 = arg(1).parse().unwrap_or(QUEST);
                let packet = format!("%xt%zm%tryQuestComplete%5%{id}%-1%false%1%wvz%");
                let bot = self.bot();
                if self.state.lock().async_outbox {
                    bot.on_socket(1, Direction::Sent, format!("{packet}\0").as_bytes());
                } else {
                    bot.on_flash_call("packet", vec![Value::String(packet)]);
                }
                let completed = {
                    let mut st = self.state.lock();
                    if st.server_accepted {
                        st.client_in_progress = false;
                        st.server_accepted = false;
                        true
                    } else {
                        false
                    }
                };
                if completed {
                    self.emit_ccqr(id);
                }
                "null".into()
            }
            "world.acceptQuest" => {
                let id: i64 = arg(1).parse().unwrap_or(QUEST);
                enum Outcome {
                    AlreadyActive,
                    Drop {
                        async_outbox: bool,
                    },
                    SyncReply {
                        accepted: bool,
                        omit_b_success: bool,
                    },
                    DelayedReply {
                        delay: Duration,
                        accepted: bool,
                        omit_b_success: bool,
                    },
                }
                let outcome = {
                    let mut st = self.state.lock();
                    // Real Game*.swf ignores `world.acceptQuest` if the quest already has status "p".
                    if st.client_in_progress {
                        Outcome::AlreadyActive
                    } else {
                        st.client_in_progress = true;
                        if st.drop_remaining > 0 {
                            st.drop_remaining -= 1;
                            Outcome::Drop {
                                async_outbox: st.async_outbox,
                            }
                        } else {
                            let accepted = if st.refuse_remaining > 0 {
                                st.refuse_remaining -= 1;
                                false
                            } else {
                                true
                            };
                            let omit_b_success = st.omit_b_success;
                            if let Some(delay) = st.reply_delay {
                                Outcome::DelayedReply {
                                    delay,
                                    accepted,
                                    omit_b_success,
                                }
                            } else {
                                if accepted {
                                    st.server_accepted = true;
                                } else if st.clear_client_on_refuse {
                                    st.client_in_progress = false;
                                }
                                Outcome::SyncReply {
                                    accepted,
                                    omit_b_success,
                                }
                            }
                        }
                    }
                };
                match outcome {
                    Outcome::AlreadyActive => {}
                    Outcome::Drop { async_outbox } => {
                        if !async_outbox {
                            self.emit_sent(id);
                        }
                    }
                    Outcome::SyncReply {
                        accepted,
                        omit_b_success,
                    } => {
                        self.emit_sent(id);
                        self.emit_reply(id, accepted, omit_b_success);
                    }
                    Outcome::DelayedReply {
                        delay,
                        accepted,
                        omit_b_success,
                    } => {
                        let async_outbox = self.state.lock().async_outbox;
                        if !async_outbox {
                            self.emit_sent(id);
                        }
                        let bot = self.bot();
                        let shared_state = self.state.clone();
                        let game_bot = Arc::downgrade(&bot);
                        std::thread::spawn(move || {
                            if async_outbox {
                                std::thread::sleep(Duration::from_millis(20));
                                if let Some(b) = game_bot.upgrade() {
                                    let pkt = format!("%xt%zm%acceptQuest%5%{id}%\0");
                                    b.on_socket(1, Direction::Sent, pkt.as_bytes());
                                }
                            }
                            std::thread::sleep(delay);
                            {
                                let mut st = shared_state.lock();
                                if accepted {
                                    st.server_accepted = true;
                                } else if st.clear_client_on_refuse {
                                    st.client_in_progress = false;
                                }
                            }
                            let Some(b) = game_bot.upgrade() else { return };
                            let reply = if accepted && omit_b_success {
                                json!({ "cmd": "acceptQuest", "QuestID": id, "msg": "success" })
                            } else if accepted {
                                json!({ "cmd": "acceptQuest", "QuestID": id, "bSuccess": 1, "msg": "success" })
                            } else {
                                json!({ "cmd": "acceptQuest", "QuestID": id, "bSuccess": 0, "msg": "refused" })
                            };
                            if async_outbox {
                                let msg = json!({ "t": "xt", "b": { "r": -1, "o": reply } });
                                b.on_socket(1, Direction::Received, format!("{msg}\0").as_bytes());
                            } else {
                                let pext =
                                    json!({ "params": { "type": "json", "dataObj": reply } });
                                b.on_flash_call("pext", vec![Value::String(pext.to_string())]);
                            }
                        });
                    }
                }
                "null".into()
            }
            _ => "null".into(),
        };
        Ok(answer)
    }
}

fn setup(
    virtual_clock: bool,
    state: State,
) -> (Arc<Bot>, Arc<FakeGame>, turu_bot::control::Participant) {
    crate::common::data_dir();
    let bot = Bot::new();
    if virtual_clock {
        bot.control.set_virtual();
    }
    let participant = bot.control.participate();
    {
        let mut options = bot.options.write();
        options.action_delay = 0;
        options.quest_accept_and_complete_tries = 5;
    }
    let game = Arc::new(FakeGame::default());
    *game.state.lock() = state;
    game.bot.set(Arc::downgrade(&bot)).ok();
    bot.set_host(Some(game.clone()));
    (bot, game, participant)
}

#[test]
fn dropped_accept_is_abandoned_and_retried_until_server_acknowledges() {
    let (bot, game, _p) = setup(
        true,
        State {
            drop_remaining: 2,
            ..State::online()
        },
    );

    let ok = api::dispatch(&bot, "quests.ensureAccept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().server_accepted);
    assert!(game.state.lock().client_in_progress);

    let calls = game.calls.lock().clone();
    assert_eq!(
        calls,
        [
            "world.acceptQuest",
            "world.abandonQuest",
            "world.acceptQuest",
            "world.abandonQuest",
            "world.acceptQuest",
        ]
    );
    let log = bot.logs.debug.text();
    assert!(
        log.contains("Quest 8543: no acceptQuest reply from the server"),
        "{log}"
    );
}

#[test]
fn single_dropped_accept_abandons_stale_client_state_and_returns_false() {
    let (bot, game, _p) = setup(
        true,
        State {
            drop_remaining: 5,
            ..State::online()
        },
    );

    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(false));
    assert!(!game.state.lock().client_in_progress);
    assert!(!game.state.lock().server_accepted);
    assert_eq!(
        *game.calls.lock(),
        ["world.acceptQuest", "world.abandonQuest"]
    );
}

#[test]
fn refused_accept_is_logged_and_clears_optimistic_client_state() {
    let (bot, game, _p) = setup(
        true,
        State {
            refuse_remaining: 1,
            ..State::online()
        },
    );

    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(false));
    assert!(!game.state.lock().client_in_progress);
    assert_eq!(
        *game.calls.lock(),
        ["world.acceptQuest", "world.abandonQuest"]
    );
    let log = bot.logs.debug.text();
    assert!(
        log.contains("Quest 8543: the server refused the accept"),
        "{log}"
    );
}

#[test]
fn absent_b_success_counts_as_accepted() {
    let (bot, game, _p) = setup(
        true,
        State {
            omit_b_success: true,
            ..State::online()
        },
    );

    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().server_accepted);
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
}

#[test]
fn late_server_ack_within_window_succeeds_without_abandoning() {
    let (bot, game, _p) = setup(
        false,
        State {
            // Past `for_quest_accept`'s 700 ms (14 * 50 ms), inside `ACCEPT_ACK_WAIT` (2700 ms).
            reply_delay: Some(Duration::from_millis(900)),
            ..State::online()
        },
    );

    let started = Instant::now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().server_accepted);
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
    assert!(
        elapsed < Duration::from_millis(1800),
        "expected early wake on Topics::QUESTS, took {elapsed:?}"
    );
}

#[test]
fn dropped_external_accept_is_hidden_from_is_in_progress_and_recovers() {
    let (bot, game, _p) = setup(true, State::online());

    // Simulate AQW Lite `bReaccept`: client optimistically marks it active and sends the packet,
    // but the server never replies.
    game.state.lock().client_in_progress = true;
    game.emit_sent(QUEST);

    assert_eq!(
        api::dispatch(&bot, "quests.isInProgress", &[json!(QUEST)]).unwrap(),
        json!(false)
    );

    let ok = api::dispatch(&bot, "quests.ensureAccept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().server_accepted);
    assert_eq!(
        *game.calls.lock(),
        ["world.abandonQuest", "world.acceptQuest"]
    );
}

#[test]
fn breaccept_sent_before_ccqr_is_not_erased_by_ccqr() {
    let (bot, game, _p) = setup(
        true,
        State {
            async_outbox: true,
            ..State::online()
        },
    );

    // On Ruffle (`player_packets`), Game*.swf handles `ccqr`, calls `world.acceptQuest` (sending
    // `Direction::Sent`) BEFORE `on_socket(Direction::Received)` delivers `ccqr`.
    game.state.lock().client_in_progress = true;
    game.emit_sent(QUEST);
    game.emit_ccqr(QUEST);

    // The server dropped the bReaccept; `isInProgress` must still see it as unacknowledged.
    assert_eq!(
        api::dispatch(&bot, "quests.isInProgress", &[json!(QUEST)]).unwrap(),
        json!(false)
    );
    let ok = api::dispatch(&bot, "quests.ensureAccept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().server_accepted);
    assert_eq!(
        *game.calls.lock(),
        ["world.abandonQuest", "world.acceptQuest"]
    );
}

#[test]
fn earlier_inflight_accept_refused_does_not_return_true() {
    let (bot, game, _p) = setup(false, State::online());

    // Simulate an external accept in flight when `quests.accept` starts; 80 ms later the server
    // refuses it (`bSuccess: 0`) while the client stubbornly leaves `status = "p"`.
    game.state.lock().client_in_progress = true;
    game.emit_sent(QUEST);

    let game_ref = game.clone();
    let reply_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        game_ref.emit_reply(QUEST, false, false);
    });

    // `accept` sees the earlier accept get refused, abandons the stale client state, then sends
    // a fresh `world.acceptQuest` which succeeds.
    let started = Instant::now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    reply_thread.join().unwrap();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().server_accepted);
    assert_eq!(
        *game.calls.lock(),
        ["world.abandonQuest", "world.acceptQuest"]
    );
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "should wake immediately on refusal"
    );
}

#[test]
fn unacknowledged_and_refused_accepts_hide_active_can_complete_and_reads() {
    let (bot, game, _p) = setup(
        true,
        State {
            client_in_progress: true,
            client_completable: true,
            ..State::online()
        },
    );

    // Unanswered accept:
    game.emit_sent(QUEST);
    assert_eq!(
        api::dispatch(&bot, "quests.isInProgress", &[json!(QUEST)]).unwrap(),
        json!(false)
    );
    assert_eq!(
        api::dispatch(&bot, "quests.canComplete", &[json!(QUEST)]).unwrap(),
        json!(false)
    );
    assert_eq!(
        api::dispatch(&bot, "quests.active", &[]).unwrap(),
        json!([])
    );
    let active_read = reads::quests(&bot, &[]).unwrap();
    assert!(active_read.quests.is_empty());
    let by_id = reads::quests(&bot, &[QUEST]).unwrap();
    assert_eq!(by_id.quests.len(), 1);
    assert!(!by_id.quests[0].in_progress);
    assert!(!by_id.quests[0].completable);

    // Server refuses (`bSuccess: 0`) while client still reports `status = "c"`:
    game.emit_reply(QUEST, false, false);
    assert_eq!(
        api::dispatch(&bot, "quests.isInProgress", &[json!(QUEST)]).unwrap(),
        json!(false)
    );
    assert_eq!(
        api::dispatch(&bot, "quests.canComplete", &[json!(QUEST)]).unwrap(),
        json!(false)
    );
    assert_eq!(
        api::dispatch(&bot, "quests.active", &[]).unwrap(),
        json!([])
    );
    let by_id = reads::quests(&bot, &[QUEST]).unwrap();
    assert!(!by_id.quests[0].in_progress);
    assert!(!by_id.quests[0].completable);

    // Explicit `quests.abandon` still clears the refused client-side quest.
    assert_eq!(
        api::dispatch(&bot, "quests.abandon", &[json!(QUEST)]).unwrap(),
        json!(true)
    );
    assert!(!game.state.lock().client_in_progress);
}

#[test]
fn ensure_complete_and_complete_do_not_false_positive_on_failed_reaccept_or_unanswered_accept() {
    // 1. `ensure_complete` whose `reaccept` is dropped must return `false`, not `true`.
    let (bot, game, _p) = setup(
        true,
        State {
            client_in_progress: true,
            server_accepted: false,
            drop_remaining: 10,
            ..State::online()
        },
    );
    bot.options.write().quest_accept_and_complete_tries = 2;
    let ok = api::dispatch(
        &bot,
        "quests.ensureComplete",
        &[json!(QUEST), json!(-1), json!(false)],
    )
    .unwrap();
    assert_eq!(ok, json!(false));
    assert!(!game.state.lock().client_in_progress);

    // 2. Bare `complete` while `unanswered_accepts` holds the quest must return `false`.
    let (bot, game, _p2) = setup(
        true,
        State {
            client_in_progress: true,
            server_accepted: false,
            ..State::online()
        },
    );
    game.emit_sent(QUEST);
    let ok = api::dispatch(
        &bot,
        "quests.complete",
        &[json!(QUEST), json!(-1), json!(false)],
    )
    .unwrap();
    assert_eq!(ok, json!(false));

    // 3. `ensure_complete` while `unanswered_accepts` holds the quest recovers the accept first
    // and then turns it in cleanly.
    let ok = api::dispatch(
        &bot,
        "quests.ensureComplete",
        &[json!(QUEST), json!(-1), json!(false)],
    )
    .unwrap();
    assert_eq!(ok, json!(true));
    assert!(!game.state.lock().client_in_progress);
}

#[test]
fn direct_flash_abandon_quest_clears_server_accepted_tracking() {
    let (bot, game, _p) = setup(
        true,
        State {
            async_outbox: true,
            ..State::online()
        },
    );
    // Accept once so `server_accepted_quests` contains QUEST.
    assert_eq!(
        api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap(),
        json!(true)
    );

    // Script calls `bot.flash.callGameFunction("world.abandonQuest", QUEST)` directly (as
    // CoreBots.checkStuckQuest does).
    api::dispatch(
        &bot,
        "flash.callGameFunction",
        &[json!("world.abandonQuest"), json!(QUEST)],
    )
    .unwrap();
    assert!(!game.state.lock().client_in_progress);

    // Next accept drops on the server: `quests.accept` must still wait for ack, abandon, and
    // return `false` instead of assuming `already_acked == true`.
    game.state.lock().drop_remaining = 5;
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(false));
    assert!(!game.state.lock().client_in_progress);
}

#[test]
fn already_active_quest_not_in_server_accepted_is_not_abandoned() {
    // On Ruffle (`player_packets() == true`, synchronous outgoing packets), `world.acceptQuest`
    // is a no-op for an already-active quest and must not stall 2.7s or abandon it.
    let (bot, game, _p) = setup(
        true,
        State {
            client_in_progress: true,
            server_accepted: true,
            player_packets: true,
            ..State::online()
        },
    );

    // Quest is already active in client (e.g. a tape started mid-session); `world.acceptQuest`
    // is a no-op in Game*.swf and must not stall 2.7s or abandon the quest.
    let started = bot.control.now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().client_in_progress);
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
    assert!(bot.control.now().since(started) < Duration::from_secs(1));
}

#[test]
fn protocol_async_outbox_still_waits_for_server_ack_and_exits_fast_on_refusal() {
    // Dropped accept with async outbox (no synchronous `Direction::Sent`): must still wait,
    // abandon the stale client state, and return false.
    let (bot, game, _p) = setup(
        true,
        State {
            drop_remaining: 5,
            async_outbox: true,
            ..State::online()
        },
    );
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(false));
    assert!(!game.state.lock().client_in_progress);
    assert_eq!(
        *game.calls.lock(),
        ["world.acceptQuest", "world.abandonQuest"]
    );

    // Delayed async `Direction::Sent` + `Direction::Received`: wakes early and succeeds cleanly.
    let (bot, game, _p2) = setup(
        false,
        State {
            reply_delay: Some(Duration::from_millis(120)),
            async_outbox: true,
            ..State::online()
        },
    );
    let started = Instant::now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(true));
    assert!(game.state.lock().server_accepted);
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "expected early wake on Topics::QUESTS"
    );

    // Refusal on async outbox exits immediately rather than burning the 700 ms initial wait.
    let (bot, game, _p3) = setup(
        false,
        State {
            refuse_remaining: 1,
            reply_delay: Some(Duration::from_millis(80)),
            async_outbox: true,
            ..State::online()
        },
    );
    let started = Instant::now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    assert_eq!(ok, json!(false));
    assert!(!game.state.lock().client_in_progress);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "expected refusal to exit early, took {:?}",
        started.elapsed()
    );
}

#[test]
fn disconnect_interrupts_ack_wait_and_clears_tracking() {
    let (bot, game, _p) = setup(
        false,
        State {
            drop_remaining: 5,
            ..State::online()
        },
    );

    let bot_ref = bot.clone();
    let game_ref = game.clone();
    let dropper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        game_ref.state.lock().logged_in = false;
        bot_ref.on_flash_call("connectionLost", vec![]);
    });

    let started = Instant::now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    dropper.join().unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "disconnect should wake accept wait early"
    );
    // Must not call `world.abandonQuest` after disconnecting, and must report false.
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
    assert_eq!(ok, json!(false));
}

#[test]
fn protocol_refusal_clears_refused_accepts_when_client_already_cleared_status() {
    let (bot, game, _p) = setup(
        true,
        State {
            refuse_remaining: 1,
            async_outbox: true,
            clear_client_on_refuse: true,
            ..State::online()
        },
    );

    assert_eq!(
        api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap(),
        json!(false)
    );
    assert!(!game.state.lock().client_in_progress);
    // No redundant `world.abandonQuest` when client already cleared status on refusal.
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
    // `refused_accepts` was cleared too: `abandon` returns `false` and `ensureComplete` does not
    // retry accepting the refused quest.
    assert_eq!(
        api::dispatch(&bot, "quests.abandon", &[json!(QUEST)]).unwrap(),
        json!(false)
    );
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
}

#[test]
fn already_accepted_quest_on_async_outbox_does_not_requeue_or_hide() {
    let (bot, game, _p) = setup(
        true,
        State {
            async_outbox: true,
            ..State::online()
        },
    );

    // Accept once and get server ack.
    assert_eq!(
        api::dispatch(&bot, "quests.ensureAccept", &[json!(QUEST)]).unwrap(),
        json!(true)
    );
    assert!(game.state.lock().server_accepted);

    // Calling `ensureAccept` again while already active must return `true` without hiding
    // `isInProgress` or sending a duplicate packet.
    assert_eq!(
        api::dispatch(&bot, "quests.ensureAccept", &[json!(QUEST)]).unwrap(),
        json!(true)
    );
    assert_eq!(
        api::dispatch(&bot, "quests.isInProgress", &[json!(QUEST)]).unwrap(),
        json!(true)
    );
}

#[test]
fn disconnect_during_earlier_accept_wait_returns_false_without_stalling() {
    let (bot, game, _p) = setup(false, State::online());
    game.state.lock().client_in_progress = true;
    game.emit_sent(QUEST);

    let bot_ref = bot.clone();
    let game_ref = game.clone();
    let dropper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        game_ref.state.lock().logged_in = false;
        bot_ref.on_flash_call("connectionLost", vec![]);
    });

    let started = Instant::now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    dropper.join().unwrap();
    assert_eq!(ok, json!(false));
    assert!(game.calls.lock().is_empty());
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "disconnect during earlier_sent_at wait must not fall through to 4s cooldown"
    );
}

#[test]
fn non_script_thread_stop_returns_false_without_abandoning() {
    let (bot, game, _p) = setup(
        false,
        State {
            drop_remaining: 5,
            ..State::online()
        },
    );

    let bot_ref = bot.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        bot_ref.control.request_stop();
    });

    let started = Instant::now();
    let ok = api::dispatch(&bot, "quests.accept", &[json!(QUEST)]).unwrap();
    stopper.join().unwrap();
    assert_eq!(ok, json!(false));
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "request_stop must wake accept wait promptly"
    );
    assert_eq!(*game.calls.lock(), ["world.acceptQuest"]);
}
