# Proposal: Renderer memory and CPU optimizations across `ruffle/`

Status (2026-12-07): All milestones R1–R6 implemented in `ruffle/` (R1 measured on macOS Metal +
Android GLES; R2 measured on Android GLES; R3–R6 verified with unit tests, cross-checks, and
clippy). Each milestone lands in the `ruffle/` submodule (`muktiarafi/ruffle-aqw`, branch `aqw`),
then bumps the submodule here.

## Context and scope

Read `CLAUDE.md`, `docs/ARCHITECTURE.md`, `docs/DIAGNOSTICS.md`, and `docs/GL_RENDERER_PROPOSAL.md`
first.

Mugetsu 2.0.0 and Turu's GL work (`GL_RENDERER_PROPOSAL.md`) already cover the largest high-level
wins: shape geometry/uniform arenas, gradient deduplication, blend-layer caching, batched glow/blur
filters, parallel segment encoding (`segments.rs`), texture-kind allocators, O(used) usage-scope
clearing (`ResourceMetadata::clear`), and GL replay state shadowing (`gles/aqw.rs`).

This proposal collects the **remaining concrete memory and CPU/GPU inefficiencies** found by
auditing the renderer patches across `ruffle/patches/wgpu-core`, `ruffle/patches/wgpu-hal`
(`dx12`, `gles`, `vulkan`, `metal`), and `ruffle/render/wgpu`.

### Already tried and rejected (do not repeat)

From `docs/GL_RENDERER_PROPOSAL.md` (measured on Galaxy S24 FE / ANGLE over Vulkan):
- Keeping the EGL context current across a frame (`current`, G5b): no gain on ANGLE; kept opt-in.
- Recycling `gles::CommandBuffer`s (`recycle`, G5c): no gain on ANGLE; kept opt-in.
- Replacing `glCopyBufferSubData` with CPU-mapped `glBufferSubData` (`upload`, G6): no gain on ANGLE.
- `StoreOp::Discard` for stencil on a target's last pass (Step 5): no gain on ANGLE.
- Increasing texture pool idle budget from 64 MB to 192 MB (Step 5): ~1 ms/picture, not worth the RAM.
- Deferring GL texture creation/deletion off the lock wait (`defer`, Step 5): render thread sets the pace.
- CPU-batching same-state solid-colour shape draws (Step 3): ~16 MB/picture vertex upload, dropped.

---

## Milestones, ordered by expected impact

| # | Area | Primary win | Targets | Status |
|---|---|---|---|---|
| **R1** | `wgpu-core` + `metal` / `gles` | Skip empty Pre-Pass command buffers (and share 1 buffer per segment on Metal/Noop) | macOS (Metal), Android / Linux (GLES) | Implemented & measured (Metal + GLES) |
| **R2** | `wgpu-hal/gles` | Inline `Shadow` arrays + targeted invalidation on copies + index-buffer tracking | Android / Linux (GLES) | Implemented & measured (GLES) |
| **R3** | `wgpu-core` | Cap / trim `CommandAllocator::free_encoders` | Windows (D3D12), Vulkan (all OSes) | Implemented |
| **R4** | `wgpu-hal/dx12` | Shrink `record::Op` (~5× smaller), remove per-op `Vec` allocs, expand `ReplayState` | Windows (D3D12) | Implemented (Windows cross-checked) |
| **R5** | `wgpu-hal/vulkan` + `render/wgpu` | Reconcile Vulkan pool trimming + enable `VK_EXT_memory_budget` on Android | Android / Linux / Windows (Vulkan) | Implemented (cross-checked) |
| **R6** | `render/wgpu` | Remove padded-upload copies & per-frame container / syscall churn | All backends | Implemented |

---

## R1: Skip empty Pre-Pass command buffers on Metal and OpenGL ES

### Problem

`wgpu-core`'s render pass encoder (`ruffle/patches/wgpu-core/src/command/render.rs:2729-2746` and
`command/mod.rs:1056-1081`) skips opening a `"(wgpu internal) Pre Pass"` command buffer only when
`buffer_barriers.is_empty() && transitions.is_empty()`.

However, two backends ignore most or all of those barriers:

1. **Metal** (`ruffle/patches/wgpu-hal/src/metal/command.rs:582-593`): `transition_buffers` and
   `transition_textures` are completely empty no-ops (Metal tracks hazards automatically). Yet every
   render pass that transitions a texture still:
   - calls `encoder.open_pass` → allocates an `MTLCommandBuffer` inside an `autoreleasepool`
     (and encodes a relay wait if enabled),
   - increments `command_buffer_created_not_submitted` against Metal's `MAX_COMMAND_BUFFERS = 4096`
     limit (the exact limit that forced `SEGMENTS_PER_SUBMIT = 16` in
     `ruffle/render/wgpu/src/segments.rs:29-37`),
   - calls the two no-ops and commits an **empty `MTLCommandBuffer`**.
2. **OpenGL ES** (`ruffle/patches/wgpu-hal/src/gles/command.rs:286-337`): `transition_buffers` only
   emits a barrier if `usage.from` contains `BufferUses::STORAGE_READ_WRITE`, and
   `transition_textures` only emits a barrier if `usage.from` intersects
   `TextureUses::STORAGE_READ_WRITE | TextureUses::STORAGE_WRITE_ONLY`. Ruffle's renderer uses
   neither storage buffers nor storage textures. Yet `drain_barriers_into_new_pass` still opens a
   `gles::CommandBuffer`, pushes 0 commands, appends the empty buffer to `encoder.list`, and
   `gles::Queue::submit` replays it — running `reset_state()` (including the unconditional
   `glBindBuffer(ELEMENT_ARRAY_BUFFER, None)` + `self.current_index_buffer.lock()` at
   `gles/queue.rs:104-107`) on every empty command buffer. This explains the ~3× command-buffer-to-pass
   ratio observed in `docs/GL_RENDERER_PROPOSAL.md` (~800 GL command buffers for ~260 render passes;
   ~3,235 for ~1,047).

