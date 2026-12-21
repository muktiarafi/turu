# Optimization Roadmap & Progress Tracker

Status (2026-12-11): Completed (`16 / 16` items completed).

Cross-layer audit of remaining CPU, GPU, memory, startup, and frame-pacing optimizations across:
- **`host/` (`turu.swf`)** and **`bot/` (`turu_bot`)**
- **`frontend/`**, **`egui_ui/`**, **`shell/`**, **`app/`**, and **`android/`**
- **`ruffle/`** (`ruffle_core`, `ruffle_render_wgpu`, `ruffle_http_cache`, and `ruffle/patches/*`)
- **`Game.swf` bytecode patching** (`air_patch/` / optional instruction-level client rewrites)

Read `CLAUDE.md`, `docs/ARCHITECTURE.md`, `docs/STATUS.md`, `docs/DIAGNOSTICS.md`,
`docs/archive/RENDERER_OPTIMIZATION_PROPOSAL.md`, and `docs/HOST_SWF_PROPOSAL.md` first.

---

## Already built or tried & rejected (do not repeat)

Before implementing or proposing changes, keep in mind what is already landed or disproven:

- **Landed in `ruffle/`:** Mugetsu 2.0.0 (`lean-scripts`, `lean-frames`, `lean-render`, shape/uniform
  arenas, blend-layer atlas `LayerCache`, `FilterBatch`, `CacheBatch`, parallel `segments.rs`,
  D3D12 `record.rs`), GL state shadowing (`gles/aqw.rs`), R1–R6
  (`docs/archive/RENDERER_OPTIMIZATION_PROPOSAL.md`), automatic complex-blend container caching
  (`BitmapCache::auto_blend`, `05bf5e677` / `b9e80e360`), lazy shape/glyph parsing + 300 s shape
  eviction (`58f4877ad`), domain-group & in-map player-gear SWF GC (`4e2bea072`), settle preservation
  across no-op `gotoAndStop` (`d0e5bc01f`), and tree-free `JSON.stringify` (`core/src/avm2/globals/json.rs`).
- **Landed in `host/` & `bot/`:** `turu.swf` v11 (`R5` `SocketObserver` packets without `sfc.debug`
  on Ruffle, `M4` batched reads `snapshot` / `getMany` / `selectArrayObjectsWhere` / `questStates`,
  `M5a` frame-change events, 100 ms `Options.as` modules, 10 s `clearSpellFX`, no-op option skip
  `54c245d4f`).
