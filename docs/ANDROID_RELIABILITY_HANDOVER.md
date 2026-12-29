# Android reliability handover

Reviewed on 2026-12-29 at Turu `f849008e9` and ruffle-aqw `1044cfdb8`. Links and timings refer
to that checkout. Fixes land one finding at a time: the table's State column and each finding's
**Fixed** paragraph say what changed. The [host checks](#host-checks)
run without accounts or a GPU. Live background disconnects and graphics crashes still need device
verification.

## What to work on first

| Order | Symptom | Evidence at review | State |
| --- | --- | --- | --- |
| 1 | [Tab switch leaves the old tab blank or blocks the next tab](#1-late-or-missing-detach) | Rust queue and Kotlin latch reproduced separately | Fixed. Switching on a device still to check |
| 2 | [Black screen after startup or resume](#2-attach-reports-success-too-early) | Success precedes surface creation in the code | Fixed. Forced failures on a device still to check |
| 3 | [Graphics failure on resize or Home](#3-paints-can-outlive-the-window) | Paint wait expired with work pending. Driver impact unverified | Fixed. A stuck driver on a device still to check |
| 4 | [Background game stalls while the service is alive](#4-gpu-cleanup-can-stall-game-traffic) | Blocking call traced. Packet delay unmeasured | Fixed. Delays on a device not measured |
| 5 | [A healthy slot stays down after a later kill](#5-sticky-recovery-after-an-init-failure) | Service return value traced | Fixed. A device check is left |
| 6 | [“Starting tab…” with a bound service](#6-bound-service-with-no-ready-message) | Kotlin recovery state reproduced | Fixed. Forced failures on a device still to check |
| 7 | [Wrong script after a restart](#7-restoring-the-wrong-script) | Startup argument selection reproduced | Fixed. Kill on a device still to check |
| 8 | [Freeze warning or unnecessary background work](#8-freeze-detection-and-idle-work) | Code inspection and estimated file lookups | Fixed. Battery cost not measured |
| 9 | [How to tell if Render Thread is on](#9-render-thread-default) | Checked startup and preference code | Fixed: docs, and the app-wide `turu-args.txt` flags that slots with a saved record ignored |

Work on **1–3 together**. They share the meaning of an attachment and the point at which a
window is safe to reuse. **4** can be measured independently. **5 and 6** need one definition of
successful startup. **7** needs a decision about launch overrides. If the symptom is a disconnect,
first establish which process survived using [device checks](#device-checks).

Read [AGENTS.md](../AGENTS.md) and [android/AGENTS.md](../android/AGENTS.md) before editing.
When a fix lands, update the table with its revision, regression test and any device checks still
open. Preserve the old observations as a baseline.

## How the pieces fit

- [TuruActivity](../android/app/src/main/kotlin/com/muktiarafi/turu/TuruActivity.kt#L374)
  owns the window. [SlotShell](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotShell.kt#L805)
  hands one surface between foreground services in separate processes. `target` is the requested
  tab, `current` receives input, `attached` is the shell's idea of the surface owner and `ready`
  records engine hellos with an API address. These can differ during a transition.
- Each [SlotService](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotService.kt#L459)
  receives Binder messages on its main looper. Ruffle runs on the slot's engine thread.
  [No Flash](../android/src/lib.rs#L1048) uses the protocol host without a GPU. Normal and
  Hidden Game use Ruffle. The [engine thread](ARCHITECTURE.md#threads-in-a-client) also drives
  Ruffle's socket futures.
- Keep [JNI bindings](../android/src/java.rs) and the Kotlin declarations in sync. After changing
  bindings, launch the rebuilt app with a test tab so [startup validation](ANDROID_NATIVE_UI.md#platform-calls)
  runs in both processes. Keep shell messages typed. Avoid waiting on the engine from the UI thread.

## 1. Late or missing detach

**Observed.** Start a switch from A to B while A's engine is busy. The slot queues a detach,
then [waits up to 30 seconds](../android/src/slots.rs#L595). On timeout,
[`detach_surface`](../android/src/lib.rs#L262) clears the slot's stored window and returns
failure. The queued closure remains. [The shell](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotShell.kt#L845)
reverts to A and keeps `attached == A`. When the closure finally runs it detaches A with no
second reply. Reselecting A can skip attachment.

A missing reply has a different outcome. [`handOver`](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotShell.kt#L805)
returns while `handingToken` is set or the owner is in `timedOutDetaches`. Neither has a
shell-side deadline while the old service stays connected. The Kotlin probe recreated the
surface and the handover token remained set. Disconnecting A cleared it.

**Change.** Identify the window generation in requests, completions and queued engine work.
The existing Binder token correlates a reply but cannot cancel queued work. Treat a timeout
as unknown ownership. Retire the old surface, prevent stale callbacks from clearing a newer
window and bound both reply paths. A fresh tab selection should supersede an older target.
Preserve asynchronous switching. The [three-second lifecycle wait](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotShell.kt#L986)
can end while the engine is still using the surface. Start stopping rendering early and ensure
that outstanding access ends before [surface destruction returns](https://developer.android.com/reference/android/view/SurfaceHolder.Callback#surfaceDestroyed(android.view.SurfaceHolder)).

**Done when** A → B → C, Home during A → B, a missing reply, and a late reply after A is
reattached all leave the latest visible tab drawing and receiving input. Verify both an alive
but delayed service and a dead service. Never hand the same window to two renderers.

**Fixed.** Nothing waits for the engine any more except where the surface must be gone before
Android goes on. In the slot (`android/src/window.rs`) each attach and detach is a request with an
ID, taken in order on the service's main thread and answered once the engine has carried it out
(`SlotService.answered`). A detach stops new paints at once, also while the engine is busy; an
attach that a later request replaced is skipped (`turu_frontend::window_requests`). In the shell one
state machine (`SurfaceHandover`) says who may draw: a slot has the surface from the moment it's
asked to draw until it says it let go, and only the answer to the last request counts. A slot that
dies, or doesn't answer (5 s to let go, 10 s to draw once its engine is up), leaves its surface in
doubt: that one isn't given to another slot, the window makes a new one. (A phone that makes none
within a second gets the old one back: Android refuses a second process in it, and the attach is
tried again.) A new choice of tab replaces the old one at any point. Home, a destroyed surface and
closing the tab still wait, at most 3 s, for the slot to let go. If the engine is stuck for longer
than that, the window can go while a frame is being drawn: nothing new is started in it, and the
slot keeps its own reference to the window until the frame is over (finding 3).
`SurfaceHandoverTest` goes through A → B → C, Home during a switch, missing, late and stale answers,
and a slot that died; the Rust tests through the order of requests. **Not checked on a device:** the
same switches with a busy engine and with a killed slot, on both backends, and that the startup
check accepts the changed JNI bindings.

## 2. Attach reports success too early

**Observed in code.** [`nativeAttach`](../android/src/slots.rs#L547) stores a native window,
queues work and returns 1. [Kotlin](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotShell.kt#L954)
sets `attached` and cancels retries. [`attach_surface`](../android/src/lib.rs#L360) enables
sound and input before [first creation](../android/src/screen.rs#L295) can return `None`.
The [reattach path](../android/src/screen.rs#L462) can log an error and leave no surface,
yet its caller still reports success. [`Screen::step`](../android/src/screen.rs#L740) then
returns before the one-second configuration retry can run.

**Change.** Return an asynchronous result for the current generation after actual creation.
Keep a failed slot hidden, muted and non-interactive. Route a failed creation into
[`SlotRecovery`'s bounded attach retries](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotRecovery.kt#L234).
Preserve the existing configure retry when a surface exists. Keep No Flash independent of GPU
completion. A late successful attach must release its stale window safely.

**Done when** a forced first-create failure and a forced reattach failure each recover on
the next successful attempt. Exercise a delayed success after switching away and permanent
failure after the retry budget. Show a recoverable error if the budget expires.

**Fixed.** A slot answers an attach once the engine has tried it, and says it draws only if there is
a surface in the window (`Screen::new`, `Screen::attach`). Without one it stays hidden, muted and
untouchable. A surface that exists but can't be configured yet still counts, and is configured again
once a second as before. No Flash answers at once. The shell asks a refused slot again after 0.5,
1.5 and 3 s, each time in a new surface (`SurfaceHandover.giveUpSurface`), then says that the tab's
game can't be shown, with **Try again** (`TabOverlayState.UNSHOWN`). That leaves the tab and its
script running, and choosing the tab or coming back to the app tries again too. A success that comes
after switching away is an answer to an old request: the slot has been told to let go, and stops
drawing before the engine gets to it (finding 1). `SurfaceHandoverTest`, `SlotRecoveryTest` and
`ShellBackgroundTest` cover the retries, the late success and the message. **Not checked on a
device:** a forced failure of the first surface and of a later one, on both backends, and the
message at font scales 1.0 and 1.3.

## 3. Paints can outlive the window

**Observed.** With Render Thread enabled, [`Paint`](../android/src/screen.rs#L1263) holds
an `Arc` to the wgpu surface. [`Screen`](../android/src/screen.rs#L75) holds the native
window separately. [`wait_for_paints`](../android/src/screen.rs#L1371) returned after about
two seconds with one pending paint in the probe. [Configure](../android/src/screen.rs#L396)
and [teardown](../android/src/screen.rs#L445) both continue after the wait. A slow paint
could retain the surface past the window's last reference or keep an acquired frame live
during resize. The probe exercised the counter and timeout only.

**Change.** Give the screen and each paint a shared owner that drops the surface before the
native window. Stop queuing work for a retired generation. Return a drain result and defer
reconfiguration while frames remain outstanding. Protecting the handle's lifetime must go
together with ending rendering on destruction. See the wgpu 30.0.2 contracts for
[raw handles](https://docs.rs/wgpu/30.0.2/wgpu/enum.SurfaceTargetUnsafe.html#variant.RawHandle)
and [surface configuration](https://docs.rs/wgpu/30.0.2/wgpu/struct.Surface.html#method.configure).

**Done when** a test pauses a paint after texture acquisition, requests resize and backgrounds
the activity. No reconfiguration occurs until the frame is released. No retired job presents
to a destroyed window. Repeat without Render Thread as a control. For missing tiles or flicker,
also see the separate [renderer clipping handover](ANDROID_RENDERER_HANDOVER.md).

**Fixed.** The surface and its window are one thing (`turu_frontend::window_target::WindowTarget`),
which the screen and every paint share: the surface goes with the last of them, and the window
after the surface. A window that goes away is retired first: a paint still queued acquires nothing,
and one already drawing drops its frame instead of presenting it. Whoever is
last lets the surface go after the GPU's work, with nothing submitted meanwhile. The surface is configured only
once no paint is left. With one still there after 50 ms, nothing new is drawn and it's tried again
4 times a second, so the engine thread isn't held up either. Each window counts its own paints: one
stuck on the last window doesn't hold up the next. The host tests pause a paint after it has the
surface, then ask for a resize and for the window. **Not checked on a device:** resize, Home and the
lock screen with a slow or stuck driver, on Vulkan and OpenGL ES, with and without Render Thread.

## 4. GPU cleanup can stall game traffic

**Observed in code.** [After acknowledging detach](../android/src/lib.rs#L280), the engine calls
[`trim_with`](../android/src/memory.rs#L467) → [`aqw_trim_memory`](../ruffle/render/wgpu/src/backend.rs#L549)
→ [`release_gpu_memory`](../ruffle/render/wgpu/src/lib.rs#L949). The last call requests
`PollType::wait_indefinitely()` even when the arenas have no pending uploads. The 500 ms poll
in surface teardown does not bound this later wait. A delayed GPU can block the same thread
that [drives sockets](../frontend/src/engine.rs#L174), timers and Flash calls. A live
notification alone cannot establish that this thread is making progress.

**Change.** Measure detach, trimming, time between engine ticks and packet handling first.
For ordinary window loss, drop idle caches and defer resource retirement to completed
submissions using the [periodic GPU poll](../android/src/memory.rs#L330). Keep urgent memory
pressure handling separate. Never release storage still in use by the GPU. Put changes to
player internals in the Ruffle submodule and Android policy in Turu.

**Done when** a delayed GPU fence under local socket traffic no longer stalls the game loop
during routine cleanup. Record the maximum tick gap, packet delay and memory after cleanup
before and after the change. Check both backends and use No Flash as a control. A real
disconnect still needs evidence of a corresponding stall.

**Fixed.** A lost window and Android's non-critical trims use `aqw_trim_memory_later`: it submits
what is recorded, sets the freed shapes aside with that submission and returns. With the
render thread it first lets that thread finish (`render_thread::idle`, asked each turn of the engine
loop), so a picture stuck in the driver holds up nothing. The 10 s GPU poll
(`aqw_finish_trim`), or the next picture's end, releases them once the GPU reports it done, so
nothing in use is reused. Low memory, the memory budget and Free Memory Now still wait, as they
need the memory at once. The trim's log line now says how long it held the engine thread. A test on
a real GPU checks that shapes stay allocated until then and go without another picture. **Not
measured on a device:** the longest gap between engine ticks and the packet delay with a slow GPU,
the memory left after cleanup, on both graphics backends and with No Flash as a control.

## 5. Sticky recovery after an init failure

**Observed in code.** On Android 11+ with [exit history](../android/app/src/main/kotlin/com/muktiarafi/turu/CrashReports.kt#L341),
[`completeStartup`](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotService.kt#L111)
sets `fatalInitLastTime` if the previous process exited with 88 in the last 60 seconds.
[`onStartCommand`](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotService.kt#L143)
then returns [`START_NOT_STICKY`](https://developer.android.com/reference/android/app/Service#START_NOT_STICKY)
for that instance even after a successful startup. The 60 seconds apply at creation. A later
system kill can leave a healthy slot down when the shell is gone and no binding or pending
intent remains.

**Change.** Preserve the crash-loop cap. Decide whether to allow a restart from consecutive
startup failures and reset the count on successful readiness, including service-only starts.
Keep allowed attempts sticky. Clearing a Kotlin flag after the command returns cannot change
the value already returned to Android.

**Done when** exit 88 → healthy startup → shell gone → system kill permits recovery.
Repeated failures before readiness still stop automatically. Cover denied foreground promotion,
explicit Retry, Quit and the [memory hold](ANDROID.md#tabs-closed-for-memory) separately.

**Fixed.** A slot whose engine started always returns `START_STICKY`. The limit moved to the next
start: failures before readiness are counted in `crash/init-failures-c<N>.log`
(`turu_frontend::init_failures`), and `SlotService.onCreate` asks `nativeMayStart` before it starts
anything. After two in a row within 10 minutes, a start without an intent (Android's own) runs no
engine and stops itself. The shell's start, and a notification's Start or Start again, always run
it. An engine that gets ready forgets the failures, with or without a shell, and so does closing the
tab. A failure that can't be counted there (a full disk) exits with 90 instead of 88, and Android's
own exit record then stops the restart (Android 11 and later). The memory hold is separate and
unchanged. Host tests cover the counting, `SlotLifecycleTest` who may start an engine. **Not checked
on a device:** a forced exit 88, then a healthy start, the shell gone and a system kill, which must
bring the slot back, and two forced failures in a row, which must leave it down.

## 6. Bound service with no ready message

**Reproduced in Kotlin.** [Binding](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotShell.kt#L174)
cancels the six-second watchdog. [`onConnected`](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotRecovery.kt#L87)
records `awaitingEngineReady` for crash counting, with no deadline. With no ready hello after
90 simulated seconds, the overlay remained visible, reselecting the tab did not schedule a
rebind and returning to the foreground produced an empty recovery plan. The unbound control
scheduled recovery.

**Two failure paths to test.** [Slot startup](../android/src/slots.rs#L105) probes a free
port, drops the listener and publishes the address before the [actual bind](../bot/src/control_api.rs#L431).
A port or token error leaves no API address. A subsequent bind failure can leave a published
but unusable address. [API startup](../frontend/src/turu.rs#L1528) logs errors and the
[shell](../android/src/slot_shell.rs#L306) treats address presence as readiness. Neither
failure was induced on a device.

**Change.** Bind the actual API once on loopback port zero and publish the returned address
only on success. Propagate required startup failures through [`fatal_slot_init`](../android/src/lib.rs#L650)
with the cap in finding 5. Track engine progress separately from Binder connection. Ask for
a fresh hello before recovering a stalled instance. Account for the legitimate
[120-second script update lock wait](../frontend/src/turu.rs#L1381) plus downloads.
The probe uses 90 seconds only to observe the state.

**Done when** token failure, listener failure, missing hello and a slow script update each end
in a working tab or an actionable error. Verify that healthy slow starts avoid restart loops.
Extend [SlotRecoveryTest](../android/app/src/test/kotlin/com/muktiarafi/turu/SlotRecoveryTest.kt)
and [SlotLifecycleTest](../android/app/src/test/kotlin/com/muktiarafi/turu/SlotLifecycleTest.kt).

**Fixed.** The slot binds its control API once, on loopback port zero, and publishes the address
only once it listens there (`slots::start_api`). A token or listener failure ends the start through
`fatal_slot_init`, within finding 5's limit, and the last process's address file is removed at
start. The shell times each bound slot's engine (`SlotRecovery.waitedForEngine`) and asks it to say
hello again (`MSG_ASK_READY`) every 15 s until it says it's up. It never restarts a slow one by
itself: after 5 minutes, past the 120 s wait for another tab's scripts update and time to download,
the overlay (`TabOverlay`) says the tab is slow, keeps spinning and offers **Try again**. A slot
past its recovery attempts gets "This tab couldn't start" with the same button, where the spinner
used to go on for good; so do No Flash and Hidden Game tabs, over their cockpit. Try again stops the
slot's process, waits until it's gone (one stuck on its main thread is killed after 3 s, which the
crash reports leave out) and starts a new one with all its attempts. What a process given up on
still says is dropped. `SlotRecoveryTest` and `ShellBackgroundTest` cover the timing, the giving up
and what the overlay says. **Not checked on a device:** a forced token failure, a forced listener
failure, a lost hello, a slow scripts update, Try again on a slot with a blocked main thread, and
the overlay itself at font scales 1.0 and 1.3, in both orientations.

## 7. Restoring the wrong script

**Reproduced with fake records.** In each case the remembered script was `Current.ts` with
options storage `CurrentSettings`. The probe called [`open_args`](../frontend/src/slots.rs#L217)
and `prepare` in `restart.rs`. It never ran either script.

| Original tab request | Effective restart request | Restored options storage |
| --- | --- | --- |
| No script | Run `Current.ts` | `CurrentSettings` |
| Load `First.ts` | Load `First.ts` | None |
| Run `First.ts` | Run `First.ts` | None |

Argument assembly (`slots::args`) includes persisted tab defaults.
`prepare` treats any load or run flag as an explicit override and returns early. Separately,
the restart watcher samples a boolean every two seconds
and can miss a rapid script change.

**Change.** Decide and test precedence for explicit startup overrides, saved tab defaults
and interrupted runs. The recommendation is to keep explicit overrides and restore the latest
eligible run ahead of stale tab defaults. Track run identity and write the script and options
atomically at transitions. Preserve intentional stops, Quit Turu,
memory holds and auto-relogin. Never attach stale credentials to a different account.

**Done when** a rapid script switch and a change of options both survive a simulated kill.
Test Stop, Quit, a held slot, a reused slot and an explicit playlist override separately.
An intentionally stopped script must stay stopped.

**Fixed.** The table above is the baseline. The rules moved to `turu_frontend::restart`, with host
tests: a run Android interrupted, script or playlist, comes back over the tab's own; what ended is
only loaded; and a run never goes to another account's login. `restart.rs` follows the runs'
numbers (`Runs::wait_changed`), so a script switched between two looks counts, and replaces the
file in one step. A new tab's flags still win: the files go when the tab closes, and again when a
tab opens in a free slot, and a process that still runs for a closed tab can't write them any
more. The password kept is now only ever the run's own account's (`servers::password_of`); before,
it could be the one the login screen remembered of another. [The
guide](ANDROID.md#the-script-after-a-restart) has the resulting table. **Not checked on a device:**
a kill during a script switch, during a playlist, during an auto-relogin and after Stop, and Quit
while another slot's script changes.

## 8. Freeze detection and idle work

[The status loop](../android/src/slots.rs#L250) treats a successful JNI call as a held wake
lock. [Kotlin posts the actual update](../android/app/src/main/kotlin/com/muktiarafi/turu/SlotService.kt#L651)
to the main looper. A scheduling delay of at least 15 seconds beyond the two-second poll
can persist a freeze marker even in the foreground. That marker influences Automatic silent
audio across slots. The loop also reads the audio setting and checks the marker before
[the policy](../frontend/src/background_audio.rs#L117) rejects idle or visible slots.
Twenty slots at two lookups per two seconds give roughly 20 lookups per second without
overrides. Battery cost is unmeasured.

**Change and verify.** Check work and visibility before doing file I/O. Always stop an
already active stream on return. Record [actual lock state](https://developer.android.com/reference/android/os/PowerManager.WakeLock#isHeld())
and require a continuous background interval before marking a freeze. Compare idle, busy,
paused and relogging tabs. A foreground delay or pending lock acquisition must leave the
marker unchanged. Preserve the [idle-tab policy](../frontend/src/turu.rs#L2459).
[Android Doze](https://developer.android.com/training/monitoring-device-state/doze-standby)
can restrict network access. Correlate timing before attributing a disconnect to a freeze.

**Fixed.** The policy is asked first: an idle tab, or any tab while Turu is on screen, reads no
file, and Automatic looks for the marker only on phones not already known to need the audio. The
stream is still told every time, so returning to Turu stops it. The main thread reports the lock
it really holds (`nativeWakeLock`), and a pause counts as a freeze only for the part of a poll spent
in the background with the lock held, without a break (`background_audio::BackgroundHold`, host
tests). A freeze that opening Turu ends still counts. **Not checked on a device:** the battery cost
before and after, a real freeze by a phone maker's battery manager, and idle, busy, paused and
relogging tabs side by side.

## 9. Render Thread default

The [Android guide](ANDROID.md) and [status page](STATUS.md#gl-renderer) now reflect the
[startup code](../android/src/lib.rs#L772). Render Thread is opt-in via Options > Application,
saved as [`render-thread.txt`](../android/src/lib.rs#L1135). The saved preference requires
shape uploads. Safe Drawing disables them. Check the effective setting after restarting the
slot. Automatic tries OpenGL ES first and the [crash-count fallback](../android/src/gl_guard.rs#L32)
is disabled. Keep backend comparisons independent of lifecycle fixes.

**Fixed.** `--render-thread` and `--no-perf-hint` in `turu-args.txt` were taken for a tab's flags,
so only the first tab of a new install read them, and its record kept them after they were taken
out of the file. So were `--monitor`, `--report-to` and `--proxy`. All are the app's now: every
slot reads them from the file at its start, and a copy in an older record is dropped
(`turu_frontend::slots::APP_FLAGS`, test
`turu_args_split_into_a_tab_its_password_and_the_apps_flags`). The guide says how to read the
effective setting from a running slot.

## Host checks

Run from the repository root with the [Android build prerequisites](ANDROID.md#build).
The probes that reproduced findings 1, 3, 6 and 7 are gone with what they showed. Regression tests
cover the fixed behavior:

```bash
cargo test -p turu_frontend --lib -- restart:: window_target:: window_requests:: init_failures::
(cd android && ./gradlew :app:testDebugUnitTest)
```

### Baseline tests

At review time 83 JVM tests and 355 Rust host tests passed. The desktop fake-client test
timed out once and passed on rerun. The host Android crate is mostly empty. Check native
code with the Android target as well. The following commands passed on macOS. The optional
pedantic lint pass separately reported style and conversion warnings.

```bash
cargo test -p turu_android -p turu_shell -p turu_frontend --lib --tests
cargo fmt -p turu_android --check
export ANDROID_NDK_HOME="$HOME/Library/Android/sdk/ndk/27.3.13750724"
export BINDGEN_EXTRA_CLANG_ARGS="--sysroot=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/darwin-x86_64/sysroot"
cargo ndk -t arm64-v8a clippy -p turu_android --all-targets --all-features -- -D warnings -A clippy::redundant_clone
```

## Device checks

Use an isolated test profile and local fake traffic. The owner's emulator has real accounts.
Follow [android/AGENTS.md](../android/AGENTS.md) for host GPU rendering, account safety and
cleanup. Restore every changed setting. Keep credentials, account names and tokens out of logs
shared for review.

1. Record the revision, Android build, phone, backend, GPU/driver, effective Render Thread
   setting, slot mode, PID, battery restrictions and thermal state. See [Watch it](ANDROID.md#watch-it).
2. For **1–3**, use two blank Ruffle tabs. Test OpenGL ES and Vulkan with Render Thread off
   and on where supported. Switch rapidly, resize, press Home during a switch, lock and resume.
   Record the surface generation, target, owner and last frame presented. Repeat with a No Flash
   tab as the destination.
3. For **4–6 and 8**, align slot and shell PIDs, exit reason, last engine tick, last socket
   read, detach and trim duration, wake-lock transitions and first frame after resume on one
   elapsed clock. A shell-only exit can leave all games running. A new slot PID means process
   recovery. A gap in ticks with the same PID points to a stall. Continuing ticks with a stale
   frame point to presentation. Check network conditions separately.
4. For **5 and 7**, distinguish a system kill from Quit or force stop. Preserve the existing
   [three GPU restarts per ten minutes](ANDROID.md#a-lost-gpu-device) and the
   [fourth memory kill hold](ANDROID.md#tabs-closed-for-memory). After the GPU limit, a frozen
   image with the script still running is intentional. Record which limit was reached.