### Design

#### Step R1a (small, low risk): Skip opening a Pre-Pass buffer when the HAL emits no barriers
- Add a method or associated capability on `wgpu_hal::CommandEncoder` and `DynCommandEncoder`
  (`ruffle/patches/wgpu-hal/src/lib.rs`, `dynamic/command.rs`), e.g.:
  ```rust
  /// Whether this backend emits any commands for the given transition slices.
  fn needs_transition_barriers(
      &self,
      buffers: &[BufferBarrier<'_, A::Buffer>],
      textures: &[TextureBarrier<'_, A::Texture>],
  ) -> bool {
      !buffers.is_empty() || !textures.is_empty()
  }
  ```
  - **Metal:** always returns `false`.
  - **GLES:** returns `false` unless `PrivateCapabilities::MEMORY_BARRIERS` is set AND at least one
    buffer barrier has `from.contains(STORAGE_READ_WRITE)` or one texture barrier has
    `from.intersects(STORAGE_READ_WRITE | STORAGE_WRITE_ONLY)`.
  - **Vulkan / D3D12 / Noop:** keep default (or `false` on `Noop`).
- In `wgpu-core/src/command/mod.rs:1056` (`drain_barriers_into_new_pass`), call
  `encoder.raw.needs_transition_barriers(&buffer_barriers, &texture_barriers)` before
  `encoder.open_pass(label)`. Even better: for `Metal` (always `false`), avoid even collecting the
  `Vec<BufferBarrier>` and `Vec<TextureBarrier>` by exposing `const NEEDS_TRANSITION_BARRIERS: bool`
  or checking before building HAL barriers (still drain `base.buffers` / `base.textures` transitions
  so tracker state stays clean!).

#### Step R1b (bigger win, optional follow-up): Share one command buffer across consecutive render passes on Metal and GLES
- Currently `encode_render_pass` (`wgpu-core/src/command/render.rs:2310-2316`) always calls
  `close_if_open()`, `open_pass(...)`, and `close()` at line 2716 so that a Pre-Pass command buffer
  can be jammed in front of it (`close_and_swap`).
- On backends where no Pre-Pass barrier buffer will be needed (Metal always; GLES when no storage
  transitions occur), if `pending_discard_init_fixups` and `pending_query_resets` are empty and
  `indirect_validation` is `None`, consecutive render passes inside one `CommandEncoder` segment
  can remain in the **same** open `MTLCommandBuffer` or `gles::CommandBuffer`!
- **Invariants to watch carefully:**
  - `DeferredQuerySetResolve::insertion_point` (`wgpu-core/src/command/query.rs`) tracks indices
    into `InnerCommandEncoder::list`; verify query resolves still insert at the right boundary if
    a pass doesn't split `list`.
  - If a pass *does* turn out to have `pending_discard_init_fixups` or `pending_query_resets` (or
    storage barriers on GLES), it must still be able to place those before the pass — so only keep
    the encoder open when the backend guarantees no pre-pass barriers *and* you check/handle fixups
    and query resets (note `pending_discard_init_fixups` is populated in `RenderPassInfo::start`,
    before `begin_render_pass` commands run, so if it's non-empty or `occlusion_query_set` /
    `timestamp_writes` is present, fall back to splitting).
  - On GLES, sharing one `gles::CommandBuffer` across passes removes inter-pass `reset_state()` and
    cuts command buffer allocations from ~800/picture to ~15–40/picture. Check that `gles::CommandEncoder`'s
    `self.state` resets properly at `begin_render_pass` (not only in `begin_encoding`) — verify
    `gles/command.rs` before enabling R1b on GLES!

### Expected gain & measurement
- **R1a:** Cuts `MTLCommandBuffer` count and `gles::CommandBuffer` count by ~40–50% with negligible
  risk.
- **R1b:** Cuts Metal command buffers per picture from hundreds/thousands down to one per segment
  (~16–40).
- Measure on Android with `RUFFLE_GL_STATS=1` (`command buffers/s`, `submit ms/s`, `state`/`buffer`
  calls) and on macOS with `TURU_PERF_LOG=5` (`finish_encoding`, `submit`).

### Implementation status (2026-12-07)
- **Verified:** All claims in R1 matched the `ruffle/` source (`metal/command.rs`, `gles/command.rs`,
  `gles/queue.rs`, `wgpu-core/src/command/{mod,render}.rs`).
- **Implemented R1a (Metal, GLES, Noop):**
  - Added `HAS_TRANSITION_BARRIERS`, `CAN_SHARE_RENDER_PASS_COMMAND_BUFFER`, and
    `needs_transition_barriers(...)` to `wgpu_hal::CommandEncoder` and `DynCommandEncoder`.
  - Added `pending_transitions()` and `clear_transitions()` on `BufferTracker` and `TextureTracker`
    so `drain_barriers_into_new_pass` and `drain_barriers` skip both HAL barrier `Vec` allocations
    and empty Pre-Pass command buffers when no backend barriers are needed.
  - Added unit tests in `wgpu-hal/src/gles/command.rs` and `wgpu-hal/src/noop/command.rs`.
- **Implemented R1b (Metal and Noop only):**
  - Enabled in `wgpu-core/src/command/render.rs` when `can_share_render_pass_command_buffer()` is
    true and `!texture_memory_actions.has_discards()`, `occlusion_query_set.is_none()`,
    `timestamp_writes.is_none()`, and `device.indirect_validation.is_none()`.
  - **Deferred on GLES:** `gles::CommandEncoder::state` (and `has_pass_label`) is only reset in
    `begin_encoding`, not `begin_render_pass`, and storage barriers cannot be ruled out before a
    pass finishes recording. GLES takes R1a only.
