# Proposal: cooling down on a hot phone, and Battery Saver (Android)

Status: **M0, M1 and M2 built and merged on `main`** (2026-12-06: `f514e23b1`, `e4d7ff691`,
`6246f5129`; see "M0 as built", "M1 as built", "M2 as built"), **M3** (on-phone measurement)
proposed. Revised after review the same day ("Review log").

When the phone gets hot, the tab whose game is on screen draws more lightly (fewer pixels, no
in-between pictures) until the phone cools. Battery Saver can do the same, under a switch of its
own. It never changes the game's frame rate, a script's timing or a saved setting, it gives way to
anything the user changes meanwhile, and it puts everything back by itself.

## Summary

* The **shell** (the activity's process) listens to Android's **thermal status** (Android 10+),
  polls the **thermal headroom** forecast (Android 11+) while the game is on screen, and watches
  **Battery Saver**.
* One state machine, `turu_frontend::cooling` (no Android in it, tested on a computer), run by the
  shell's Rust, turns them into a **cooling level**: `None`, `Warm` or `Hot`.
* The shell sends the level to the **slot on screen** as a typed `SlotMessage`; a slot that comes
  on screen gets it at once. The slot applies it as **temporary overrides** on two levers it
  already changes live: Performance mode's render scale and frame interpolation. Nothing is
  written to the data folder.
* The shell shows a notice once per cooling episode. Options > Application gets **Cool Down When
  Hot** and **Draw Lightly in Battery Saver**, both on by default.
* Milestone 0 measures first: every slot logs the thermal status with its memory readings, and
  Sentry gets one event when a phone reaches `SEVERE`, so we see how often heat happens, not only
  before crashes.

## Why

A bot runs for hours with the screen on, often while charging. That is the worst case for heat,
and a hot phone does two things Turu can't control: it slows its own CPU and GPU (frames drop,
the engine thread falls behind its ticks), and some makers' battery managers close apps that keep
the CPU busy while hot (ColorOS's and MIUI's kills are already in Sentry, TURU-ANDROID-4 and -D,
though their reports don't say whether heat was why).

Turu already has the levers. What it lacks is any reaction: Performance mode and frame
interpolation are user choices, and the graphics tips (`turu_frontend::graphics_tips`) offer
Performance mode once per data folder, after 15 s of slow pictures, but never act alone and never
undo it. A phone that is fine for the first hour and hot after the third gets no help.

MoVibeSkua (MVS, the C# Android port) warns from 45 °C battery temperature and switches to a cooler
mode at 47 °C. Turu should react too, with better signals: battery temperature lags the chip by
minutes and depends on charging, while Android's thermal status is the maker's own judgement of
the whole device, and the headroom forecast says what is coming before it happens.

## What does not change

* **The game's frame rate.** The FPS goal (Options > Game > Set FPS, or a script's) sets
  `stage.frameRate` (`host/as3/turu/host/Main.as`) and Ruffle ticks at it: AQW's animations and
  the bot's waits run against it. Cooling never touches it (open question 1).
* **Script timing and behaviour.** Nothing in `bot/` changes. A script runs the same on a hot
  phone as on a cool one; only what is drawn is lighter.
* **AQW's Quality setting.** As the graphics tips say, AQW keeps its own copy and puts it back on
  login; Turu doesn't fight it.
* **Saved settings.** `mugetsu-performance.txt` and `mugetsu-interpolation.txt` are never written
  by cooling, and the graphics tips can't be set off by it (see "Graphics tips").
* **Tabs that aren't on screen, and Headless Mode.** They draw nothing already, so there is
  nothing to lighten and no notice. Their heat comes from the game logic and the bot, which this
  proposal leaves alone. They still log the status (M0).

## Signals

| Signal | API | Android | How it's read |
|---|---|---|---|
| Thermal status: `NONE`, `LIGHT`, `MODERATE`, `SEVERE`, `CRITICAL`, `EMERGENCY`, `SHUTDOWN` | `PowerManager.addThermalStatusListener`, `getCurrentThermalStatus` | 10+ (API 29) | the shell: a listener, plus one explicit read when it registers. Each slot: `getCurrentThermalStatus` at each memory reading (M0). |
| Thermal headroom, forecast 30 s ahead | `PowerManager.getThermalHeadroom(30)` | 11+ (API 30) | the shell, every 5 s while a slot is on screen |
| The device's headroom for each status | `PowerManager.getThermalHeadroomThresholds()` | 15+ (API 35) | the shell, until the phone answers, then kept; replaces the guessed headroom thresholds below |
| Battery Saver | `PowerManager.isPowerSaveMode`, `ACTION_POWER_SAVE_MODE_CHANGED` | all (minSdk 26) | the shell: read once, then a receiver registered in code (the broadcast reaches no manifest receiver) with `ContextCompat.registerReceiver(..., RECEIVER_NOT_EXPORTED)` |

About headroom: 1.0 is where the device reaches `SEVERE`; it is normalized but not linear, can go
above 1.0, and is `NaN` when the phone doesn't support it or it's asked much more often than once
a second. A missing or `NaN` reading counts as **no signal**, never as hot or cool. Whether AOSP's
temperature sampling goes idle between calls, so that a 5 s poll gets stale or `NaN` values, is
unverified: M0 logs what the polls return.

Android 8 and 9 (API 26 to 28) get Battery Saver only. A battery temperature fallback
(`ACTION_BATTERY_CHANGED`'s `EXTRA_TEMPERATURE`) is possible there but misleads while charging;
leave it out unless M0 shows enough users on those versions (open question 3).

**Why the shell and not each slot.** Only the slot on screen draws, and only the shell knows which
one that is. With one state machine per slot process, a tab that comes on screen would have no
headroom reading, draw in full, then drop, and show its own notice again. In the shell, the level
and the episode survive a tab switch. Slots run without the activity too, but with no activity
nothing is drawn, so there is nothing to apply; they only log (M0).

## Levels

`cooling.rs` keeps the level from the latest readings, checked on the shell's 5 s poll (while the
app is on screen and a tab draws), not only when a signal arrives: the status listener fires only
on a change, so a phone that stays at `LIGHT` sends nothing more. Readings more than 15 s apart
(nothing on screen meanwhile) start the hold again: it must hold while watched.

| Level | Up to it at once when | Down one step when this has held for 60 s |
|---|---|---|
| `Warm` | status `MODERATE`, or headroom at or above the `MODERATE` threshold (guess: 0.85) | status at most `LIGHT` and headroom below the `LIGHT` threshold (guess: 0.75) or no headroom signal |
| `Hot` | status `SEVERE` or worse, or headroom at or above 0.95 (guess; 1.0 is `SEVERE` itself) | status at most `MODERATE` and headroom below 0.85 or no headroom signal |

One rule: going up is immediate; going down is one step at a time, once the step's exit condition
has held without a break for 60 s (any reading that breaks it starts the 60 s again). `Hot` to
`None` takes at least 120 s. On API 35+ the device's own thresholds replace the guesses (`Warm`
from its `MODERATE` headroom, ending below its `LIGHT`; `Hot` from its `SEVERE`); below that, M0's
readings set them.

