# Native Android pieces in Turu's UI

Turu's windows on Android are egui, the same code as the desktop's (`egui_ui/src/gui/turu/`),
drawn over the game. Some of what they do works better as Android's own components: typing,
first-start questions, file dialogs, installing an update, alerts. This says which pieces were moved
to native Android, how each works, what stays in egui and why, and what was learned doing it. Read
`docs/ANDROID.md` first.

| Piece | Commit | Implementation |
|---|---|---|
| The game's text fields as a native field above the keyboard | `1c32e1adb` | `SurfaceField.kt` (was `DialogField.kt`), `game_field.rs` |
| Turu's own text boxes as a native field; a tap outside closes it | `8174af2e9` | `ui_field.rs` |
| "Send crash reports?" as a native dialog | `b37f9f790`; since process tabs, `models::prompts` | `PromptsHost.kt` over `models::prompts` |
| File dialogs through the system picker | `c013aa4c0` (Turu had them before) | `saf.rs` |
| An update's APK installed by Android's installer, not the browser | `67ec55652` | `PackageUpdate.kt` (shared), `platform.rs` |
| Drop and script-stopped alerts as notifications | "Alert drops and stopped scripts" (after `67ec55652`) | `Alerts.kt`, `Foreground.kt` (shared), `notify.rs` |

Shared pieces live in `turu_frontend` (`gui/turu/native_field.rs`, `documents.rs`, the `Host` hooks)
and in the Gradle module `android/shared` (package `com.muktiarafi.turu.shared`): `NativeField`,
`CrashQuestion`, `CrashReports`, `CrashUploads`, `Tombstone`, `PackageUpdate`, `Alerts`,
`Foreground`. Turu's app depends on it (`android/settings.gradle.kts`), keeps its JNI glue,
activity and service, places the text field via `SurfaceField`, and passes `CRASH_APP` (`CrashApp`)
from `TuruService.kt`. (The separate `:shared` module originally served the now-retired Turu Mas app
too; see `docs/archive/TURU_MAS.md`.)

## Already native before this

The foreground service and its notification, the notification and battery-optimisation prompts
(`TuruActivity.askOnce`, `Prompts.kt`), account passwords in the Android Keystore (`Storage.kt`,
`Passwords.kt`), crash records and Sentry (`CrashReports.kt`, `Tombstone.kt`,
`CrashUploads.kt`), the share sheet and links (`Intent`s), and Turu's file pickers.

## Text fields

