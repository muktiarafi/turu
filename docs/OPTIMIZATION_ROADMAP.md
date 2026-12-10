# Optimization Roadmap & Progress Tracker

Status (2026-12-11): In progress (`5 / 16` items completed).

Cross-layer audit of remaining CPU, GPU, memory, startup, and frame-pacing optimizations across:
- **`host/` (`turu.swf`)** and **`bot/` (`turu_bot`)**
- **`frontend/`**, **`egui_ui/`**, **`shell/`**, **`app/`**, and **`android/`**
- **`ruffle/`** (`ruffle_core`, `ruffle_render_wgpu`, `ruffle_http_cache`, and `ruffle/patches/*`)
- **`Game.swf` bytecode patching** (`air_patch/` / optional instruction-level client rewrites)

Read `CLAUDE.md`, `docs/ARCHITECTURE.md`, `docs/STATUS.md`, `docs/DIAGNOSTICS.md`,
`docs/RENDERER_OPTIMIZATION_PROPOSAL.md`, and `docs/HOST_SWF_PROPOSAL.md` first.

---

## Already built or tried & rejected (do not repeat)

Before implementing or proposing changes, keep in mind what is already landed or disproven:

- **Landed in `ruffle/`:** Mugetsu 2.0.0 (`lean-scripts`, `lean-frames`, `lean-render`, shape/uniform
  arenas, blend-layer atlas `LayerCache`, `FilterBatch`, `CacheBatch`, parallel `segments.rs`,
  D3D12 `record.rs`), GL state shadowing (`gles/aqw.rs`), R1–R6
  (`docs/RENDERER_OPTIMIZATION_PROPOSAL.md`), automatic complex-blend container caching
  (`BitmapCache::auto_blend`, `05bf5e677` / `b9e80e360`), lazy shape/glyph parsing + 300 s shape
  eviction (`58f4877ad`), domain-group & in-map player-gear SWF GC (`4e2bea072`), settle preservation
  across no-op `gotoAndStop` (`d0e5bc01f`), and tree-free `JSON.stringify` (`core/src/avm2/globals/json.rs`).
- **Landed in `host/` & `bot/`:** `turu.swf` v11 (`R5` `SocketObserver` packets without `sfc.debug`
  on Ruffle, `M4` batched reads `snapshot` / `getMany` / `selectArrayObjectsWhere` / `questStates`,
  `M5a` frame-change events, 100 ms `Options.as` modules, 10 s `clearSpellFX`, no-op option skip
  `54c245d4f`).
- **Tried and rejected (`docs/RENDERER_OPTIMIZATION_PROPOSAL.md`, `docs/GL_RENDERER_PROPOSAL.md`, `docs/HOST_SWF_PROPOSAL.md` M7):**
  - `gles`: keeping EGL context current across frames (`G5b`), recycling `gles::CommandBuffer`s
    (`G5c`), CPU-mapped `glBufferSubData` (`G6`), `StoreOp::Discard` for stencil, 192 MB texture-pool
    idle budget, deferring GL texture creation/deletion, and CPU-batching solid-colour draws (~16 MB/pic upload).
  - `turu.swf` M7a/M7b: `stripFilters`, `mouseOff`, `lowQuality`, `cacheStatic`, and automatic
    off-screen `stopAnimations` gave no measurable gain and were removed.
  - GPU-time-based pacer budget (`docs/STATUS.md`, "Pictures under way together"): GPU clocks scale
    with frame rate (10 ms/pic interpolating vs 14 ms/pic at 1/frame), causing irreversible step-down.

---

## Progress Tracker

 Ordered by effort-to-impact ratio across four tracks. Update the checkbox, status, and commit/measurements as each lands.