Battery Saver isn't a thermal level: while it's on and its switch is on, the slot gets at least
`Warm`'s levers, without the heat notice.

## Levers

| Lever | `Warm` | `Hot` | Where it is today |
|---|---|---|---|
| Performance mode (render scale) | at least Balanced (0.85) | Fast (0.7) | `android/src/lib.rs`, `PERFORMANCE`, read each picture through `render_scale()` (a change reallocates the game's texture) |
| Frame interpolation | off | off | `ruffle_core::frame_interpolation::set_enabled`, the user's switch in `platform.rs`, saved by `save_interpolation` |

Both are per process, so a slot's overrides stay its own. Cooling goes through `platform.rs`, where
the user's changes also pass, so it can tell them apart:

* **The user wins, on each lever.** If the user changes Performance mode or interpolation during
  an episode, that choice applies and cooling lets go of that lever until the episode ends.
  `render_scale()` uses cooling's level only while cooling still holds the lever.
* **At the end**, each lever cooling still holds goes back to the user's saved value.
* **Options shows the user's setting**, not the override: Frame Interpolation reads the saved
  switch (today it reads `frame_interpolation::enabled()`, `application_options.rs`), and both
  rows say "Lighter while the phone is hot" while cooling holds them.
* **Few changes.** The level moves at most once a minute down (above), and a render scale change
  costs a texture reallocation, so cooling never changes it more often than the level changes.

Each lever cuts the GPU's work (fewer pixels, one picture per game frame instead of one per
refresh); how much heat that saves is M3's to measure.

**Not a lever: the display mode.** The slot asks the activity for a faster mode only for an FPS
goal above 61 (`screen.rs`, `prefer_refresh_rate`); at 60 or less it lets the system choose. With
interpolation off the slot draws once per game tick whatever the refresh rate, so at the usual
goals a slower mode saves no drawing, only some panel power. For goals above 60, cooling could ask
for exactly 60 (`preferRefreshRate` picks the slowest mode at least that fast, so never less than
60, which keeps the UI responsive). Left for M3 to measure (open question 5).