egui alone gets only keys from the soft keyboard (GameActivity's text input asked for keys only,
`ui::soft_keyboard`): no suggestions, autocorrect, composing, selection handles,
text toolbar or autofill. And the keyboard covers the field being typed in. So while a field has
the focus, a real Android `EditText` sits just above the keyboard holding what the field holds
(as AQW's own Android launcher does), and edits go back to the field.

Kotlin's `NativeField` (`:shared`) is that strip: one for the game's
focused field, one for Turu's text boxes, each with a `FieldTarget` (where edits, Send and Back go) and a `FieldStyle`
(password, `max` characters, hint, several lines, number). Positions are UTF-16 units on the
Kotlin side, characters in egui.

* **Turu's text boxes** (`native_field.rs`). Each box calls `native_field::follow(ui, &mut
  response, text, hint, kind)` right after it's added. While it has the focus, it records what it
  holds for the frame and takes the native field's edit, if one came, a frame later
  (`response.mark_changed()`, so the caller's `changed()` sees it). After each frame the app reads
  the focused box (`take_focused`) and keeps the strip in step (`NativeField::sync`: `Show`,
  `Update`, `Hide`). Send is Enter in egui, sent only once the last edit is in the box
  (`input_events`), or Enter would act on the old text. Back takes the focus off the box.
  **A new text box must call `follow` too**, or it falls back to the keys-only keyboard and
  `pan.rs` (which moves its window above the keyboard). `widgets::text_box` and
  `widgets::touch_number` already do.
* **The game's fields** (`game_field.rs`): the field's text and selection come from the player;
  each edit is typed into the game as the change it is, so the game sees ordinary typing.
* While one of Turu's boxes has the strip, the game's steps aside (and comes back after, if the
  game's field still has the focus).
* **A tap outside the strip and the keyboard closes both**, as Back does, and still reaches what it
  landed on. `TuruActivity.dispatchTouchEvent` sees every touch on its window first and
  closes a strip a finger lands outside of (`SurfaceField.touchedOutside`); a tap on the keyboard
  isn't one, its window is above. With process tabs it hands every other touch to the tab on
  screen (`SlotShell.touch`), but a gesture that starts on the strip (`SurfaceField.touchedInside`)
  goes to the views, so a tap moves the cursor and a long press selects (cut, copy, paste): sent to
  the tab, it took the focus off the field and closed the strip.

How the strip is placed:

* **Turu** puts the strip in its own view hierarchy (`SurfaceField`), along the bottom over
  GameActivity's `SurfaceView`, where the game and Turu's windows are drawn: a view over a
  `SurfaceView` draws on top of it, so nothing has to keep clear of the strip. Its bottom padding is
  the keyboard's height from the window's insets (the window stays put: `adjustNothing`). Once it
  goes, GameActivity's surface takes the focus back (`TuruActivity.focusSurface`), its text input
  what the keyboard types into for egui's own boxes. Under NativeActivity, whose
  views don't show, it was a `Dialog` of its own (`DialogField`) placed above the keyboard from
  where its window was (`fitAboveKeyboard`).

## "Send crash reports?"

A one-time question at first start. The Rust side decides when to ask and what it says, and keeps
the answer (`models::prompts`: `crash_uploads_waiting`, `crash_upload_question`,
`answer_crash_upload_question`, any thread). Privacy policy opens the link and leaves the question
up; closing it without an answer asks again at the next start.

* **Turu**: since process tabs the engine runs in each slot's process, which has no activity, so
  `Host::ask_crash_uploads` couldn't show `CrashQuestion.kt` there and egui drew its dialog in
  the slot's picture (seen 2026-11-21). It is now one of the engine's prompts (`uploads`, after
  the crash notice), shown by the shell's `PromptsHost` as the same Material dialog as the others,
  with the link as a text button. Each slot keeps its own copy of the settings, so a slot reads
  `sendCrashReports` from `settings.json` (every 3 s while it would ask) and takes up an answer
  another tab gave, uploads included, instead of asking again.
* **The desktop**: egui asks.

## File dialogs

The bot windows' `Host::pick_file` and `save_file` answer with a path, as on a desktop, so
their callers work unchanged. `turu_frontend::documents` manages the SAF flow: one dialog at
a time (`begin`), what the picker is asked for (`open_request`: MIME types and, for a script, the
scripts folder's `Imported/`; `save_request`: MIME type and suggested name), and the answers
(`picked`; `created`, which copies the window's file into the document once it stops changing).

`TuruActivity.openDocument` / `createDocument` start the picker; `Storage.kt` copies and writes
documents.

## Updates

The update window's Android button was Download APK, which opened the APK's URL in the browser:
the browser downloaded it, and the user found it and opened it. Now it's **Download & install**
(`client_update.rs`, `turu::install_update`), as on a desktop: the engine downloads the APK with
`turu_bot::updates::download`, the desktops' code, which checks it against the release's
`SHA256SUMS.txt`, and `Host::install_package` hands it to `PackageUpdate.kt` (shared). That
writes it into a `PackageInstaller` session and commits it; Android asks, the first time, to
allow installs from this app ("install unknown apps", which needs `REQUEST_INSTALL_PACKAGES` in
the manifest), installs it and stops the app. The user opens the new version. On Android 12+
the app updating itself installs without Android's "Do you want to update this app?": the session
asks for that (`setRequireUserAction(USER_ACTION_NOT_REQUIRED)`), and the manifest declares
`UPDATE_PACKAGES_WITHOUT_USER_ACTION`, which it needs (without it Android still asked). Before 12,
or whenever Android still wants one, the session reports `STATUS_PENDING_USER_ACTION` and the
confirmation shows as below. The session's outcome comes back through `nativePackageInstalled` to
`turu::package_install_finished`: cancelled brings the button back, a failure shows Android's
message.

* **Not `DownloadManager`**, which the survey named: it would save the APK without the sums
  check, and its progress wouldn't show in the window as the desktops' does. The engine's download
  holds the APK in memory while it checks it (~75 MB), as on a desktop.
* **Android's confirmation is an activity**, which an app can start only while it's on screen.
  `PackageUpdate` follows the app's resumed activity (starting from the one Download & install was
  tapped in) and, when the download ends with the app in the background, shows the confirmation
  when one of its activities comes back.
* Installing stops every tab, so the button waits for running scripts, as Download & restart does.
* **Testing**: Android can't be started with `TURU_RELEASES_URL`, so `--releases-url <url>` in
  `turu-args.txt` stands in for it. A feed is a JSON list as GitHub's API gives it (`tag_name`,
  `assets` with `name` and `browser_download_url`), naming `turu-<version>-android-arm64.apk` and
  `SHA256SUMS.txt` (`shasum -a 256`); serve it from the
  host with `python3 -m http.server`, at `http://10.0.2.2:<port>/` from the emulator (the engine's
  HTTP doesn't follow Android's network security config). A debug build offered as a newer version
  installs over the same debug build. On the Android 16 arm64 emulator (2026-11-14), Turu
  downloaded, checked and committed the APK, showed Android's dialog and went back to the button
  when it was cancelled. On 2026-11-15, with installs from the app already allowed (`adb shell
  appops set com.muktiarafi.turu REQUEST_INSTALL_PACKAGES allow`) and a 0.3.0 debug build offered
  0.3.1 (`-PturuVersion=0.3.1`), Turu installed
  the update with no dialog and stopped; the new version was installed. Not tried: the first
  update, where Android asks to allow installs from the app, and whether its confirmation then
  shows too.

