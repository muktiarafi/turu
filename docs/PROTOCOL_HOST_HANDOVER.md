# Flashless wire-protocol host (`turu_protocol`, `turu-headless`): handover & parity backlog

For whoever continues work on the Flashless wire-protocol backend (a person or an agent). Written
from a full parity audit on 2026-12-20 (`main` at `dea2baa64`) comparing `protocol/` and
`app/src/headless.rs` against:

1. Stock AQW `Game*.swf` packets and Flash answers recorded in `bot/tests/tapes/*.tape.jsonl.gz`
2. Turu's host SWF (`host/as3/turu/host/*.as`, `bot/assets/turu.swf`)
3. Engine callers in `bot/src/` (`turu_bot`)
4. TypeScript scripts in `scripts/` (`CoreBots`, `CoreDailies`, `CoreAdvanced`, `ultraslw/`, ...)

Read `AGENTS.md` and `docs/PROTOCOL_HOST_PROPOSAL.md` (design, M0–M4 milestones) alongside this
file; see `docs/HEADLESS.md` for CLI/Docker/service operation.

---

## Where it stands

Milestones **M0–M4** from `docs/PROTOCOL_HOST_PROPOSAL.md` are built and merged on `main`:

- **`turu_protocol` library (`protocol/src/`)**: HTTP auth + dynamic `Game*.swf` `vParam` extraction
  (`auth.rs`), SmartFox NUL-framed XML/XT/JSON codec (`wire.rs`), paced TCP session + reconnect/aggro
  actor (`socket.rs`, `driver.rs`), headless `WorldState` + `InvCat` + dotted-path router
  (`world/mod.rs`: the state and which method handles each packet, in `on_xt` and `on_json`; the
  handlers by area in `world/area.rs`, `auras.rs`, `bank.rs`, `inventory.rs`, `monsters.rs`,
  `quests.rs`, `shop.rs`, `skills.rs`; `world/inv_cat.rs`, `world/path.rs`), static map SWF
  label/pad/walkable parser
  on `ruffle/swf` (`swf_meta.rs`, `map_hooks_default.json`), and the 68-callback `FlashHost`
  implementation (`bridge.rs`).
- **Entry points**:
  - Standalone `turu-headless` binary (`protocol/src/bin/turu_headless.rs`) and slim
    `docker build --target protocol` image — zero `ruffle_core`, `wgpu`, `egui`, `winit`, `cpal`,
    or `fontconfig` dependencies.
  - Desktop/server `turu --headless --backend=protocol` (`app/src/headless.rs::run_protocol`).
  - Tab/slot `HeadlessBackend::Protocol` ("No Flash", `bot/src/startup.rs`).
- **Tests**: 34 unit tests (`cargo test -p turu_protocol --lib`), 7 tape-replay parity tests
  (`protocol/tests/parity.rs`), and loopback auth/socket driver tests (`protocol/tests/live_driver.rs`,
  `protocol/tests/transport.rs`).

### Parity backlog status

All **19 audited parity items (`P0-1`–`P2-4`)** were implemented and merged on `main`
(`18fdf3b39`..`92b5f617d`). Remaining verification is live soak / relogin testing against a quiet
server (`Twig`).

