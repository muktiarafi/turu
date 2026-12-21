# Proposal: telling Android how fast Turu must draw (performance hints)

Status: **built and merged on `main`** (`ec52e7cfb`: `android/src/perf_hint.rs`,
`android/tests/perf_hint.rs`, `android/src/frame_perf.rs`, `android/src/screen.rs`,
`android/src/lib.rs` — ADPF performance hint sessions, `ANativeWindow_setFrameRate`, and per-window
CPU core/frequency telemetry). Not yet measured live on physical Android 13+ hardware
(`--perf-log 5` vs `--no-perf-hint`). Originally proposed 2026-12-06.

A player reports that the game looks choppy on their phone until they touch the screen, and smooth
while they do. Phones raise the CPU's (and often the GPU's and the display's) speed for a moment
after each touch. A game that needs that speed all the time is expected to say so through
Android's **performance hint sessions** (ADPF, Android 13+): the app names its frame threads, says
how long a frame may take, and reports how long each one took; the system raises or lowers the
clocks to fit. Turu does none of this today.

This proposal is an exploration. **The cause is not proven**: M0 measures on the player's phone
before anything reacts, as `docs/THERMAL_PROPOSAL.md` did.

## Summary

* **M0, measure.** The perf log gains the frame threads' core and that core's clock, beside the
  refresh-rate line it already writes, so an untouched minute and a touched one on the phone tell
  a CPU boost apart from a display change. The slot's process state is logged once, because
  Android only honours a session in a process it ranks high enough (below).
* **M1, a hint session in the slot on screen.** The slot process that draws the game opens one
  session for its engine thread and its render thread, with the game's frame interval as target,
  and reports each game frame's work. Android 13+; nothing on older phones. Off with
  `--no-perf-hint` in `turu-args.txt` for an A/B on the same phone.
* **Cooling wins.** While the phone cools (`thermal.rs`, Warm or Hot) the session is closed: a hint
  asks for more CPU, cooling asks for less.
* **Not in v1:** Android 16's graphics-pipeline and surface-binding sessions, and
  `ANativeWindow_setFrameRate` (a sibling lever, below).

## What the platform offers

From the NDK's `android/performance_hint.h` (NDK 27) and its reference page:

| Call | API |
|---|---|
| `APerformanceHint_getManager`, `createSession(tids, n, target_ns)`, `updateTargetWorkDuration`, `reportActualWorkDuration`, `closeSession` | 33 (Android 13) |
| `APerformanceHint_setThreads` | 34 |
| `setPreferPowerEfficiency`, `reportActualWorkDuration2` with `AWorkDuration` (CPU, GPU, total) | 35 |
| `createSessionUsingConfig`, graphics pipeline, `setNativeSurfaces`, auto CPU/GPU timing, `notifyWorkloadIncrease/Reset/Spike` | 36 (not in NDK 27 or `ndk-sys` 0.6) |

The Java `android.os.PerformanceHintManager` is Android 12 (API 31).

Rules that matter here:

* A session's threads must belong to the process that creates it, and should live as long as it.
* `getManager` or `createSession` returns null where sessions aren't supported: Turu carries on
  without one.
* Durations are `CLOCK_MONOTONIC` wall time per cycle, reported at the end of each cycle.
* **Process state gates sessions.** `dumpsys performance_hint` on the emulator (API 36) lists
  `SessionAllowedByProcState` and `SessionForcePaused` for each session, so a session in a
  process Android ranks low is paused. The reference pages don't say which states qualify.
* The emulator supports sessions ("Hint Session Support: true", its `ranchu` power HAL), so it can
  prove the plumbing: a session is created, allowed, and its reports return 0. Its power HAL
  doesn't change any clock, so **only a real phone can show a benefit**.

## The slot process

The game is drawn by a slot process (`com.muktiarafi.turu:c1`), bound by the shell with
`BIND_IMPORTANT` while it's on screen (`SlotShell.kt`), not by the activity. If Android ranks that
process below top-app, its session may be paused, and the process may also run in a smaller
cpuset than the activity's. That would be a second explanation for the choppiness, one a hint
won't fix. M0 reads it: `dumpsys activity processes` (procstate, sched group) and
`/proc/<pid>/cpuset` for the slot on screen, against the activity's.

## M0: measure