## GameActivity

Turu's `TuruActivity` was a `NativeActivity`, which draws its window itself: its views don't show,
it has no text input of its own, and a picker's result arrives through the deprecated
`startActivityForResult`. Now it's AndroidX's `GameActivity` (`androidx.games:games-activity`
4.4.0, the version android-activity 0.6 is written against; android-activity's `game-activity`
feature, its own native glue, no prefab), which draws the Rust side in a `SurfaceView` of an
ordinary view hierarchy. `GameActivity` is an `AppCompatActivity`: the app adds AppCompat and
Core itself (its POM names neither) and the activity has an AppCompat theme (`Theme.Turu`, no
action bar, full screen, black).

Nothing else had to change: `activity_as_ptr` is still the Java activity, so the JNI glue is the
same; touches, keys and the window's events come through android-activity as before. On the
Android 16 arm64 emulator (2026-11-14): the game drew and the tabs logged in; touches on the rail
and the windows; the game's field and Turu's text boxes through the strip, Back closing it; a
hardware Enter reaching the game (its chat took the focus); Home and back drawing again; Back with
nothing open sending Turu to the background; Load Script's picker opening and its cancel coming
back. Choosing a file in the picker wasn't tried.

The strip followed as a view (`SurfaceField`, "How the strip is placed" above): on the same
emulator the game's field and Search Scripts' box typed through it, it sat right above the keyboard,
Back and a tap outside closed it (the tap reaching the game or the window), and the keys-only
text view had the focus after. Not tried: Android before 11, where the keyboard's height comes from the deprecated
`systemWindowInsetBottom` (`NativeField.keyboardHeight`).

Then the rest of what NativeActivity had needed:

* **The keyboard for egui's own text boxes** (those that don't go through the strip) is
  GameActivity's text input (`GameTextInput`), not `KeyInput.kt`, an invisible view of Turu's
  that held the focus for it. `ui::soft_keyboard` asks for keys only (`TYPE_NULL`: no
  suggestions, no composing), empties the input and shows or hides the keyboard, all through
  android-activity (GameActivity passes these calls to the UI thread itself; NativeActivity's
  didn't, which Android 15 refused). The keys come as key events, as before. GameTextInput also
  listens to the surface's keys and took each one into its text, which came back as a `TextEvent`
  after the key had typed: the letters came out twice or three times, so `TuruActivity` takes its
  key listener off the surface. A `TextEvent` now only brings what a keyboard commits without keys
  (voice, an emoji), typed key by key (`input::typed`), and the input is emptied again.
* **The pickers** start through the Activity Result API (`registerForActivityResult`, one
  launcher each for open and save, with Turu's own intents), not `startActivityForResult` and
  `onActivityResult`.

Tested on the same emulator: every text box sent down the keys-only path for the test (`follow`
doing nothing), Search Scripts' box took "token" typed on the keyboard's keys exactly and one
delete; Back hid the keyboard. Logs > Save went through the save picker and the log was in the
document. With `follow` as it is, the strips worked as before. Not tried: text committed without
keys (voice, emoji) and choosing a file to open.

## Alerts

Notify Drop's beep (`Host::beep`) and a stopped script's place in the windows say it only
to someone looking at the phone. Now both are notifications too, heard with the screen off, through
`Host::alert` and `Alerts.kt` (shared), each kind in a channel of its own ("Drops", "Script
stopped", high importance) that the user can silence or turn off in Android's settings, instead of
a switch in Options.

* **Drops** (`notify_drop.rs`): a watched item that drops, "<item> dropped", "<tab>: <item>". The
  handler hears a drop twice (it drops, then reaches the inventory, as VibeSkua's
  `ItemDroppedMessage`), so the same item alerts once within 10 s.
* **Script stopped** (`turu::watch_alerts`, on every tab): "Script finished", "Script failed" (with
  the error's first line) or "Script stopped", "<tab>: <script>", 2 s after the stop, unless the
  auto-relogin stopped it, it runs again, or a playlist goes on to its next script.
* **Only while the app isn't on screen** (`Foreground.kt`, which follows the app's resumed activity
  and is also what `PackageUpdate` shows Android's confirmation from): there the beep and the
  windows say it, and a Stop pressed in Turu would alert the person who pressed it.
* Turu posts through `TuruService`'s class (`notify::alert`), which is there without the activity,
  after Android killed and restarted the process. It logs each alert sent (`Alert: ...`) and, in
  Kotlin, one held because the app is on screen.
* **Tested** on the Android 16 arm64 emulator (2026-11-14) with a script that sleeps 15 s, started
  through the control API (`--api` in `turu-args.txt`, `adb forward tcp:9091 tcp:9091`): in the
  background Turu posted "Script finished" and "Script stopped" for a Stop; on screen it didn't
  post. A drop wasn't tried (it needs a watched item to drop in the game); its alert
  goes through the same `Alerts.post`. `dumpsys notification --noredact` lists them, with the
  title a few lines below each `NotificationRecord`; Android adds a group summary of its own
  (`g:Aggregate_AlertingSection`) once there are two.

## Platform calls

The bot windows' links, share sheet and clipboard are one Kotlin method each, called from Rust over
JNI: `TuruActivity.openUrl`, `shareText`, `copyText` and `clipText` (`android/src/platform.rs`,
which spelled the `Intent`s and the `ClipboardManager` out as JNI call chains before). `copyText`
and `shareText` run on the UI thread, `clipText` answers on the engine thread (the game waits for
it; `ClipboardManager` reads from any thread), and what Rust hands them is cut to
`crash_reports::SHARE_BYTES` (400 KB), below Android's ~1 MB binder limit, past which Kotlin
throws. `clipText` is Ruffle's clipboard hook (`UiBackend::clipboard_content`), while a paste
happens in the native field above the keyboard, an `EditText` that pastes by itself, and reaches
the game's field or Turu's box as any other edit. Logs > Copy and Share exercise `copyText` and
`shareText`; `openUrl` and `clipText` (the game's Ctrl+V) are harder to reach on a phone: a link
only shows in some windows (an update's release page, Options' web control), and the native field
holds the keyboard while the game's field has the focus.

**Every Kotlin class Rust reaches is bound in one file**, `android/src/java.rs` (`TuruActivity`,
`TuruService`, `Storage`, and since process tabs and the native shell `SlotService`, `SlotShell`,
`AccountsPanel`), with jni 0.22's `bind_java_type!`: each method Rust calls, and each `external` it
implements, is written there once, with its Java types. Rust calls the generated methods
(`activity.share_text(env, ...)`, `SlotService::status(env, ...)`), never a method by name. The
`native*` functions keep their bodies and `Java_...` exports where they are; the binding names
each one (`fn = ...`), so a Rust function that doesn't match its declared signature doesn't
compile, and registers them with `RegisterNatives`.

`java::check` looks up every bound method and registers the natives when the app starts: from
`android_main` (the shell's process, through the activity's class loader) and from
`SlotService.nativeStartSlot` (each tab's slot process, through the service's context). A renamed
Kotlin method, a changed parameter, or a Rust binding with no Kotlin method behind it stops the app
at once, naming it ("Kotlin and Rust disagree on Storage: Method not found: deletePasswords
(Ljava/lang/String;)V"), instead of failing the first time that feature is used. Release builds
too: a build that was never started is the only way one ships. The service restarts a crashed
process, so the message repeats in logcat a few times before Android gives up.

What it can't catch: a new Kotlin `external` that nobody bound (it fails, as before, when called:
bind it in `java.rs`), and a Kotlin method Rust no longer calls (harmless). After the check,
calls from engine threads use the cached class and method IDs, so the class loader no longer
matters there. Tried on the Android 16 arm64 emulator (2026-11-15): a wrong method name and a
wrong native signature each stopped Turu at launch with that message; with them right, Turu's
activity and service-only starts logged "Kotlin bindings checked", and the game's text fields,
Turu's text boxes and the notification worked through the bindings. Not tried since: the clipboard,
links, the share sheet, the pickers, installing an update, alerts and passwords (the same generated
calls, checked at start).

## Kept in egui

Since 2026-11-20 the shell draws much of Turu's UI in Compose (`docs/NATIVE_UI_PROPOSAL.md`, L5a
and L5b, its "Handover" for the current list; `docs/UI.md`, "Android, as built"): the tabs and
Accounts, the rail, and the daily windows as pages of a side panel, each over a view model the
egui window shares. What follows stands for what isn't ported:

* **The windows not ported**: on Android only HotKeys since 2026-11-21 (every other
  window has its native page, with Full window for egui's); egui in the slot's picture, opened from
  More, as on the desktop.
* **Modals and confirmations** in those windows (26: Remove account, Clear stats, Delete loadout,
  ...): they lead back into Turu's windows. Since 2026-11-21 the engine's own dialogs (a script's
  message box, Butler's notice, the crash notice, the Tab Limit notice, the graphics tips) are
  native on Android (`models::prompts`); egui still draws them on the desktop.
* **Drop-downs and number boxes**: egui's, sized for a finger (`widgets::dropdown`,
  `widgets::touch_number`); a number box's typing goes through the native field.

## Still open

What's still egui on Turu's Android app, as of 2026-12-24 (what only a Full window has, plus
HotKeys; Headless Mode / No Flash now uses the native Compose `HeadlessCockpit.kt`, and crash
reports are native in Logs > Crashes): `docs/NATIVE_UI_PROPOSAL.md`, "Handover", "What's still
egui on Android".

Nothing from the survey these came from is left.

## Pitfalls

* **The strip floated a strip's height above the keyboard** (Turu): its padding was the keyboard's
  height read from the dialog's own insets while the keyboard slid up, stale once Android 15+
  moved the window above it. Placed from where the window is now (`fitAboveKeyboard`), until the
  strip became a view in the activity's own window.
* **An empty title row** above the strip, while it was a dialog: the activity's theme gives
  dialogs one (`FEATURE_NO_TITLE`).
* **Android's install confirmation never showed** until the app was left and opened again:
  `PackageUpdate` learnt which activity was on screen only from resume callbacks, registered
  after the activity had resumed. It starts from the caller's activity now.
* **`system_server` logs `ServiceNotFoundException: persistent_data_block`** when an install
  session is committed on the emulator: the emulator lacks that service; harmless.
* **Back closed only the keyboard; the strip stayed** (on a phone with gesture
  navigation): a back swipe reaches the keyboard, which hides itself and never passes Back on to
  the field (`onKeyPreIme`), and the keyboard's own hide arrow does the same; the emulator's Back
  key had worked. The strip now closes whenever the keyboard goes down while it's up
  (`NativeField.keyboardMoved`, from the insets listener).
* **Every letter typed two or three times** on the keys-only keyboard under GameActivity: its
  text input took the surface's keys in too. Its key listener is taken off (`TuruActivity`).
* **Clearing the game's field with adb's Ctrl+A then Delete, at once,** left it one character
  short: the game took the delete before the selection. A human's pace (or 0.5 s between them)
  clears it.
* **Testing on the emulator**: `uiautomator dump` gives the strip's bounds, `dumpsys
  input_method | grep mInputShown` whether the keyboard is up.
  Start the app with `am start -n com.muktiarafi.turu/.TuruActivity`:
  `adb shell monkey -p com.muktiarafi.turu -c android.intent.category.LAUNCHER 1` exits with
  code -5.