## Graphics tips

Cooling must not set off the graphics tips. Their slow-picture windows skip only while
interpolation is on (`screen.rs`), and the Performance offer checks the user's level
(`graphics_tips.rs`, `performance_offerable`), so a hot phone with cooling's interpolation off
would count as slow, and get the once-per-data-folder offer, whose button saves Performance mode
for good. So while the level isn't `None` (or Battery Saver holds the levers), the slot calls
`pictures.not_shown()`, as it does in Headless Mode.

## What the user sees

* **A notice**, once per episode (shown by the shell, so a tab switch doesn't repeat it; as built,
  once until the phone cools: "M2 as built"): "The
  phone is hot: Turu is drawing more lightly until it cools. Your settings are unchanged." With a
  button to Options > Application. The first time Battery Saver holds the levers: "Battery Saver
  is on: Turu is drawing more lightly", with the same button.
* **The slot's notification** adds "Cooling down" to its line while a level is on.
* **Usage** (the Compose page) shows the thermal status beside memory and CPU.
* **Options > Application:** Cool Down When Hot and Draw Lightly in Battery Saver, on by default,
  saved as `turu-cooling-off.txt` and `turu-battery-saver-off.txt` in the data folder while off
  (the switches' existing pattern). Off: no levers, still logged.
* The perf log (`--perf-log`) gains a `cooling:` line (level, status, headroom, Battery Saver).

UI work follows Impeccable (CLAUDE.md): the Options rows in egui, the notice and the Usage column
in Compose, checked with the Compose hook and screenshots at font scale 1.0 and 1.3.

## Milestones

**M0: measure.** Each slot reads the thermal status (a static Kotlin call bound in
`android/src/java.rs`, or the NDK's `AThermal_getCurrentThermalStatus` from Rust on API 30+:
whether the `ndk` crate exposes it is unverified) and Battery Saver with each memory reading
(`android/src/memory.rs`, a reading a minute), so exit reports carry them with no change to
`CrashReports.kt` (which runs after the exit, in another process). The shell polls headroom as
above and logs it. Since exit reports only reach Sentry when something went wrong, a process that
reaches `SEVERE` also sends one Sentry event ("The phone got hot", the phone, the status, how long
the process had run, whether it was charging), at most once a day per install. Then read Sentry
for two to four weeks: how often phones reach `MODERATE` and `SEVERE`, which phones, how headroom
polls behave, and whether exits follow hot readings. This sets the thresholds and is the gate for
M1.

**M0 as built** (2026-12-06, `android/src/thermal.rs`, Kotlin's `Thermal`, `TuruService`'s
statics bound in `java.rs`, `CrashUploads.phoneHot`). Three things differ from the plan above:

* **The slot on screen polls the headroom**, every 5 s from the engine loop, not the shell: the
  shell has no loop of its own yet, and with one slot drawn there is still one caller. M1 moves the
  poll to the shell with the state machine.
* **Nothing listens yet.** The status, Battery Saver and charging are read on demand (each poll,
  and each memory reading in every slot); the listener and the receiver come with M1, when
  something reacts.
* **No perf-log line.** The memory reading's line (in logcat and `memory-<pid>.log`) carries it.

A reading ends `; thermal light, headroom 0.62 (0.55-0.70, 12 polls, 1 NaN), charging, Battery
Saver on` ("not polled" off screen; "n/a" before Android 10). Checked on the emulator (on the host
GPU): readings with 12 polls a minute, no `NaN`; `cmd thermalservice override-status 3` gave
the warning in the log within the 5 s poll and `thermal SEVERE` in the next reading, with the
day's marker keeping it from Sentry. The emulator's headroom is a constant 0.90, which would read
as `Warm` with the guessed thresholds: M1's thresholds can't be tried there. Not run on a phone,
and the Sentry event itself not sent yet.

**M1: levels and levers.** `turu_frontend::cooling` (unit tests: up at once, down one step after
60 s, a breaking reading restarts the hold, `NaN` and missing headroom, the user's change releasing
a lever, the end restoring everything), the shell's listener, poll and receiver, the
`SlotMessage` with the level, the slot's overrides in `platform.rs` and `render_scale()`, and the
graphics tips' `not_shown`. Logged only, no notice yet.

**M1 as built** (2026-12-06): `turu_frontend::cooling` (`Cooling`, `Thresholds`, `Episode`, eight
unit tests); the shell's side in `SlotShell.kt` (a 5 s poll while the activity is on screen and a
slot draws, the status listener and the Battery Saver receiver from `Thermal.listen`, a poll as a
tab takes the surface) and `slot_shell.rs` (`nativeThermal`: the state machine, answering with a
`ToClient::Thermal` for that slot); the slot's in `thermal.rs` (`shell_said`, `user_changed`, the
lowest Performance mode `render_scale()` uses), `platform.rs` (the user's changes release a lever;
`Host::frame_interpolation` is the user's setting, which both Options read) and `screen.rs` (the
graphics tips don't count during an episode). Differences from the plan:

* **The shell's message is `ToClient::Thermal`, written by the shell's Rust and passed on**
  (`ShellAction::Send`), not a `SlotMessage` built in Kotlin: the level is worked out in Rust. It
  carries the headroom too, so the slots' readings keep logging the polls (moved from the slot to
  the shell, as planned); the slot still reads the status itself for the day's warning.