- **Tried and rejected (`docs/archive/RENDERER_OPTIMIZATION_PROPOSAL.md`, `docs/GL_RENDERER_PROPOSAL.md`, `docs/HOST_SWF_PROPOSAL.md` M7):**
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
|[x]|**O5b**|A: `host/` + UI|Opt-in *Freeze Animations* (`stopAnimations`) setting across desktop + Android UI|All (esp. Turu Mas & phones)|Exposes M7a's `0.67 -> 0.26 ms` crowded-room lever|Implemented|
|[x]|**O6**|B: `egui_ui/` + `frontend/`|Replace 1 ms `device.poll(Poll)` client loop wakeups with GPU waiter wakeup|Desktop clients|Eliminates up to 1,000 engine-thread wakeups/s while shared pictures are in flight|Implemented|
|[x]|**O7**|B: `frontend/` + `egui_ui/`|Feed `skipped` pictures into `Pacing` + add step-trial hysteresis (`LIMIT_TRIAL`)|Desktop + Android|Stops `Refresh` <-> `Frames` oscillation near 1.5x boundary and uneven GPU-saturated pacing|Implemented|
|[x]|**O8**|B: `app/` + `android/`|Validate & enable `render-thread` where beneficial + Android ADPF `perf_hint` & `ANativeWindow_setFrameRate`|Windows, macOS, Linux, Android 13+|Unlocks `850 ms/s` separate render budget and stops untouched mobile CPU/display downclocking|Implemented|
|[x]|**O9**|B: `egui_ui/`|Recycle pixel-fallback readback `Vec<u8>` buffers|Desktop fallback path|Eliminates ~115 MB/s heap allocation churn at 1080p30 when shared surfaces are unavailable|Implemented|
|[x]|**O10**|C: `ruffle/patches/`|R1b for OpenGL ES (`CAN_SHARE_RENDER_PASS_COMMAND_BUFFER` in `wgpu-hal/gles`)|Android + Linux (GLES)|Collapses ~2.1 GL command buffers/pass (~3,500/s) to 1 per segment (~15–40/pic), cutting inter-pass `reset_state()`|Implemented|
|[x]|**O11**|C: `ruffle/core/`|Subtree / parent-limb complex-blend rollup in `BitmapCache::auto_blend`|All Ruffle|Extends >90% complex-blend pass reduction to multi-clip outfits where each limb has 1–3 `Overlay`/`HardLight` blends|Implemented|
|[x]|**O12**|C: `ruffle/render/wgpu`|Allow `CacheBatch` to pack filtered cached containers with nested blends|All Ruffle|Keeps filtered UI/nameplate/aura clips with inner blends on batched `FilterBatch` atlas pages|Implemented|
|[x]|**O13**|C: `ruffle/core/`|Reuse thread-local scratch `Vec<u8>` in AVM2 `JSON.stringify`|All Ruffle|Zero Rust-heap reallocations on 2–20 KB bot read payloads (`questStates`, `availableMonsters`, inventory)|Implemented|
|[x]|**O14**|D: `Game.swf` patch|Optional ABC early-return guards on `Game.doAnim` / `World.castSpellFX` / damage popups for `Disable FX` & `Lag Killer`|Ruffle + Turu Mas|Stops ~16k Flash objects/h (`_spFXQueue`) and combat MovieClip/`TextField` allocations at the source|Implemented|
|[x]|**O15**|D: `air_patch/` (Turu Mas)|SmartFox packet hook (drop `sfc.debug`) + off-screen tab `ENTER_FRAME` / no-op `gotoAndStop` guard in `turu_air_patch`|Turu Mas (Android AIR)|Removes SmartFox debug string + JSON overhead and cuts 4-tab shared-stage frame spikes (>50 ms)|Implemented|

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

### O5b: Expose `Animations.as` (`stopAnimations`) as a user-facing Performance option (Implemented)
- **Files:** `host/as3/turu/host/Levers.as`, `bot/src/settings.rs`, `bot/src/api/options.rs`,
  `frontend/src/turu.rs`, `frontend/src/models/application_options.rs`,
  `egui_ui/src/gui/turu/application_options.rs`.
