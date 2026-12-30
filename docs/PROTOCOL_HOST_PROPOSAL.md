# Proposal: a Flashless protocol host for headless Turu

Status (2026-12-21): **M0–M4 and all 19 audited parity items (`P0-1`–`P2-4`) built and merged on
`main`** (design reviewed by Gemini 4 Neon (Medium); each milestone reviewed to `VERDICT: CLEAN`;
see "Review log"). Remaining verification: live soak/relogin runs on `Twig`.
Touches crate `protocol/` (`turu_protocol`, standalone `turu-headless` binary), `frontend/`
(`map_pads.rs` tag 86 extension), `app/src/headless.rs`, `bot/src/host.rs`, `bot/src/flash.rs`,
`Dockerfile`, and `docs/HEADLESS.md`.
Reference: `docs/PROTOCOL_HOST_HANDOVER.md` (traps, invariants, and verification checklist),
`docs/ARCHITECTURE.md`, `docs/HEADLESS.md`, `docs/HOST_SWF_PROPOSAL.md`, `docs/VIBESKUA_SPEC.md`,
`docs/REPLAY_TESTS_PROPOSAL.md`.

## The problem

Turu's `--headless` mode (`app/src/headless.rs`) runs without a display, GPU, or Xvfb, but it still
embeds and runs **Ruffle** (`Player` + `NullRenderer` + `NullUiBackend`) executing `turu.swf`,
AQW's live `Game*.swf`, and every map SWF the bot visits at 2 FPS.

That buys full fidelity—AQW's own ActionScript runs—at a steep cost for unattended servers,
containers, and multi-account farms:

- **Memory and binary weight.** Each headless instance carries Ruffle's AVM2 VM, GC heap, SWF
  decompression/parsing, and loaded movie graphs (hundreds of MB per process), plus native
  dependencies (`libasound2`, `libfontconfig1`, `libfreetype6`) and long build times from `ruffle/`.
- **Ruffle-specific failure modes.** Uncaught AVM2 errors, GC retention across map changes, and
  SWF loader quirks still affect headless farms even though nobody is watching the stage.
- **One-account-per-heavy-process scaling.** Running 6–10 accounts on a small VPS or Docker host
  is bounded by Ruffle's per-process RAM rather than by `turu_bot` or QuickJS.

Meanwhile, `turu_bot` (`bot/`) already has **zero dependency on Ruffle**. Its entire game boundary
is a single trait, `FlashHost` (`bot/src/host.rs`), plus inbound callbacks (`Bot::on_flash_call`,
`Bot::on_socket`, `Bot::on_socket_closed`). On Ruffle builds, `turu_bot` already derives much of
its state (drops, chat, guild, kills, quests, map changes) directly from socket packets
(`player_packets() == true`).

## Goals and non-goals

Goals:

- **Run `turu_bot` and the full `turu-scripts` library without Flash or Ruffle** by implementing
  `FlashHost` over a native Rust AQW wire-protocol client and an in-memory model of AQW's client
  state (`turu_protocol`).
- **Keep `turu_bot` unchanged at the API boundary.** Scripts (`bot/js/turu.ts`), `api/*.rs`,
  `control_api.rs`, `monitor/`, `butler/`, `army.rs`, `scheduler.rs`, and `turu-mcp` work without
  knowing whether the host is Ruffle or `turu_protocol`.
- **Small footprint.** Target ~15–40 MB RSS per account (plus QuickJS while a script runs), minimal
  idle CPU, and a standalone binary / Docker image that does not link `ruffle_core`, `wgpu`,
  `cpal`, or fontconfig.
- **Static SWF inspection where maps need it.** Reuse and extend Turu's existing `swf` + AVM2
  bytecode readers (`frontend/src/map_items.rs`, `frontend/src/map_pads.rs`) to read cell labels,
  pads, doors, map items, and the live client's `vParam` version without executing Flash.
- **Verifiable parity.** Validate callback answers and packet state transitions against Turu's
  recorded session tapes (`bot/tests/tapes/`), `turu_bot`'s unit/draft tests, and live checks on a
  quiet server (`Twig`).

Non-goals:

- **Replacing Ruffle or Turu Mas (AIR).** Windowed play, interactive login, Grid View, Cosmetics
  rendering, and fallback for unusual or newly added scripted maps stay on Ruffle / AIR. The
  protocol host is an opt-in headless backend (`--headless --backend=protocol` and later a
  standalone `turu-headless` binary).
- **Executing arbitrary map ActionScript.** We will not build a general AVM2 interpreter. Map-side
  triggers that cannot be inferred statically from bytecode are handled explicitly via a small,
  inspectable hook table and logged when an unhandled map event arrives.
- **Multi-account multiplexing inside one `Bot` instance in v1.** Each account still gets its own
  `Bot` + `ProtocolHost` (one lightweight process per account, matching `docs/HEADLESS.md`).
- **Changing VibeSkua / Turu script semantics.** Delays, `World.lock` cooldowns, and packet formats
  follow AQW's live client and `docs/VIBESKUA_SPEC.md`.

## Architecture