- **Measurements (macOS Metal, 2026-12-07):**
  Measured back-to-back in Battleon on a quiet server (`twig`, 55 s each, `TURU_PERF_LOG=5`,
  debug `turu` build with identical Rust heap ~190–200 MB):
  - **Process RSS (settled):** `708–737 MB` (peak `741 MB`) → **`374–382 MB` (peak `443 MB`)**
    — **~330 MB lower RSS (~46% reduction)** from eliminating ~350+ `MTLCommandBuffer`s/picture
    down to ~13/picture (1 per segment).
  - **Commit:** `563 MB` → **`545 MB`** (-18 MB).
  - **Frame time (matched complexity: ~174–179 passes, ~5,430–5,590 draws, ~13 segments/picture):**
    `47.3–50.5 ms` avg (`16–28` slow frames / 5 s, `21.0–21.6 pictures/s`) → **`43.6–43.9 ms` avg**
    (`2–3` slow frames / 5 s, `22.7–23.2 pictures/s`) — **~3.5–6.5 ms/frame faster** with zero
    wgpu/Metal warnings or errors.
  - **Android GLES measurement (2026-12-07):**
    Measured back-to-back on `turu_api36 -gpu host` (`Android Emulator OpenGL ES Translator
    (Apple M5)`, OpenGL ES 3.0) in Battleon on `twig` (65 s each, release Rust build,
    `--graphics gl --perf-log 5 --env RUFFLE_GL_STATS=1`):
    - **Command buffers / pass:** `3.15–3.19` → **`2.07–2.16`** (**−1.00 to −1.09 CB/pass, ~32–34%
      fewer `gles::CommandBuffer`s**, eliminating every empty Pre-Pass barrier buffer).
    - **Matched pass-rate window (~1,600–1,800 passes/s):** `5,286–5,963 command buffers/s` →
      **`3,389–3,799 command buffers/s`** (~36% fewer), `finish_encoding` `1.72–1.96 ms/pic` →
      **`1.46–1.81 ms/pic`**, with zero GL errors or panics.

---

## R2: Eliminate `Replay::forget()` churn and heap allocations in OpenGL / GLES

### Problem

In `ruffle/patches/wgpu-hal/src/gles/aqw.rs`:

1. **`Shadow` allocates 7 `Vec`s per submit and drops/reallocates all 7 on every copy:**
   `Shadow` (`aqw.rs:289-323`) stores `textures`, `samplers`, `buffer_ranges`, `attrib_enabled`,
   `attrib_divisor`, `binding_divisor`, and `vertex_buffers` as heap `Vec`s.
   `Replay::forget()` (`aqw.rs:492-494`) does `self.s = Shadow::default()`, freeing all 7 `Vec`s.
2. **Overly broad invalidation on copy commands:**
   `Replay::unmodeled()` (`aqw.rs:1098-1109`) marks `CopyBufferToBuffer`, `CopyBufferToTexture`,
   `CopyTextureToBuffer`, `CopyTextureToTexture`, and `ClearBuffer` with `changes_state = true`,
   triggering `self.forget()`.
   `docs/GL_RENDERER_PROPOSAL.md` G5 measured **~31,000 `CopyBufferToBuffer` / `CopyTextureToTexture`
   per second** (~2,500/picture) on a phone. Inspecting `ruffle/patches/wgpu-hal/src/gles/queue.rs`
   shows what each copy actually modifies:
   - `CopyBufferToBuffer` (`queue.rs:407-487`): binds `COPY_READ_BUFFER` and `COPY_WRITE_BUFFER`
     (or temporarily `ELEMENT_ARRAY_BUFFER`, which it explicitly restores from
     `self.current_index_buffer` at lines 477-483). Touches **zero** fields of `Shadow`.
   - `ClearBuffer` (`queue.rs:365-406`): binds `COPY_READ_BUFFER` / `dst_target` (check lines
     365-399: if `dst_target` can be `ARRAY_BUFFER`, invalidate only `s.array_buffer`; if
     `UNIFORM_BUFFER` / `SHADER_STORAGE_BUFFER`, note `glBindBuffer` only affects the generic
     binding point, NOT indexed `glBindBufferRange` slots unless `dst_target` is indexed — verify
     driver behaviour, and at most invalidate `s.array_buffer` + `s.buffer_ranges`).
   - `CopyBufferToTexture` (`queue.rs:776-913`): calls `glBindTexture(dst_target, Some(dst))` on
     the currently active texture unit, sets `UNPACK_*`, and binds/unbinds `PIXEL_UNPACK_BUFFER`.
     Only invalidates `s.textures[active_unit]` (or all `s.textures` if `active_texture` is `None`).
   - `CopyTextureToTexture` (`queue.rs:714-775`): binds `READ_FRAMEBUFFER` to `copy_fbo` and calls
     `glBindTexture(dst_target, Some(dst))`. Only invalidates `s.read_fbo` and
     `s.textures[active_unit]` (or all `s.textures` if `active_texture` is `None`).
   - `CopyTextureToBuffer` (`queue.rs:914-975`): binds `READ_FRAMEBUFFER` to `copy_fbo` and
     binds/unbinds `PIXEL_PACK_BUFFER`. Only invalidates `s.read_fbo`.
   - `ResolveAttachment`: modifies `READ_FRAMEBUFFER`, `DRAW_FRAMEBUFFER` (verify `queue.rs`), and
     possibly `SCISSOR_TEST` — keep `forget()` or narrow after verifying `queue.rs`.
3. **O(N) linear scan in `texture_levels`:** `aqw.rs:879-888` scans `Vec<(glow::Texture, i32, i32)>`
   linearly on every `BindTexture`, growing with unique textures bound per submit.
4. **Unconditional `ELEMENT_ARRAY_BUFFER` unbind and mutex lock in `reset_state`:**
   `gles/queue.rs:104-107` always calls `gl.bind_buffer(ELEMENT_ARRAY_BUFFER, None)` and locks
   `self.current_index_buffer` on every command buffer even when already `None`.
5. **Unconditional `Instant::now()`:** `gles/queue.rs:1918` calls `Instant::now()` on every submit
   even when `stats_enabled()` is `false`.

### Design