- **Implemented:**
  1. Extended `Levers.as` `setLever("stopAnimations", enabled)` to accept `"others"` and `"all"` scope strings alongside `true` (`"all"`) and `false`/`""` (`""`), keeping the 68-callback `turu.swf` set unchanged.
  2. Added `FreezeAnimations` (`Off`, `Others`, `All`) and `AppSettings::freeze_animations` (default `Off`) in `bot/src/settings.rs`, and applied it on change via `setLever("stopAnimations", scope)` in `bot/src/api/options.rs` (`needs_apply` and `apply_with`) whenever `setLever` is supported by the host.
  3. Added `apply_settings_to_tabs` and `freeze_animations` propagation in `follow_settings_file` (`frontend/src/turu.rs`), exposed `Freeze Animations` (`Off` / `Other Players` / `Players & Map`) as a typed `KindView::Choice` option in `frontend/src/models/application_options.rs` (rendered automatically by Android's `AppOptionsPage.kt`), and wired its chip selector in `egui_ui/src/gui/turu/application_options.rs`.

---

## Track B: Desktop & Android Frame Pacing / Client Loop

### O6: Replace 1 ms `device.poll(Poll)` client wakeups with a GPU completion wakeup (Implemented)
- **Files:** `frontend/src/gpu_waiter.rs`, `egui_ui/src/client_screen.rs`, `app/src/client.rs`.
- **What changed:**
  1. Made `GpuWaiter` `Clone` (`jobs: Option<mpsc::Sender<Job>>`, `thread: Arc<Mutex<Option<JoinHandle<()>>>>`) and added `GpuWaiter::shutdown(&mut self)` so the client waiter thread joins cleanly during exit phase 1 (before DX12 driver unload on Windows).
  2. `ClientScreen` spawns `"Turu client GPU waiter"`, wakes the client loop via `set_readback_wake` on submission completion for both `Readback::Shared` and `Readback::Pixels`, replaces 1 ms / 2 ms / 4 ms polling with a 50 ms safety fallback (`READBACK_FALLBACK_POLL`), and skips `device.poll(Poll)` in `collect()` when the front readback is already done.
  3. Wired `set_readback_wake` and `shutdown_gpu` in both `app/src/client.rs` `run` (after render/present thread settle) and `run_protocol` (using a dedicated `ProtocolEvent::Readback` variant).

### O7: Feed `skipped` pictures into `Pacing` + add step-trial hysteresis (`LIMIT_TRIAL`) (Implemented)
- **Files:** `frontend/src/pacing.rs`, `egui_ui/src/client_screen.rs`.
- **What changed:**
  1. Added EWMA `skip_rate` tracking (`record_picture_slot` / `clear_skips`) in `Pacing`; when `in_flight > 1` and `skip_rate > 0.15`, `plan` requires at least `(draw_divisor + 1).min(16)` and resets `skip_rate` on divisor changes.
  2. Added 5 s step-down trial backoff (`trial_started` / `down_hold_scale`, doubling up to `4x` if a faster divisor steps back up within 5 s and resetting to `1x` once held stably for 5 s).
  3. Wired `record_picture_slot` on due refresh pictures in `ClientScreen::step` (`Pace::Refresh`) and `clear_skips` when leaving `Pace::Refresh` in `plan_pace`, with unit tests in `frontend/src/pacing.rs`.

### O8: Android ADPF `perf_hint`, `ANativeWindow_setFrameRate`, & M0 CPU Telemetry (Implemented)
- **Files:** `android/src/perf_hint.rs`, `android/tests/perf_hint.rs`, `android/src/lib.rs`,
  `android/src/screen.rs`, `android/src/frame_perf.rs`.
- **What changed:**
  1. Added `android/src/perf_hint.rs` with a cross-platform `Controller<B: HintBackend>` state
     machine (`SessionGate`, `CloseReason`, `target_ns_for_fps`, `parse_stat_cpu`) and Android
     `dlsym` bindings against `libandroid.so` for ADPF (`APerformanceHint_*`, API 33+) and
     `ANativeWindow_setFrameRate` (API 30+), gated behind `--no-perf-hint` for A/B testing.
  2. Kept `Render Thread` opt-in (`off` by default per `ca20ee5f9`), while automatically including
     the render thread's OS TID (via `render_thread::on_render_thread`) alongside the engine
     thread's TID in `APerformanceHintSession` whenever `Render Thread` is enabled.
  3. Wired session gating (`on_screen && !headless && !cooling`, with cooling winning), per-frame
     work reporting (including running `draw_cost` estimate on skipped draws so `Screen::behind`
     doesn't trigger false under-budget downclocking), and `ANativeWindow_setFrameRate` resets on
     detach/interpolation/headless into `android/src/lib.rs` and `android/src/screen.rs`.
  4. Added M0 `/proc/self/cpuset` startup logging and per-window `/proc/self/task/<tid>/stat` CPU
     core + `scaling_cur_freq` MHz + ADPF session status to `frame_perf::Snapshot::report`, plus
     host-runnable unit tests in `android/tests/perf_hint.rs`.

### O9: Pool pixel-fallback readback `Vec<u8>` buffers (Implemented)
- **Files:** `frontend/src/shell.rs`, `egui_ui/src/client_screen.rs`, `app/src/client.rs`.
- **What changed:**
  1. Added a bounded recycled-buffer pool (`MAX_RECYCLED_BUFFERS = 2`, capacity capped at 64 MiB) to `FrameSender`'s `Outbox`, recycling both overwritten newest-wins frames and buffers returned after `"Turu Shell Out"` writes them, exposed via `FrameSender::take_pixel_buffer(len)` with a unit test in `frontend/src/shell.rs`.
  2. Added `ClientScreen::set_pixel_pool` used in `collect()` for `Readback::Pixels`, wired to `out.take_pixel_buffer` in both `app/src/client.rs` `run` and `run_protocol`.

---

## Track C: `ruffle/` Submodule, Patches, and Renderer

*(All changes in Track C live in `ruffle/`, marked `// Turu:` or `// AQW build:`, tested and
formatted before bumping the submodule pointer.)*

### O10: Complete R1b on OpenGL ES (`CAN_SHARE_RENDER_PASS_COMMAND_BUFFER`) (Implemented)
- **Files:** `ruffle/patches/wgpu-hal/src/{lib.rs, dynamic/command.rs}`, `ruffle/patches/wgpu-hal/src/gles/{mod.rs, aqw.rs, device.rs, command.rs}`, `ruffle/patches/wgpu-core/src/command/render.rs` (`ruffle` `9ad0241a2`).
- **What changed:**
  1. Added dynamic `CommandEncoder::can_share_render_pass_command_buffer(&self)` and per-device writable storage-resource tracking (`SpareBuffers::has_storage_resources`), plus the `share_cb` lever (default `true`) in `RUFFLE_GL_LEVERS` / `RUFFLE_GL_AB`.
  2. Enabled shared render-pass command buffers on GLES when `share_cb` is on, `MESA_I915_SRGB_SHADER_CLEAR` is off, and no writable storage resources exist, while keeping `gles::CommandEncoder::state.primitive` synchronized across consecutive passes and clearing per-pass vertex buffer bindings and immediates scratch data.
  3. Added a barrier-free `debug_assert!` in `wgpu-core` and unit tests in `gles/command.rs`.

### O11: Subtree / parent-limb complex-blend rollup in `BitmapCache::auto_blend` (Implemented)
- **Files:** `ruffle/core/src/display_object.rs` (`ruffle` `ff636ee09`).
- **What changed:**
  1. Replaced `top_level` in `scan_auto_blend_commands` with `isolated_surface`, rolling up complex blends across `BlendMode::Layer`, `BlendMode::Normal`, and nested blend subtrees (outside stencil-mask geometry) while preserving stage-backdrop safety, `Stage3D`, and `Alpha`/`Erase`/`Shader` rejections.
  2. Added a sustained-settle limb tier (`AUTO_BLEND_LIMB_THRESHOLD = 2`, `AUTO_BLEND_LIMB_SETTLE_FRAMES = 4`) in `AutoBlendState::record_eligible` so 2–3 complex-blend limbs translated by `(tx, ty)` during idle breathing settle and cache cleanly while `>= 4` complex-blend containers keep the 2-frame settle window.

### O12: Expand `CacheBatch` to filtered containers with inner blends (Implemented)
- **Files:** `ruffle/render/wgpu/src/{cache_batch.rs, surface.rs, surface/commands.rs}` (`ruffle` `ff636ee09`).
- **What changed:**
  1. Added `can_batch_in_slot` (allowing nested builtin blends except `Alpha` and `Erase`, rejecting `Shader`, `RenderAlphaMask`, and `RenderStage3D`) and switched `cache_batch::signature` to it.
  2. Made `offset_commands` recursive, added `layer_rect_in_slot` to clamp inner blend surfaces strictly within their packed slot, preserved slot scissors across chunk flushes via `ensure_scissor`, and applied/restored slot scissors around `ChunkSink::complex_blend`.

### O13: Thread-local scratch `Vec<u8>` in AVM2 `JSON.stringify` (Implemented)
- **Files:** `ruffle/core/src/avm2/globals/json.rs` (`ruffle` `ff636ee09`).
- **What changed:**
  1. Added `STRINGIFY_SCRATCH` (`RefCell<Vec<u8>>`) and `with_stringify_scratch` with a `Drop`-based `TrimGuard` (clearing and shrinking capacities above 32 KiB on exit, including early `Err`, and falling back to a fresh buffer on re-entrant `toJSON` calls), with unit tests covering reuse, re-entrancy, and trimming.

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
- **Implemented:**
  - `Options.as` (`host/as3/turu/host/Options.as`): toggles `world.showAnimations = false` (saving/restoring the original value per `world` in a weak-key `Dictionary` without touching `SharedObject`) while `DisableFX` or `LagKiller` is on, calls `mc.clearSpFXQueue()` during `DisableFX` passes, and reports `(disableFX, lagKiller)` to `Host.setVisualFlags` (`AirHost` -> `TuruHost.setVisualFlags` -> `TuruStage`).
  - `turu_air_patch` (`air_patch/src/lib.rs`): injects an early-return `this.spFX == null` guard on `AvatarMC/queueSpFX` under default options, and shared-stage `TuruStage` early-return guards on `AvatarMC/queueSpFX` (`skipAvatarFX`), `World/castSpellFX` (`skipSpellFX`), `World/showActionImpact` & `World/showAuraImpact` (`skipImpact`), and `AvatarMC/queueAnim` (`skipAvatarAnim`, keeping `"Walk"`). All guards are idempotent and degrade gracefully without failing `Report::problem()` if a future `Game.swf` renames a method.

### O15: Turu Mas (`turu_air_patch`) SmartFox packet hook & off-screen tab `ENTER_FRAME` gating
- **Files:** `air_patch/src/lib.rs`, `air/app/src/`, `air/ane/rust/src/`, `host/as3/turu/host/Packets.as`.
- **Problem:**
  1. Ruffle builds get zero-AS3-overhead packet capture from `SocketObserver` (R5), leaving
     `sfc.debug = false`. Turu Mas runs on Adobe AIR, so `turu.swf` still forces `sfc.debug = true`,
     making SmartFox build debug strings for every packet both ways + `JSON.stringify` every `pext`.
  2. Turu Mas runs up to 4 tabs on a single shared AIR stage at 24 FPS without Ruffle's settle/lean
     walks (`docs/HOST_SWF_PROPOSAL.md` Open Questions: ~25% of frames >50 ms with 4 idle tabs in
     Battleon/Yulgar).
- **Implemented:**
  1. `turu_air_patch` (`Options::shared_stage`) pre-checks that all three methods (`SmartFoxClient/SmartFoxClient`, `SmartFoxClient/writeToSocket`, `SmartFoxClient/handleMessage`) match, then hooks them into `TuruStage.socketHooked`, `socketSent`, and `socketReceived` -> `TuruExternal.socketFrom` (raw message, no AS3 `JSON.stringify` array wrapping) -> `Bridge.nativeFlashCall` -> `Bot::on_socket` / `on_socket_closed`. `AirFlashHost::player_packets()` reflects the per-client `SOCKET_HOOKED` bitmask, and `Packets.as` skips `sfc.debug = true`, `onExtension`, and `onDebugMessage` whenever `host.capturesPackets()` is true (leaving `onConnectionLost` active).
  2. `TuruStage`'s shared-stage visual guards (`skipAvatarFX`, `skipSpellFX`, `skipImpact`, `skipAvatarAnim`) also gate spell FX, combat popups, and non-`"Walk"` avatar timeline animations / `checkQueue` `ENTER_FRAME` listeners whenever `client != active`.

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
