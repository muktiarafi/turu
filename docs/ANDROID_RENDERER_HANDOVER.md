# Android renderer handover for Vulkan and OpenGL ES

**Fixed on 2026-12-28; still to be checked on real phones.** The findings are from Turu
`87e33ea11` and ruffle-aqw `b9efc0f81` (`next-base-3.0.0`): line numbers and "current" below mean
those. A skipped blend could leave later draws clipped to a single 16×16 tile. Both Android backends
reproduced it.

| Item | State |
|---|---|
| Clipping | Fixed in ruffle-aqw (`Scissor` in `surface/commands.rs`), after the [proposed patch](android-renderer/restore-scissor.patch), with a pixel test (`surface::tests`) and one without a GPU |
| Safe Drawing | Sets `RUFFLE_NO_STILL` too |
| Tile grouping | `join` in `surface/still.rs` finds the same rectangles 7 to 17 times faster from 192 runs on, instead of the bounded grid ("Separate performance experiment") |
| **Open** | The affected phones ("Safe Drawing and real phones"), and how often real rooms reach many runs |

The [Mali-G57 report](ANDROID.md#misdrawing) has a similar grid size. A match in tile size
alone cannot identify the cause. The tests used Ruffle offscreen on an Android 16 API 36 arm64
emulator with an Apple M5 host GPU, Vulkan via MoltenVK and GLES 3.0 via the Android Emulator
OpenGL ES Translator. They did not exercise the game, Turu's window or a physical phone.

## Work in priority order (as handed over)

1. **Correct clipping in Ruffle and add a regression test.** Keep partial redraws, Vulkan command
   buffer merging and GLES state reuse enabled. Reproduce the failure before applying the patch.
2. **Make Safe Drawing disable partial redraws.** This is a separate Turu change. Test the
   affected phones with the same backend and scene before changing driver defaults.
3. **Measure fragmented redraws on phones.** The CPU benchmark below suggests a possible
   improvement. It trades CPU time for extra pixels and can be evaluated independently.

## Why a draw disappears

Ruffle saves a background and redraws changing regions. The result must match a full redraw
([still.rs](../ruffle/render/wgpu/src/surface/still.rs), lines 9–32). The tiles are 16×16.
Opaque single-sample frames qualify in [surface.rs](../ruffle/render/wgpu/src/surface.rs)
around line 323. Android enables Flash-style edge smoothing, which selects one sample
([android/src/lib.rs](../android/src/lib.rs), around line 858).

The failure is in `WgpuCommandHandler` in
[commands.rs](../ruffle/render/wgpu/src/surface/commands.rs). Line numbers refer to the
Ruffle revision above.

1. A real draw in tile A emits a GPU clipping rectangle (a scissor).
2. `clip_to(Some(B))` clears `scissor_set` immediately (2773–2788). An Alpha or Erase
   blend with no parent layer returns early in `blend` (3543–3550). No draw sets B.
   The GPU is still clipping to A.
3. `clip_to(None)` sees a false flag and omits the reset. `set_scissor` (3449–3456)
   handles only explicit rectangles. The next unrestricted draw is confined to A. A later
   pass or a background repair can restore the image, which can look like flicker.

The patch keeps the requested `layer_scissor` separate from the last `emitted_scissor` (in the
renderer: `Scissor::wanted` and `Scissor::set`, with `begin_scissor` folded into `clip_to`).
`begin_scissor` records the atlas clip it emits. `emit_draw` resets the emitted state for
each new chunk. Before an actual draw, `set_scissor` emits the requested clip if it changed,
using the full render target when the requested clip is absent.

## What the Android probe showed

The [probe](android-renderer/scissor_probe.rs) keeps 160 rectangles still, removes two objects
on frame 2, then draws a moving green square or a full green stage after the skipped blend.
Frame numbers start at zero. The table counts green pixels on frame 2. See the
[readbacks from all 18 runs](android-renderer/android-results.txt) for the per-frame counters.

| Test | Vulkan | GLES |
|---|---:|---:|
| Current renderer, moving square | 0 / 64 | 0 / 64 |
| Current with `RUFFLE_VK_NO_MERGE=1` or `RUFFLE_GL_LEVERS=none`, respectively | 0 / 64 | 0 / 64 |
| Current with the Safe Drawing renderer flags | 0 / 64 | 0 / 64 |
| Safe Drawing flags plus `RUFFLE_NO_STILL=1` | 64 / 64 | 64 / 64 |
| Current with only partial redraws disabled | 64 / 64 | 64 / 64 |
| Current with skipped blend removed | 64 / 64 | 64 / 64 |
| Patched, optimizations on | 64 / 64 | 64 / 64 |
| Current, full stage | 256 / 40,960 | 256 / 40,960 |
| Patched, full stage | 40,960 / 40,960 | 40,960 / 40,960 |

All 24 patched frames passed. In the original square run, Vulkan missed frames 2–5 and
GLES missed 2–3. GLES repaired the base on frame 4. Repair timing depends on the 100 ms
survey and the frame count in `still.rs` around line 337. This timing difference cannot
rank drivers. Metal also reproduced the missing square and recovered with the patch.

## Reproduce and verify

Use the Turu root for the commands below. The [Android build prerequisites](ANDROID.md#build)
and `jq` are needed. This build on macOS for arm64 Android links the probe against Turu's locked
dependencies. Use the matching NDK host directory on other systems.

```bash
set -eu
ndk="${ANDROID_NDK_HOME:-$HOME/Library/Android/sdk/ndk/27.3.13750724}"
llvm="$ndk/toolchains/llvm/prebuilt/darwin-x86_64"
export CC_aarch64_linux_android="$llvm/bin/aarch64-linux-android26-clang"
export AR_aarch64_linux_android="$llvm/bin/llvm-ar"
export BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android="--sysroot=$llvm/sysroot --target=aarch64-linux-android26"
out=target/android-renderer
mkdir -p "$out"
cargo build --locked -p ruffle_render_wgpu --target aarch64-linux-android \
    --message-format=json-render-diagnostics > "$out/artifacts.jsonl"
renderer_rlib() {
    jq -er --arg name "$1" 'select(.reason == "compiler-artifact" and .target.name == $name)
        | .filenames[] | select(endswith(".rlib"))' "$out/artifacts.jsonl"
}
deps=$(dirname "$(renderer_rlib ruffle_render)")
rustc --edition 2024 --target aarch64-linux-android \
    -C linker="$CC_aarch64_linux_android" -C link-arg=-Wl,-z,max-page-size=16384 \
    -C strip=debuginfo -L dependency="$deps" -L dependency=target/debug/deps \
    --extern swf="$(renderer_rlib swf)" --extern ruffle_render="$(renderer_rlib ruffle_render)" \
    --extern ruffle_render_wgpu="$(renderer_rlib ruffle_render_wgpu)" \
    docs/android-renderer/scissor_probe.rs -o "$out/scissor_probe"
```

Set `SERIAL` to a test emulator or device from `adb devices`. Run each variant in a fresh
process because the renderer caches switches. The probe prints counts and does not fail
automatically on a pixel mismatch.

```bash
adb -s "$SERIAL" push target/android-renderer/scissor_probe /data/local/tmp/scissor_probe
adb -s "$SERIAL" shell chmod 755 /data/local/tmp/scissor_probe
settings='RUFFLE_FLASH_AA=1 RUFFLE_NO_BLUR_SUMS=1 RUFFLE_NO_PILES=1 RUFFLE_PAGE_BLENDS=1'
for api in vk gl; do
    for variant in '' 'FILL_STAGE=1' 'OMIT_ALPHA=1' 'RUFFLE_NO_STILL=1'; do
        adb -s "$SERIAL" shell "$settings $variant /data/local/tmp/scissor_probe $api"
    done
done
```

For the Safe Drawing runs, omit `RUFFLE_PAGE_BLENDS=1`, set `RUFFLE_LAZY_SHAPES=1` and use
the eight `SAFE_DRAWING` values [frontend/src/host.rs](../frontend/src/host.rs) had at the
reviewed revision (nine now, with `RUFFLE_NO_STILL`). The logs label these runs `safe`, and `safe_full` adds `RUFFLE_NO_STILL=1`.

The baseline needs ruffle-aqw `b9efc0f81`: later commits have the fix (the patch no longer applies
to them). The renderer's own tests:

```bash
cargo test --locked -p ruffle_render_wgpu --lib
```

**Acceptance checks**

- Confirm the printed backend. With optimizations on, verify the failing path ran on frame 2
  (`kept=1 repairs=0 skipped_alpha=1`). If a repair masked the bug, repeat the run.
- Require `green=64/64` for the square and `green=40960/40960` for the full stage on **every**
  patched frame on both backends. Check the square center too. Removing Alpha or disabling
  partial redraws should also pass on the baseline.
- Add a permanent regression covering clip A → skipped clip B → full draw. Include both Alpha
  and Erase. The supplied probe exercises Alpha. The tests near `still.rs:720` simulate the
  draw plan and cannot catch a missing GPU scissor command. Exercise the command stream or
  assert the captured pixels. Include a pass break and atlas clipping in the test coverage.

## Safe Drawing and real phones

`SAFE_DRAWING` in [frontend/src/host.rs](../frontend/src/host.rs) omitted
`("RUFFLE_NO_STILL", "1")`, which Ruffle reads on its own (`still_enabled` in `surface.rs`). It is
the ninth switch now, and `safe_drawing_turns_them_all_off_but_the_freeing_of_shapes` checks that
only Safe Drawing sets it. Run that test with the drawing switches unset in the shell.

```bash
cargo test -p turu_frontend safe_drawing_turns_them_all_off_but_the_freeing_of_shapes
```

For an affected phone on the existing build, start with the vivo V2157 (Mali-G57, r32p1)
if available. Record the debug log's `Graphics:` line, app version, backend, scene, scale
and quality. Compare the same scene after adding this single line to `files/turu-args.txt`
and restarting the affected slot.

```text
--env=RUFFLE_NO_STILL=1
```

Remove the line and restart to restore the baseline. Repeat on GLES and Vulkan where
available, then compare a patched build with partial redraws enabled. Capture the game
area separately from the native UI. Android's performance log reports `still_pictures` and
`still_repairs` when nonzero ([frame_perf.rs](../android/src/frame_perf.rs), line 123).

Full redraws can cost more in crowded rooms. If corruption persists, test
`RUFFLE_VK_NO_MERGE=1` on Vulkan and `RUFFLE_GL_LEVERS=none` on GLES separately.
Vulkan merging bounds Adreno command buffer allocations
([command.rs](../ruffle/patches/wgpu-hal/src/vulkan/command.rs), line 32).
Keep the existing [PowerVR GLES defaults](../ruffle/patches/wgpu-hal/src/gles/aqw.rs)
unless device tests justify changing them.

## Separate performance experiment

`Tiles::rectangles` in `still.rs:171–246` repeatedly searched pairs until at most twelve
rectangles remained. Many disjoint runs could make the total pair scans grow cubically.
The [standalone benchmark](android-renderer/tile_cost.rs) keeps the current grouping
through 96 runs, then divides the tile map into four columns by three rows and bounds
marked tiles within each cell. The [raw measurements](android-renderer/tile-results.txt)
are medians of nine calls on the Android emulator for a synthetic 1920×1080 map.

| Disjoint runs | Original CPU | Bounded CPU | Pixels covered before | Pixels covered after |
|---:|---:|---:|---:|---:|
| 128 | 769 µs | 6 µs | 162,816 | 193,792 |
| 256 | 6,335 µs | 5 µs | 388,096 | 414,976 |
| 384 | 23,171 µs | 7 µs | 616,448 | 788,480 |

The benchmark checks coverage, bounds, rectangle count and overlap. It measures only CPU
grouping time. At 256 runs the GPU would cover 6.9% more pixels.

**What ruffle-aqw does instead** (`join`, "nearest" in the benchmark): each rectangle keeps its best
partner, and a join looks again only for those it changed. The rectangles are the same as before,
which a test checks against the old search, so there are no extra pixels and no threshold to choose.
Measured again on the emulator:

| Disjoint runs | Original CPU | Now | Pixels covered |
|---:|---:|---:|---:|
| 32 | 7 µs | 11 µs | 23,552 |
| 96 | 319 µs | 84 µs | 111,104 |
| 128 | 718 µs | 160 µs | 162,816 |
| 256 | 5,613 µs | 609 µs | 388,096 |
| 384 | 19,440 µs | 1,421 µs | 616,448 |

These are times on an M5; a phone takes longer. The bounded grid stays the cheaper choice if real
rooms turn out to reach many hundreds of runs, which hasn't been measured.

## Other verification and limits

- With the fix, all 60 frames of the probe are right (square and full stage, optimizations on and
  Safe Drawing's nine values, square without the blend, on Vulkan and GLES), and the renderer's
  95 tests pass. The new pixel test fails with the old `commands.rs`: everything outside the 16×16
  tile is wrong (32,512 of 32,768 pixels).
- The baseline passed 91 renderer and 69 wgpu-core unit tests on the host. The patched copy
  passed all 91 renderer tests. Some host tests can skip GPU operations without an adapter.
- Android arm64 Clippy passed on the baseline for the renderer, wgpu-core and wgpu-hal.
  The HAL test binary was not run separately.
- An early short GLES process aborted in `eglMakeCurrent` during teardown on the detached
  `gl warm-up` worker ([descriptors.rs](../ruffle/render/wgpu/src/descriptors.rs), lines
  339–354). The final probe waits for that worker. All 18 final runs exited cleanly.
  No connection to production crashes or flicker has been established.