```
  turu-headless (or `turu --headless --backend=protocol`)
   ├─ turu_frontend (default-features = false: startup, control API, monitor, game_files, map_items/map_pads)
   ├─ turu_bot::Bot           (unchanged: QuickJS, api/*, control_api, monitor, butler, army)
   │     │ FlashHost::call / loaded_swf          ▲ Bot::on_socket / on_socket_closed / on_flash_call
   │     ▼                                       │
   └─ turu_protocol::ProtocolHost (Arc<dyn FlashHost>)
         ├─ auth.rs           HTTPS login (`api/login/now`), server list (`api/data/servers`),
         │                    `api/data/gameversion` + `Game*.swf` `vParam` extraction
         ├─ socket.rs         Dedicated Tokio runtime + session actor: TCP SmartFoxServer client,
         │                    NUL framing, CaptureProxy + `turu_bot::capture::unpack`, adaptive
         │                    outbound pacing, priority queue, AFK postpone, liveness, aggro timers
         ├─ world/            In-memory AQW client state (avatars, uoTree, monTree, questTree,
         │                    inventory/temp/house/bank + AQW 5.0 pools, shops, actions/skills,
         │                    auras, cooldowns/haste/GCD, World.lock, synthetic UI/static state)
         ├─ bridge.rs         `turu.swf` callback surface + `hostInfo` + `getGameObject` /
         │                    `setGameObject` / `callGameFunction` / `getMany` / event wakes
         └─ swf_meta.rs       Async cached map SWF fetcher + static `swf` readers (cells, pads,
                              doors, map items, `mtcid` pads, static map-hook extractor)
```

### Crate layout and dependencies