| ID | Priority | Status | Area | Primary files | Summary |
|---|---|---|---|---|---|
| [P0-1](#p0-1-missing-callgamefunction-methods-and-cmd-setachievement) | P0 | Done (`18fdf3b39`) | `callGameFunction` + `on_json` | `bridge.rs`, `world/mod.rs` | Implement `world.getAchievement` (+ `cmd: "setAchievement"`), `world.myAvatar.getCPByID`, `world.myAvatar.getRep`, `world.myAvatar.isEmailVerified`, `world.testAction`, `world.loadHouseInventory`, `world.loadMap`, `world.myAvatar.addItem` |
| [P0-2](#p0-2-non-ac-ibankcount-and-worldbankinfocount) | P0 | Done (`be85431c4`) | Bank slot math | `world/mod.rs`, `world/path.rs` | Track non-AC `bank_count` from `loadInventoryBig.bankCount` and `!bCoins` bank moves instead of `bank_items.len()` |
| [P0-3](#p0-3-live-aggromonsters-and-aggroallmonsters-across-cells-maps-and-deaths) | P0 | Done (`383a56654`) | Combat options | `bridge.rs`, `socket.rs`, `driver.rs`, `world/mod.rs` | Derive aggro `MonMapID`s dynamically per tick from current cell/map while `intState > 0` instead of a one-shot snapshot at `modEnable` |
| [P0-4](#p0-4-keep-infiniterange-applied-across-sact-and-seia) | P0 | Done (`9f4158228`) | Combat options | `world/mod.rs` | Re-apply `InfiniteRange` (`20000`) on `apply_sact` / `seia` and include `passive_skills` |
| [P0-5](#p0-5-expose-worldinvtree-and-mirror-enhid-to-ienh) | P0 | Done (`7738e28e9`) | Inventory / enhancements | `world/path.rs`, `world/mod.rs` | Resolve `world.invTree.<ItemID>.*` and mirror `EnhID` -> `iEnh` on `loadInventoryBig` / `initInventory` / `enhanceItemShop` |
| [P0-6](#p0-6-support-litepreferencedatadoptions-in-path-router) | P0 | Done (`55fe027eb`) | `bot.lite` options | `world/path.rs`, `world/mod.rs` | Handle `litePreference.data.dOptions` in `resolve_path`, `resolve_key`, `set_path`, `set_key`, `delete_key` |
| [P0-7](#p0-7-handle-standalone-cmd-sars-rejected-skill-casts) | P0 | Done (`bcf703153`) | Skill cooldowns | `world/mod.rs` | Stamp `actID` on cast skills and release optimistic skill cooldown when server replies `cmd: "sars"` with `iRes == 0` |
| [P0-8](#p0-8-seed-initial-class-points-from-equipped-class-on-loadinventorybig) | P0 | Done (`9f5b97bd5`) | Vitals / Class rank | `world/mod.rs` | Initialize `iCP` / `iRank` / `iCurCP` / `iCPToRank` from the equipped Class item's `iQty` in `loadInventoryBig` when `iCP == 0` |
| [P1-1](#p1-1-worldmonsters-and-worldplayers-shapes-for-monsterhud-and-partyhealth) | P1 | Done (`5f5e59f2b`) | World paths | `world/path.rs` | Expose `objData` / `dataLeaf` / `pMC` on `world.monsters` and implement `world.players` for `PartyHealth` (`PH`) skill rules |
| [P1-2](#p1-2-pre-connect-server-eligibility-checks-from-serversas) | P1 | Done (`e1b3fb034`) | Login / servers | `driver.rs`, `world/mod.rs` | Port `Servers.as::connectChecked` checks (offline, full, `bCCOnly`, under-13, member-only, testing, unconfirmed email) |
| [P1-3](#p1-3-inventoryhasspacefor-parity-with-itemsas-and-invcat) | P1 | Done (`a65ba8196`) | Inventory space | `world/inv_cat.rs`, `bridge.rs` | Match `InvCat.isFullFor` (`freedBy` regardless of `purchase`, and validate `outgoingJson` via `freed_by`) |
| [P1-4](#p1-4-inbound-balance-loadprefs-and-equipitem-objdataeqp-updates) | P1 | Done (`3ae2f6d11`) | Inbound JSON packets | `world/mod.rs`, `world/path.rs` | Handle `cmd: "balance"`, read `result.prefs` in `loadPrefs`, sync `my_obj_data["eqp"]` on `equipItem`/`unequipItem`, and support nested `objData.eqp` key edits |
| [P1-5](#p1-5-recompute-questtree-status-after-bag-deductions-and-bank-moves) | P1 | Done (`60139c4e2`) | Quest turn-in state | `world/mod.rs` | Call `refresh_quest_statuses()` after `buyItem`, `sellItem`, `removeItem`, `bankFromInv`, `bankToInv`, `bankSwapInv`, and align `house_items` handling in `maximum_quest_turn_ins` |
| [P1-6](#p1-6-walkto-arrival-event-and-travel-pacing) | P1 | Done (`a6de093c4`) | Movement / events | `bridge.rs`, `driver.rs`, `world/mod.rs` | Emit `event("arrived")` (and evaluate walk pacing vs synchronous teleport) |
| [P1-7](#p1-7-reconcile-toggleitemequip-in-protocol_auditrs-and-proposal-docs) | P1 | Done (`299f38204`) | Audit / docs hygiene | `bot/tests/protocol_audit.rs`, `docs/PROTOCOL_HOST_PROPOSAL.md` | Remove unused `toggleItemEquip` from `protocol_audit.rs` / `PROTOCOL_HOST_PROPOSAL.md` (`Items.as` has 8 callbacks, 68 total) |
| [P2-1](#p2-1-avoid-1-s-idle-wakeups-in-appsrcheadlessrsrun_protocol) | P2 | Done (`15e590612`) | CPU / idle wakeups | `app/src/headless.rs` | Sleep for `min(60s, perf_log_every)` instead of waking every 1 s when `TURU_PERF_LOG` is unset |
| [P2-2](#p2-2-bump-rev_temp-on-buyitem-merge-deductions) | P2 | Done (`f4b6608ac`) | `ReadCache` invalidation | `world/mod.rs` | Increment `rev_temp` when `buyItem` deducts temp merge materials via `apply_turnin_pairs` |
| [P2-3](#p2-3-pass-json-detail-second-argument-in-emit_flash_events) | P2 | Done (`55e7a52cb`) | Event bridge parity | `driver.rs`, `world/mod.rs` | Match `Events.as` 2-argument `ExternalInterface.call("event", name, JSON.stringify(data))` shape |
| [P2-4](#p2-4-resolve-worldmyavatartarget-when-targeting-a-player) | P2 | Done (`92b5f617d`) | PvP / friendly target | `world/path.rs` | Fall back to `state.target_player_uid` in `resolve_my_avatar` `"target"` |

---

## Traps & invariants (read before editing)

1. **Verify wire shapes against committed tapes before changing packets**:
   - Real server/client sessions live in `bot/tests/tapes/*.tape.jsonl.gz` (`bank_moves`,
     `chute_quest`, `core_story`, `enhance_equipped`, `kill_farm`, `merge_buy`, `relogin`).
   - **False-positive trap — `%xt%zm%gar%1%...%` and `%xt%zm%cmd%1%...%`**: `Game*.swf` really does
     send hardcoded room `1` (not `curRoom`) in `gar`, `afk`, and `cmd` packets even when `curRoom`
     is e.g. `106740`. Do **not** "fix" `useSkill`'s room ID `1` in `world/skills.rs`. `World.rest`'s
     `restRequest` and `emotea` go to room `1` too.
   - **No argument isn't an empty argument**: `wire::xt` ends `[]` at the room (`%firstJoin%1%`) and
     `[""]` with one more `%` (`%restRequest%1%%`), as the game's `sendXtMessage` does.
   - **A cast's `actID` starts at 0**, goes up to 250, then starts at 0 again.
   - **What a join asks for** (`driver.rs`; `Game.as`, `World.objectByIDArray`, and every tape's
     start). The first map: `loadWarVars` to room `1`, `moveToCell`, then `retrieveUserData` for you
     and `retrieveUserDatas` for the others **in your cell**. Your `initUserData` brings
     `retrieveInventory`, and `guildrefresh` when it has no guild; `mailList` follows the inventory.
     Later maps ask about the others only, so your own data (`my_obj_data`, which `WorldState::avatar` reads for you too) must be
     kept up from packets: no `initUserData` comes to repair a field that a handler forgot. Still unhandled:
     the ACs of `buyGSlots` and `gRename` (a guild leader's), and the looks of `changeColor` and
     `changeArmorColor`. The first join's own delays are half the game's: `CoreBots.relogin()` gives
     `player.loaded` 2 s from `moveToArea`, and the two replies alone took up to 1.55 s. A player
     who comes into your cell is asked about on their own (`retrieveUserData`).
   - **False-positive trap — `cmd: "aura+p"`**: In `Game4000r10.swf`, `aura+p` (class passives)
     writes to `leaf.passives`, never `leaf.auras` or `leaf.hudAuras`, and `Auras.as` ignores
     `passives`. `WorldState::apply_aura_event` intentionally ignores `aura+p`.
   - **`buyItem` has no price and takes no materials**: the reply is only `CharItemID`, `iQty`,
     `ItemID` and `bBank`. AQW charges the shop entry it asked for (`iCost` by `bCoins`), and a
     merge's materials go with the `turnIn` the server sends just before (`merge_buy` tape).
     Deducting them on `buyItem` too takes them twice.
   - **`stu` is usually partial**: only the first after login (and some others) carries every stat.
     Merge its `sta` into your leaf's, and keep your `sta` on `moveToArea`, whose `uoBranch` has none.
   - **`uotls` revives you, `resTimed` places you**: `resTimed` has named no cell in any recording,
     so AQW goes to `world.spawnPoint` (Enter/Spawn on every new map, or what `setSpawnPoint` set)
     and sends `moveToCell`, also for Enter/Spawn.
   - **`au` and `auSnap` are only the HUD's auras** (`GetAuraSnapshots`): `leaf.auras`, which
     `GetPlayerAura`, `GetAurasValue` and `HasAnyActiveAura` read, gets nothing from them.
   - **Skill targets**: the one aimed at (you, for a friendly skill without a friendly target), then
     the lowest HP, up to `tgtMax` (1 without it). `kill_farm` and `merge_buy` check it.
     Range isn't checked, as if Infinite Range were always on: `moveToArea` doesn't say where monsters stand.
   - **An equipped potion waits for its `seia`** (`lockdownPots`; a class change or 5 s end it too):
     until then the slot's target and cooldown are our guesses. `equip_usable_item` waits for it.
   - **Party packets**: `pi` (invite) and `ps` (summon) only ask the player; `pa`, `pr`, `pp` and `pc`
     change the party. No tape has any of them: this is from the client's code alone.
   - **A dropped connection isn't a lost session** (`resume.rs`, from `SmartFoxClient.as`): when the
     server gave a token (`~h`), the client connects again and each side sends what the other lacks.
     Both sides count every message that doesn't start with `~`, so an inbound one is counted before
     `CaptureProxy` can drop it (empty ones too) and an outbound one after. A miscount ends the
     session, or loses or repeats messages. `Bot` never sees the `~` messages: `~h` and `~r` hold
     the session's token. Until the resume ends, nothing says `Disconnected`: `connected` stays
     true, and `WorldState::link` says the connection is down.
     No tape has a `~h`, a resume or a refusal: those are from the client's code alone.
   - **`mtcid` moves only the client**: `moveToCellByIDb` finds the door with that `tID` (or named
     `ia<tID>`) and calls `moveToCell(tCell, tPad, clientOnly = true)`, so no `moveToCell` goes back:
     the server has already moved you. The doors' numbers are component parameters in the map's
     `__setProp_...` functions (`scan_door_pads`); `/bludrutbrawl` and `/dagepvp` have 30 each. In a
     live run the server left the first `mtcid` of most rooms unanswered (probably until the `mv`
     walk reaches the door) and took the second; `Core.pvpMove` asks again by itself.
     An `mtcid` in `map-hooks.json` overrides the scan, so list one only for a door the scan
     misses, read from that map's SWF.
   - **Maps whose own ActionScript asks the server for something** need a hook in
     `map_hooks_default.json` (`MapHook` in `swf_meta.rs`; `<data>/map-hooks.json` adds more).
     A sweep of the 606 maps in `scripts/story/` (2026-12-23) found the ones there. What a hook needs
     is in the map's `eventTrigger` / `responseEvent` and in the frame scripts of its cells:
     - `trigger`: `cell_enter` (`cell`), `monster_death` (`mon_map_id`), `player_death` (with
       `mon_map_id`, only to that monster), `monster_hp` (`mon_map_id`, `below_percent`: once until
       it dies), `event` (`name`).
     - Conditions: `quest_id` (accepted), `quest_value` `[slot, value]`, `unless_temp_item`,
       `min_kills` `[[MonMapID, ...], kills]` since joining the map.
     - Actions: `map_item_id`, `complete_quest` with `complete_after_ms` (the maps'
       `mapInfo.delayedTurnin` waits 3000) and `complete_item_id` (-1 by default), `move_to`
       `[cell, pad]`.
     `playerDeath` names you by `UserID` (the account's), not by the `entID` that `WorldState::uid`
     holds; its `monPad` is the killer's `MonMapID`. The maps' cutscenes and moves aren't copied,
     nor their turn-ins of quests the scripts turn in themselves (`/firewar`'s 6298).
     The hooks' monsters and cells were checked against the live maps, but **none of the hooks added
     in that sweep has fired against the live server yet.**
   - **Requests that mustn't be made twice** (`LinkState::request`, AQW's `World.pend`): a purchase
     or a map item isn't asked for again until the server has the last one or answered it, for at
     most 15 s, and never while the connection is down or in the 3 s after for one asked before.
     A script's own packets wait only for one that a lost connection holds up.
2. **Always bump `rev_*` counters when mutating cached state**:
   - `ProtocolHost` (`bridge.rs`) caches serialized JSON strings in `ReadCache` keyed by
     `WorldState`'s `rev_items`, `rev_temp`, `rev_house`, `rev_bank`, `rev_quests`, `rev_shop`,
     and `rev_map`. Any new mutation of those collections that forgets to increment its `rev_*`
     will cause `getGameObject` to serve stale JSON until the next unrelated bump.
3. **Keep `turu_protocol` free of Ruffle runtime, GPU, audio, and font crates**:
   - `protocol/Cargo.toml` may only use `swf` (`ruffle/swf`, pure tag parser), `turu_bot`, and
     `turu_frontend` (`default-features = false`). Never add `ruffle_core`, `wgpu`, `egui`, `winit`,
     `cpal`, or `fontconfig`.
4. **Lock ordering in `driver.rs` / `bridge.rs`**:
   - Never hold `WorldState`'s `RwLock` across blocking I/O, map SWF HTTP waits, or
     `Bot::on_flash_call` / `Bot::on_socket` callbacks (which may re-enter `FlashHost::call`).
   - Spawned Tokio tasks in `driver.rs` must only capture `Arc<LiveDriverInner>`, never
     `Arc<LiveDriver>`, so `LiveDriver::drop` never drops the Tokio `Runtime` from inside a worker
     thread.
5. **Testing & privacy rules (`AGENTS.md`)**:
   - Use only made-up player names (`"Questwalker"`) in tests, fixtures, and docs.
   - Any live check or relog test must target a quiet server (e.g. `Twig`), never `Twilly`, `Artix`,
     or `Alteon`.

---

## Detailed discrepancy backlog

### P0 — Critical / High (breaks real scripts or engine features)

#### P0-1. Missing `callGameFunction` methods and `cmd: "setAchievement"`

- [x] **Status**: Done
- **Files**: `protocol/src/bridge.rs` (`call_game_function`, lines 525–725), `protocol/src/world/mod.rs` (`on_json`, lines 1038–1662)
- **Callers affected**:
  - `bot/src/api/quests.rs:748-755` (`daily_complete`, `is_available`, `DailyTracker`) and `scripts/core/CoreBots.ts:5245` (`hasAchievement`, shop achievement checks at line 1758) call `world.getAchievement(field, index)`.
  - `bot/src/api/quests.rs:814-829` (`may_accept` / `is_available` / `GET /quests`) and `scripts/ultrasv3/.../CoreEngine.ts:239-249` call `world.myAvatar.getCPByID(classItemId)` and `world.myAvatar.getRep(factionId)`.
  - `scripts/core/CoreDailies.ts:758` (`powerGem`) and yearly AC-gift scripts call `world.myAvatar.isEmailVerified()`.
  - `scripts/core/CoreBots.ts:6906` (`usePotion`) calls `world.testAction(skillObj)`.
  - `scripts/ultraslw/CoreLoneWolf.ts:4981` calls `world.loadHouseInventory()`.
  - `scripts/core/CoreBots.ts:6627` calls `world.loadMap(swfPath)`.
  - `scripts/core/CoreBots.ts:2303` calls `world.myAvatar.addItem(item)`.
- **Problem**: Unhandled `callGameFunction` paths return `"null"` (`0` / falsy):
  - Every daily quest always looks incomplete (`isDailyComplete == false`), and every achievement-gated shop looks locked. In addition, `WorldState::on_json` drops inbound `{"cmd": "setAchievement", "field": "ia1", "index": 8, "value": 1}` (recorded in `core_story.tape.jsonl.gz`).
  - Every quest with `required_class_points` or `required_faction_rep` reports `isAvailable == false`.
  - `CoreDailies.powerGem` and AC-gift scripts abort with `"Account doesn't have a verified email"`.
  - `CoreBots.usePotion()` does nothing.
- **Expected `Game*.swf` behaviour & fix**:
  - `world.getAchievement(field, index)`: validate `0 <= index <= 31`; read integer `ia = val_i64(my_obj_data.get(field))` and return `((ia >> index) & 1).to_string()` (or `0` when out of range).
  - `on_json("setAchievement")`: read `field` (`"ia0"` / `"ia1"`, etc.), `index` (`0..=31`), `value` (`0` or `1`); set (`ia | (1 << index)`) or clear (`ia & !(1 << index)`) the bit on `my_obj_data[field]`.
  - `world.myAvatar.getCPByID(item_id)`: find `ItemID == item_id` in `w.items` and return `val_i64(it.get("iQty"))` (`0` if not in inventory).
  - `world.myAvatar.getRep(faction_id)`: find `FactionID == faction_id` in `w.factions` and return `val_i64(f.get("iRep"))` (`0` if unknown).
  - `world.myAvatar.isEmailVerified()`: return JSON boolean `val_i64(w.my_obj_data.get("intActivationFlag")) == 5`.
  - `world.testAction(action_obj)`: match `action_obj.get("ref")` (e.g. `"i1"` -> slot 5, or `"aa"`/`"a1"`..`"a4"` -> slots 0..=4) and dispatch through the same `use_skill(slot, now)` + `sink.send_packet` path as `useSkill`.
  - `world.loadHouseInventory()`: send `%xt%zm%retrieveInventory%<cur_room>%<uid>%` (or house inventory request when connected).
  - `world.loadMap(swf_path)`: trigger `wait_for_map_meta(swf_path, ...)` so `loaded_swf` / map items are available to `bot.map`.
  - `world.myAvatar.addItem(item)`: apply client-side item grant via `apply_single_item_grant(&item)`.

#### P0-2. Non-AC `iBankCount` and `world.bankinfo.Count`

- [x] **Status**: Done
- **Files**: `protocol/src/world/mod.rs` (`WorldState`, `loadInventoryBig` at lines 1052–1071, `loadBank` at lines 1088–1104, `bankFromInv` / `bankToInv` / `bankSwapInv` at lines 1430–1494), `protocol/src/world/path.rs` (lines 256, 306)
- **Callers affected**: `bot/src/api/inventory.rs:260-273` (`bank::used_slots`, `bank::free_slots`).
- **Problem**: In AQW, AC items (`bCoins == 1` / `true`) take **0 bank slots**. `loadInventoryBig` sends `"bankCount": <non_ac_count>` (verified in `enhance_equipped.tape.jsonl.gz`: `{"cmd":"loadInventoryBig","items":[...],"hitems":[...],"bankCount":0}`). Currently `WorldState` ignores `bankCount`, and `world.myAvatar.iBankCount` / `world.bankinfo.Count` return `state.bank_items.len()`. Before `loadBank`, `usedSlots` is `0`; after `loadBank`, any player with more banked AC items than `iBankSlots` sees `freeSlots == 0` and cannot bank non-AC items.
- **Fix**:
  - Add `pub bank_count: i64` to `WorldState` (reset on `reset_session`).
  - On `loadInventoryBig`, set `self.bank_count = val_i64(data.get("bankCount"))` when `"bankCount"` is present (also check `initUserData`'s `iBankCount` if present).
  - On `loadBank`, recompute `self.bank_count = self.bank_items.iter().filter(|it| !inv_cat::is_ac(it)).count() as i64` (where `is_ac` handles both `bCoins: 1` and `bCoins: true` — note `bank_moves.tape.jsonl.gz` shows `"bCoins": true` after client normalization and `1` in raw packets; `is_truthy_flag` handles both).
  - On `bankFromInv` / `bankToInv` / `bankSwapInv`, increment/decrement `self.bank_count` by 1 for each non-AC item entering/leaving the bank (and merge stacks if moving into an existing partial stack).
  - Return `state.bank_count` from `world.myAvatar.iBankCount` and `world.bankinfo.Count`.

#### P0-3. Live `AggroMonsters` and `AggroAllMonsters` across cells, maps, and deaths

- [x] **Status**: Done
- **Files**: `protocol/src/bridge.rs` (`set_mod`, lines 1150–1185), `protocol/src/socket.rs` (lines 244–255), `protocol/src/driver.rs`, `protocol/src/world/mod.rs`
- **Reference**: `host/as3/turu/host/Options.as` (`onAggro`, `aggroAll`, `playing`, lines 345–363 and 396–406); `bot/src/api/options.rs:194-220`.
- **Problem**: `ProtocolHost::set_mod("AggroMonsters" | "AggroAllMonsters", true)` snapshots `monster_map_ids` **once** when `modEnable` runs and hands a static `Vec<i64>` to `Session::set_aggro_targets`. Because `bot/src/api/options.rs` caches `AppliedOptions` and does not re-send `modEnable` on cell jumps or map changes (unless a script explicitly toggles the option off and on), `Session` keeps spamming stale `MonMapID`s from the old cell/map (or an empty list if enabled before monsters loaded), and keeps sending `aggroMon` while the player is dead (`intState == 0`) or loading a map.
- **Fix**:
  - Match `Options.as`: evaluate aggro targets dynamically on every 250 ms tick from `WorldState`:
    - Require `w.connected && !w.map_load_in_progress && w.cur_room > 0` and `myAvatar`'s `intState > 0` (`playing(w)` in `Options.as`).
    - If `AggroAllMonsters` is enabled: take up to `30` (`MAX_AGGRO`) distinct positive `MonMapID`s from `w.monsters`.
    - Else if `AggroMonsters` is enabled: take positive `MonMapID`s of monsters in `w.str_frame` (living or present in cell, matching `world.aggroAllMon()`).
    - Send `%xt%zm%aggroMon%<cur_room>%<id1>%<id2>%...%` only when the list is non-empty.

#### P0-4. Keep `InfiniteRange` applied across `sAct` and `seia`

- [x] **Status**: Done
- **Files**: `protocol/src/world/mod.rs` (`apply_sact` at lines 1665–1713, `seia` at lines 1015–1037, `apply_infinite_range`)
- **Reference**: `host/as3/turu/host/Options.as:299-309`, `host/as3/turu/host/Combat.as:406-420`.
- **Problem**: `Options.as` re-applies `InfiniteRange` every 100 ms because AQW resets skill `range` values on every `sAct` (login and class switches). `WorldState::apply_sact` overwrites `self.active_skills[slot] = next` without re-applying `range = 20000`, and `apply_infinite_range` only updates `active_skills` (omitting `passive_skills`, which `Combat.as::infiniteRange` also sets to `20000`).
- **Fix**: Update `apply_infinite_range()` to set `"range": 20000` on every object in `self.active_skills` and `self.passive_skills`, and call it at the end of `apply_sact` and `seia` whenever `self.enabled_mods.contains("InfiniteRange")`.
- **Since 2026-12-26**: the module goes through `keep_infinite_range`, which remembers each skill's own range by slot, and `modDisable` gives them back (`end_infinite_range`), as `Options.as` does. The one-shot `infiniteRange` remembers none.

#### P0-5. Expose `world.invTree` and mirror `EnhID` to `iEnh`

- [x] **Status**: Done
- **Files**: `protocol/src/world/path.rs` (`resolve_world`, lines 220–285), `protocol/src/world/mod.rs` (`loadInventoryBig`, `initInventory`, `enhanceItemShop`, `apply_single_item_grant`)
- **Callers affected**: `scripts/core/CoreBots.ts:6927` (`getItemProperty`, `CoreAdvanced` enhancement checks), recorded in `enhance_equipped.tape.jsonl.gz` (`getGameObject("world.invTree.20664.iEnh") -> "3649"`).
- **Problem**: `world.invTree` is absent from `resolve_world`, so `world.invTree.<ItemID>.*` always resolves to `None` (`"null"`). Also, raw `loadInventoryBig` items carry `EnhID` (not `iEnh`), whereas `Game*.swf` sets `item.iEnh = item.EnhID` when building `invTree`.
- **Fix**:
  - Normalize items on `loadInventoryBig`, `initInventory`, `apply_single_item_grant`, and `enhanceItemShop` / `enhanceItemLocal` so whenever `EnhID > 0` (or `iEnh` is updated), `"iEnh"` is also present on the item object (keep `null` or omit when unenhanced so `world.invTree.15651.iEnh` on an unenhanced item returns `"null"`, matching `enhance_equipped.tape.jsonl.gz` call #359!).
  - Add `"invTree"` in `world/path.rs::resolve_world`:
    - `["invTree"]` -> object mapping `ItemID.to_string()` -> item across `items` (and `house_items` / `temp_items` if present).
    - `["invTree", id_str, rest @ ..]` -> fast lookup of `ItemID == id` in `state.items` without cloning the whole inventory, then `walk_value(item, rest)`.

#### P0-6. Support `litePreference.data.dOptions` in path router

- [x] **Status**: Done
- **Files**: `protocol/src/world/path.rs` (`resolve_key`, `resolve_path`, `set_path`, `set_key`, `delete_key`, lines 42–162), `protocol/src/world/mod.rs` (`WorldState::lite_pref`)
- **Callers affected**: `bot/src/api/lite.rs:15-34` (`bot.lite.get`, `bot.lite.set` — 20 calls in the recorded tapes).
- **Problem**: `bot/src/api/lite.rs` reads and writes nested `dOptions` keys via `getGameObjectKey("litePreference.data.dOptions", key)` and `setGameObjectKey("litePreference.data.dOptions", key, value)`. `world/path.rs` only matches `"litePreference.data"`, so `set_key("litePreference.data.dOptions", ...)` hits `_ => {}` (silent no-op) and `get_key` returns `None`.
- **Fix**: Ensure `state.lite_pref` initializes or stores `"dOptions"` as a `Value::Object` (or a dedicated `lite_doptions: BTreeMap<String, Value>`), and handle `"litePreference.data.dOptions"` (plus `litePreference.data.dOptions.<key>` in `resolve_path` / `set_path`) across `resolve_key`, `resolve_path`, `set_path`, `set_key`, and `delete_key`.

#### P0-7. Handle standalone `cmd: "sars"` rejected skill casts

- [x] **Status**: Done
- **Files**: `protocol/src/world/mod.rs` (`on_json` around line 1045, `use_skill` around lines 2425–2455)
- **Evidence**: `core_story.tape.jsonl.gz` records 5 standalone packets:
  `{"cmd": "sars", "cInf": "p:18416", "a": [], "actID": 17, "iRes": 0}` right when a monster dies before the cast lands.
- **Problem**: `use_skill` stamps `ts = now_ms` optimistically and increments `self.action_id`, without recording `actID` on the skill, and `on_json` ignores `cmd: "sars"`. When the server rejects a cast (`iRes == 0`), a long-cooldown skill stays locked on full cooldown locally.
- **Fix**:
  - In `use_skill`, record `"actID": self.action_id` (and save `OldCD` / previous `ts`, e.g. in a small per-slot array `[i64; 6]`) when casting.
  - In `on_json`, add `Some("sars")`: apply any aura/effect entries in `"a"`, and when `val_i64(data.get("iRes")) == 0` and `cInf` matches `"p:<self.uid>"`, find the skill slot whose `actID` matches `val_i64(data.get("actID"))` and restore its previous `ts` (if non-auto). Check `ct.sarsa` for `iRes == 0` entries the same way if present.

#### P0-8. Seed initial Class Points from equipped class on `loadInventoryBig`

- [x] **Status**: Done
- **Files**: `protocol/src/world/mod.rs` (`on_json("loadInventoryBig")`, lines 1052–1071)
- **Evidence**: In `core_story.tape.jsonl.gz`, `initUserData` arrives with `iCP: 0`; immediately after `loadInventoryBig` (and before `updateClass` arrives), `Game*.swf` already answers `iRank = 6, iCurCP = 33711, iCPToRank = 34300` from the equipped Class item (`bEquip == 1 && inv_cat::is_class(it)`, `iQty == 77811`).
- **Fix**: At the end of `loadInventoryBig` (and `initInventory`), if `val_i64(self.my_obj_data.get("iCP")) == 0`, look for an equipped class item (`inv_cat::is_class(it) && is_truthy_flag(it.get("bEquip"))`) and, if found, set `strClassName` (if empty) and call `self.set_class_points(val_i64(it.get("iQty")))`.

---

### P1 — Medium Discrepancies

#### P1-1. `world.monsters` and `world.players` shapes for `MonsterHud` and `PartyHealth`

- [x] **Status**: Done
- **Files**: `protocol/src/world/path.rs` (`resolve_world`, lines 220–285), `protocol/src/world/mod.rs`
- **Callers affected**:
  - `bot/src/monster_hud.rs:467-486`: calls `selectArrayObjects("world.monsters", "objData.MonMapID")` and `getGameObject("world.monsters.{index}.pMC.x")`. Currently `state.monsters` holds flat objects `{ MonMapID, ... }` without an `objData` wrapper, so `selectArrayObjects` returns `[null, ...]`. (Note: `Combat.as` / `bridge.rs` callbacks `getMonsters`, `availableMonsters`, and `getTargetMonster` use `WorldState::all_monsters()` / `available_monsters()` / `target_monster()` directly, which expect flat objects — keep those flat, and wrap `{ objData, dataLeaf, pMC }` only when resolving `world.monsters` in `path.rs`!)
  - `bot/src/skills.rs:1380-1399` (`PartyHealth` skill rule `PH<50`, `PH>50`): reads `bot.flash.get_opt("world.players")` expecting `[{ "strFrame": "...", "dataLeaf": { "intHP": ..., "intHPMax": ... } }]`. Add `"players"` to `resolve_world` projecting `state.uo_tree.values()` into that shape.

#### P1-2. Pre-connect server eligibility checks from `Servers.as`

- [x] **Status**: Done
- **Files**: `protocol/src/driver.rs` (`connect_server_entry`, lines 599–639), `protocol/src/bridge.rs` (`connectToServer`, `clickServer`)
- **Reference**: `host/as3/turu/host/Servers.as` (`connectChecked`, lines 75–115).
- **Problem**: `Servers.as` checks 7 stock `ServerList.onServerClick` conditions before opening a TCP socket, setting `active_modal_message` to the exact stock modal string so `bot/src/api/servers.rs` fails fast with a clear message instead of opening doomed sockets:
  1. `bOnline == 0` -> `"Server currently offline!"`
  2. `iCount >= iMax` -> `"Server is Full!"`
  3. `bCCOnly && server.sLang != login.sCountry` -> `"This server is restricted to a specific country."`
  4. `login.iAge < 13 && login.iUpgDays < 0 && server.iChat > 0` -> `"Ask your parent to upgrade your account in order to play on chat enabled servers."`
  5. `server.bUpg == 1 && login.iUpgDays < 0` -> `"Member Server! Do you want to Upgrade your account to access this premium server now?"`
  6. `server.iMax % 2 > 0` -> `"Testing Server! Do you want to Upgrade to a Member account to help test new game features?"`
  7. `server.iLevel > 0 && login.iEmailStatus <= 2` -> `"This server requires a confirmed email address."`
- **Fix**: Implement a pure helper `check_server_eligibility(server: &Value, login: &Value) -> Result<(), &'static str>` (tested with unit tests for all 7 cases) and run it in `connectToServer` / `clickServer` before spawning a socket session; on `Err(msg)`, set `w.active_modal_message = msg.into()` and `w.conn_detail_text = msg.into()` without connecting.

#### P1-3. `inventoryHasSpaceFor` parity with `Items.as` and `InvCat`

- [x] **Status**: Done
- **Files**: `protocol/src/world/inv_cat.rs` (`has_space_for`, lines 194–215), `protocol/src/bridge.rs` (`inventory_has_space_for`, lines 943–971)
- **Reference**: `host/as3/turu/host/Items.as:56-76`.
- **Problem**:
  1. `Items.as` calls `invCat.isFullFor(items, item, qty, slots)`, which always credits `freedBy(items, item, qty)` internally (ignoring `purchase`), whereas `inv_cat.rs:202` only calls `freed_by` when `mode == SpaceMode::Purchase`.
  2. When `outgoing` is passed (`bankSwapInv`), `inv_cat.rs:206` unconditionally adds `freed += 1` if `pool_of(out) == pool`, even if `out` is `KEPT_AT_ZERO` (`18927` Treasure Potion), not in `items`, or only partially consumed; `Items.as:73` calls `invCat.freedBy(items, outgoing, qty)`.
- **Fix**: Compute `let mut freed = freed_by(items, item, quantity);` unconditionally in `has_space_for`, and for `outgoing` add `freed_by(items, out, quantity)`.

#### P1-4. Inbound `balance`, `loadPrefs`, and `equipItem` (`objData.eqp`) updates

- [x] **Status**: Done
- **Files**: `protocol/src/world/mod.rs` (`on_json`), `protocol/src/world/path.rs` (`set_path`, `set_key`, `delete_key`)
- **Evidence & fixes**:
  1. **`cmd: "balance"`** (recorded in `core_story.tape.jsonl.gz` & `kill_farm.tape.jsonl.gz`: `{"cmd": "balance", "intGold": 40351, "intExp": 13355, "intCoins": 200, "iUpgDays": -1}`): copy present `intGold`, `intExp`, `intCoins`, `iUpgDays` fields into `self.my_obj_data`.
  2. **`cmd: "loadPrefs"`** (recorded in tapes: `{"cmd": "loadPrefs", "success": true, "result": {"costumes": {}, "loadouts": {}, "prefs": {...}}}`): `world/mod.rs:1593` checks `data.get("data")` instead of `data.pointer("/result/prefs").or_else(|| data.get("data"))`.
  3. **`cmd: "equipItem"` / `"unequipItem"` & `objData.eqp`** (recorded in `enhance_equipped.tape.jsonl.gz`: `{"cmd": "equipItem", "uid": 17903, "strES": "he", "ItemID": 20664, "sFile": "items/helms/BOHood.swf", "sLink": "BOHood", "sType": "Helm"}`): update `self.my_obj_data["eqp"][strES]` (insert `{ ItemID, sFile, sLink, sType, sMeta }` on `equipItem`, remove `strES` on `unequipItem`, and update `self.avatars.get_mut(&uid)` for other players). Also update `world/path.rs` `set_path` / `set_key` / `delete_key` so paths starting with `"world.myAvatar.objData."` traverse nested `Value::Object` maps (needed by `bot/src/cosmetics/avatar.rs:255-335`).

#### P1-5. Recompute `questTree` status after bag deductions and bank moves

- [x] **Status**: Done
- **Files**: `protocol/src/world/mod.rs` (`buyItem`, `sellItem`, `removeItem`, `bankFromInv`, `bankToInv`, `bankSwapInv` at lines 1354–1494; `maximum_quest_turn_ins` at lines 2728–2751)
- **Problem**: `refresh_quest_statuses()` runs when items arrive (`apply_single_item_grant`) and on `turnIn`, not when items leave inventory via `buyItem` (merge `turnin`), `sellItem`, `removeItem`, `bankFromInv`, `bankToInv`, or `bankSwapInv`. If a quest reached `"status": "c"` and its turn-in item is banked, sold, or spent in a merge shop, `status` stays `"c"` and `canComplete` falsely returns `true`. Also align `maximum_quest_turn_ins` with `refresh_quest_statuses` on `house_items` lookup.

#### P1-6. `walkTo` arrival event and travel pacing

- [x] **Status**: Done
- **Files**: `protocol/src/bridge.rs` (`walkTo`, lines 1039–1064), `protocol/src/world/mod.rs` (`WorldEvent`), `protocol/src/driver.rs` (`emit_flash_events`)
- **Reference**: `host/as3/turu/host/Events.as:210-221`, `bot/src/api/player.rs:341-345`.
- **Problem**: `walkTo` teleports `w.avatar_x = x; w.avatar_y = y;` synchronously and never emits `event("arrived")` (`WorldEvent::Arrived` does not exist). Add `WorldEvent::Arrived` -> `"arrived"` in `emit_flash_events` so subscribers on `Topics::ARRIVED` wake reliably (and consider whether a short distance/speed timer before setting final `(x, y)` + emitting `"arrived"` is needed if rapid `walkTo` scripts hit server movement checks).

#### P1-7. Reconcile `toggleItemEquip` in `protocol_audit.rs` and proposal docs

- [x] **Status**: Done
- **Files**: `bot/tests/protocol_audit.rs:47`, `docs/PROTOCOL_HOST_PROPOSAL.md`
- **Problem**: `host/as3/turu/host/Items.as` exports 8 callbacks (none is `toggleItemEquip`), and `host/as3/turu/host/*.as` registers 68 callbacks total (all 68 listed in `bridge.rs::CALLBACKS`). `bot/tests/protocol_audit.rs` and `docs/PROTOCOL_HOST_PROPOSAL.md` listed `toggleItemEquip` as a top-level `callGameFunction` root even though `bot/src/api/inventory.rs` sends `%xt%zm%equipItem%...%` directly and never calls it. Removed from both.

---

### P2 — Low / Headless & Rust Review Polish

#### P2-1. Avoid 1 s idle wakeups in `app/src/headless.rs::run_protocol`

- [x] **Status**: Done
- **Files**: `app/src/headless.rs:112-126` (compare `protocol/src/bin/turu_headless.rs:152-164`)
- **Problem**: `turu-headless` parks its main thread when `TURU_PERF_LOG` is unset, whereas `app/src/headless.rs::run_protocol` wakes every 1 s (`std::thread::sleep(Duration::from_secs(1))`) even when `memory_log` is `None`. Sleep for `memory_log.as_ref().map_or(Duration::from_secs(60), |(every, _)| (*every).min(Duration::from_secs(60)))` so idle `turu --headless --backend=protocol` only wakes once per minute for `release_free_memory()`.

#### P2-2. Bump `rev_temp` on `buyItem` merge deductions

- [x] **Status**: Done
- **Files**: `protocol/src/world/mod.rs:1388-1402`
- **Problem**: `buyItem` calls `self.apply_turnin_pairs(pairs)` (which can deduct from `self.temp_items`) and bumps `self.rev_items += 1`, omitting `self.rev_temp += 1` (unlike `turnIn` at line 1236). Have `apply_turnin_pairs` bump `self.rev_items` / `self.rev_temp` directly whenever it mutates the respective bag.
- **Since then**: `buyItem` no longer deducts anything (it took a merge's materials a second time); `turnIn` alone does, through the same `apply_turnin_pairs`.

#### P2-3. Pass JSON detail second argument in `emit_flash_events`

- [x] **Status**: Done
- **Files**: `protocol/src/driver.rs:195-207`, `protocol/src/world/mod.rs` (`WorldEvent`)
- **Reference**: `host/as3/turu/host/Events.as:105-107`.
- **Problem**: `Events.as` sends 2 arguments to `ExternalInterface.call("event", name, JSON.stringify(data))` (e.g. `{"present": true}`, `{"map": "battleon"}`, `{"cell": "Enter", "pad": "Spawn"}`), whereas `LiveDriverInner::emit_flash_events` passes 1 argument (`vec![Value::String(name)]`). `bot/src/events.rs` currently ignores arg 1 except for `"frames"`, so this is non-breaking today, though passing the matching JSON string keeps the bridge contract identical.

#### P2-4. Resolve `world.myAvatar.target` when targeting a player

- [x] **Status**: Done
- **Files**: `protocol/src/world/path.rs:308-321`
- **Problem**: `resolve_my_avatar` `"target"` only checks `state.target_mon_map_id`, returning `None` (`null`) when `attackPlayer` set `state.target_player_uid`. Fall back to `state.target_player_uid` (wrapping `{ "npcType": "player", "objData": avatar, "dataLeaf": leaf }`, and `"npcType": "monster"` for monster targets).

---

## Verification checklist for every change

Run these before finishing any task in `protocol/` or `app/src/headless.rs`:

```bash
# Format & lint (zero warnings required by AGENTS.md)
cargo fmt -p turu_protocol -- --check
cargo clippy -p turu_protocol --no-deps --all-targets -- -D warnings -A clippy::redundant_clone

# Unit, tape-parity, and loopback driver tests
cargo test -p turu_protocol

# Verify standalone binary and workspace integration
cargo build -p turu_protocol --bin turu-headless
cargo test -p turu_bot --test protocol_audit
```

If `app/src/headless.rs` was touched, also run the full workspace clippy/test command from
`AGENTS.md` (`--no-default-features --features turu/software_video,turu/external_video,turu/lzma,turu/jpegxr,turu/fontconfig-dlopen`).