* **The headroom is reused for 2 s** (`Thermal.headroom`): a tab taking the surface just after a
  poll would otherwise ask within a second and get `NaN`.
* **With the phone's thresholds, `Hot` starts at its `SEVERE` headroom**, not 95 % of it: the
  emulator's are 0.93, 0.97 and 1.0, where 95 % of `SEVERE` fell below `MODERATE`.
* **A tab that leaves the screen ends its episode** (`thermal::off_screen`, as it lets go of the
  surface): it draws nothing, and the shell says the level again when it's back, which starts a
  new episode (a lever the user took back in the old one is cooling's again). A late poll reaching
  a slot that has let go is ignored.
* **The shell's state is its process's**: a shell that starts again (Android stopped the activity's
  process) starts at `None`, so an episode can end early once; the next hot reading starts it again.
* **M0's gate was skipped**: M1 was built the same day as M0, on the owner's word, before Sentry
  had any readings, so it runs on the guessed thresholds below Android 15. On a phone whose idle
  headroom sits near 0.85 (the emulator's is 0.90) that could keep a tab at `Warm`; M0's readings
  are to settle it before a release.
* **No switch yet**: cooling is always on until M2's Cool Down When Hot and Draw Lightly in
  Battery Saver. The episode's start and end are logged (`Cooling: drawing at Warm`), and memory
  readings say `cooling warm` or `cooling hot` while one is on.

Checked on the emulator (host GPU; launch only): the phone's thresholds read; `override-status 2`
gave `Warm` and `3` gave `Hot` within the listener's call, in the shell and the slot; with the
status back to 0, `Hot` went to `Warm` after 63 s and `Warm` to none after 65 s (the 5 s poll), the
slot logging the end; Battery Saver on (`settings put global low_power 1`, unplugged) gave `Warm`
at once and off ended it. The render scale and interpolation switching aren't seen in a log;
they follow `Episode`, which the unit tests cover. Not run on a phone.

**M2: the user's side.** The notices, the notification line, the two Options switches and the
rows' hints, the Usage column. STATUS.md's Android section and docs/ANDROID.md describe it.

**M2 as built** (2026-12-06): `turu_frontend::cooling` gains `Switches` (the two files, read and
saved), `Notices` (when the shell tells the user) and `CoolingNotice`'s words; the shell's
`nativeThermal` (`slot_shell.rs`) filters the level by the switches before the slot hears it, and
answers a typed `ShellAction::Cooling` (the level for Usage, the notice as an episode begins),
which `SlotShell.kt` hands to `ShellScreens.cooling`. The notice is drawn by `PromptsHost` as the
engine's dialogs are (after any prompt of the tab's own): OK, or Options, which opens Application
Options searching for the switch that turns it off. Options > Application gains the two switches
(`Field::Cooling`, `Host::cooling_switches`, Android only), and `application_options::description`
gives Performance Mode's and Frame Interpolation's rows "Lighter while the phone is hot" (or
"while Battery Saver is on") for the egui window and the native page alike. The slot's
notification adds "Cooling down"; Usage has a "Phone heat" line under the memory bar (Android's
status by name, amber from `Moderate`, and what Turu does about it). Choices made here:

* **Heat is told once until the phone cools**, not once per slot episode: the shell keys it on the
  phone's own level, so a tab switch, the app leaving the screen and coming back, or Cool Down
  When Hot turned off and on again doesn't tell it again. A notice still up goes when its own
  cause ends (heat's when the phone cools or Cool Down When Hot is off, even with Battery Saver
  still on; Battery Saver's when it's off), and when no tab draws.
* **Battery Saver is told the first time ever**, kept by `turu-battery-saver-told.txt` in the data
  folder: it may stay on for days, and a notice at each app start would nag.
* **A switch turned off acts at once** in the tab that changed it (`thermal::switch_off`, on the
  engine thread; the slot also checks the switches on each message, so one the shell sent just
  before can't bring it back); in other tabs, and when turned on, at the shell's next reading
  (5 s at most).
* **The shell tells Usage the cause apart** (`ShellAction::Cooling`'s `level` and
  `battery_saver`, as the slot was told them), so "until the phone cools" and "Battery Saver is
  on" follow the switches, not the raw status.
* **The hints show only when cooling changes what's drawn**: the render scale when cooling's
  Performance mode is above the user's, frame interpolation when the user's is on.
* **Usage's status is a line, not a third figure beside memory and CPU**: "Moderate" at the
  figures' size doesn't fit a third of the panel at font scale 1.3.
* **No `cooling:` line in the perf log** yet: the memory readings and the `Cooling:` lines carry it.

Checked on the emulator (host GPU; no script started, everything set back after):
`override-status 2` gave the notice and "… Cooling down" in the notification; Options opened at
Cool Down When Hot with Performance Mode's hint; turning the switch off ended the episode at once
and wrote the file, on again restarted it; with the status reset the level stepped down, and
Battery Saver then gave its notice once and wrote the marker, and off took the notice away. Usage
and the notices were looked at at font scale 1.0 and 1.3. Not run on a phone.

**M3: on a phone.** A real phone: a one-hour farm on a quiet server with the game on screen,
while charging, once with cooling on and once off, comparing the drawn FPS, the engine's tick
times and the headroom over time. Use a made-up test account, not the owner's tabs. The path can
be tested on the emulator with `adb shell cmd thermalservice override-status 3` (undone with
`cmd thermalservice reset`), which fakes the status but not headroom: the headroom path needs a
phone.

## Out of scope

* **Turu Mas.** AIR draws the game; none of these levers exist there.
* **The desktop.** Laptops overheat too, but their OS gives no common signal; `cooling.rs` takes
  plain inputs, so a desktop source can be added later.
* **Automatic quality steps from frame drops alone** (MVS's "Auto smooth"). The graphics tips
  cover slow phones once; repeated automatic stepping on frame rate would fight the user's
  choices for less benefit than heat-driven steps. Revisit after M3.

## Open questions

1. **Cap the game's FPS goal when `Hot`, if it's set above AQW's usual 24?** It would cut CPU work
   as well as GPU work, which drawing alone can't. But it is the game's rate, a script may have set
   it, and this proposal's promise is not to touch it. Proposed: no, until M3 shows drawing alone
   isn't enough.
2. **The thresholds** below API 35 (0.75, 0.85, 0.95 headroom; 60 s hold): from M0's readings.
3. **Android 8 and 9:** a battery temperature fallback, only if M0 shows those versions matter.
4. **Act in the background?** A slot with no screen draws nothing, so there's nothing to lighten.
   Lowering the game's frame rate there would be Headless Mode's job (it already lowers it),
   which stays the user's choice.
5. **The display mode for goals above 60:** ask for 60 while cooling? Only if M3 shows it saves
   heat that the other levers don't.

## Review log

**2026-12-06, review of the first draft** (an Opus reviewer, checked against the code):

* The display mode lever did almost nothing: the slot asks for a mode only above 61 FPS, and with
  interpolation off it draws once per tick anyway; `min(goal, 60)` could also ask for a 24 Hz
  mode. Dropped to open question 5.
* Cooling would have set off the graphics tips' Performance offer, which saves for good: now
  `not_shown()` while cooling.
* `NaN` headroom would have kept `Warm` for ever: now "no signal".
* Two different hold rules were stated; now one, run on a clock.
* One state machine per slot fitted tab switches badly: moved to the shell.
* "The user wins" held for interpolation only; now for both levers, and Options shows the
  user's settings.
* M0 couldn't see heat outside crashes, and `CrashReports.kt` runs after the exit: now memory
  readings plus one Sentry event at `SEVERE`.
* Battery Saver, left on by some users for good, gets its own switch.
* API details: headroom isn't linear and can exceed 1.0; API 35's per-device thresholds; the
  receiver registered with `ContextCompat`; `thermalservice` fakes status, not headroom; AQW's
  usual rate is 24, not 30.