|Done|ID|Track|Optimization|Targets|Primary Win|Status|
|---|---|---|---|---|---|---|
|[x]|**O1**|A: `host/`|Deterministic query (or none) on `Game*.swf` load instead of `?ver=Math.random()`|All Ruffle + Turu Mas|Fixes 0% `HttpCache::is_fresh` hit rate on `Game*.swf` (~11 MB) at every tab launch|Implemented|
|[x]|**O2**|A: `bot/`|Fold Butler class & target checks into existing `getMany`|All|Eliminates 2 s inventory scan (`selectArrayObjectsWhere`) + idle `getTargetMonster` on every tab|Implemented|
|[x]|**O3**|A: `bot/`|Computed sleep in `wait.forActionCooldown` (`EVENT_WAITS` Phase 1)|All|1–2 Flash calls instead of up to 40 polling calls per cooldown wait|Implemented|
|[x]|**O4**|A: `bot/`|Packet-woken waits (`COMBAT`, `DROPS`, `QUESTS`, `ITEMS`, `SELF`) (`EVENT_WAITS` Phase 3)|All|Cuts 20–100 ms poll latency per kill/drop/turn-in and lowers multi-tab idle polling|Implemented|
|[x]|**O5a**|A: `host/` + `bot/`|Slim periodic JSON payloads (`snapshot` target summary & `questStates` summary) + `reset_on_target` snapshot reuse|All (esp. Turu Mas & phones)|Shrinks 10 Hz skill-timer and quest-watcher JSON serialization; eliminates 20/s `getTargetMonster` calls when `reset_on_target` is on|Implemented|
|[ ]|**O5b**|A: `host/` + UI|Opt-in *Freeze Animations* (`stopAnimations`) setting across desktop + Android UI|All (esp. Turu Mas & phones)|Exposes M7a's `0.67 -> 0.26 ms` crowded-room lever|Proposed|
|[ ]|**O6**|B: `egui_ui/` + `frontend/`|Replace 1 ms `device.poll(Poll)` client loop wakeups with GPU waiter wakeup|Desktop clients|Eliminates up to 1,000 engine-thread wakeups/s while shared pictures are in flight|Proposed|
|[ ]|**O7**|B: `frontend/` + `egui_ui/`|Feed `skipped` pictures into `Pacing` + add step-trial hysteresis (`LIMIT_TRIAL`)|Desktop + Android|Stops `Refresh` <-> `Frames` oscillation near 1.5x boundary and uneven GPU-saturated pacing|Proposed|
|[ ]|**O8**|B: `app/` + `android/`|Validate & enable `render-thread` where beneficial + Android ADPF `perf_hint` & `ANativeWindow_setFrameRate`|Windows, macOS, Linux, Android 13+|Unlocks `850 ms/s` separate render budget and stops untouched mobile CPU/display downclocking|Proposed (`docs/PERF_HINT_PROPOSAL.md`)|
|[ ]|**O9**|B: `egui_ui/`|Recycle pixel-fallback readback `Vec<u8>` buffers|Desktop fallback path|Eliminates ~115 MB/s heap allocation churn at 1080p30 when shared surfaces are unavailable|Proposed|
|[ ]|**O10**|C: `ruffle/patches/`|R1b for OpenGL ES (`CAN_SHARE_RENDER_PASS_COMMAND_BUFFER` in `wgpu-hal/gles`)|Android + Linux (GLES)|Collapses ~2.1 GL command buffers/pass (~3,500/s) to 1 per segment (~15–40/pic), cutting inter-pass `reset_state()`|Proposed|
|[ ]|**O11**|C: `ruffle/core/`|Subtree / parent-limb complex-blend rollup in `BitmapCache::auto_blend`|All Ruffle|Extends >90% complex-blend pass reduction to multi-clip outfits where each limb has 1–3 `Overlay`/`HardLight` blends|Proposed|
|[ ]|**O12**|C: `ruffle/render/wgpu`|Allow `CacheBatch` to pack filtered cached containers with nested blends|All Ruffle|Keeps filtered UI/nameplate/aura clips with inner blends on batched `FilterBatch` atlas pages|Proposed|
|[ ]|**O13**|C: `ruffle/core/`|Reuse thread-local scratch `Vec<u8>` in AVM2 `JSON.stringify`|All Ruffle|Zero Rust-heap reallocations on 2–20 KB bot read payloads (`questStates`, `availableMonsters`, inventory)|Proposed|
|[ ]|**O14**|D: `Game.swf` patch|Optional ABC early-return guards on `Game.doAnim` / `World.castSpellFX` / damage popups for `Disable FX` & `Lag Killer`|Ruffle + Turu Mas|Stops ~16k Flash objects/h (`_spFXQueue`) and combat MovieClip/`TextField` allocations at the source|Proposed|
|[ ]|**O15**|D: `air_patch/` (Turu Mas)|SmartFox packet hook (drop `sfc.debug`) + off-screen tab `ENTER_FRAME` / no-op `gotoAndStop` guard in `turu_air_patch`|Turu Mas (Android AIR)|Removes SmartFox debug string + JSON overhead and cuts 4-tab shared-stage frame spikes (>50 ms)|Proposed|