* Each perf-log window (`--perf-log`) adds the core the engine thread and the render thread last
  ran on (`/proc/self/task/<tid>/stat`, field 39) and that core's
  `/sys/devices/system/cpu/cpuN/cpufreq/scaling_cur_freq` (readable from a shell on the emulator;
  check an app can read it on the phone, as SELinux decides).
* Once per slot start: the process's cpuset (`/proc/self/cpuset`).
* On the phone, in a busy Battleon, the player records a minute untouched, then a minute with a
  finger moving. Higher clocks and shorter draws with the finger down point to a CPU boost (M1
  should help). A new refresh-rate line points to the display (`ANativeWindow_setFrameRate`,
  below). If neither changes, the cause is elsewhere.

## M1: one session in the slot on screen

**Bindings.** Turu's minimum is Android 8 (API 26). A plain import of an API 33 symbol can keep
`libturu_android.so` from loading on Android 8 to 12, so the calls are looked up at run time
(`dlopen("libandroid.so")` + `dlsym`), in a new `android/src/perf_hint.rs`, and a missing
symbol means no session. The Java API (Android 12+) would reach one more Android version, but
needs a JNI call per frame through `java.rs`; the NDK's needs none.

**Threads.** "Turu Engine" (its tid from `gettid()` when the session opens, on that thread), and
Ruffle's render thread ("render", `ruffle/render/wgpu/src/render_thread.rs`) when it's on. Its
tid comes from ruffle-aqw: a call that runs a job on the thread and returns `gettid()`, committed
there as `Turu:` and bumped here. Reading `/proc/self/task/*/comm` for "render" would avoid that,
but names aren't unique. The GPU driver's own threads stay out: Turu doesn't own them.

**Durations.** The target is the game's frame interval (33.3 ms at 30 FPS), updated when Set FPS
changes it. Each game frame reports the engine thread's wall time for the tick plus its draw:
`Step::Ticked`'s `took` plus the draw `Screen::draw_picture` already times. With the render
thread on, the frame's actual time is the longer of that and the render thread's time for the
picture. With frame interpolation the cycle is still the game frame (the in-between pictures ride
in its draw time). A frame whose draw was skipped (`Screen::behind`) reports its tick alone, so
the session learns the draws don't fit and asks for more.

**When there's a session.** Only the slot whose game is on screen holds one. A slot that goes off
screen, Headless Mode, the screen off, or cooling (`thermal::cooling()`) closes it. A slot that
comes back opens a new one. On Android 35+, Battery Saver without cooling could keep the session
with `setPreferPowerEfficiency` instead (an open question).

**Switch.** `--no-perf-hint` in `turu-args.txt` turns it off, for the A/B on the phone. No
Options row until it's shown to help.

**Seeing it.** The perf log says whether a session is open, its target, and the last report's
result; `dumpsys performance_hint` shows the same from outside.

## A sibling lever: the surface's frame rate

Turu asks the display for a mode only above 60 FPS (`TuruActivity.preferRefreshRate`) and never
calls `ANativeWindow_setFrameRate` (API 30) on the game's surface. Telling the system the game
draws at 30 lets the display pick a rate that divides it evenly. Android 16's surface binding
helps only with it. If M0 shows the display rate changing on touch, this comes before M1.

## Testing

* `perf_hint.rs` keeps the decision (open, close, what to report) apart from the calls, so the
  rules are tested on a computer with a fake session: cooling closes it, off screen closes it, a
  skipped draw reports the tick alone, a Set FPS change updates the target.
* On a throwaway AVD (API 36): the session appears in `dumpsys performance_hint` with both tids and
  `SessionAllowedByProcState: true` while the slot is on screen, and goes when the tab leaves the
  screen. Not on the owner's AVD, whose tabs are real accounts.
* On the player's phone: the same busy room, untouched, with and without `--no-perf-hint`:
  pictures per second, draw ms, skipped draws, and the cores' clocks.

## Out of scope

* Desktop, Turu Mas (Adobe AIR runs its own loop) and Headless Mode.
* Android 16's graphics pipeline sessions, auto timing and workload notifications: NDK 27 lacks
  them, and they need the surface binding first.

## Open questions

* Does Android honour a session in the slot process while the activity is on top (M0)?
* Battery Saver without cooling: close the session, or keep it with power efficiency (API 35+)?
* Is the session worth its battery for a 30 FPS game the phone already draws in time? The report
  keeps the clocks only as high as the frames need, but measure the battery over an hour (Usage).