1. **New crate `protocol/` (`turu_protocol`):**
   - Depends on `turu_bot`, `turu_frontend = { path = "../frontend", default-features = false }`
     (or a small `swf_scan` crate if `turu_protocol` should sit below `turu_frontend`), `tokio`,
     `reqwest` (reusing `turu_bot`'s `native-tls` / `rustls-tls` feature split), `serde`,
     `serde_json`, `swf = { path = "../ruffle/swf", default-features = false, features = ["flate2", "lzma"] }`,
     `parking_lot`, `tracing`.
   - **Zero dependency on `ruffle_core`, `wgpu`, `egui`, `winit`, `cpal`, or fontconfig.**
     `ruffle/swf` is pure Rust with no `ruffle_core` dependency; CI checks that `turu_protocol`
     (and `turu-headless`) never pull in `ruffle_core`.
   - Note for `Dockerfile.headless`: because `swf` and `http-cache` are path dependencies inside
     `ruffle/`, the Docker build context keeps `ruffle/swf` (and `ruffle/http-cache` via
     `turu_frontend`), without compiling `ruffle_core` or any renderer/audio crates.

2. **Reusing `turu_frontend` (`default-features = false`):**
   - `turu_frontend` already builds without `ruffle_core`, `wgpu`, `cpal`, `egui`, `winit`, or
     fontconfig (used by `turu_shell` and `air/ane/rust`).
   - It already owns the headless plumbing (`configure_startup`, `start_api`,
     `start_headless_monitor_election`, `start_monitor`, `start_updates`, `shut_down`,
     `game_files::cache()`, `map_items`, `map_pads`, and `reads::set_script_repo` /
     `set_map_item_scanner`).
   - Having `turu-headless` depend on `turu_frontend (default-features = false)` + `turu_protocol`
     reuses all of that without duplication.

3. **Entry point:**
   - **M1–M3:** Behind `--headless --backend=protocol` in `app/` (defaulting to `ruffle` until
     proven) so existing scripts, flags, control API, monitor, and systemd units work identically.
   - **M4:** Add a standalone `turu-headless` binary target linking only `turu_frontend`
     (`default-features = false`) + `turu_bot` + `turu_protocol`, plus a slim Docker build target.

## Detailed design

### 1. Authentication, version discovery, and SmartFoxServer transport

1. **Client version (`vParam`) discovery (`auth.rs`):**
   - Fetch `https://game.aq.com/game/api/data/gameversion` (with `turu_bot::GAME_USER_AGENT`) to get
     `sFile` (e.g., `Game4000r1.swf`).
   - Download `https://game.aq.com/game/gamefiles/<sFile>` through the shared game-files cache
     (`<data>/cache/gamefiles/`) so restarts skip the download.
   - Decompress via `swf::decompress_swf` (with `flate2` and `lzma` enabled so both `CWS` and
     `ZWS` SWFs work) and read `Game.vParam` from the `DoAbc`/`DoAbc2` tags: inspect ABC
     class/instance `TraitKind::Slot` default string values first, falling back to `cinit`/`iinit`
     bytecode `PushString`/`SetProperty` pairs. Persist the last known version in
     `<data>/protocol-version.json` as an offline fallback.
   - Re-check on startup and if the server rejects a login with `apiKO` or stalls after
     `loginResponse`.

2. **HTTP login & server list (`auth.rs`):**
   - `POST https://game.aq.com/game/api/login/now?ran=<rand>` with `application/x-www-form-urlencoded`
     form body (`user`, `pass`, `option=1`, matching Flash's `URLVariables`), `User-Agent:
     turu_bot::GAME_USER_AGENT` (required to pass Cloudflare), `Referer:
     https://game.aq.com/game/gamefiles/`, and `X-Requested-With`.
   - Returns `{ login: { bSuccess, sToken, unm, userid, iLevel, iUpgDays, ... }, servers: [...] }`.
   - `GET https://game.aq.com/game/api/data/servers` (short TTL cache) for server list queries when
     not logging in.

3. **TCP SmartFoxServer session (`socket.rs`):**
   - Connect to `(sIP, iPort)` with `TCP_NODELAY` and TCP keepalive; assign a monotonically
     increasing `socket_id: u64` per connection.
   - Handshake:
     1. Send `<msg t='sys'><body action='verChk' r='0'><ver v='166' rs='1' /></body></msg>\0`.
     2. On `apiOK`, send `<msg t='sys'><body action='login' r='0'><login z='zone_master'><nick><![CDATA[SPIDER#0001~<user>~<vParam>]]></nick><pword><![CDATA[<sToken>]]></pword></login></body></msg>\0`.
     3. On `%xt%loginResponse%-1%true%<uid>%...`, wait ~700 ms (matching the game client) and send
        `%xt%zm%firstJoin%1%\0`, then the empty ignore list,
        `%xt%zm%cmd%1%ignoreList%$clearAll%\0`.
     4. On `logKO` or `loginResponse` with `false`, update synthetic modal/connection state
        (`mcConnDetail.txtDetail.text`, active modal message, `mcLogin.warning.visible` if kicked)
        so `bot/src/api/servers.rs` distinguishes server-full, invalid credentials, bans, and kicks
        identically to Flash.
   - **Framing, `CaptureProxy`, and `Bot::on_socket` contract:**
     - `ProtocolHost::player_packets()` returns `true`.
     - Reuse `turu_bot::capture::unpack` (no duplicate decompression implementation).
     - **Inbound pipeline** per `\0`-delimited frame (max frame size 16 MiB):
       1. Strip `\0` to get raw wire bytes (still `'Z'`-compressed if AQW 5.0 compressed it).
       2. Run `bot.capture.process(raw, false)` (`bot/src/capture.rs`), which unpacks internally,
          runs Diagnostics > Interceptor edit/drop rules, and repacks if edited. If it returns
          `None` (dropped), stop here.
       3. Unpack `kept` via `turu_bot::capture::unpack`, parse into `Packet::Sys | Packet::Xt | Packet::Json`,
          and update `WorldState` under the actor's write lock.
       4. Release the `WorldState` write lock.
       5. Forward `kept` **with its trailing `\0` restored** to
          `bot.on_socket(socket_id, Direction::Received, &framed)` synchronously in packet order
          (`SocketBuffers::messages` in `bot/src/player_packets.rs` splits on `\0` and unpacks
          internally).
     - **Outbound pipeline** per packet:
       1. Run `bot.capture.process(raw, true)`. If dropped (`None`), stop here.
       2. Update `WorldState` (`on_outgoing`), write `kept + b"\0"` to TCP, release lock, and call
          `bot.on_socket(socket_id, Direction::Sent, &framed)`.
     - **Disconnect:** Call `bot.on_socket_closed(socket_id)` so `SocketBuffers` and `bot.guild`
       clean up cleanly.
     - **`sendClientPacket(packet, type)`:** Inject locally into the inbound parser (`WorldState` +
       `bot.on_socket(..., Received, ...)`) without touching TCP.
   - **Adaptive outbound pacing & priority:**
     - No flat 220 ms floor during normal play (which would conflict with `AggroMonsters` at 250 ms
       + `restRequest` at 1200 ms + combat/drops/turn-ins). Normal sends rely on `World.lock`,
       skill GCD, and `aggroMon` deduplication, with light burst smoothing only.
     - On a server `"Please slow down"` / `"too soon"` message, refund the refused skill cooldown
       and widen the outbound send gap to 220–500 ms for 30 s.
     - Priority lanes:
       - **High priority (front of queue):** consumable/scroll casts (`gar` with `i1>`, e.g. taunt
         scrolls in ultras) and movement (`mv`, replacing any stale queued `mv`).
       - **Deduplicated:** `aggroMon` coalesces to at most one queued entry and drops identical
         repeats within 2 s.
       - **Bounded queue:** cap at 60 entries, dropping filler (`aggroMon`, `mv`) first if
         backlogged, logging any drop.
   - **AFK, aggro timers & liveness:**
     - Clear AFK (`%xt%zm%afk%1%false%`) automatically before action packets when `dataLeaf.afk`
       is true, and when `uotls` sets `afk:true`.
     - Active module timers inside the session actor: `modEnable("AggroMonsters")` and
       `modEnable("AggroAllMonsters")` send `aggroMon` every 250 ms (matching `Options.as`),
       respecting `aggroMon` deduplication.
     - Liveness watchdog: if a reply-expecting request (`tfer`, `getQuests`, `acceptQuest`,
       `loadShop`, `loadBank`, `tryQuestComplete`, `buyItem`, `sellItem`, `bankFromInv`,
       `bankToInv`, `retrieveUserData`) receives zero inbound traffic for 25 s, send a
       `retrieveUserData` probe; if silent for another 10 s, close the socket and emit
       `ConnectionLost` so `turu_bot`'s auto-relogin takes over. This is for servers without
       connection resume: with it, the session pings after 4 s of silence and reconnects after
       8 s (`resume.rs`; `docs/PROTOCOL_HOST_HANDOVER.md`, "Traps & invariants").

### 2. In-memory AQW world model (`world/`)

`WorldState` is a strongly typed Rust struct hierarchy updated deterministically on every inbound
and outbound packet before the packet is forwarded to `turu_bot`, using an injectable `Clock`
trait (real Unix epoch ms in production; virtual/tape time in tests):

| Subsystem | Source packets | Key state & rules |
|---|---|---|
| **Session & Login** | `apiOK`, `loginResponse`, `initUserData`, `stu`, `multiLoginWarning`, `logoutWarning` | `sfc.isConnected`, `sfc.myUserId`, `sfc.myUserName`, `loginInfo`, `objLogin`, `objServerInfo`, `serverIP`, `serialCmd.servers`, kick/warning state (`isKicked`), `loaded` readiness. |
| **Map & Cells** | `moveToArea`, `joinOK`, `gtc`, `dungeonMTC`, `mtcid`, `exitArea`, outbound `moveToCell` | `strMapName`, `strAreaName`, `curRoom`, `areaId`, `strFrame`, `strPad`, `mapLoadInProgress`, `map.currentScene.labels` (from `swf_meta`), `uoTree` (players by lowercase name), `avatars` by UID. |
| **Monsters** | `moveToArea` (`monmap`, `mondef`, `monBranch`), `mtls`, `ct`, `cb`, `respawnMon`, `spcs` | `monTree` (live HP/state/auras by `MonMapID`), `monsters` list, cell membership, target clearing on death or phase swap (`spcs`). |
| **Combat, Skills & Auras** | `sAct`, `stu`, `ct`, `cb`, `aura+`, `aura-`, `aura--`, `aura++`, `aura=`, `clearAuras`, `server` ("slow down") | `actions.active` (slots 0–5: `aa`, `a1`–`a4`, `i1` potion/scroll), `actions.passive`, GCD (`GCDTS`/`GCD`), haste-adjusted per-skill cooldowns (`$HASTE` from `stu` + aura haste modifiers capped at AQW's 50% haste cap; `canUseSkill`, `useSkill` → `gar` packet, cooldown refund on server refusal), and **dual aura models**: `leaf.auras` (accurate Unix-ms `ts` + `dur` for `expiresAt` on refresh) and AQW 5.0 `leaf.hudAuras` (stack counts `n`, `remaining`, `seq`, `persist`, `desc` for `GetAuraSnapshots` / `getAuraStacks`). |
| **Party** | `pi`, `pa`, `pr`, `pl`, `ps`, `loadPrefs` | `world.partyMembers`, `world.partyOwner`, and `uoPref.bParty` (used by party/temple-shrine scripts). |
| **Inventory, Bank & Pools** | `loadInventoryBig`, `initInventory`, `loadHouseInventory`, `loadBank`, `addItems`, `getDrop`, `dropItem`, `turnIn`, `buyItem`, `sellItem`, `removeItem`, `bankFromInv`, `bankToInv`, `bankSwapInv`, `equipItem`, `unequipItem`, `wearItem`, `unwearItem`, `updateClass`, `addGoldExp` | `myAvatar.items`, `tempitems`, `houseitems`, `bankinfo.items`, `factions` + rank calculation (`RANK_POINTS`), equipped flags (`bEquip`), class points (`iCP`/`iQty`), stack-grant lag handling (`iQtyNow` vs held), AQW 5.0 4-pool slot accounting (`class`, `misc`, `house`, `bag`, `iBagSlots`, `iMiscSlots`, `iHouseSlots`). |
| **Quests** | `getQuests`, `getQuests2`, `acceptQuest`, `ccqr`, `turnIn`, `initUserData` (`strQuests`, `ia0`, `ia1`) | `questTree` (preserving quest requirement order), `status = "p"` tracking, quest progress slot base-36 encoding (`strQuests`, `getQuestValue`, `isQuestInProgress`, `isQuestComplete`, `maximumQuestTurnIns`), quest-fetch dedup timer. |
| **Shops** | `loadShop`, `loadHairShop`, `buyItem`, `sellItem`, `enhanceItemShop`, `enhanceItemLocal` | `shopinfo`, `hairshopinfo`, `buyItemByName`/`ByID`, `getUnmetPurchaseRequirements` (quest prereqs, merge materials, tokens). |
| **Client-side locks & options** | `World.lock` table, `litePreference`, `userPreference` | Per-action cooldowns with `ts` in **Unix epoch ms** (`bot/src/api/wait.rs` compares against `Utc::now().timestamp_millis()`): `tfer` 3000 ms, `loadShop` 3000 ms, `equipItem` 1500 ms, `acceptQuest` 1000 ms, `tryQuestComplete` 1250 ms, `rest` 1900 ms, etc.; option flags (`infiniteRange`, `untargetDead`, `untargetSelf`, `disableDeathAd`, `killLag`). |

#### Synthetic UI & static-class state

`turu_bot`'s login, relogin, map, and stuck-loading code (`api/servers.rs`, `api/player.rs`,
`api/map.rs`, `background.rs`) polls specific Flash display-object and static-class paths.
`WorldState` projects these deterministically across connection phases:

| Path (or call) | Login / Server list | Connecting / Loading map | In-world | Disconnected / Error |
|---|---|---|---|---|
| `mcLogin.visible` | `true` | `false` | `false` | `true` after `gotoAndPlay("Login")` / logout |
| `mcLogin.sl.iList` / `.numChildren` | non-null / `servers.len()` | `null` / `0` | `null` / `0` | `null` / `0` |
| `mcLogin.warning.visible` (`isKicked`) | `false` | `false` | `false` | `true` on kick / `multiLoginWarning` |
| `mcConnDetail.stage` | `null` | non-null | `null` | non-null while showing error text |
| `mcConnDetail.txtDetail.text` | `""` | `"Connecting..."` / `"Loading map..."` | `""` | `"Connection has been lost..."`, `"Server is full"`, `"banned"`, etc. |
| `getActiveModalMessage()` | `""` | `""` | `""` | Server-full / lockout / ban notice text |
| `ui.mcInterface.areaList.title.t1.text` | `""` | `""` | `strAreaName` (e.g. `"battleon-1"`) | `""` |
| `ui.mcPopup.currentLabel` | `""` | `""` | `"Bank"` after `loadBank` / `world.toggleBank`, else `"Init"` / `""` | `""` |
| `ui.monsterIcon.redX.visible` | `false` | `false` | Boolean toggled by `world.toggleMonsters` | `false` |
| `world.myAvatar.pMC.artLoaded()` | `false` | `false` | `true` once `initUserData` + `moveToArea` arrive | `false` |
| Static paths (`getGameObjectS`): `loginInfo.strUsername`, `loginInfo.strPassword`, `objLogin.iUpgDays`, `objServerInfo.sName`, `serverIP` | Set by `login()` | Set by `connectTo()` / `clickServer()` | Maintained live | Retained for relogin until overwritten |

### 3. Implementing `FlashHost` and `hostInfo` (`bridge.rs`)

`ProtocolHost` implements `turu_bot::host::FlashHost`:

- **`hostInfo()`:** Returns `{ name: "turu-protocol", version: 11, features: ["errors", "packetCapture", "events"], callbacks: [...] }` listing the **exact 68 `expose()` callbacks** from `host/as3/turu/host/*.as` (checked by `bot/tests/protocol_audit.rs`) so `Flash::call` never fails with `BotError::NotInHostSwf`:
  - **Core (`Main.as`, `GameCalls.as`):** `hostInfo`, `loadClient`, `setBackgroundValues`,
    `setPacketCapture`, `catchPackets`, `isNull`, `getGameObject`, `getGameObjectS`,
    `getGameObjectKey`, `setGameObject`, `setGameObjectKey`, `deleteGameObjectKey`,
    `getArrayObject`, `selectArrayObjects`, `selectArrayObjectsWhere`, `getMany`,
    `callGameFunction`, `callGameFunction0`, `sendClientPacket`.
  - **Combat & Auras (`Combat.as`, `Auras.as`):** `snapshot`, `availableMonsters`, `getMonsters`,
    `getTargetMonster`, `attackMonsterName`, `attackMonsterID`, `attackPlayer`, `canUseSkill`,
    `useSkill`, `infiniteRange`, `magnetize`, `untargetSelf`, `HasAnyActiveAura`, `GetAurasValue`,
    `GetPlayerAura`, `GetMonsterAuraByName`, `GetMonsterAuraByID`, `GetAuraSnapshots`,
    `GetAuraIcon`.
  - **Items & World (`Items.as`, `World.as`):** `buyItemByName`, `buyItemByID`,
    `hasInventoryCategories`, `inventoryBagUsedSlots`, `isFavoriteItem`, `inventoryHasSpaceFor`,
    `getUnmetPurchaseRequirements`, `rejectExcept`, `isLoggedIn`, `isKicked`, `walkTo`,
    `getAvatar`, `gender`, `jumpCorrectRoom`, `questStates`, `getActiveModalMessage`.
  - **Servers (`Servers.as`):** `clickServer`, `connectToServer`, `killLoginModals`,
    `resetConnectionState`, `loadPolicyFile`, `loadPolicyFiles`.
  - **Options, Events & Levers (`Options.as`, `Events.as`, `Levers.as`):** `modEnable`,
    `modDisable`, `keepWalkSpeed`, `disableDeathAd`, `skipCutscenes`, `killLag`, `setFrameReport`,
    `setLever` (plus any event-subscription callbacks in `Events.as`).
  - **Active vs no-op distinction:** `modEnable`/`modDisable` are **active** for `AggroMonsters`,
    `AggroAllMonsters`, `InfiniteRange`, and `UntargetLite`; `killLag`, `skipCutscenes`,
    `disableDeathAd`, `setBackgroundValues`, `setPacketCapture`, `catchPackets`, `loadPolicyFile`,
    `loadPolicyFiles`, `setFrameReport`, and `setLever` are clean no-ops / flag updates.
  - **`callGameFunction` dispatch:** Includes `login`, `logout`, `connectTo`, `gotoAndPlay`,
    `showCharPage`, `sfc.sendString`, `sfc.sendJson`, `world.*` actions, and clean
    `"null"` no-ops for visual-only functions called by Cosmetics/Butler (`world.myAvatar.unloadMovieAtES`,
    `world.destroyPet`, `world.destroyPetMC`, `world.myAvatar.unloadPet`,
    `world.myAvatar.pMC.updateColor`, `world.myAvatar.pMC.draw`; `world.toggleMonsters` flips
    `ui.monsterIcon.redX.visible` so scripts that check it do not loop).
- **Startup lifecycle (matching `bot/src/events.rs` & `bot/src/background.rs`):**
  1. `ProtocolHost::start` emits `Bot::on_flash_call("requestLoadGame", &[])`.
  2. `turu_bot`'s `Turu Startup` thread receives `Work::LoadClient`, calls `ask_host_info()`,
     `setPacketCapture(false)`, and `loadClient(fps)`.
  3. Inside `loadClient`, `ProtocolHost` ensures `vParam` is loaded (using cache or fetching
     `gameversion` + `Game*.swf`), then emits `Bot::on_flash_call("loaded", &[])` (skipping
     `pre-load` so `background.rs` does not sleep 1 s for visual background setup).
  4. `loaded` triggers `bot/src/startup.rs` (`--user`/`--password`/`--server` → `ensure_relogin`
     → `--run-script`).
- **`loaded_swf(path)`:** Returns the cached uncompressed bytes of the map SWF fetched by
  `swf_meta.rs`, so Grabber > GetMap Item IDs and `/map?items=1` in the control API work
  identically to Ruffle.
- **Event wakes (`Events.as` parity):** Directly triggers `Bot::on_flash_call("event", ...)` on
  `moveToArea`, cell changes, shop/bank loads, and login completion so M5a's event-driven waits
  wake immediately without polling.

### 4. Static SWF metadata and map-specific ActionScript (`swf_meta.rs`)

Without Flash, two things normally come from the map SWF:

1. **Cells, pads, doors, and map items (solved dynamically via `swf`):**
   - On `moveToArea` (`strMapFileName`), spawn an async fetch of
     `https://game.aq.com/game/gamefiles/maps/<file>` through `turu_frontend::game_files` (shared
     disk cache).
   - Parse cells and pads using `turu_frontend::map_pads` (extended in M0/M3 to also read
     `DefineSceneAndFrameLabelData` tag 86 alongside `FrameLabel` tag 43) to populate
     `world.map.currentScene.labels` and `jumpCorrectRoom`'s pad lookup.
   - `moveToArea` never blocks on the download; if a script reads `world.map.currentScene.labels`
     or calls `jumpCorrectRoom` before the fetch finishes, the caller awaits a cloned
     `watch::Receiver` **outside any `WorldState` lock**, with a bounded timeout shorter than
     `HostError::Timeout`.

2. **Map-specific AS3 hooks:**
   - A small subset of AQW maps embed custom ActionScript triggered by server events:
     - `mtcid` (`World.moveToCellByIDb(tID)`): server moves the player through a numbered pad ID
       (e.g., `/bludrutbrawl`, `/dagepvp`); the client follows without sending `moveToCell`.
     - `playerDeath` / `eventTrigger` / cell-entry triggers that call `world.getMapItem(id)` when a
       quest is in progress (e.g., `/firewar`).
   - **Two-layer strategy:**
     - **Layer 1 (static bytecode extraction):** Extend `map_items`/`map_pads` to extract `mtcid`
       pad mappings and simple `isQuestInProgress(q)` → `getMapItem(id)` hooks from `DoAbc` tags.
     - **Layer 2 (data-driven fallback table + loud logging):** Ship an embedded default
       `map-hooks.json` (overridable in `<data>/map-hooks.json`) for complex map triggers. Log
       unhandled map-script packets (`mtcid` with unknown `tID`, `dungeonCompleted`, custom `event`
       triggers) once per map so gaps surface immediately.

### 5. Threading and locking model

- **Dedicated Tokio runtime:** `ProtocolHost` owns a single background Tokio runtime thread (never
  calls `blocking_recv` or `block_on` on a caller's Tokio runtime).
- **Single-writer actor + lock-free/RwLock pure reads:**
  - The **session actor** on that runtime is the **sole writer** of `WorldState`. It owns the TCP
    socket, outbound pacing queue, liveness watchdog, and `AggroMonsters`/`AggroAllMonsters`
    timers.
  - **Pure reads** (`getGameObject`, `getMany`, `isLoggedIn`, `canUseSkill`, `snapshot`, etc.) read
    directly from `Arc<RwLock<WorldState>>` without hopping to the actor—sub-microsecond latency
    and zero write-write races.
  - **Mutating calls** (`useSkill`, `callGameFunction` that sends packets or mutates state,
    `setGameObject`, `modEnable`/`modDisable`, `login`, `connectToServer`, `clickServer`) send a
    command to the session actor over a bounded channel and wait on a `std::sync::mpsc` /
    `oneshot` reply with `HostError::Timeout`. Because the actor serializes inbound packets and
    mutating calls, there is zero interleaving between e.g. `useSkill` and `moveToArea`/`logout`.
- **Ordered, deadlock-free inbound dispatch:**
  - On each inbound packet, the session actor acquires `WorldState.write()`, applies the state
    transition, **drops the write guard**, and then calls `bot.on_socket(...)` and any
    `bot.on_flash_call(...)` **synchronously in packet order**.
  - This is deadlock-free because `CLAUDE.md` guarantees `Bot::on_flash_call` and `Bot::on_socket`
    never block or call Flash, and it guarantees `turu_bot`'s `Work` / `Topics` wakes always see
    the updated `WorldState` in exact packet order.

### 6. Path resolution (`getGameObject` / `setGameObject` / `callGameFunction`)

- Keep **strongly typed structs** for `WorldState` (zero-allocation updates on high-frequency
  combat ticks `ct`/`cb`/`uotls`/`mtls`).
- Implement a **typed path router** (`resolve_path(&WorldState, &str) -> Option<Value>`) matching
  known path prefixes (`world.myAvatar.*`, `world.uoTree.*`, `world.monTree.*`,
  `world.questTree.*`, `world.shopinfo.*`, `world.bankinfo.*`, `world.actions.*`, `world.map.*`,
  `mcLogin.*`, `mcConnDetail.*`, `ui.mcInterface.*`, `ui.mcPopup.*`, `ui.monsterIcon.*`,
  `stage.*`, `loaderInfo.*`, `uoPref.*`, `litePreference.*`, `userPreference.*`,
  `sfc.*`, `loginInfo.*`, `objLogin.*`, `objServerInfo.*`, `serialCmd.*`, `serverIP`) and
  serializing only the requested leaf or subtree.
- **Revision-cached big reads:** `world.myAvatar.items`, `world.bankinfo.items`, `world.questTree`,
  and `world.shopinfo` (40–210 KB of JSON) carry per-subsystem `u64` revision counters bumped only
  by packets/calls that mutate that subsystem, caching the serialized JSON string until the
  revision moves.
- **Unknown paths:** Log once per path at `debug`/`warn` and return `"null"` (matching `turu.swf`'s
  `quiet` read semantics).

## Risks, trade-offs, and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| **AQW wire protocol or client changes** (new packet compression, login header, `InvCat` rule) | Protocol host breaks until updated, while Ruffle keeps working | Dynamic `vParam` extraction from `Game*.swf`; clear error logging on `apiKO` / unknown packet framing; keep Ruffle `--headless` as fallback. |
| **Subtle state drift** (inventory stack count, quest status, skill cooldowns, target clearing) | Scripts loop forever or stall waiting on a condition | Port exact rules from AQW's client & `docs/VIBESKUA_SPEC.md`; tape-driven parity tests + static audit over `bot/src/` and `scripts/`. |
| **Map-specific AS3 triggers** | Certain story/boss quests stall because the map SWF never ran | Static AVM2 scan (`map_items`/`map_pads`) for `mtcid` + `getMapItem` hooks, plus embedded `map-hooks.json` and one-time warning logs on unhandled map events. |
| **Server rate limiting / anti-bot heuristics** | `"Please slow down"` kicks or disconnects | Mirror AQW's `World.lock` cooldowns, adaptive outbound backoff on slow-down warnings, `afkPostpone`, and `turu_bot::GAME_USER_AGENT`. |
| **Maintenance burden of a second host** | Every new `turu.swf` callback needs a `turu_protocol` counterpart | `hostInfo.callbacks` contract + CI test checking that every callback `host/as3/` exposes (and `bot/src/` calls) is implemented in `protocol/src/bridge.rs`. |

## Milestones

Each milestone is independently testable and leaves existing Ruffle / Android / Turu Mas builds
untouched.

- **M0 — Static audit & `map_pads` tag-86 extension (implemented):**
  - Added `bot/tests/protocol_audit.rs` (registered in `bot/tests/main.rs`) checking that:
    - every literal callback in `bot/src/` is among the **68** `expose()` callbacks in
      `host/as3/turu/host/*.as`;
    - every literal Flash path / `call_game_function` / `get_many` path in `bot/src/` starts with
      a documented root (`KNOWN_ROOTS`, including `stage.frameRate`, `stage.quality`,
      `ui.mcFPS.visible`);
    - `bot/src/` has zero hardcoded `host_info().name == "turu"` checks.
  - Audited `sfc.send*`: only `sfc.sendString` (`bot/src/flash.rs`, `bot/src/api/send.rs`) and
    `sfc.sendJson` (`bot/src/spammer.rs`) are used; zero `sfc.sendXt` callers exist in `bot/src/`
    or `scripts/`.
  - Extended `frontend/src/map_pads.rs` to parse `DefineSceneAndFrameLabelData` (tag 86) alongside
    `FrameLabel` (tag 43), deduplicating identical labels per frame and skipping empty labels.

- **M1 — `turu_protocol` transport & login (done on `protocol-m1`; live check on `Twig` to do):**
  - Implement `auth.rs` (`gameversion`, ABC `TraitKind::Slot` + bytecode `vParam` extraction from
    `Game*.swf`, `api/login/now` form-encoded with `GAME_USER_AGENT`, `api/data/servers`) and `socket.rs`
    (dedicated Tokio actor, SmartFox handshake, NUL framing, `CaptureProxy` + `capture::unpack` +
    `Bot::on_socket` / `on_socket_closed`, adaptive pacing, liveness probe, `AggroMonsters` timers).
  - Unit tests against an in-process fake SmartFox TCP server (login, compressed packets, slow-down
    backoff, interceptor edit/drop, disconnect/relogin, `apiKO`).
  - Live check on a quiet server (`Twig`): connect, `firstJoin`, receive `moveToArea` +
    `initUserData` + `loadInventoryBig`, disconnect cleanly.

- **M2 — `WorldState` + `FlashHost` bridge (done on `protocol-m2`; `TURU_TAPE_FROM_START=1` tape on `Twig` to do):**
  - Implement `world/` (including synthetic UI/static state and injectable Unix-ms `Clock`) and
    `bridge.rs` (all 68 `turu.swf` callbacks, `hostInfo`, typed path router, revision-cached big
    reads, event wakes, Cosmetics/Butler visual no-ops).
  - **Tape-driven parity tests:** feed socket packets from `bot/tests/tapes/*.tape.jsonl.gz` into
    `ProtocolHost` using a virtual clock (`Header.started_unix_ms + Line.t`), seeding initial
    session/login identity from each tape's opening `Note`/`Call` records (since committed tapes
    have `"fromWorld": true` and omit HTTP login responses and map SWFs), and asserting matching
    `FlashHost` replies on packet-derived paths. Record one `TURU_TAPE_FROM_START=1` tape on `Twig`
    for full login-to-world coverage.
  - CI checks: `turu_protocol` has no `ruffle_core` dependency and covers every callback in
    `host/as3/` and the M0 audit.

- **M3 — Static map metadata & CLI integration (`--headless --backend=protocol`; done on `protocol-m3`, live soak test on `Twig` to do):**
  - Implement `swf_meta.rs` (async cached map SWF download via `turu_frontend::game_files`,
    lock-free `watch::Receiver` wait, `map_pads`/`map_items`, `loaded_swf`, `mtcid` & map-hook
    table + unhandled-event logging).
  - Wire `--backend=protocol` (defaulting to `ruffle`) into `app/src/headless.rs` so `--user`,
    `--server`, `--run-script`, `--run-playlist`, `--api`, `--monitor`, `--report-to`, Butler,
    and `turu-mcp` all work identically.
  - Live soak test on `Twig` (farming, quest turn-ins, bank load, shop buy, auto-relogin) and
    memory/CPU measurement via `TURU_PERF_LOG` vs Ruffle `--headless`.

- **M4 — Standalone `turu-headless` binary & slim Docker image (done on `protocol-m4`):**
  - Add a `turu-headless` binary linking `turu_frontend` (`default-features = false`) + `turu_bot`
    + `turu_protocol` (no `ruffle_core`, `wgpu`, `cpal`, or fontconfig).
  - Add a slim Docker build target and update `docs/HEADLESS.md` with comparison numbers (RSS,
    image size, when to use `protocol` vs `ruffle`).

## Open questions

1. **CLI UX:** Ship `--headless --backend=protocol` first in M3 and add the standalone
   `turu-headless` binary in M4, or go straight to `turu-headless`?
2. **Multi-account in one process:** For v1, one process per account matches `docs/HEADLESS.md`
   (systemd `turu@.service`, Docker Compose) and isolates panics/memory. Once a single account is
   ~25 MB, is a multi-account hub mode worth considering later?
3. **`turu_bot::world_fake` overlap:** `world_fake` simulates a fake server for offline draft tests
   (synthesizing kills/drops/quests), whereas `turu_protocol::world` reflects a real server's
   packets. Keeping them separate avoids coupling test synthesis to live protocol fidelity, though
   they may share JSON/path helper types.

## Review log

### Review 1 — Gemini 4 Neon (Medium), 2026-12-08

Independent review against `bot/src/`, `host/as3/turu/host/*.as`, `frontend/`, `app/src/headless.rs`,
and `bot/tests/tapes/`. All 13 findings incorporated into revision 2:

- **Callback inventory (High):** Replaced ad-hoc list with the exact 49 `expose()` callbacks from
  `host/as3/turu/host/*.as` (adding `snapshot`, `selectArrayObjectsWhere`, `deleteGameObjectKey`,
  `questStates`, `getActiveModalMessage`, `killLoginModals`, `resetConnectionState`,
  `loadPolicyFile`/`loadPolicyFiles`, `modEnable`/`modDisable`/`keepWalkSpeed`, `isFavoriteItem`,
  `GetAuraIcon`, `magnetize`, `setFrameReport`, `setLever`; removing non-existent callbacks;
  moving `login`/`logout`/`connectTo` to `callGameFunction`; making `AggroMonsters` /
  `AggroAllMonsters` active 250 ms timers in the session actor).
- **Synthetic UI & static state (High):** Added explicit state table for `mcLogin.*`,
  `mcConnDetail.*`, `ui.mcInterface.areaList.title.t1.text`, `world.myAvatar.pMC.artLoaded`, and
  `getGameObjectS` static paths (`loginInfo.*`, `objLogin.*`, `objServerInfo.*`, `serverIP`) needed
  by `api/servers.rs`, `api/player.rs`, `api/map.rs`, and `background.rs`.
- **`CaptureProxy` & `Bot::on_socket` framing (High):** Fixed pipeline to pass raw pre-decompression
  bytes (no `\0`) to `bot.capture.process`, reuse `turu_bot::capture::unpack`, restore trailing `\0`
  before `Bot::on_socket`, and call `bot.on_socket_closed(socket_id)` on disconnect.
- **Concurrency & locking (High):** Made the session actor on a dedicated Tokio thread the sole
  writer of `WorldState` (keeping `RwLock` strictly for pure reads), moved `Bot::on_socket` /
  `Bot::on_flash_call` to synchronous in-order dispatch right after dropping the write guard, and
  moved map SWF download waits outside any `WorldState` lock.
- **Tape-parity tests (High):** Accounted for `"fromWorld": true` in committed tapes (seeding
  initial session state, adding an injectable Unix-ms clock, and planning a `TURU_TAPE_FROM_START=1`
  tape on `Twig`).
- **`turu_frontend` reuse & `ruffle/swf` (Medium):** Switched `turu-headless` to depend on
  `turu_frontend` (`default-features = false`) instead of duplicating startup/API/monitor/cache
  wiring; clarified `swf` path dependency in `ruffle/swf` with `lzma` enabled.
- **Startup order, outbound pacing, HTTP & ABC details (Medium/Low):** Wait for `loadClient` before
  emitting `loaded` (skipping `pre-load`'s 1 s sleep); replaced flat 220 ms pacing with adaptive
  backoff on slow-down warnings + local `sendClientPacket` injection; added `GAME_USER_AGENT` + JSON
  body for `api/login/now` and ABC `TraitKind::Slot` `vParam` extraction; specified Unix epoch ms
  for `World.lock`, Cosmetics/Butler `callGameFunction` no-ops, and `map_pads.rs` tag 86 support.