---

## Track A: `host.swf` (`turu.swf`) & `bot/` Quick Wins

### O1: Fix `?ver=Math.random()` defeating `HttpCache` on `Game*.swf`
- **Files:** `host/as3/turu/host/Main.as:225-237`, `ruffle/http-cache/src/lib.rs:226-234` (rebuild `bot/assets/turu.swf` via `cargo run -p turu_host`).
- **Problem:** `Main.as:233` loads:
  ```actionscript
  loader = host.load(GAME_URL + "gamefiles/" + vars.sFile + "?ver=" + Math.random());
  ```
  `ruffle_http_cache::Meta::is_fresh` checks `self.query == url.query().unwrap_or("")`. Because
  `Math.random()` changes on every launch, `is_fresh` is **always false** for `Game*.swf` (~11 MB),
  even though `api/data/gameversion` was just fetched uncached and already returned the versioned
  SWF filename `vars.sFile` (e.g. `Game3151.swf`) and `vars.sVersion`. Every tab launch therefore
  performs a blocking HTTPS conditional revalidation (`304`) and rewrites the 1 KB `.entry` header
  (racing across simultaneous Army tab startups).
- **Design:** Drop the random query string (or use deterministic `?ver=" + encodeURIComponent(String(vars.sVersion || vars.sFile))` if a query parameter is desired). Verify `HttpCache` serves `Game*.swf` as a direct disk `hit` (`0` revalidations) on the second tab/launch while a changed `sFile` or `sVersion` fetches/revalidates cleanly.
- **Verification:** `cargo run -p turu_host`, unit/cache check, and verify `game_files::summary()` in `TURU_PERF_LOG` across two consecutive launches.

### O2: Fold Butler class & target checks into its existing `getMany`
- **Files:** `bot/src/butler/mod.rs:554-650`.
- **Problem:** On every logged-in tab, `butler::broadcast` runs `bot.flash.get_many(...)` (line 556),
  then separately:
  1. Calls `player::in_combat(bot)? || player::has_target(bot)?` (line 595) — when not in combat,
     `has_target` calls `getTargetMonster` (copying `target.objData` + `JSON.stringify`).
  2. Every 2 s, calls `inventory::current_class(bot)` (line 614), which calls
     `selectArrayObjectsWhere("world.myAvatar.items", {bEquip: true, sType: "Class"})`, scanning the
     entire inventory in AS3 and deserializing `ItemBase` just for the class name.
- **Design:** Add `("class", "world.myAvatar.objData.strClassName")` and
  `("targetHp", "world.myAvatar.target.dataLeaf.intHP")` to `broadcast`'s existing `get_many` call.
  Fall back to `inventory::current_class` only if `strClassName` is empty while `check_class` is due.
  Steady-state Butler cost drops to **1 `getMany` call per heartbeat** (and 0 inventory scans).
- **Verification:** `cargo test -p turu_bot` (update fake-host fixtures if any test omits `strClassName`, keeping the fallback so existing fake games pass unchanged) + `/debug/perf` call count comparison.

### O3: Computed sleep in `wait.forActionCooldown`
- **Files:** `bot/src/api/wait.rs:131-157` (`docs/EVENT_WAITS_PROPOSAL.md`, Phase 1).
- **Problem:** `for_action_cooldown` calls `until(bot, || is_action_available(bot, action), timeout)`,
  polling `world.lock.<action>` every 100 ms up to 40 times.
- **Design:** Read `world.lock.<action>` (`{ts, cd}`) once; if `now - ts < cd`, sleep via
  `bot.sleep` / `control.sleep_until` for `(cd - (now - ts)).min(remaining_timeout)` (honouring
  Stop/Pause and due JS handlers), then confirm with `is_action_available`, falling back to the
  100 ms loop only if the game reset `ts` meanwhile.
- **Verification:** Fake-game unit tests in `bot/tests/` covering already-cooled, mid-cooldown,
  reset-mid-wait, timeout, and Stop interruption.

