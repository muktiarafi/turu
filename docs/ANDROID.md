# Turu on Android

How to build, run and check the Android app. The design and the plan are in
`docs/ANDROID_PROPOSAL.md`.

For stuck tabs, blank screens, background disconnects and recovery after a process kill, see the
[Android reliability handover](ANDROID_RELIABILITY_HANDOVER.md). It includes host checks and
the cases that still need a phone.

> **Status:** Android runs each tab as an isolated foreground service (`Slot1Service`–`Slot20Service`,
> `:c1`–`:c20`) under `TuruActivity` as a Compose shell (rail, tabs, Accounts, and daily bot windows
> in Jetpack Compose; remaining tools in egui over the game), with OpenGL ES by default (Vulkan
> only where it can't start), AAudio sound, native text fields above the soft keyboard, SAF file pickers,
> Android Keystore passwords, thermal cooling, and ADPF performance hints.
>
> **Twenty slots since 2026-12-26** (`Slot1Service` ... `Slot20Service`, `slots::POOL`; nine since
> 2026-11-22): at most 20 tabs in all, of which at most 9 run Ruffle (`slots::RUFFLE_MOST`). Tab
> Limit goes up to those 9, still 4 by default, and applies to **Ruffle tabs** (Normal and Hidden
> Game, ~200-400 MB each). **No Flash** (`SlotMode::Protocol`, Flashless) tabs bypass
> Tab Limit and can use all 20 slots. Adding slots: the manifest's services, `SlotService.kt`'s
> classes and `SlotShell.kt`'s `SLOTS` and `CLASSES` go with `POOL` (a test in
> `frontend/src/slots.rs` compares them). Android shows at most 50 notifications of one app (25 on
> Android 10 and 11): 20 tabs and their summary take 21, so on those two, alerts (drops, stopped
> scripts) past the fourth left unread aren't shown. The shell reads Tab Limit from `settings.json` (again whenever
> the file changes) and opens no Ruffle tab past it, whichever way the tab is asked for (New tab,
> Accounts, a slot's egui menus). The slot that saves a new one says so (`ToShell::TabLimitSaved`),
> so New tab and Accounts follow at once, and the other slots, told by the shell, read it again too
> (`Bot::reload_tab_limit`). Raising it above 4 asks first, with the phone's memory beside
> what the Ruffle tabs take (docs/UI.md, "Application Options and CoreBots"). Checked on the emulator (`-gpu host`, 6 GB AVD,
> blank tabs at
> the login screen): at Tab Limit 4 a fifth tab was refused, with the Tabs footer's Raise Tab Limit
> and Accounts' "No tab is free" landing on the setting; Keep 4 left it as it was; Allow 6 opened
> slots 5 and 6 in `:c5` and `:c6`. **Twenty slots checked on the emulator** (2026-12-26, `-gpu host`,
> 6 GB AVD, offline, no account logged in): 20 No Flash tabs bound in 20 processes within 4 s, ~70 MB
> PSS each, 1.4 GB in all, with 21 notifications; nine Ruffle tabs at Tab Limit 9 offered New tab for
> No Flash and no Raise Tab Limit; with 3 Ruffle and 17 No Flash tabs, slot 20 closed alone. Not
> tried: 20 accounts in game, whose memory and logins from one address are unmeasured.
>
> **Quit Turu (2026-11-22):** players couldn't find a way to end Turu. Back goes to the background,
> swiping Turu out of Recents only closes the window (the slots are processes of their own and go
> on), and Android brings back a slot it killed (`START_STICKY`), which left Settings > Force stop
> as the only exit. Every tab's notification now ends with **Quit Turu** (the group's summary
> shows no buttons on Android 7+). With no script running it quits at once; while any tab's script
> runs, that notification asks in place, "Quit Turu? 2 tabs are running scripts. They stop and log
> out." with Quit and Keep running, and goes back after 10 s unanswered (the count comes from a
> `running` extra in each slot's notification; opening the app to ask would start drawing the
> game). Quitting forgets every slot's running script (`android-restart-c<N>.txt`, with the
> password kept for it) and turns the tabs' `--run-script`/`--run-playlist` into `--load-...`
> (`restart.rs`'s `quit`), so when Turu is opened again the tabs come back logged in with their
> scripts waiting for Start. Then the window closes and leaves Recents (a broadcast within the
> app; a bound slot outlives its stop until it's unbound), and every slot is stopped, the tapped
> one last, each ending its process as a closed tab does. A `quitting` file in the app's files
> folder tells the slots' `onDestroy` to take the summary down rather than post it again, since they
> all end at once in their own processes; a slot starting removes it.
> Checked on the emulator (`-gpu host`, Android 16, two tabs in game, a script that only sleeps):
> Quit Turu from the idle tab's notification asked "1 tab is running a script" (counted from the
> other slot's process), went back after 10 s, and Keep running left both tabs; Quit then ended
> `:c1` and `:c3` within 1.5 s with the window open and with it in the background, left no
> notification, removed the window from Recents and the restart records, and nothing came back
> in 30 s. A tab record's `--run-script` became `--load-script`, and Turu opened again showed
> the script loaded, not running. With nothing running, Quit Turu quit at once. Laid out at font
> scale 1.0 and 1.3 (Pause, Stop and Quit Turu fit on one row). The collapsed group shows no
> buttons: Quit Turu is a tap on the group, then on a tab, away.
>
> **Checked on MuMu (2026-11-07, at the login screen, no account logged in):** a second tab
> from Army > New Tab, switching between the two, closing one, and the second reopened from
> `android-tabs.json` after a restart (two clients at the login screen: ~245 MB PSS); the
> Army menu, Army Control's sheet and its Map Travel window, a map preset saved to
> `army-control-jump.json`; Butler and its Send to player pop-up; Accounts' server list with
> each server's ping; Advanced Stats, Notification Center ("Script started/stopped: name"),
> Junk Items and Game Options at phone width; Load Script through the SAF picker (the script
> copied to `scripts/Imported/`); HotKeys from MuMu's keyboard (F9 opened Load Script, F10
> started the loaded script, Escape closed a dialog; HotKeys have since been hidden on Android). Army Queue is hidden on Android: its
> squads run as processes of their own, which Android can't start.
>
> **Checked on MuMu, logged in (2026-11-07):** typing the username and password into the
> game's login fields with MuMu's keyboard (the soft keyboard is now shown on the UI thread:
> Android 15 refused it from the engine thread); a script joining a private room
> (`greenguardwest-93101`), killing Slimes with the class's saved rotation, `monsterKilled`,
> `itemDropped` and `extensionPacket` events in the script, and the drop grabber asking for
> its drops (the server refused them: already full or banked on that account), and
> `bot.drops.pickup` landing one (Bludrut's Dark Energy: `getDrop` succeeded, an AC item,
> into the bank); a death counted once (`playerDeath`, at Ultra Engineer); Fast Travel to
> Tercessuinotlim (it asks for room 111111, as VibeSkua; the server put it in another room,
> 111111 being full); Army Control > Map Travel jumping to a saved preset (`yulgar`), the
> recent list filling in.
>
> **Unverified on a device:** Butler with a master and a follower and an army script across
> two tabs (they need a second account); using a boost (the lookup runs: no boost in that
> account's inventory, none active); sound switching with
> the active tab; the notification's lines and the wake lock with two tabs; a script that
> starts once its tab is logged in by hand; `onTrimMemory` stopping hidden tabs' scripts (not
> done).
>
> **Known gaps:** the soft keyboard covers the game's own text fields (close it to see the
> text; a native text field above it holds what they hold, with Android's caret, selection
> handles and text toolbar); the windows are the desktop's, at the phone's
> density: a window too big for the screen opens as a full-screen sheet, and the side bar hides
> (its logo, or Menu > Hide Side Bar; the `›` tab at the left edge brings it back; it stays
> hidden when Turu opens again: `sideBarHidden` in `settings.json`); after a restart a Scheduler playlist starts again from the top; phone makers' own battery managers (Xiaomi, Samsung, Huawei) can still kill
> the service: see their settings.
>
> **Quick controls (2026-11-08, checked on MuMu at the login screen):** the notification has
> Start while the active tab's script is loaded and stopped (silent: the saved options, no
> Script Options window), besides Pause and Stop while it runs. The Script Loader's ★ beside the
> script's name makes it a favourite; once there are favourites or recently started scripts
> (the last 6, any start: by hand, the notification, the Scheduler, the API), a tap on the side
> bar's script chip lists them under the Script Loader, and a tap on one loads and starts it.
> They're kept in `quick-scripts.json` in the data folder, shared by the tabs. Checked: the
> side bar hidden with its logo stayed hidden after a force stop and a new start, and came back
> with the `›` tab; the chip's list started a recent script (`turu_long`), its ★ in the Script
> Loader moved it under Favourites; the notification read "turu_long loaded" with Start, which
> started it (then Pause and Stop), and Stop brought Start back.
>
> **Touch controls (2026-11-08, removed 2026-11-11):** Turu's own joystick and action bar
> buttons over the game (Menu > Show / Edit Touch Controls, `touch-controls.json`) are gone:
> AQW's own mobile joystick and buttons (`liteAssets.mobile`) do the same. They show by default
> (the game's "Mobile Controls" setting on Auto; Off hides them): Turu's player reports a finger
> touch screen ("Things that bit us" below). A `touch-controls.json` left in the data folder is
> unused. The rail's Menu and the
> script chip's list now scroll: on MuMu both were taller than the screen, which hid Hide Side
> Bar, and the chip list's top.
>
> **Scripts for the map (2026-11-08):** joining a map puts a badge on the side bar's script
> chip with how many scripts are made for it, and the chip's list has them under "On <map>"
> (scrolling), the scripts naming the map most first; a tap loads and starts one, and one not
> downloaded yet (marked ↓, from the index's `maps`) is downloaded first. A script's maps are
> the ones its source names in a call that takes a map (`huntMonster`, `killMonster`, `join`,
> ...; `turu_bot::map_scripts`, and the scripts repository's `tools/build-index.mjs` the same
> way); a script that takes its map from a variable or its options isn't found, and maps
> scripts only pass through (`whitemap`, `battleon`, `yulgar`, `house`) list none. The
> scripts folder is read once in the background (MuMu: 1869 files, 809 maps, 636 ms) and again
> after Search Scripts changes it. On MuMu, `tercessuinotlim` showed 24 on the chip and the
> list "On tercessuinotlim · 24" under the Script Loader; a download from it is not checked on
> a device yet.
>
> **High frame rates (2026-11-08):** Options > Game > Set FPS goes up to 240, with a ▾ of the
> usual rates (Off, 24, 30, 60, 90, 120, 144, 165, 240). Above 60 the screen asks the activity
> for a display mode that keeps up (`TuruActivity.preferRefreshRate`: the slowest refresh rate
> at least that fast, at the same resolution, else the fastest; at 60 or less the system
> chooses again), since many 90 and 120 Hz phones hold an app at 60 Hz otherwise. When the game
> still ticks faster than the display, the screen shows the newest picture once a refresh
> instead of waiting for vsync after every tick, so the game keeps its rate. On MuMu (one
> 480 Hz mode, so the mode switch itself isn't exercised; the request is logged): 120 FPS ran
> at 121-123 in an empty room (`whitemap`), 24 FPS at 23.9; crowded Battleon (10 players) ran
> at 14-16 FPS whatever the setting, the engine thread taking a whole core of the emulator.
>
> **Without a computer (2026-11-07, compiled, not yet tried on a device):** file dialogs are the
> system picker (`saf.rs`): Load Script, Junk Items' and Loadouts' import and export, the
> Scheduler, the Interceptor's export and the logs' Save work as on a desktop (a picked script
> is copied into `scripts/Imported/`, other files into the app's cache). Accounts keeps
> passwords in the Android Keystore (`storage.rs`, `Storage.kt`) and logs in by itself (once
> tabs bring back the Army menu). A Turu
> text box is typed in through a native field above the keyboard, as the game's are (`ui_field.rs`,
> `docs/ANDROID_NATIVE_UI.md`). After a kill the
> script that was running comes back, with its options and the account ("The script after a
> restart" below).

## What's where

| Path | What |
|---|---|
| `android/Cargo.toml`, `android/src/lib.rs` | crate `turu_android`: `android_main`, the engine thread, logcat, `turu-args.txt`. `screen.rs` (the GPU, the game's texture, Turu's egui UI over it, who gets a touch or a key), `input.rs` (touch, keys), `audio.rs` (AAudio, from ruffle-android), `ui.rs` (the game's soft keyboard), `platform.rs` (the bot windows' `Host`: the browser, file dialogs through `saf.rs`). Empty on other systems. |
| `android/src/storage.rs`, `android/app/.../Storage.kt` | account passwords (Accounts' `SecretStore`): AES-GCM with a key in the Android Keystore, in the app's internal storage (`noBackupFilesDir/passwords`, not the shared data folder); copying and writing the picker's documents. |
| `android/src/restart.rs` | the script that was running, kept in the data folder's `android-restart-c<N>.txt` (its options storage, the account and server; the password, when Accounts hasn't it, with the Keystore's key) and run again when Android brings the slot back. The rules: `turu_frontend::restart`, "The script after a restart" below. |
| `android/src/notify.rs` | `TuruService`'s native methods (start the engine, the notification's Start, Pause and Stop) and the status it shows (a line per tab with several), sent every 2 s when it changed; alerts (a watched drop, a stopped script) as notifications of their own (`alert`, docs/ANDROID_NATIVE_UI.md, "Alerts"). |
| `frontend/src/saved_tabs.rs` | `android-tabs.json`: the tabs after the first, written when they change and reopened when the engine starts. |
| `android/app/` | the Gradle app module: manifest (landscape), `TuruActivity` (a GameActivity, AndroidX's: full screen, Back to the background, asks once for notifications and battery optimisation, starts the service), `TuruService` (JNI statics), `SlotService` / `SlotShell` (process tabs), `CrashReports` / `Tombstone` / `CrashUploads` / `CrashQuestion`, `NativeField` (text field above the keyboard), `PackageUpdate`, `Alerts`, `Foreground`, and the `cargoNdk` task that builds the crate into `app/src/main/jniLibs/`. |
| `android/rustls-platform-verifier/` | Gradle module building the Kotlin half of `rustls-platform-verifier` (HTTPS certificate checks against Android's trust store) from the submodule `android/vendor/rustls-platform-verifier`. |
| `frontend/src/engine.rs`, `frontend/src/players.rs` | the windowless player loop with its tabs (shared with the desktop's `--headless`, one tab there), and the tabs' players and thread state (shared with the desktop's window). |

## Build

Needs the Android SDK with platform 36, build-tools 36, NDK 27.3.13750724, JDK 17 or newer,
`cargo-ndk`, the Rust targets, and libclang (rquickjs generates its QuickJS bindings for Android
with bindgen). On macOS:

```bash
brew install --cask android-commandlinetools
```

```bash
sdkmanager --sdk_root=$HOME/Library/Android/sdk "platform-tools" "build-tools;36.0.0" "platforms;android-37.1" "platforms;android-36" "ndk;27.3.13750724"
```

The app compiles against Android 37.1 (Compose 1.13 and Material 3 1.5 need it; targetSdk stays
36); the verifier compiles against 36.

```bash
rustup target add aarch64-linux-android x86_64-linux-android && cargo install cargo-ndk --locked
```

```bash
git submodule update --init android/vendor/rustls-platform-verifier
```

libclang comes from the Command Line Tools on macOS (`xcode-select --install`); elsewhere set
`LIBCLANG_PATH`. Then, with `sdk.dir` in `android/local.properties`:

```bash
cd android && ./gradlew assembleDebug
```

The APK is `android/app/build/outputs/apk/debug/app-debug.apk`. It builds arm64-v8a and x86_64
by default; `ndkAbis=arm64-v8a` in `android/local.properties` builds one (faster). The Rust
library is always a release build: a debug engine is too slow to play.

## Releases

The release workflow (`.github/workflows/release.yml`, on a `v*` tag) builds
`turu-<version>-android-arm64.apk` with `./gradlew assembleRelease -PturuVersion=<version>`.
`turuVersion` sets the APK's version name, and its version code comes from it (0.2.0-alpha.1 is
200101: see `versionCode` in `app/build.gradle.kts`), so each release updates the one before.
The nightly build (`0.4.0-nightly.20261118`, the rolling `nightly` release: docs/STATUS.md,
"Client updates") is signed with the same key and gets stage 8 (400800 whatever its date): it
installs over 0.4.0's alphas, betas and release candidates, and 0.4.0 installs over it, but a
later 0.4.0 pre-release doesn't (uninstall the nightly first). It doesn't check for updates.

Every release must be signed with the same key, or a phone refuses the update. The key lives in
the repository's Actions secrets: `ANDROID_KEYSTORE` (the keystore, base64),
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`. A tag or nightly build
fails without them; a run by hand signs with a debug key. Make the keystore once and keep a copy
somewhere safe (losing it means users uninstall to update):

```bash
keytool -genkeypair -keystore turu-release.jks -alias turu -keyalg RSA -keysize 4096 -validity 10000
```

```bash
base64 -i turu-release.jks | gh secret set ANDROID_KEYSTORE --repo muktiarafi/turu
```

```bash
gh secret set ANDROID_KEYSTORE_PASSWORD --repo muktiarafi/turu
```

```bash
gh secret set ANDROID_KEY_ALIAS --repo muktiarafi/turu --body turu
```

```bash
gh secret set ANDROID_KEY_PASSWORD --repo muktiarafi/turu
```

keytool makes a PKCS12 keystore, whose key password is the keystore's: give both secrets the
same one. `gh secret set` without `--body` asks for the value, so it stays out of the shell
history.

Locally, the same environment variables the workflow sets (`TURU_KEYSTORE` with the file's
path, `TURU_KEYSTORE_PASSWORD`, `TURU_KEY_ALIAS`, `TURU_KEY_PASSWORD`) sign `assembleRelease`
with it; without them it's signed with the debug key.

The release build runs R8 (`isMinifyEnabled`, `isShrinkResources`, rules in
`app/proguard-rules.pro`): Compose, Sentry and Kotlin's libraries shrink from ~10 MB of DEX to
~2.6 MB. Names aren't obfuscated, and the mapping goes to Sentry for the frames R8 inlined
("Sent to Sentry", below). R8 can't see JNI: Turu's own packages, GameActivity's and
rustls-platform-verifier's Kotlin are kept whole, and any other library class Rust reaches by JNI
needs a `-keep` there too, or the release APK fails where the debug one works. Try a change on a
release build (`./gradlew assembleRelease`) before shipping it.

## Run on an emulator

```bash
sdkmanager --sdk_root=$HOME/Library/Android/sdk "emulator" "system-images;android-36;google_apis;arm64-v8a" "cmdline-tools;latest"
```

```bash
$HOME/Library/Android/sdk/cmdline-tools/latest/bin/avdmanager create avd -n turu_api36 -k "system-images;android-36;google_apis;arm64-v8a" -d pixel_7
```

```bash
$HOME/Library/Android/sdk/emulator/emulator -avd turu_api36 -gpu host
```

```bash
adb install -r android/app/build/outputs/apk/debug/app-debug.apk && adb shell am start -n com.muktiarafi.turu/.TuruActivity
```

## Setup: `turu-args.txt`

The data folder is the app's files folder on shared storage,
`/sdcard/Android/data/com.muktiarafi.turu/files` (Turu's usual data folder layout: `scripts/`,
`options/`, `options.json`, ...). The app reads `turu-args.txt` there at start: the desktop's
startup flags (`docs/HEADLESS.md`), **one argument per line**, `#` for comments, plus
`--graphics auto|vulkan|gl` (auto, the default: OpenGL ES, and Vulkan only where OpenGL ES can't
start; crashes don't change it: docs/GL_RENDERER_PROPOSAL.md, "Step 1"; without the flag,
Options > Application > Graphics, saved as `graphics.txt`, from each tab's next start), `--background-audio auto|on|off` (Options > Application > Background Audio Keep-Alive, saved as `background-audio.txt`, applied live: silent low-power audio stream off screen while active background work or relogin runs, auto-armed on Transsion phones or after a detected background freeze), `--test-gpu-loss` (destroys the GPU device
20 s after the start: "A lost GPU device" below), `--test-memory-kills` (every `SIGKILL` of a
slot counts as a kill for memory, so `kill -9` tries "Tabs closed for memory" below), `--test-low-prompt` and `--test-performance-offer`
(the graphics tips' Quality Low tip and Performance mode offer about 30 s after the game is drawn,
every time: `RUFFLE_TEST_LOW_PROMPT`, `RUFFLE_TEST_PERFORMANCE_OFFER`), `--safe-drawing` (forces
Safe for this start without changing the saved Graphics Compatibility choice, under
"Misdrawing" below) and `--perf-log <seconds>`
("Watch it" below), and `--env NAME=value`, repeatable, for an environment variable the app can't be
started with (Ruffle's switches, such as `RUFFLE_GL_STATS`, `RUFFLE_GL_LEVERS` and
`RUFFLE_GL_AB`, which flips a lever every few seconds for an A/B run in one session:
docs/GL_RENDERER_PROPOSAL.md, G5). `--env NAME` alone unsets a variable such as `RUFFLE_LEAN_RENDER`.

**Render Thread is off by default.** The switch in Options > Application applies at each slot's
next start (`render-thread.txt`), and `--render-thread` in `turu-args.txt` turns it on for every
slot. Render Thread needs shape uploads. Safe disables them. Normal and Compatibility keep them
enabled. To override the saved switch for a comparison, put `--env` and `RUFFLE_RENDER_THREAD=0`
on separate lines. The debug log says `Render Thread: pictures are drawn on a render thread`
when it's on, and a diagnostic report's "Drawing:" line has `renderThread=`, with the
saved switch beside it when they differ. `--no-perf-hint` turns off the performance hints
(docs/PERF_HINT_PROPOSAL.md).
See [the graphics test matrix](ANDROID_RELIABILITY_HANDOVER.md#device-checks).

A tab's own flags in the file (login, server, script, playlist, `--headless`...) open the first tab
and are kept with it. The app's (the ones above, `--monitor`, `--report-to`, `--proxy`) are read by
every slot at each start, so changing the file is enough.

Without `turu-args.txt` or saved tabs, the game starts at its login screen. A sample
`turu-args.txt` follows.

```
--user
YourName
--password
your password
--server
Twilly
--run-script
farm/GoldFarm
--api=127.0.0.1:9091
```

```bash
adb push turu-args.txt /sdcard/Android/data/com.muktiarafi.turu/files/
```

Restart the app after changing it (`adb shell am force-stop com.muktiarafi.turu`, then start it).
The password sits in that file in the clear, readable with `adb`: for testing. On the phone
itself, log in on the game's screen and start the script: after a kill it comes back with
the login, kept with the Android Keystore's key. Accounts keeps its passwords the same way
(Army > Accounts, hidden on Android until tabs work).

## Watch it

The log is in logcat under the tag `turu`, with the desktop's default filter:

```bash
adb logcat -s turu
```

`--perf-log <seconds>` in `turu-args.txt` is the desktop's `TURU_PERF_LOG` (an app can't be
started with environment variables): every `seconds` the log has each tab's Flash calls and ticks
(`docs/HEADLESS.md`), and, from `android/src/frame_perf.rs`, the engine thread's time while there
is a window: game frames per second and stutters (gaps of 1.5 frames), draws (and the ones skipped,
below), and per draw rendering the game, Turu's UI, getting the next picture and presenting, then
ruffle-aqw's render timers and counters per rendered picture (the desktop's `ruffle_aqw_perf`
lines: render passes, blend layers, cacheAsBitmap redraws, new textures). With `--env
RUFFLE_GPU_TIMING=1` and a GPU with timestamps (Vulkan; not OpenGL ES here), a `gpu time per
picture` line too.

```bash
adb logcat -s turu | grep -E "engine thread|render per|per rendered|gpu time"
```

`--releases-url <url>` in `turu-args.txt` is the desktop's `TURU_RELEASES_URL`: where client
updates are looked for, such as a test feed for the update window (docs/ANDROID_NATIVE_UI.md,
"Updates").

**Crowded rooms** (2026-11-08, emulator `-gpu host` on an Apple M5, battleon on Alteon, ~300 render
passes a frame from the avatars' multiply and overlay blends, the same as on the desktop): one
render of the game took ~45-50 ms (the desktop: ~8 ms), nearly all of it on the CPU in recording
and submitting those passes (`gpu_wait` 0.1 ms); the game's frames ~4-9 ms, the UI and presenting
under 1 ms. As the screen was drawn after every tick and Mugetsu's catch-up
(`Player::max_frames_per_tick`) leaves no time when a render alone is longer than a frame, the game
ran one frame per render: 14-19 FPS instead of 30, in slow motion. Now a tick's draw is skipped
while it would still hold the engine thread when the game's next frame is due (`Screen::behind`:
the time to the movie's next frame against the last draws' cost; drawn at least every 250 ms): 25-28
game FPS with 16-18 pictures a second there. The test was "more than half a frame of game time
waiting" until 2026-11-29, read from `time_til_next_frame`, which is clamped to the next AS3 timer:
AQW's timers falling due soon skipped 17-21 draws a second in a light room (battleon on Alteon, 5-7
players, a render ~4-5 ms) with nothing late; now 0.3-1 a second, 30 game FPS either way. That
test (0.4.0-beta.5) skipped every draw dearer than a frame, which can never fit: in battleon-1 on
Twig (2026-12-06, the emulator, 160-730 render passes) without the render thread or with Safe
Drawing it drew 3.8 pictures a second, the game at 30, for minutes at a time (a draw costs ~48 ms
when rare and ~20 ms when drawn every frame, so it stays there). Now
`turu_frontend::pacing::skip_draw` decides. A draw that fits in what a tick on time leaves of a
frame (the frame less the game's frames' recent cost) waits until it fits, as before. A dearer
one never fits, so waiting gains nothing: Android opts into `Player::set_skip_late_renders(true)`
so non-rendering catch-up ticks budget against the full frame time without subtracting render time
and scale their catch-up cap to a ~66 ms window (2 frames at 24/30 FPS, 4 at 60 FPS, 8 at 120 FPS),
and `skip_draw` picks the smallest catch-up frame count (up to `Player::max_frames_per_tick()`)
needed to fit the draw plus headroom (at least a quarter of a frame or 22% of `draw_cost` for
uneven draws, accounting for overdue tick elapsed time without saturating to zero) so 1-frame
catch-up is kept whenever it suffices. One-off slow draws (such as room-join tessellation) are
clamped to 3x the running `draw_cost` average, and AS3 timer-only ticks with
`!player.needs_render()` no longer run a wasted draw or reset `picture_started` (while still
serving due UI repaints and painting newly attached surfaces immediately). Without the render
thread, the same room
(0.4.0-beta.6): 29.4 pictures a second, the game at 30, 0.4 hitches per 10 s (beta.5: 3.8, 26);
with `set_skip_late_renders`, 50-75 ms draws at 30 FPS (Safe Drawing or slower phones) and crowded
rooms at `Set FPS = 60` also stay above the forced-draw floor at full game speed, while draws past
the catch-up window (~100+ ms at 30 FPS) still fall cleanly to the 250 ms forced draws. Also,
cacheAsBitmap textures freed by objects that changed size are reused
at the same size for ~1 s (ruffle-aqw `TextureRecycler`): ~4.5 new textures a frame, ~1 ms each on
the emulator's Vulkan, of which ~25% are now reused (`texture_create` 6-9 -> ~3 ms a render). A
phone's balance between the CPU's command recording and the GPU's drawing (`gpu_wait`) isn't
measured yet.

## Crash reports

logcat's buffer is gone by the time someone says "it crashed", so Turu keeps its own record
in the data folder's `crash/` (`/sdcard/Android/data/com.muktiarafi.turu/files/crash/`):

* `exit-<time>-<reason>.txt`: at each start, `CrashReports.kt` reads Android's record of how
  the earlier processes ended (`ActivityManager.getHistoricalProcessExitReasons`, Android 11 and
  later) and writes one for each exit nobody asked for: low memory, a native crash, a hang
  (ANR, with its trace), a kill by the system or a battery saver (`SIGNALED`, `OTHER`), with the
  memory at the end (PSS only when the phone's memory could hold it: an OPPO reported 20 million
  MB), the phone and whether battery optimisation is off. Force stop, an update, the "Install
  unknown apps" switch (Android ends the app when it's changed: `OTHER`, "REQUEST_INSTALL_PACKAGES
  changed.") and a clean exit are left out. A closed tab's slot process ends itself with status 0 for that
  (`SlotService.onDestroy`): it used to kill itself, which Android records as `SIGNALED`, signal 9,
  and every closed tab reached Sentry as "The system killed Turu (signal 9)" (TURU-ANDROID-C,
  0.4.0 betas). A native crash (Android 12 and later) comes with its tombstone,
  read into text by `Tombstone.kt` (signal, abort message, backtraces, the end of the log), and
  the raw `-tombstone.pb` next to it. Android keeps these records across reboots and updates, but
  not across an uninstall: a tester who saw a crash should install the new build over the old one.
* `init-failures-c<N>.log`: when slot N's engine failed to start (exit 88, or 90 if it can't be
  written here, with why in `init-error-<pid>.txt`). After two in a row within 10 minutes Android's own restarts leave the slot
  down. A start someone asks for still tries, and an engine that starts deletes the file
  (`turu_frontend::init_failures`).
* `doing-c<N>.log` and `idle-kills-c<N>.log`: what slot N is doing, and when the phone killed it
  while that was nothing ("Tabs killed while idle" below). `no-engine-c<N>.log`: slot N's processes
  that ran no engine.
* `killed-by-shell.txt`: the hung tab processes that **Try again** killed (PID and time). Android
  records them as its own kills; the reports and the memory hold leave them out. The only `.txt`
  here that isn't a report (`crash_reports::is_report`).
* `panic-<time>.txt`: a Rust panic's message and backtrace, written by the panic hook before the
  abort (the abort then shows up as an `exit-...-crash_native` report too).
* `memory-<pid>.log`: the running process's memory and CPU share, a reading a minute (GPU memory,
  below). An
  exit report gets its process's log under "Memory over the run", and the logs of earlier
  processes are then deleted. Each reading says how many tabs were open, and how hot the phone
  was (`android/src/thermal.rs`, docs/THERMAL_PROPOSAL.md, M0): Android's thermal status, the
  headroom polls since the reading before (the slot on screen polls every 5 s; "not polled"
  elsewhere), charging and Battery Saver. A process that sees the status at `SEVERE` or worse
  sends Sentry one warning, "The phone got hot", at most once a day per install: the slot that
  makes the day's marker in the data folder, `thermal-reported-<YYYY-MM-DD>` (the phone's local
  date), sends it. `adb shell cmd thermalservice override-status 3` fakes the status (undo with
  `cmd thermalservice reset`); make today's marker first (an empty file of that name) to keep a
  test out of Sentry, and remove it after. The emulator's headroom is a constant 0.90. The same
  readings make the tab on screen draw more lightly while the phone is hot or in Battery Saver
  (docs/THERMAL_PROPOSAL.md, M1): the shell logs `Shell: cooling Warm -> Hot`, the slot `Cooling:
  drawing at Hot`; `cmd thermalservice override-status 2` and `3` start it, and Battery Saver with
  `dumpsys battery unplug` and `settings put global low_power 1` (undo with `low_power 0` and
  `dumpsys battery reset`). The shell says so in a dialog (`Shell: cooling notice Hot`), once until
  the phone cools; Battery Saver's only the first time, noted by `turu-battery-saver-told.txt` in
  the data folder (remove it to see it again). Options > Application's Cool Down When Hot and Draw
  Lightly in Battery Saver are off while `turu-cooling-off.txt` and `turu-battery-saver-off.txt`
  are in the data folder (M2).
* `tabs-<pid>.log` (`turu_frontend::tabs_log`): a line each time the tabs change:
  how many are open, the most this run, and each one's state (not logged in, in game, script
  running; which is shown), with no account names. An exit report starts with "Tabs at the end"
  and gets the log under "Tabs over the run", and its Sentry event the tags `tabs` and
  `tabs_most`, so low-memory kills with one account can be told from those with several
  (docs/TAB_PROCESSES_PROPOSAL.md, M0). The report's phone line has Android's memory class too.

The first start after a new report shows "Turu closed unexpectedly"; Diagnostics > Logs >
Crashes lists them, with Share (Android's share sheet: mail, a chat, Drive), Copy and Delete. The
Logs tabs have Share too. From a computer: `adb pull
/sdcard/Android/data/com.muktiarafi.turu/files/crash`, or `adb shell dumpsys activity exit-info
com.muktiarafi.turu` for Android's own list.

The APK's library is stripped, so Turu's frames show only an address (`pc 0000000001e8d904
.../base.apk`). Read them with the unstripped library of the same build: the release workflow
keeps it as the `symbols-android-arm64` artifact (90 days), a local build has it in
`android/app/src/main/jniLibs/arm64-v8a/`:

```bash
$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/darwin-x86_64/bin/llvm-symbolizer --obj=libturu_android.so 0x1e8d904 0x1e89568
```

### Sent to Sentry

Builds made with a Sentry DSN also send crash reports to the developers, once the user agrees:
the first start asks "Send crash reports?" in Android's own dialog (`CrashQuestion.kt`, through
`Host::ask_crash_uploads`; the desktop asks in Turu's window; closing it asks again next
time), and Options >
Application > Send Crash Reports changes it (`sendCrashReports` in `settings.json`, applied at
once). Nothing is sent before a yes; builds without a DSN never ask. `CrashUploads.kt` starts
Sentry (`io.sentry:sentry-android`, auto-init off in the manifest):

* Native and Java crashes are caught as they happen (Sentry's NDK handler), so a phone that
  keeps its tombstones to itself (the Redmi 10's MIUI) still reports, and merged with the
  tombstone where Android gives one (Android 12+, raw tombstone attached). ANRs come from
  Android's exit records. Reports are sent at the next start. Each process keeps its own Sentry
  cache directory (`cacheDir/sentry/<process>`) so `main` and `:c1`–`:c20` never overwrite each
  other's persisted scope or double-send cached envelopes, and process tags (`client`, `process`)
  are set in `SentryAndroid.init` options rather than after init. Because every process still reads
  Android's exit records as it starts, `beforeSend` defers another process's recent tombstone or
  ANR (for 2 minutes, leaving it unmarked for retry) so the crashed process itself restarts first
  and merges its own NDK envelope and persisted scope (`panicked()`, GPU breadcrumbs); if the
  crashed process never restarts, any other process uploads it as a fallback once the grace window
  passes, tagged with the crashed process. `files/sentry-exits.txt` (updated atomically under
  `sentry-exits.txt.lock`) claims each tombstone and ANR by its exit's time so only one process
  sends it (logcat: "sent by another process already").
* `libturu_android.so` has a GNU build ID (`android/build.rs`, since 2026-12-28; `llvm-readelf -n`
  shows it): a tombstone's frames name their library by it, and Sentry should find the uploaded
  symbols by it. Before, crashes read from a tombstone had no names, and different ones shared an
  issue (TURU-ANDROID-7 and -H). Not yet seen on Sentry with a release.
* A Rust panic's message goes with the native crash (`TuruService.panicked`, from the panic
  hook: a breadcrumb and the `panic` extra); the next start clears stale `panic` scope markers
  after startup integrations queue their reads.
* Exits Sentry doesn't catch (low memory, a kill by the system or a battery saver) are sent as
  `CrashReports`' report with per-event tags, fingerprint and attachment set directly on the
  `SentryEvent`/`Hint` (never mutating Sentry's persisted scope): warnings for running tabs and
  background CPU kills of the shell (`EXCESSIVE_RESOURCE_USAGE`), info for idle clears and benign
  window-only evictions (`OTHER`/`LOW_MEMORY` while tabs played on).
* No personal data: `sendDefaultPii` off (no IP address), no screenshots, no logs. Sessions are
  counted (crash-free rate) under an anonymous install ID.

Setup, in the GitHub repository: the `SENTRY_DSN` secret (the project's DSN; the release build
passes it to Gradle), and for readable native frames the `SENTRY_AUTH_TOKEN` secret (an
organization auth token) with the `SENTRY_ORG` and `SENTRY_PROJECT` variables: the release
workflow then uploads `libturu_android.so`'s symbols and R8's `mapping.txt` with `sentry-cli`.
The mapping goes under a UUID each release build writes into the APK
(`assets/sentry-debug-meta.properties`, task `sentryProguardUuid`), which the app sends with each
report: Sentry then puts back the Kotlin and library frames R8 inlined. A local build takes the
DSN from `-PsentryDsn=...`, `SENTRY_DSN` or `sentryDsn` in `android/local.properties`.

The desktop app sends its own to a separate project (docs/STATUS.md, "Crash reports to Sentry").

## Misdrawing

A driver that draws garbage says nothing: no error, no crash report. An Infinix Hot 30i (PowerVR
GE8320, going by its spec sheet) showed streaks, stripes and blocks of colour over the login
screen and bands around the game's menus (2026-11-07). So the debug log (Diagnostics > Logs >
Debug, and its Share) starts with the GPU and its driver, as
`Graphics: Vulkan on <name> (<type>, vendor 0x...., device 0x....); driver <name> <version>`,
plus a `Graphics: ... failed` line for each API that couldn't start.

MSAA isn't the cause there: Android always draws with Flash-style edge smoothing (no MSAA, at
any of AQW's Quality settings). On PowerVR GPUs using OpenGL ES (such as OPPO A1k and Infinix Hot
30i, PowerVR Rogue GE8320), `base_vertex` draws and `RUFFLE_GL_LEVERS` automatically default off
while `BufferArena` (per-slice sub-buffers) and Mugetsu's drawing speed-ups stay on and Render
Thread can still be turned on; both can still be overridden for testing (`--env RUFFLE_BASE_VERTEX=1`,
`--env RUFFLE_GL_LEVERS=...`).

**Options > Application > Graphics Compatibility** replaces the Safe Drawing switch.
Restart each tab to apply the choice. It leaves the graphics API and Performance Mode alone.

* **Normal** is the default.
* **Compatibility** draws the full game image every frame. This disables only partial redraws
  (`RUFFLE_NO_STILL=1`) and keeps the other speed-ups, including support for Render Thread.
* **Safe** is the previous Safe Drawing setting. It also turns off most of Mugetsu's speed-ups,
  OpenGL call skipping (`RUFFLE_GL_LEVERS`) and Vulkan command buffer merging
  (`RUFFLE_VK_NO_MERGE`). This can make movement choppy.

If scenery flickers or disappears, try Compatibility first, then Safe if needed. Keep the same
graphics API, Performance Mode and scene for each test. The debug log pins the startup choice
after the GPU line. The diagnostic report shows the running tab's `graphicsCompatibility=`,
adds `(saved=...)` if a different mode is saved, and lists the actual overrides in `switchesOff=`.

The data folder's `safe-drawing.txt` holds `compatibility` for Compatibility. An old marker,
even an empty one, still selects Safe. Choosing Normal removes the file. In `turu-args.txt`,
`--safe-drawing` forces Safe without changing the file. Explicit `--env` overrides take precedence
over any mode.

**Open: Vulkan on a Mali-G57** (vivo V2157, driver r32p1, 0.5.0-beta.4, 2026-12-28): the game's
picture, not Turu's own screens, showed garbage in a grid of 16 pixels, the size of Mali's tiles.
Cause not found; ruffle-aqw's merged command buffers are one suspect, which Safe turns off
(untried there).

Ruffle also redraws the game in 16×16 tiles (`surface/still.rs`). Until 2026-12-28 a blend that
draws nothing (Alpha or Erase with no layer above it) could leave what was drawn after it clipped to
some of those tiles, on every graphics API: parts of the picture missing until a later picture drew
them, which can look like flicker. That is fixed in ruffle-aqw. Whether it is what the Mali-G57 showed isn't known.
The [renderer handover](ANDROID_RENDERER_HANDOVER.md) has the emulator results and the checks
still needed on phones.

**Compute blur and piles** (Mugetsu 3.0.0; `android/src/lib.rs` turns both off). `--env
RUFFLE_NO_BLUR_SUMS`, without a value, turns the first on (with OpenGL ES, `--env
RUFFLE_BLUR_SUMS=1` as well: ruffle-aqw leaves it off there on every platform), and the debug log's
`Drawing:` line says whether the GPU got it. `--env RUFFLE_NO_PILES` lets the renderer time both
ways and choose; `--env RUFFLE_PILES=1` with it always draws in piles. Measured on 2026-12-26 on a
Galaxy S24 FE (Xclipse 940), the only phone tried: this says nothing about Mali or Adreno.

* **OpenGL ES** (ANGLE on Samsung's Vulkan, driver 24.1.307): the compute blur stops the tab with a
  SIGSEGV in `libGLESv2_samsung.so`, under `glDispatchCompute`, 4 times out of 4, 3 of them at the
  login screen about 3 s after the start. Whether the driver alone is at fault isn't known. The
  renderer never chooses piles with OpenGL on an integrated GPU, and they weren't forced on.

  With both off, as Turu ships, a minute in battleon-3 (10 players, the game's news window open)
  ran without a crash or a GL error: 30 game FPS, 19-26 pictures a second, ~26 ms of CPU to render
  one.
* **Vulkan** (driver 24.0.534), battleon with 9-10 players, each switched every 15 s within one
  login and each turn compared with its neighbours (mean, 95% interval):

  | | Compute blur on | Piles on |
  |---|---|---|
  | Render passes | -38% (-44 to -33) | -19% (-22 to -16) |
  | GPU time per picture | +1% (-3 to +5) | +8% (+4 to +13) |
  | CPU render time per picture | 0% (-7 to +8) | -1% (-6 to +6) |
  | Pictures per second | +1% (-8 to +9) | 0% (-6 to +6) |

  The compute blur was compared in a heavier room (~200 passes a picture), where the renderer had
  chosen piles; piles in a lighter one (~57), with the compute blur off. The piles column starts
  53 s after joining. Counted from 23 s after, with one turn at twice the usual passes, the GPU time
  is +11% (+6 to +15) and the passes 0% (-20 to +26). No crash, and no misdrawing in the
  screenshots compared (two for each). Memory wasn't compared.

  In the heavier room the renderer's own trials (`pile_choice`, its `blends in piles:` lines) chose
  piles, at 7% less GPU time (median of 10). A trial gives the other way only a few pictures to
  settle, and piles were already in use in 7 of the 10, so that isn't a fair comparison; one was
  only made in the lighter room.

## GPU memory

A phone's GPU shares its RAM, and running out of GPU memory aborted Turu: a Redmi 10 (Mali-G52,
4 GB) crashed logging in, and an Infinix HOT 11S (6 GB) 1 to 6 minutes into a session (Sentry
TURU-ANDROID-3, 0.2.0-beta.2), both with wgpu panicking on a 64-byte buffer that came back invalid
(`Globals::new`, from `Player::render`). The GPU had refused the buffer and ruffle-aqw's
out-of-memory handler tolerated that, but wgpu's `create_buffer_init` then `expect`s the invalid
buffer's mapping, a panic the handler can't catch. ruffle-aqw now creates such buffers with its
own `utils::create_buffer_init`, which leaves a buffer that failed unfilled (it draws nothing),
and `TexturePool::get_globals` frees idle textures and retries once when the GPU is out of memory
for one. ruffle-aqw's GPU warnings (`ruffle_aqw_perf`, at most 100) also go to Sentry as
breadcrumbs, so a later crash report shows the out-of-memory errors before it. Mugetsu's desktop
memory watch reads the GPU's own budget, which Android doesn't give, so `android/src/memory.rs`
works from the phone's memory:

* Idle pooled textures are capped at Mugetsu's low-memory budget, 64 MB, for the whole run
  (`set_memory_pressure(true)`; the "idle texture budget" log line still prints the normal one).
* Every minute, the geometry of shapes not drawn for 5 minutes is freed (AQW keeps every SWF it
  loaded; on a desktop this grew ~500 MB an hour). Unlike the desktop's sweep, the 5 minutes
  don't shorten as the store fills. Each reading in `memory-<pid>.log` gives the shapes'
  geometry ("shape geometry N MB (M meshes)"), and each sweep and trim logs it before and after,
  to tell from a phone's run whether shapes are a large part of its memory.
  A tab hidden for 5 minutes, or in Headless Mode, frees the shapes it showed last too (2 minutes
  and 30 s for the trims below) and lets go of their buffers, which else waits for a picture. Until
  2026-12-31 it kept them for as long as it was hidden: shapes are stamped by a clock that only moves
  when a picture is drawn. The pictures kept of its cached objects go with them (a hidden
  tab in a crowded room on a Galaxy S24 FE held 97 MB of them, with OpenGL ES); the log says how many,
  and how many are left on objects off the stage, which aren't looked for. Shown again, its first picture makes both
  anew and waits up to 0.1 s for its shapes, as on entering a room (3-17 ms in all for test scenes on
  a Mac). Neither what this gives back nor what it costs is measured on a phone yet.
* Spare textures and the shapes not drawn for 2 minutes are freed when the window goes away,
  when Android calls `onTrimMemory` at `RUNNING_LOW` or above (the service passes it on), and
  every 30 s while `/proc/meminfo`'s `MemAvailable` is under 15% of the phone's memory.
* The same trim runs, at most every 2 minutes, while Turu itself is over its budget
  (`process_memory::over_budget`): RSS above the larger of 1 GB and 20% of the phone's memory, or
  more than 30 000 mappings (half the kernel's usual limit, which apps can't read). Going over and
  back are warnings, so they reach Sentry as breadcrumbs. On the emulator (with a test budget of
  300 MB) it trimmed as meant but RSS hardly moved: most of a farming client's ~470 MB is the
  game's own, which a trim can't free.
* Every 10 s the engine polls the GPU without waiting, so finished GPU work's command buffers are
  let go though the game may submit nothing new for minutes in the background (wgpu only looks
  after a submit or a poll), and ruffle-aqw's Vulkan encoders keep at most 16 spare command
  buffers: 3904 command buffers had been kept alive for good after a few minutes of farming on
  the emulator, ~500 with the fix.
* Unexplained, on the emulator only so far: 1-2 minutes after going to the background the heap
  jumps ~820 MB (~1600 new 1 MB blocks, allocated by the emulator's Vulkan driver,
  `vulkan.ranchu.so`, when a command buffer begins), in every run, and stays. It isn't the game's
  drawing: in the background ruffle-aqw records ~50 render passes per 10 s (the skill bar's 50x50
  icons, redrawn with `BitmapData.draw`), with no burst at the jump. It isn't AQW's own quality
  steps (High, Medium, Low, a minute apart as the frame rate stays at 2), which come at about the
  same time: with them blocked the jump still came. A phone's per-minute memory log will say
  whether real drivers do the same.

None of that says what grows. A Pixel 8 (8 GB, 0.2.0-beta.2) aborted after 27 minutes in the
background on a failed allocation (`handle_alloc_error` in a mouse pick's tiny matrix cache, just
the allocation that hit the limit) at 1.9 GB of RSS and 2.5 GB of PSS, with 3 GB of the phone's
memory still free: a limit of the process (the allocator's regions, or the number of mappings)
rather than the phone's. So the engine logs the process's memory every minute
(`turu_frontend::process_memory`, `memory.rs`): RSS and its parts, PSS, the `malloc` heap
(`mallinfo`: bytes handed out, above anonymous RSS while pages are untouched), swap, address
space, mappings and threads, its share of a CPU core since the reading before (from
`/proc/self/stat`) with the 4 busiest threads' shares by name (`/proc/self/task/*/stat`, e.g.
`CPU 94% of a core (Turu Engine 60%, Script Thread 25%)`; threads that call into Java attach
under their own name, `crate::attach`, as Android otherwise renames them "Thread-N", and rayon's
workers are "Turu Rayon N", not their maker's name), and every 5 minutes the largest
mappings by name (e.g. `[anon:scudo:primary_reserve]`, the GPU driver's device). It goes to logcat, to
`crash/memory-<pid>.log` (the last 150 readings) for that process's exit report, and every 5
minutes to Sentry as a breadcrumb. On the emulator at the login screen: RSS ~230-300 MB, ~3500
maps; 152% of a core in the first minute (the game loading), 3% in the background.

The CPU share is for kills like Sentry's TURU-ANDROID-4: an OPPO A9 2020 (ColorOS, Android 11,
beta.2) closed Turu with `EXCESSIVE_RESOURCE_USAGE` "o-kill:6" while it ran as a foreground
service with battery optimisation off. Android's own CPU check spares foreground services, so
that was ColorOS's background manager; on OPPO, realme and OnePlus phones the exit report's hint
now points to ColorOS's own switches (App battery management: background activity, auto launch).
TURU-ANDROID-D (the same phone, beta.7, 5 kills in 8 hours) killed it at ~20% of a core, 3.5
hours in: the log showed 11-17% in the background at 2 FPS (the emulator: ~3%) and stretches of
~94% for 10 minutes, but not whose; the thread shares are there to say. Since then the player
also has no pointer while no window shows the game (`set_touchable` in `src/lib.rs`): Ruffle
hit-tested the whole display list for it on every update, about 50 a second whatever the frame
rate, which was 75% of the player's time at 2 FPS (measured with `--headless`, which runs the
same loop; not yet measured on a phone).

Since process tabs, TURU-ANDROID-D's kills are of the shell (`process: main`, "cached in the
background", 20 MB): 160 of them on 0.4.0, on Android 11, 13 and 15 (realme, Xiaomi), at about 7%
of a core against a limit of 2%. The shell has no foreground service, so Android's own check of
cached processes applies to it. Its pages kept reading the tab on screen in the background: with a
script writing 5 log lines a second, the shell took 15% of a core off screen, 11% on its main
thread putting the lines and views into Compose's state (measured on the emulator with the shell
kept thawed, `adb shell am unfreeze --sticky <pid>`: Android 14 and later freeze a cached process,
Android 11 doesn't). Now every `ModelClient` pauses while the activity is stopped (closing SSE
connections off the main thread so `NetworkOnMainThreadException` cannot silently abort teardown,
and skipping off-screen log fetches), and reads its views and logs again when it starts: the same
check then gave the shell no CPU at all over 20 s, and the Script Loader's log came back whole.
The shell also hides `SlotShell`'s indeterminate `ProgressBar` overlay while stopped, coalesces
background `ShellAction.tabs` updates in `ShellScreens` until `onStart()` (avoiding off-screen
Compose recompositions, `Avatar` spinners, and Keystore/disk `AccountsPanel` reloads), cancels
pending `UsageMonitor` callbacks, pauses `DailyTrackerPage`'s auto-refresh via
`repeatOnLifecycle(STARTED)`, and unregisters `TuruActivity`'s `DisplayListener` in `onStop()`.

A kill of the shell alone (not a crash, with a tab's process that started before it still running)
is reported as such (`CrashReports.windowEndedAlone`): "Android closed Turu's window ...", a hint
that the tabs kept running instead of the battery savers', no notice (the report is marked seen),
and in Sentry an issue of its own (fingerprint `window-alone`, tag `window_alone`), to watch shrink
after the release with the pause above. To try it: background Turu, then `adb shell run-as
com.muktiarafi.turu kill -9 <the shell's pid>` and open it again.

On 0.4.0-beta.4 the pause worked (the shell's CPU kills went from 139 on beta.3 to 7, four of them
ColorOS's), but none of its ~95 shell exits was found alone: all "cached in the background", 4 to
90 MB, with no tab's process killed beside them for most. Either no tab ran or the check missed
them, and the report couldn't say which. Now every shell exit's report says how long after the exit
it was read and gives two independent signs: "Tab processes now:" (each running `:cN`, and whether
it started before the exit or its start couldn't be read — read from `crash/slot-<pid>.started`
written by `SlotService.onCreate`, falling back to `tabs-<pid>.log` / `memory-<pid>.log` headers
and `/proc/<pid>/stat`; Sentry's tag `tab_processes`: "none", "2 before", "1 unreadable"), and
"Tab logs across the exit:" (the tabs' `memory-<pid>.log` or `tabs-<pid>.log` that
started before it and have an update over a minute after it, so a tab that played on and ended
before the report was read still shows; `tabs-<pid>.log` only updates on tab state changes, so a
steady-state No Flash tab that also dies before the next open isn't shown there; tag
`tab_logs`). Either makes the exit the window's alone.
And an exit of a process with nothing running in it is reported as idle
(`CrashReports.idle`): cached in the background (a process playing has its foreground service, the
window on screen is foreground), no tab open in it, neither sign of a tab that may have outlived
it, and closed for memory, by a cleaner or as an empty process ("empty #9", SwipeUpClean), not for
CPU. Its report says "Android cleared Turu from the background while nothing ran in it", shows no
notice, and goes to Sentry at level info as an issue of its own (fingerprint `idle`, tag `idle`),
out of TURU-ANDROID-A and -F. A tab's process's report names its slot (`exit-<time>-signaled-c3`):
tabs ended in the same second (one sweep, Quit Turu) wrote one file before, and the last overwrote
the others'.

Frame interpolation (Options > Application > Frame Interpolation, off by default; saved as
`mugetsu-interpolation.txt` in the data folder) is paced as on a desktop (`turu_frontend::pacing`):
the engine loop (`engine::run_loop_paced`) calls `Screen::step` after each tick and at the times it
asks for, and the screen is presented on every refresh of the display (FIFO present waits for
vsync), with a new in-between picture on every n-th refresh, as many as the engine thread can
afford. The activity sends the display's refresh rate (`nativeRefreshRate`, again when the display
changes mode). Without interpolation the screen is drawn once after each tick, as before.

Multisampling is already off: Flash-style edge smoothing (`set_flash_aa`, on for Android) draws
with one sample at every stage quality. To test a trim: `adb shell am send-trim-memory
com.muktiarafi.turu RUNNING_LOW` (with the app in the background); the log says "freed spare
textures".

The control API (`--api`) works as on a desktop. Keep it on `127.0.0.1` and reach it through
`adb forward`, which connects to the phone's own localhost. `--api=0.0.0.0:9091` would serve it
in plain HTTP to everyone on the Wi-Fi, who could read the token off the network. To steer the
phone from another machine without adb, report to that machine's web monitor instead
(`--report-to`, `docs/HEADLESS.md`): the phone connects out, so it opens no port. From the
computer:

```bash
adb forward tcp:9091 tcp:9091
```

Its token file (`api-token` in the data folder) is made readable by the app only, which `adb`
can't read on shared storage. Put your own token there before starting the app (32 characters or
more), and it's used as is:

```bash
openssl rand -hex 24 > api-token && adb shell rm -f /sdcard/Android/data/com.muktiarafi.turu/files/api-token && adb push api-token /sdcard/Android/data/com.muktiarafi.turu/files/
```

```bash
curl -H "Authorization: Bearer $(cat api-token)" http://127.0.0.1:9091/status
```

Windowless (phase 1) the app used ~164 MB (PSS) and ~4% of a CPU at AQW's title screen, and
~410 MB and 4-16% while farming. On screen at the login screen (emulator, `-gpu host`): Vulkan
~199 MB and 16-23%. The emulator translates both APIs to the Mac's GPU, so a phone will differ.

## A lost GPU device

The GPU can drop the device: wgpu marks it lost when the driver runs out of memory or resets.
That aborted Turu: the next `Device::poll` (the engine's every 10 s, or ruffle-aqw's) panicked,
as wgpu treats any poll error but a timeout as fatal (Sentry TURU-ANDROID-7 on beta.6, a Redmi 10
2022 with 4 GB, "Error in Device::poll: ... Parent device is lost"). A device can't come back, and
the game's shapes and bitmaps live on it, so the slot starts again (since 2026-11-18, as a desktop
tab's client does), and goes on without a picture when that's done too often:

* ruffle-aqw's wgpu-core patch makes a lost device's poll return as if its queue were empty, and
  its error handler tolerates every GPU error once the device-lost callback fired
  (`ruffle_render_wgpu::device_lost`). Frames aren't drawn, and reading an image back
  (`BitmapData.draw`) gives transparent black instead of waiting for a submission that failed.
* `memory.rs` says so once: in logcat, the debug log and to Sentry as a warning of its own (`gpu:
  lost`, one issue whatever the driver's message, which it carries).
* Then the slot's process ends (status 86, which `CrashReports.kt` doesn't report as a crash),
  Android starts the slot's service again (`START_STICKY`), logged in from its record, with the
  script it ran (`restart.rs`), and the shell binds it again: the tab is back with a new GPU
  device. At most 3 times in 10 minutes (`crash/gpu-lost-c<N>.log` keeps the times): a GPU that
  keeps failing would log the account in again and again.
* After that the slot goes on without a picture, as every slot did before: the screen stops
  drawing (the activity shows its last picture or black), the game, its scripts and the
  notification's Stop and Pause go on, and the notification says "Graphics stopped: restart Turu
  to see the game".

Checked on the emulator with `--test-gpu-loss`: in game, the device destroyed, Turu kept running
(its memory readings went on) and the notification said so. On a phone: a Redmi 10 2022 lost its
device 5.5 minutes in on beta.8, in the foreground (Sentry TURU-ANDROID-B, "Unknown: Device is
lost"), and Turu went on with a frozen screen, as meant; it was that phone's third loss. Getting
the picture back without a restart was proposed in `docs/archive/GPU_RECOVERY_PROPOSAL.md` (superseded by process tabs).

## The script after a restart

Android starts a killed slot's service again by itself, and Turu ends a slot's process to start it
again (a lost GPU device, Start again). What runs then (`turu_frontend::restart`; `restart.rs`
watches the runs, on each start and end and every 2 s for changed options or another login, and
replaces `android-restart-c<N>.txt` in one step, with a running playlist beside it in
`android-restart-c<N>-playlist.json`):

| When the process ended | The tab comes back |
|---|---|
| A script was running, or an auto-relogin was about to start it again | logged in, with that script running on the options it had, whatever script or playlist the tab was opened with |
| The script or playlist had ended (stopped, finished or failed) | logged in, with the tab's own script or playlist loaded, waiting for Start |
| A Scheduler playlist was running | logged in, with that playlist running from the top |
| Nothing had run yet | as the tab was opened |
| Held after kills for memory | at the login screen, with what would have run loaded |
| Killed a 4th time in an hour at the login screen, with nothing running | not by itself: when Turu is opened ("Tabs killed while idle") |

The run goes back to the account it was on, with the password that account last logged in with and
its server, also when the tab was opened with an older password or another server. When that isn't
the tab's own account and its password isn't saved, nothing logs in: never the tab's account
instead. A script starts without the Script Options window or message boxes, as nobody may be there
to answer. One the engine writes for one run (an agent's `/enhance`) isn't run again, and changes
nothing in the file.

Closing the tab and Quit Turu forget the files. The slot's process may still be running then, and a
new tab can open in the slot at once, so a process first writes that the files are its own
(`android-restart-c<N>.owner`). Forgetting them ends that, under a lock (`jobs/`), and a process
whose files they aren't writes nothing.

## Tabs closed for memory

When Android ends a tab's slot process for memory, the slot comes straight back (`START_STICKY`:
1 s, 4 s, 16 s on the emulator), logs in from its record and runs its script again
(`restart.rs`). While memory is still short, that can push out another slot, which comes back in
turn: the restart storm docs/TAB_PROCESSES_PROPOSAL.md warned of. So (`memory_kills.rs`, rules in
`turu_frontend::memory_kills`):

* As a slot starts, `SlotService` reads how its process (`:c<N>`) last ended from Android's
  exit records (`CrashReports.lastExit`, Android 11 and later). A kill for memory is
  `REASON_LOW_MEMORY`, or a plain `SIGKILL` (`REASON_SIGNALED`, status 9: phones whose killer
  doesn't say why) while the phone is still low on memory (MemAvailable under 15%), so a battery
  saver's kill isn't taken for one.
* Each kill's time goes into `crash/memory-kills-c<N>.log` (the exit record's time, so the same
  kill seen twice counts once). Up to 3 in 30 minutes, the slot starts as before, first waiting
  up to 20 s while the phone is still low on memory (less than the 30 s the shell gives a starting
  slot to let go of the screen).
* The 4th kill in 30 minutes holds it, and the file keeps that (`held 4`), however long ago the
  kills were, until it's started again by hand, its tab closes (the shell clears the file then), or
  it gets in game or runs a script anyway (logged in by hand on the game's screen). A
  held slot comes back at the game's login screen with no password given and the script or
  playlist that would have run loaded, not run (`restart.rs`'s file is kept, so Start again runs it). Its notification starts with "Android
  closed this tab 4 times for memory. Lower Tab Limit or close other apps, then start it again."
  and offers Start again instead of Start; the Tabs panel's row says "Closed for memory" in red,
  with its dot red, the reason under it and Start again (no Log in), and while another tab is on
  screen the Tabs item's count turns amber, as for a tab that waits for you.
* Start again (either) clears the file and ends the slot's process with status 87, which
  `CrashReports.kt` doesn't report; Android starts it again as after any end it didn't ask for,
  logged in and with its script.

Without exit records (Android 8 to 10) nothing is counted and slots come back as before.

Checked on the emulator (2026-11-22, `--test-memory-kills`, a blank tab killed with `kill -9`):
it came back after 2, 4 and 16 s with "1 (2, 3) of 3 times", and after the 4th kill (64 s later)
held, with the notification, the red row and Start again as above; Start again ended it with
status 87 (no exit report), it was back in 2 s as a plain start and its file was gone. The
notification's Start again did the same, a hold written into the file survived a reinstall, and
the row wraps at font scale 1.3. Not seen yet: a real `REASON_LOW_MEMORY` kill, on a phone; a held
tab with a saved login and a script (its flags are tested on the host: `held_args`); the hold
lifting once a held tab gets in game by hand. Each test kill still made an exit report and the
"Turu closed unexpectedly" prompt, as any `SIGKILL` does.

## Samsung's small cores

Seen on a Galaxy S24 FE (Android 16, One UI 8.5). 10-15 s after Turu left the screen (Home, another
app, the screen off; within a second the next times), the phone moves every tab's process to a CPU
group of its own, `/dev/cpuset/moderate`: cores 0-3 of ten. That's for apps with nothing but a
foreground service to show, and Turu's battery exemption doesn't spare it. What it costs a script in
the background wasn't measured.

The trouble was coming back: the tab on screen stayed there, and a crowded room drew 4-13 pictures a
second. Two things of the phone's together, read from this one's system code:

* It drops its mark on the app only when a process that counted as a foreground service's becomes
  something else by itself, such as the screen, before what is bound to it counts. Turu's window is
  the shell's process and the services are the slots', so none ever did.
* The shell's binding (`BIND_IMPORTANT`) should lift the shown slot to the window's group, but
  Samsung gave the small-core group a higher number than the window's, and a binding only ever
  raises it.

So once the app or another tab is on screen, the shell looks at the shown slot's group
(`SlotShell.checkCores`: until it's another, four times in 5 s at most). In `/moderate`, it lets go
of the important binding, so that the slot counts as a foreground service's again; the slot stops
that service and starts it again at once (`SlotService.renewForeground`, the notification is meant
to stay up); and the shell binds it again. The mark is gone then for the whole app. Hidden tabs
follow when the phone next looks at them, at the latest at a tab switch: seen after 10 s, and not
yet after 30. If Android refuses the service, the slot asks again for 10 s, and each time the app
comes back. Other phones have no such group, and nothing happens there.

To check it: `adb shell cat /proc/<pid>/cpuset` for a slot (`/top-app` on screen, `/foreground`
hidden), after 20 s at Home. The log says `kept on the small cores` (tag `turu-slots`). Checked on
2026-12-30 with four tabs at the login screen, after Home and after two minutes locked: the shown
tab off the small cores about half a second after coming back, same processes, services still in the
foreground, the engine's thread on cores 4-6. Not checked: the frame rate in a crowded room, and
that the notifications stay up (the test build wasn't allowed any).

## Tabs killed while idle

A phone's battery saver can kill a slot that Android then starts again, over and over: an Infinix
X6882 (XOS, Android 14) did it about every 10 minutes and 15 seconds for a night to a tab at the
login screen, with 2 GB free and battery optimisation off, and each kill sent a report
(TURU-ANDROID-C, 0.5.0-beta.2). What killed it isn't known. The hold for memory above leaves such
kills out, and wouldn't end the loop, as a held slot starts again too. So
(`turu_frontend::idle_kills`):

* A slot keeps what it's doing in `crash/doing-c<N>.log`: `to run` from a start with a login and a
  script or playlist to run, `logging in <ms>` from one with only a login, `busy` in game or while anything runs or relogs (`turu::keep_awake`), `nothing` at
  the login screen. A `logging in` that hasn't got in game after 5 minutes counts as nothing; a
  `to run` never does, as the game may be out of reach for hours.
* As its service is created (`nativeMayStart`), a kill of an idle slot goes into
  `crash/idle-kills-c<N>.log`: `SIGKILL`, `EXCESSIVE_RESOURCE_USAGE`, `OTHER` or `FREEZER`, but not
  one for memory. After the 4th in an hour the slot is down (a `down` line there): Android's own
  restart starts no engine and the service stops itself. Its notification goes, and Turu starts the
  tab when it's opened again, with its 3 restarts back. A shell in the background unbinds the
  slot, or its binding would make the process again. One that Android has frozen can't: the process
  then stays, without an engine (its PID in `no-engine-c<N>.log`), and its kills are neither
  reported nor counted.
* A slot that was busy, logging in or started to run something, or whose file can't be read, always
  comes back.

Without exit records (Android 8 to 10) nothing is counted.

Checked on the emulator (2026-12-30, a blank tab killed with `kill -9`, no network): it came back
after 3 kills and not after the 4th, Turu opened again started it with its count gone, and a tab
marked `busy` with 3 kills counted came back. **Not checked on a phone that does this**, nor with a
script running.

## Things that bit us (pitfalls)

Kept from the original Android handover (`docs/archive/ANDROID_HANDOVER.md`):

* **Background network:** Android 16 cuts a background app's network ~17 s after Home unless a
  foreground service runs.
* **Start order:** anything that calls `turu::bot()` before `start_engine` sets the data folder
  makes the bot with a relative `Turu/` path, which Android refuses. Start new threads after
  `start_engine`.
* **Vulkan allows one surface per window:** `Screen::attach` skips a window it already has a
  surface on (`ERROR_NATIVE_WINDOW_IN_USE_KHR` otherwise).
* **Touch routing (`GameTouches` + `TouchEvent`):** AQW's mobile joystick and skill buttons share
  one mouse, while dash/keys listen for non-primary `TouchEvent.TOUCH_BEGIN` when
  `Multitouch.supportsTouchEvents`. `turu_frontend::touch::GameTouches` routes each finger by
  pointer ID and `Screen::touch` sends non-primary touches to `Player::handle_touch` first.
  AQW shows Mobile Controls on Auto because `ruffle-aqw` reports `touchscreenType = "finger"`.
* **egui must receive `egui::Event::Touch`:** without touch events, `ScrollArea` drag-to-scroll
  never triggers. Always use `widgets::number` instead of bare `egui::DragValue` so drags scroll
  instead of scrubbing values.
* **Text fields & soft keyboard:** Ruffle edits text fields via `PlayerEvent::TextControl`, not
  `KeyDown`. Keep `SOFT_INPUT_ADJUST_NOTHING` / `always_hidden` in `TuruActivity` so the keyboard
  doesn't pop up on resume; on the emulator run
  `adb shell settings put secure show_ime_with_hard_keyboard 1` when testing Gboard.
* **Cutout & resize flicker:** `TuruActivity` sets short-edges cutout mode and
  `setDecorFitsSystemWindows(false)`, and `Screen::resize` only reconfigures the surface on an
  actual size change.
* **JNI bindings (`android/src/java.rs`):** every Kotlin method Rust calls stays non-`internal`,
  `native*` externals stay `@JvmStatic` in the companion object, and mismatches fail at startup
  in `java::check` (always launch once after changing either side). Never change `applicationId`.
* **Build quirks:** AGP 9's built-in Kotlin compiles only `kotlin` source folders (`verifier`
  lists upstream sources as both `java` and `kotlin`); `rquickjs` uses `bindgen` with NDK sysroot
  via `BINDGEN_EXTRA_CLANG_ARGS`; TLS uses `rustls-no-provider` + `ring` +
  `rustls-platform-verifier` initialized over JNI; `tracing` requires `log` + `log-always`.