1. Replace the 7 `Vec`s in `Shadow` with fixed-size inline storage (falling back to not-skipping
   only for indices past the inline bound, which Ruffle never hits):
   - `textures: [Option<(u32, glow::Texture)>; 16]`
   - `samplers: [Option<Option<glow::Sampler>>; 16]`
   - `attrib_enabled: [Option<bool>; 16]`
   - `attrib_divisor: [Option<u32>; 16]`
   - `binding_divisor: [Option<u32>; 16]`
   - `vertex_buffers: [Option<(glow::Buffer, i32, i32)>; 16]`
   - `buffer_ranges: arrayvec::ArrayVec<((u32, u32), (glow::Buffer, i32, i32)), 16>` (or fixed
     `[Option<(glow::Buffer, i32, i32)>; 16]` for `UNIFORM_BUFFER` slots 0..16, which are 100% of
     Ruffle's range binds, with fallback for other targets).
   Zero heap allocations in `Shadow` and `Replay::forget()`.
2. Replace `changes_state: bool` in `Replay::unmodeled()` with targeted invalidation for the copy
   commands above (double-check every GL call in `gles/queue.rs` for each copy command first, and
   keep a `RUFFLE_GL_LEVERS` / `RUFFLE_GL_AB` switch or include under `state` so A/B testing is
   trivial).
3. Replace `texture_levels: Vec<...>` with `rustc_hash::FxHashMap` / `hashbrown::HashMap` (check
   what's already in `wgpu-hal/Cargo.toml`: `hashbrown` is already a dependency!).
4. Track `element_array_buffer: Option<Option<glow::Buffer>>` in `Shadow` (and sync
   `current_index_buffer` only once or when changed) so `reset_state` skips redundant
   `glBindBuffer(ELEMENT_ARRAY_BUFFER, None)`.
5. Change `gles/queue.rs:1918` to `let started = super::aqw::stats_enabled().then(std::time::Instant::now);`.

### Verification
- Unit tests in `gles/aqw.rs` covering targeted invalidation (copy commands preserve unrelated
  shadowed state and invalidate the exact affected bindings) and out-of-bounds slot handling.
- Screenshot comparison on Android emulator (`-gpu host` and `-gpu swiftshader_indirect`) with
  `RUFFLE_GL_LEVERS=none` vs default, and `RUFFLE_GL_STATS=1` to confirm fewer state/texture/buffer
  calls and lower `submit` time.

### Implementation status & measurements (2026-12-07)
- **Implemented in `ruffle/patches/wgpu-hal/src/gles/{aqw,queue}.rs`:**
  - Replaced all 7 heap `Vec`s in `Shadow` with fixed-size inline arrays (`SLOTS = 16`, with
    out-of-bounds slots falling back to not skipping) so `Shadow` and `Replay::forget()` do zero
    heap allocations.
  - Replaced broad `changes_state: bool` / `self.forget()` in `Replay::unmodeled()` with targeted
    `Invalidation` (`CopyBufferToBuffer` → `None`; `ClearBuffer` → matching buffer target;
    `CopyBufferToTexture` → active texture unit; `CopyTextureToBuffer` → `read_fbo`;
    `CopyTextureToTexture` → `read_fbo` + active texture unit; `ResolveAttachment` → `All`).
  - Replaced `texture_levels` `Vec` with `hashbrown::HashMap` on native (`#[cfg(not(webgl))]`).
  - Added `Replay::bind_element_array_buffer` to shadow `ELEMENT_ARRAY_BUFFER` and skip redundant
    `glBindBuffer(ELEMENT_ARRAY_BUFFER, ...)` + `Queue::current_index_buffer.lock()` in
    `reset_state` and `SetIndexBuffer`.
  - Gated `Instant::now()` in `gles::Queue::submit` behind `stats_enabled()`.
  - Added unit tests in `gles/aqw.rs` for `same_at` / `clear_at` out-of-bounds safety and targeted
    invalidation.
- **Measurements (Android GLES, `turu_api36 -gpu host`, Battleon on `twig`, 65 s, release Rust,
  `--graphics gl --perf-log 5 --env RUFFLE_GL_STATS=1`):**
  - **`buffer` GL calls / pass:** `41.9–53.2` (`0.6–1.9` skipped/pass) → **`13.9–14.5`**
    (**`39.9–43.3` skipped/pass, ~70% fewer buffer bind calls** and matching reduction in
    `current_index_buffer` locks).
  - **`state` GL calls / pass:** `28.7–33.2` (`79–114` skipped/pass) → **`19.8–20.7`**
    (**`112–120` skipped/pass, ~33% fewer state calls**).
  - **Overall GL call skip rate:** `46.3–47.9%` → **`54.4–54.5%`**, with zero GL errors or panics.

---

## R3: Cap / trim `wgpu-core::CommandAllocator::free_encoders`

### Problem

`ruffle/patches/wgpu-core/src/command/allocator.rs:15-51` pools finished `hal::CommandEncoder`s in
`free_encoders: Mutex<Vec<Box<dyn hal::DynCommandEncoder>>>` with **no upper bound and no
trimming**.

Because `segments.rs` cuts crowded frames into dozens of encoders across 3–5 frames in flight,
`free_encoders` grows to **200+ live encoders** (documented in `wgpu-hal/src/lib.rs:318` and
`dx12/command.rs:124`) and never shrinks after leaving a crowded room:
- **D3D12:** Every `dx12::CommandEncoder` owns an `ID3D12CommandAllocator`. Calling
  `ID3D12CommandAllocator::Reset()` does **not** release committed backing pages to the OS — all
  200+ allocators stay at their peak high-water mark until destroyed. Each also holds up to
  `4 × 256` `Op`s in `free_ops` and `temp` `Vec` capacities.
- **Vulkan:** Every `vulkan::CommandEncoder` owns a `VkCommandPool`, up to 16 `vk::CommandBuffer`s
  (225 × 16 = 3,600 live command buffers), a `framebuffers` `FastHashMap`, and `temp` `Vec`s.
- **All backends:** `Device::usage_scopes` (`wgpu-core/src/track/mod.rs:516-535`) is likewise
  unbounded (in practice bounded by rayon thread concurrency, though its `Vec` tables stay sized to
  the historical maximum tracker index).

### Design

1. In `CommandAllocator::release_encoder` (`wgpu-core/src/command/allocator.rs:48-51`), cap
   `free_encoders.len()` at a configurable limit (default e.g. `64`, overrideable with
   `WGPU_MAX_FREE_ENCODERS` for A/B testing; `0` = drop every encoder, `usize::MAX` = upstream
   unbounded). When full, drop the returned `encoder` outside the lock (`drop(encoder)` after
   releasing `free_encoders` mutex!).
   - **Important:** When dropping a `vulkan::CommandEncoder` or `dx12::CommandEncoder`, verify
     `Drop` destroys its `VkCommandPool` / `ID3D12CommandAllocator` cleanly. Note `release_encoder`
     is only called from `EncoderInFlight::drop` *after* `reset_all` has already confirmed the GPU
     is done with all command buffers from that encoder — verify this in
     `wgpu-core/src/device/life.rs` and `wgpu-hal/src/{vulkan,dx12}/command.rs`!
2. Also add a `CommandAllocator::trim(&self, keep: usize)` method wired into
   `Device::aqw_trim_memory` / `WgpuRenderBackend::aqw_trim_memory` (or called under
   `MEMORY_PRESSURE` / Free Memory Now), which drains `free_encoders` down to `keep` (e.g. `16`) and
   drops the excess outside the lock.
3. Wait: check `vulkan::CommandEncoder::Drop` (`wgpu-hal/src/vulkan/mod.rs:1120`) to verify
   `AQW_COMMAND_BUFFERS` is decremented when an encoder is dropped! (Look at `vulkan/mod.rs:1126` —
   it already adjusts `AQW_COMMAND_BUFFERS` on drop; verify it matches.)

### Verification
- Unit test on `CommandAllocator` verifying the cap drops surplus encoders.
- Perf log check (`command_encoders` in `aqw_memory_report()`, `render/wgpu/src/backend.rs:254`)
  before and after entering/leaving a crowded room, verifying `command_encoders` drops back to the
  cap instead of staying at 200+.

### Implementation status (2026-12-07)
- **Verified:** `InnerCommandEncoder::drop` (`wgpu-core/src/command/mod.rs:822-834`) always calls
  `discard_encoding()` (if open) and `reset_all(...)` before `release_encoder(raw)`. Every HAL
  backend's `Drop for CommandEncoder` (`vulkan`, `dx12`, `metal`, `gles`) cleans up its native
  pool/allocator and decrements `counters.command_encoders` (and `AQW_COMMAND_BUFFERS` on Vulkan).
- **Implemented:**
  - `ruffle/patches/wgpu-core/src/command/allocator.rs`: Capped `release_encoder` at
    `DEFAULT_MAX_FREE_ENCODERS = 64` (overrideable with `WGPU_MAX_FREE_ENCODERS`; `0` drops every
    returned encoder), dropping overflow encoders outside the `free_encoders` mutex. Added
    `trim_all(keep)` (dropping excess encoders outside the pool locks) and unit tests for
    `push_capped` and `drain_excess`.
  - `ruffle/patches/wgpu-core/src/lib.rs`: Exposed `pub fn aqw_trim_command_encoders(keep: usize)`.
  - `ruffle/render/wgpu/src/lib.rs`: Called `wgpu_core::aqw_trim_command_encoders(16)` from
    `release_gpu_memory(...)` (used by `aqw_trim_memory` / Free Memory Now and OOM retry).
- **Checks:** `cargo test -p ruffle_render_wgpu --lib` (20 passed) and workspace clippy (`-D warnings`)
  pass with 0 warnings. Crowded-room D3D12 / Vulkan commit measurement pending.

---

## R4: Shrink D3D12 `record::Op` (~5× smaller) and remove per-op heap allocations

### Problem

In `ruffle/patches/wgpu-hal/src/dx12/record.rs`:

1. **`size_of::<Op>()` is ~144–160 bytes** because `Op::CopyTextureRegion` (`lines 51-58`) embeds
   two `D3D12_TEXTURE_COPY_LOCATION` structs (~48 B each) + `Option<D3D12_BOX>` (~28 B) + `x/y/z`
   inline. 95%+ of recorded ops (`DrawIndexed`, `GraphicsConstant`, `GraphicsTable`, `GraphicsCbv`,
   `StencilRef`, `Topology`) only need 16–24 bytes, so `Vec<Op>` wastes ~80% of its memory and
   CPU cache lines on both recording and replay (and each recycled `free_ops` buffer of capacity 256
   holds ~39 KB instead of ~8 KB).
2. **Hot-path heap allocations per pass and per draw:**
   - `Op::SetDescriptorHeaps(Vec<Option<ID3D12DescriptorHeap>>)` (`line 33`): D3D12 supports at
     most **2** heaps (`dx12/command.rs:146-155` always passes 2 heaps in `begin_pass` and 0 in
     `end_pass`). Currently `begin_pass` allocates a `Vec` (+ 2 COM `AddRef`s), `end_pass` pushes
     an empty `SetDescriptorHeaps(Vec::new())` that `replay` ignores (`lines 501-503`), and
     **`replay` allocates another `Vec<usize>` on every pass** (`lines 504-507`) just to compare two
     raw pointers.
   - `Op::VertexBuffers(u32, Vec<D3D12_VERTEX_BUFFER_VIEW>)` (`line 34`): `dx12/command.rs:168`
     **always** binds 1 view (`[..1]`), allocating a 1-element `Vec` on every vertex buffer bind.
   - `Op::Viewports(Vec<D3D12_VIEWPORT>)` and `Op::Scissors(Vec<RECT>)` (`lines 95-96`):
     `dx12/command.rs:1105-1106, 1373, 1387` **always** pass `core::slice::from_ref(...)` (1 item).
   - `Op::RenderTargets { rtvs: Vec<...>, .. }` (`lines 77-82`): Ruffle almost always binds 1 RTV.
   - `Op::Barriers(Vec<ManuallyDrop<D3D12_RESOURCE_BARRIER>>)` (`line 42`): allocates a small `Vec`
     per barrier call.
3. **`ReplayState` (`lines 467-469`) only deduplicates `SetDescriptorHeaps`:** When merging ~48
   render passes into one `ID3D12GraphicsCommandList`, consecutive passes also re-emit identical
   `SetGraphicsRootSignature`, `SetPipelineState`, `IASetPrimitiveTopology`, `OMSetStencilRef`,
   `IASetIndexBuffer`, `RSSetViewports`, and `RSSetScissorRects` because `begin_pass` clears
   `self.pass`.
4. **`merge_command_buffers` (`dx12/command.rs:487, 519`):** Replaces `*command_buffers = merged;`
   where `merged` has capacity 4, discarding `command_buffers`'s capacity (~64) every finish.

### Design

1. **Box large rare variants** in `Op`:
   - `CopyTextureRegion(Box<CopyTextureRegionOp>)`
   - `ExecuteIndirect(Box<ExecuteIndirectOp>)`
   - `ResolveQueryData(Box<ResolveQueryDataOp>)`
   - `CopyBufferRegion(Box<CopyBufferRegionOp>)`
   - `ResolveSubresource(Box<ResolveSubresourceOp>)`
   - `ClearRtv(Box<ClearRtvOp>)` / `ClearDsv(Box<ClearDsvOp>)` (or inline without `Option<Vec<RECT>>` when `rects` is `None` — `ClearRenderTargetView` / `ClearDepthStencilView` in `dx12/command.rs` almost always pass `rects: None`).
   Add a `const _: () = assert!(core::mem::size_of::<Op>() <= 40);` (aim for `<= 32` bytes!) so
   future edits can't silently re-bloat `Op`.
2. **Inline single-element slices (zero heap alloc):**
   - `SetDescriptorHeaps([Option<ID3D12DescriptorHeap>; 2])` (and skip recording empty
     `SetDescriptorHeaps(&[])` in `Recorder::SetDescriptorHeaps` when `heaps.is_empty()`). Store
     `heaps: [usize; 2]` in `ReplayState` — zero heap allocations on record or replay.
   - `VertexBuffer(u32, D3D12_VERTEX_BUFFER_VIEW)` when `views.len() == 1` (plus
     `VertexBuffers(u32, Box<[D3D12_VERTEX_BUFFER_VIEW]>)` fallback if ever `len != 1`).
   - `Viewport(D3D12_VIEWPORT)` / `Scissor(Foundation::RECT)` for `len == 1` (plus boxed slice
     fallback).
   - `RenderTarget { rtv: Option<D3D12_CPU_DESCRIPTOR_HANDLE>, dsv: Option<D3D12_CPU_DESCRIPTOR_HANDLE> }`
     for `count <= 1` (plus boxed `RenderTargets` fallback for MRT).
   - Store barriers in a side `Vec<ManuallyDrop<D3D12_RESOURCE_BARRIER>>` on `Recorder` (returned
     with `ops` and recycled alongside `ops`), referenced by `Op::Barriers(u32, u32)` (`start`,
     `len`).
3. **Expand `ReplayState`** in `dx12/record.rs` to deduplicate across consecutive passes in the same
   command list:
   - `graphics_root_sig: usize` (raw pointer; invalidate cached root tables/CBVs/constants when it
     changes!)
   - `pipeline: usize` (raw pointer)
   - `topology: Option<D3D_PRIMITIVE_TOPOLOGY>`
   - `stencil_ref: Option<u32>`
   - `viewport: Option<[u32; 6]>` / `scissor: Option<[i32; 4]>` (bit-exact comparison)
   - **Caution:** Never deduplicate `GraphicsTable` / `GraphicsCbv` / `GraphicsConstant` unless
     `graphics_root_sig` is unchanged AND you clear that cache whenever `SetGraphicsRootSignature`
     changes (D3D12 invalidates root arguments on root-signature change). Same for `Compute*`.
4. **Type-check for Windows from macOS** as documented in `docs/STATUS.md` ("Things to know") since
   D3D12 code is `#[cfg(windows)]`.

### Implementation status (2026-12-07)
- **Implemented in `ruffle/patches/wgpu-hal/src/dx12/{record,command,mod}.rs`:**
  - Boxed rare large variants (`CopyBufferRegion`, `CopyTextureRegion`, `ResolveQueryData`,
    `RenderTargets`, `ClearRtvRects`, `ClearDsvRects`, `ResolveSubresource`, `ExecuteIndirect`)
    and pinned `const _: () = assert!(size_of::<Op>() <= 32);` (5× smaller than the previous ~160 B).
  - Inlined hot single-element calls with zero heap allocation: `SetDescriptorHeaps([Option<_>; 2])`
    (skipping empty `&[]`), `VertexBuffer`, `RenderTarget`, `ClearRtv`, `ClearDsv`, `Viewport`,
    and `Scissor`, with boxed-slice fallbacks for multi-element slices.
  - Added `RecordedOps` pairing `ops` with a recycled `barriers` side buffer (`Op::Barriers(start, len)`),
    removing per-barrier `Vec` allocations.
  - Expanded `ReplayState` with zero-alloc `[usize; 2]` heap tracking plus `graphics_root_sig`,
    `compute_root_sig`, `pipeline`, `topology`, `stencil_ref`, single `viewport` (bit-exact), and
    single `scissor` deduplication across merged passes.
  - Updated `merge_command_buffers` to collect merged native lists in `SmallVec<[_; 4]>` and
    `command_buffers.extend(merged)` so `command_buffers` keeps its existing capacity.
- **Checks:** `cargo check -p ruffle_render_wgpu --target x86_64-pc-windows-msvc` passed with
  0 warnings and confirmed `size_of::<Op>() <= 32`. Runtime benchmark pending on Windows D3D12.

---

## R5: Reconcile Vulkan pool trimming and enable `VK_EXT_memory_budget` on Android

### Problem

1. **Vulkan command-buffer churn vs. slab retention (`ruffle/patches/wgpu-hal/src/vulkan/command.rs:268-297`):**
   - `reset_all` currently frees every command buffer beyond `MAX_FREE_COMMAND_BUFFERS = 16` AND
     passes `vk::CommandPoolResetFlags::RELEASE_RESOURCES` on every reset where `excess > 0`.
   - Because one segment (`PASSES_PER_SEGMENT = 48`) uses ~50–96 command buffers, `excess > 0`
     fires on almost every frame for every active encoder, causing continuous `vkFreeCommandBuffers`
     + `vkAllocateCommandBuffers` churn.
   - As Mugetsu measured (`ruffle/patches/wgpu-hal/src/lib.rs:320-323`), on desktop NVIDIA Vulkan
     freeing single command buffers from a pool does not return slab memory (it grew commit by
     ~400 MB), whereas destroying/replacing an oversized pool (`RUFFLE_LEAN_POOLS`) or dropping
     excess pooled encoders (R3) returns all of it.
   - Also a minor unnecessary allocation at `vulkan/command.rs:271`:
     `let freed = self.free.split_off(self.free.len() - excess);` allocates a `Vec` on every reset
     just to pass a slice. `&self.free[MAX_FREE_COMMAND_BUFFERS..]` followed by
     `self.free.truncate(MAX_FREE_COMMAND_BUFFERS)` is zero-allocation.
2. **Missing `VK_EXT_memory_budget` on Android (`ruffle/render/wgpu/src/backend.rs:107-112`):**
   ```rust
   #[cfg(target_os = "android")]
   {
       return adapter
           .as_hal::<wgpu::hal::api::Gles>()
           .and_then(|adapter| adapter.memory_budget());
   }
   ```
   On Android, `adapter_memory()` only queries `Gles` (which always returns `None` on GLES) and
   never queries `Vulkan`, unlike the Linux branch right above it (`lines 93-104`). Phones running
   Vulkan (selected in Options or via `gl_guard` fallback) therefore never get GPU memory budgets
   for `MEMORY_PRESSURE` and trimming.

### Design

1. In `render/wgpu/src/backend.rs:107-112`, query `Vulkan` first on Android, falling back to `Gles`
   (matching the Linux branch).
2. In `vulkan/command.rs:271` (and line 288 for `test.keep`), replace `split_off` with slicing +
   `truncate` (zero heap allocation).
3. Once R3 caps `CommandAllocator::free_encoders`, revisit `MAX_FREE_COMMAND_BUFFERS`:
   - Raise it to match a normal segment (e.g. `64` or `96`) so steady-state segments don't
     allocate/free command buffers every frame.
   - Gate `vkFreeCommandBuffers` + `RELEASE_RESOURCES` or enable safe pool replacement
     (`aqw_pool_limit`, checking `done >= submitted`) for pools that spike above a higher watermark
     (e.g. `128`), and measure commit + frame time on both Android Vulkan and desktop Vulkan.

### Implementation status (2026-12-07)
- **Implemented:**
  - `ruffle/render/wgpu/src/backend.rs`: Unified the Linux and Android branches in `adapter_memory()`
    to query `Vulkan::memory_budget()` (`VK_EXT_memory_budget`) first, falling back to `Gles`.
  - `ruffle/patches/wgpu-hal/src/vulkan/command.rs`: Replaced `self.free.split_off(...)` with
    zero-allocation `&self.free[keep..]` + `self.free.truncate(keep)` in `reset_all` (both the
    default trim and `test.keep`), and raised `MAX_FREE_COMMAND_BUFFERS` from `16` to `64` now
    that R3 caps `CommandAllocator::free_encoders`.
- **Checks:** `cargo check -p ruffle_render_wgpu --target x86_64-pc-windows-msvc`,
  `cargo check -p ruffle_render_wgpu --target aarch64-linux-android`, and workspace clippy
  (`-D warnings`) passed with 0 warnings.

---

## R6: Remove upload copies and per-frame container / syscall churn in `render/wgpu`

Low-risk wins that apply to **all** backends (Metal, Vulkan, D3D12, GLES):

1. **`BufferArena::alloc_at_multiple` (`ruffle/render/wgpu/src/arena.rs:280-287`):**
   When `data.len() != size` (true for almost every vertex/index upload due to alignment padding),
   it allocates `let mut padded = vec![0; ...]`, copies `data` into `padded`, and copies `padded`
   into the mapped staging `view`. Write directly into `view` instead:
   ```rust
   let lead = (data_start - start) as usize;
   let end = lead + data.len();
   if lead > 0 {
       view[..lead].fill(0);
   }
   view[lead..end].copy_from_slice(data);
   if end < view.len() {
       view[end..].fill(0);
   }
   ```
   Zero heap allocation and half the memory copy bandwidth during room/gear loads.

2. **`BufferArena::end_frame` (`ruffle/render/wgpu/src/arena.rs:294-308`):**
   Calls `std::mem::take(&mut inner.pending).into_iter().partition(...)` every frame even when
   `pending` is empty (allocating two `Vec`s). Change `pending` to `VecDeque<(u64, usize, Range<u64>)>`
   (entries are pushed in monotonically non-decreasing `frame` order), and pop ready entries from
   the front in a `while` loop — O(ready) with zero allocations.

3. **`LayerCache` (`ruffle/render/wgpu/src/layer_cache.rs`):**
   - `lookup()` (`line 199`) and `insert()` (`line 332`) call `Instant::now()` on every layer hit
     (~300–500 times per picture). Pass a single `now: Instant` captured once at the start of the
     atlas planning loop (`surface/commands.rs:1469`) and once for `insert` batch.
   - `end_picture()` (`line 359`) does `self.seen_last = std::mem::take(&mut self.seen_now)`,
     dropping `seen_last`'s hash table and reallocating `seen_now` from capacity 0 every picture.
     Use `std::mem::swap(&mut self.seen_last, &mut self.seen_now); self.seen_now.clear();`.
   - Switch `entries`, `seen_last`, `seen_now`, `page_made`, and `end_picture`'s `pages` / `sparse`
     from SipHash `std::collections::{HashMap, HashSet}` to `fnv::{FnvHashMap, FnvHashSet}`
     (already a dependency of `ruffle_render_wgpu`). Also consider reusing a scratch `pages` map on
     `LayerCache` (`self.scratch_pages.clear()`) instead of allocating per picture.
   - In `layer_key()` (`line 471`), evaluate replacing SipHash `DefaultHasher` with a fast 64-bit
     non-cryptographic hasher (keep collision resistance high — e.g. `FxHash`/`foldhash` or keep
     SipHash if `layer_keys` in the perf log is already negligible; check `of which layer_keys` in
     `TURU_PERF_LOG` first!).

4. **`TexturePool::limit_idle_bytes` (`ruffle/render/wgpu/src/buffer_pool.rs:326-361`):**
   Currently allocates `let mut sizes: Vec<(u64, TextureKey, u64)>` across every size bucket on
   **every frame** even when `total <= allowed` (the normal steady state). Sum `total` in a plain
   iterator pass first, and only collect + sort `sizes` when `budget != 0 && total > allowed`.

5. **`PendingDraw::new_with` (`ruffle/render/wgpu/src/mesh.rs:129-169`) + `BufferBuilder` (`buffer_builder.rs`):**
   Currently collects converted vertices (`Vec<PosColorVertex>` / `Vec<PosUvVertex>`) and 16-bit
   indices (`Vec<u16>`) into temporary `Vec`s per draw, only to immediately copy them into
   `BufferBuilder::inner` and drop them. Add `BufferBuilder::add_strided_iter<T: NoUninit>(iter: impl ExactSizeIterator<Item = T>)`
   that aligns `self.inner`, reserves `iter.len() * size_of::<T>()`, and writes each item's bytes
   directly into `self.inner` with zero intermediate `Vec` allocations.

### Implementation status (2026-12-07)
- **Implemented across `ruffle/render/wgpu/src/`:**
  - `arena.rs`: Direct staging writes via `view.slice(..lead).fill(0)`, `view.slice(lead..end).copy_from_slice(data)`,
    `view.slice(end..).fill(0)` (zero temporary padded `Vec`); switched `ArenaInner::pending` to
    `VecDeque` with O(ready) front-popping in `end_frame()`.
  - `layer_cache.rs` & `surface/commands.rs`: Passed a single `Instant` captured per lookup/insert
    batch (and locked `layer_cache()` once per atlas page instead of per layer); swapped + cleared
    `seen_last`/`seen_now` instead of reallocating; switched `entries`, `seen_last`, `seen_now`,
    `page_made`, `reported`, `stats`, and `end_picture`'s `pages`/`sparse` to `FnvHashMap`/`FnvHashSet`
    with a reused `scratch_pages` map; kept `DefaultHasher` in `layer_key()` (`of which layer_keys`
    was already ~0.06 ms/pic).
  - `buffer_pool.rs`: Summed idle bytes in a plain iterator pass in `TexturePool::limit_idle_bytes`,
    only collecting + sorting `sizes` when `budget != 0 && total > allowed`.
  - `buffer_builder.rs` & `mesh.rs`: Added `BufferBuilder::add_strided_iter` and used it in
    `PendingDraw::new_with` for `Color`, `Gradient`, `Bitmap` vertices and `Uint16` indices.
- **Checks:** `cargo test -p ruffle_render_wgpu --lib` (20 passed) and workspace clippy (`-D warnings`)
  passed with 0 warnings.

---

## Rules and workflow reminders for the implementing agent

- **Where changes live:** All edits above belong in the `ruffle/` submodule (`muktiarafi/ruffle-aqw`).
  Mark new changes with `// Turu:` or `// AQW build:` comments matching surrounding files.
  Do **not** push or force-push (`CLAUDE.md`, "Never push or open a pull request unasked").
- **Formatting and warnings (`CLAUDE.md`):** Format both `ruffle/` workspace crates and
  `ruffle/patches/` crates; clear all clippy/compiler warnings (prefer `#[allow(..., reason = "...")]`
  over `#[expect]` in `ruffle/patches/`).
- **Testing:**
  - `cargo test -p ruffle_core --lib` and `cargo test -p ruffle_render_wgpu --lib` (plus unit tests
    in `ruffle/patches/wgpu-hal` and `ruffle/patches/wgpu-core`).
  - `cargo clippy -p turu_bot -p turu_frontend -p turu_egui -p turu_shell -p turu -p turu_api_types -p turu_mcp --all-targets --no-default-features --features turu/software_video,turu/external_video,turu/lzma,turu/jpegxr,turu/fontconfig-dlopen -- -D warnings -A clippy::redundant_clone`
  - For Windows-only D3D12 changes (R4), cross-check with `cargo check --target x86_64-pc-windows-msvc`
    (or the Windows check command in `docs/STATUS.md`, "Things to know").
  - For Android changes (R1, R2, R5), build/check with `cd android && ./gradlew assembleDebug` and
    test on the emulator with `-gpu host` (never software llvmpipe) and a quiet server (never
    Twilly, Artix, or Alteon).
  - Never include real account/character names in tests, logs, or docs ("Questwalker").
- **Measurement:** Benchmark each milestone separately with `TURU_PERF_LOG=5` (and `RUFFLE_GL_STATS=1`
  / `RUFFLE_GL_AB` for GLES) in a settled room before keeping any risky change; record the before
  and after numbers in this doc and `docs/STATUS.md`.