### O4: Packet-woken waits (`EVENT_WAITS_PROPOSAL` Phase 3)
- **Files:** `bot/src/control.rs`, `bot/src/api/packets.rs`, `bot/src/api/wait.rs` (`docs/EVENT_WAITS_PROPOSAL.md`).
- **Problem:** Only M5a's `turu.swf` frame topics (`MAP`, `CELL`, `ARRIVED`, `LOADING`, `SESSION`)
  and `SIGNALS` (`forItemBuy`/`forItemSell`/`forBankLoad`) wake early today. `for_monster_death`
  (20 ms loop), `for_combat_exit`, `for_drop`, `for_pickup`, `for_quest_accept`,
  `for_quest_complete`, and `for_item_equip` still poll blindly.
- **Design:** Add `COMBAT`, `SELF`, `DROPS`, `QUESTS`, and `ITEMS` topic bits to `Topics`, fire them
  in `packets.rs` (`ct`, `dropItem`/`getDrop`, `acceptQuest`/`ccqr`/`getQuests`, `addItems`/`equipItem`),
  invalidate the 100 ms `player::shared` cache on `SESSION | SELF`, and use `for_true_on` (preserving
  `for_monster_death`'s 20 ms `untargetSelf` cadence and load-aware timeout lengths).
- **Verification:** Fake-game latency & call-count tests + a quiet-server `farmrun` checking that
  `"Please slow down"` server warnings do not increase.

### O5a: Slim periodic JSON payloads in `turu.swf` & `reset_on_target` snapshot reuse (Implemented)
- **Files:** `host/as3/turu/host/Combat.as:47-155`, `host/as3/turu/host/World.as:67-93`,
  `bot/src/api/quests.rs`, `bot/src/skills.rs`, `bot/src/testing.rs`, `protocol/src/world/mod.rs`,
  `bot/tests/batched_reads.rs`.
- **What changed:**
  1. `Combat.as` `snapshot(true)` now uses `targetSummaryJson(target)` (copying only the 9 fields
     `turu_bot::models::Monster` deserializes, with no `for..in` walk over `objData`), mirrored in
     `protocol/src/world/mod.rs` and `bot/src/testing.rs`.
  2. `World.as` `questStates(ids)` now emits a 5-field quest summary (`QuestID`, `sName`, `status`,
     `bOnce`, `sField`), mirrored in `protocol/src/world/mod.rs` and `bot/src/testing.rs`;
     `bot/src/api/quests.rs` deserializes directly into `QuestSummary` instead of `RawQuest -> Quest`.
  3. `SkillProvider::on_target_reset` is now pure (`Option<&Monster> -> bool`) and runs before `poll`
     reusing `snap.target()`, eliminating 20/s `getTargetMonster` Flash calls and the lock-across-Flash
     when `reset_on_target` is enabled.

### O5b: Optional *Freeze Animations* (`stopAnimations`) UI setting
- **Files:** `host/as3/turu/host/Animations.as`, `bot/src/options.rs`, desktop + Android UI.
- **Problem:** `Animations.as` (`stopAnimations`: `"others"` / `"all"`) cut crowded-room game logic
  from `0.67 -> 0.26 ms/frame` in M7a (and keeps clips settled for `lean_render` / `LayerCache`),
  but is only reachable via `TURU_LEVER_AB`.
- **Design:** Expose *Freeze Animations* (`Off` / `Other Players` / `Other Players & Map`) as an
  opt-in performance setting (off by default, automatically restored when turned off).

---

## Track B: Desktop & Android Frame Pacing / Client Loop

### O6: Replace 1 ms `device.poll(Poll)` client wakeups with a GPU completion wakeup
- **Files:** `egui_ui/src/client_screen.rs:980-995`, `egui_ui/src/client_screen.rs:1082-1132`,
  `frontend/src/gpu_waiter.rs`.
- **Problem:** While `self.readbacks` is non-empty and interpolation is active (or wanted),
  `ClientScreen::step` returns `Instant::now() + READBACK_POLL_PACED` (`1 ms`), waking the client
  engine thread up to 1,000 times/second just to call `device.poll(wgpu::PollType::Poll)`.
- **Design:** Reuse the `gpu_waiter` pattern (already used by `shell/src/desktop.rs` to release
  shared surfaces) or `queue.on_submitted_work_done` to send an `EngineEvent` wakeup to the client
  loop when a submission finishes, falling back to polling only if needed.
- **Verification:** `TURU_PERF_LOG=5` idle/interpolating CPU % and wakeups/sec on macOS Metal +
  Windows/Linux.

### O7: Feed `skipped` pictures into `Pacing` + add step-trial hysteresis (`LIMIT_TRIAL`)
- **Files:** `frontend/src/pacing.rs:179-244`, `egui_ui/src/client_screen.rs:932-950, 1000-1048`.
- **Problem:** Documented in `docs/STATUS.md` ("Frame interpolation in a tab's client", "Pictures
  under way together"):
  1. When GPU-bound with `SHARED_IN_FLIGHT = 3`, due refreshes find all 3 slots or all 5 shared
     surfaces busy and increment `ClientScreen::skipped`, **but `Pacing` never sees `skipped`**, so
     it keeps targeting e.g. 83 Hz while delivering an uneven 61–75 Hz instead of stepping to an
     even divisor.
  2. Near the `1.5 * frame_rate` boundary (e.g. 55 Hz vs 30 FPS), `plan_pace` can flip between
     `Pace::Refresh` and `Pace::Frames` within a second without a trial/hold backoff.
- **Design:** Feed per-window `skipped / due` ratio into `Pacing::plan` to step `draw_divisor` up
  when GPU backpressure consistently drops due pictures, and add a trial/backoff hold (Mugetsu's
  `LIMIT_TRIAL`) when stepping `draw_divisor` down or crossing `Frames <-> Refresh`.
- **Verification:** Unit simulations in `frontend/src/pacing.rs` (`tests`) + crowded Battleon/Yulgar
  run on a quiet server with `TURU_PERF_LOG=5`.

### O8: Finish `render-thread` sign-off + Android ADPF `perf_hint` & `ANativeWindow_setFrameRate`
- **Files:** `app/src/client.rs`, `android/src/platform.rs`, `android/src/screen.rs`,
  `docs/PERF_HINT_PROPOSAL.md`.
- **Problem:**
  1. `ThreadedBackend` (`render-thread`) is implemented in clients and slots (`850 ms/s` separate
     render budget) but remains opt-in pending crowded-room and Windows teardown checks.
  2. On Android, untouched screens allow the governor/display to downclock (`docs/PERF_HINT_PROPOSAL.md`);
     Turu neither opens an `APerformanceHintSession` (API 33+, `dlsym` from `libandroid.so`) for the
     visible slot's engine + render TIDs nor calls `ANativeWindow_setFrameRate` (API 30+).
- **Design:** Follow `docs/PERF_HINT_PROPOSAL.md` M0 -> M1 (closing the hint session whenever
  `thermal::cooling()` is active, off screen, or in Headless Mode).

### O9: Pool pixel-fallback readback `Vec<u8>` buffers
- **Files:** `egui_ui/src/client_screen.rs:1096-1115`, `frontend/src/shell.rs`.
- **Problem:** On systems without shared surfaces (or after a cross-backend GPU fallback),
  `collect()` allocates a fresh `Vec::with_capacity(row * height)` (~3.8 MB at 1080p, ~115 MB/s at
  30 FPS) every picture.
- **Design:** Keep a small bounded pool (2–3 `Vec<u8>` buffers) recycled by the client frame-writer
  thread once written to the shell stream.

---

## Track C: `ruffle/` Submodule, Patches, and Renderer

*(All changes in Track C live in `ruffle/`, marked `// Turu:` or `// AQW build:`, tested and
formatted before bumping the submodule pointer.)*

### O10: Complete R1b on OpenGL ES (`CAN_SHARE_RENDER_PASS_COMMAND_BUFFER`)
- **Files:** `ruffle/patches/wgpu-hal/src/gles/command.rs`, `ruffle/patches/wgpu-hal/src/gles/device.rs`,
  `ruffle/patches/wgpu-core/src/command/render.rs` (`docs/RENDERER_OPTIMIZATION_PROPOSAL.md` R1b).
- **Problem:** R1a eliminated empty Pre-Pass barrier command buffers on GLES (`3.17 -> 2.10` CB/pass),
  but each render pass still closes and opens a new `gles::CommandBuffer` (~3,500/s in Battleon),
  causing `gles::Queue::submit` to run `reset_state()` between every pass.
- **Design:**
  1. Track whether any storage buffer or storage texture has ever been created on `gles::Device`
     (always `false` in Ruffle), so `can_share_render_pass_command_buffer()` can safely return `true`
     when none exist.
  2. Audit every field of `gles::command::State` (`command.rs:45-74`) and reset the per-pass fields
     inside `begin_render_pass` / `end_render_pass` (not only `begin_encoding`), keeping a
     `RUFFLE_GL_LEVERS` gate for A/B verification.
- **Verification:** Unit tests in `wgpu-hal/src/gles/command.rs`, screenshot parity on
  `emulator -avd turu_api36 -gpu host` with `RUFFLE_GL_LEVERS` on vs off, and `RUFFLE_GL_STATS=1`
  measuring `command buffers/s` (`~3,500/s -> ~150–400/s`) and `submit ms/s`.

### O11: Subtree / parent-limb complex-blend rollup in `BitmapCache::auto_blend`
- **Files:** `ruffle/core/src/display_object.rs` (`AutoBlendState`, `scan_auto_blend_commands`).
- **Problem:** `05bf5e677` / `b9e80e360` auto-caches a settled container whose own `CommandList` has
  `>= 4` complex blends (`Overlay`, `HardLight`, `Darken`, `Lighten`, `Difference`, `Invert`) after
  a normal base draw. Multi-part outfits in Battleon/Yulgar often split 1–3 complex blends across
  each child MovieClip (limbs, cape, helm, weapon), so individual children stay `< 4` while an idle
  avatar still emits 15–40 complex-blend passes per frame.
- **Design:** Verify whether parent containers (`AvatarMC` or settled equipment holders `<= 1024x1024`
  with `ColorTransform::IDENTITY`) already aggregate child commands in `render_self` or if child
  `Command::Blend` / clip boundaries prevent `scan_auto_blend_commands` from counting across children
  (e.g. when a child itself has `BlendMode::Layer` or non-Normal wrapper, or when `myAvatar`/other
  avatars have a dynamic child like a breathing tween or nameplate `TextField` unsettling the whole
  `AvatarMC` every frame). Separating or excluding moving nameplates / breathing offsets—or lowering
  the per-limb threshold to `>= 2` when settled for `>= 4` SWF frames—can capture multi-limb gear
  without thrashing.
- **Verification:** Measure `passes/pic` and `overlay` count in Battleon on a quiet server with
  `TURU_PERF_LOG=5` and `auto_blend_cache_tests`.

### O12: Expand `CacheBatch` to filtered containers with inner blends
- **Files:** `ruffle/render/wgpu/src/cache_batch.rs:52-75`, `ruffle/render/wgpu/src/surface/commands.rs`.
- **Problem:** `cache_batch::signature` rejects `!is_leaf(&entry.commands)`. Filtered clips
  (`GlowFilter`, `BlurFilter`, `DropShadowFilter`) whose child command list contains a nested blend
  bypass instanced `FilterBatch` page packing and allocate dedicated offscreen targets + filter passes.
- **Design:** Pre-resolve inner blends (or allow leaf-after-layer-cache commands) before packing into
  `CacheBatch` pages when dimensions fit `PAGE_WIDTH x PAGE_MAX_HEIGHT`.

### O13: Thread-local scratch `Vec<u8>` in AVM2 `JSON.stringify`
- **Files:** `ruffle/core/src/avm2/globals/json.rs:488-511`.
- **Problem:** `let mut result = Vec::with_capacity(128);` reallocates 5–8 times per call on large
  bot read answers (`questStates`, `availableMonsters`, `selectArrayObjectsWhere`, `getMany`) before
  copying `&result` into `AvmString::new_utf8_bytes`.
- **Design:** Borrow a thread-local `Vec<u8>` (handling re-entrancy via `try_borrow_mut` fallback if
  a `toJSON` getter ever re-enters `JSON.stringify`, though `AvmSerializer::write` only runs when
  `replacer.is_none()`, note `toJSON` methods can still run!), clear it on exit, and `shrink_to(32768)`
  if an outlier payload exceeds 32 KB.
- **Verification:** `RUFFLE_JSON_CHECK=1` parity + unit test covering re-entrant `toJSON` calls.

---

## Track D: `Game.swf` Runtime Bytecode Patching

Because AQW's client classes (`Game`, `World`, `AvatarMC`, `MonsterMC`) are **sealed AS3 classes**,
`turu.swf` cannot replace their methods from AS3. However, `air_patch/` (`turu_air_patch`) already
parses and rewrites `Game*.swf` AVM2 ABC bytecode in Rust via `ruffle/swf` with SHA-256 disk caching
(~0.2–0.5 s once per client update, 0 ms thereafter).

**Rule for any `Game.swf` patch:** Match instruction patterns rather than fragile symbol indices,
gate behaviour on dynamic flags toggled by `turu.swf`, and **always degrade gracefully** to the
unpatched SWF if an AQW update changes a method shape so a game update never breaks login.

### O14: Early-return ABC guards on `Game.doAnim` / `World.castSpellFX` / damage popups
- **Files:** `air_patch/` (or shared `swf_patch` module), `host/as3/turu/host/Options.as`.
- **Problem:**
  - `Lag Killer` (`world.visible = false`) only skips drawing `world`; AS3 still runs combat
    animations, sound triggers, and floating damage/heal `TextField` popups every frame.
  - Even with `Disable FX` on (`mc.spFX = null`), `Game.doAnim` still pushes ~2.7 `{strl, fx, avts}`
    entries per kill onto `AvatarMC._spFXQueue` (~16,000 objects/hour, pinning monster domains until
    `Events.as`'s 10 s `clearSpellFX` timer purges them).
- **Design:** Survey the current `Game*.swf` ABC bytecode (from `<data>/cache/gamefiles/`) for
  `doAnim`, `castSpellFX`, and combat popup creation (`showDamage` / `mcPopup`). Inject an optional
  early-return check reading a boolean property on the root `Game` instance (set by `Options.as`
  when `Disable FX`, `Lag Killer`, or `Headless Mode` is active). Measure GC object creation/hour
  and frame tick ms/s before and after.

### O15: Turu Mas (`turu_air_patch`) SmartFox packet hook & off-screen tab `ENTER_FRAME` gating
- **Files:** `air_patch/src/lib.rs`, `air/app/src/`, `host/as3/turu/host/Packets.as`.
- **Problem:**
  1. Ruffle builds get zero-AS3-overhead packet capture from `SocketObserver` (R5), leaving
     `sfc.debug = false`. Turu Mas runs on Adobe AIR, so `turu.swf` still forces `sfc.debug = true`,
     making SmartFox build debug strings for every packet both ways + `JSON.stringify` every `pext`.
  2. Turu Mas runs up to 4 tabs on a single shared AIR stage at 24 FPS without Ruffle's settle/lean
     walks (`docs/HOST_SWF_PROPOSAL.md` Open Questions: ~25% of frames >50 ms with 4 idle tabs in
     Battleon/Yulgar).
- **Design:**
  1. Since Turu Mas already patches `Game.swf` via `turu_air_patch`, hook `ExtHandler.handleMessage`
     and `SmartFoxClient`'s outgoing send in `turu_air_patch` -> `TuruHost`, and call
     `setPacketCapture(false)` on Turu Mas as Ruffle does.
  2. Survey `Game.swf`'s heaviest visual `ENTER_FRAME` / redundant `gotoAndStop` sites on AIR and
     gate purely visual avatar/effect ticks when `!TuruHost.isShown(client)`.

---

## Verification & Measurement Checklist (Per Item)

1. **Measure on release builds and quiet servers:** Debug builds overstate CPU ~3–4x. Always test
   in-game runs on a quiet server (e.g. `twig` or `galanoth` — **never** Twilly, Artix, or Alteon)
   and scrub/replace any account names with `"Questwalker"` in docs, tests, and logs.
2. **Telemetry flags:**
   - Desktop / Headless: `TURU_PERF_LOG=5` (plus `TURU_CACHE_CENSUS=1` for bitmap caches,
     `RUFFLE_GPU_TIMING=1` for GPU pass times, `TURU_PACKET_LOG=1` for `"Please slow down"` checks).
   - Android (host GPU only: `emulator -avd turu_api36 -gpu host`): `--perf-log 5 --env RUFFLE_GL_STATS=1`.
3. **Host SWF rebuild & check:** After any `host/as3/` edit, run `cargo run -p turu_host` and verify
   `cargo run -p turu_host -- --check`.
4. **Formatting & zero warnings (`CLAUDE.md`):**
   - Format touched crates (`cargo fmt` in `bot/`, 120-col rustfmt on `egui_ui/src/gui/turu/` files,
     and `ruffle/` workspace + `ruffle/patches/`).
   - Run full workspace clippy with `-D warnings`:
     ```bash
     cargo clippy -p turu_bot -p turu_frontend -p turu_egui -p turu_shell -p turu -p turu_api_types -p turu_mcp --all-targets --no-default-features --features turu/software_video,turu/external_video,turu/lzma,turu/jpegxr,turu/fontconfig-dlopen -- -D warnings -A clippy::redundant_clone
     ```
