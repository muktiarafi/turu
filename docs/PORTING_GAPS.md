# VibeSkua features not in Turu

What VibeSkua has that Turu doesn't (as of 2026-11-06), from `docs/STATUS.md`, `docs/UI.md`,
`docs/VIBESKUA_SPEC.md` and VibeSkua's source. Mark each row's **Decision** column: `port`,
`skip` (won't port) or `later`. "C# uses" counts the files in `../Scripts` that call it.

## Client windows (greyed "Coming soon" in the nav bar)

| # | Feature | VibeSkua | Notes | Decision |
|---|---|---|---|---|
| 1 | Scheduler | Scripts > Scheduler | Queue of scripts run one after another; also the Script Repo's Queue button. **Ported** (`bot/src/scheduler.rs`, `egui_ui/src/gui/turu/scheduler.rs`), with the Queue button. | port (done) |
| 2 | Application Themes | Options > Application Themes | Accent editor, presets, user themes, backgrounds. Turu has one fixed Mugetsu palette; the greyed menu entry is gone. | skip |
| 3 | HotKeys | Options > HotKeys | Bindings for OpenBank, Toggle Headless/Streamer/HidePlayers/FX/Magnetise/InfiniteRange, Logout, StopScript, JumpToHome, ... and Army broadcasts. **Ported** (`egui_ui/src/gui/turu/hotkeys.rs`, `hotkeys_window.rs`): VibeSkua's whole catalog, rebindable, saved in `HotKeys.json`; works while Turu's window has focus (no global hook); hidden on Android. | port (done) |
| 4 | Loadouts Manager | Tools & Helpers | Save and equip gear sets. **Ported** (`egui_ui/src/gui/turu/loadouts.rs`, `bot/src/loadouts.rs`), laid out for phones too: VibeSkua's file format; Equip holds while a script runs (Stop script & equip) and enhancing is its own action. No `bot.loadouts` for scripts, army sets or control API routes yet (`ARMY_EQUIPMENT_PROPOSAL.md` phase 2). | port (done) |
| 5 | Fast Travel | Tools & Helpers | Saved map/cell/pad destinations, private room toggle. **Ported** (`egui_ui/src/gui/turu/fast_travel.rs`, `turu_bot::api::map::fast_travel`), laid out for phones too: tiles in 1-3 columns with a ⋮ menu, editing in the add form, saved at every change to `FastTravels.json`. | port (done) |
| 6 | Loader | Tools & Helpers | Load shops/quests by ID, quest cache (update, rebuild, range), copy IDs, fake complete. **Ported** (`egui_ui/src/gui/turu/loader.rs`, `bot/src/quest_cache.rs`): same `QuestData.json` format in Turu's data folder. Turu ships no cache (VibeSkua bundles a 19 MB one): the Loader downloads the community cache (`auqw/Scripts`) when it opens without one, and its Download button refreshes it. | port (done) |
| 7 | Grabber | Tools & Helpers | Dumps shops, quests, inventory, bank, monsters... into lists for script writing. **Ported** (`egui_ui/src/gui/turu/grabber.rs`, `bot/src/grabber.rs`) with every list's actions. GetMap Item IDs reads the map SWF's AS3 bytecode (`frontend/src/map_items.rs`) instead of running FFDec. | port (done) |
| 8 | Junk Items | Tools & Helpers | `JunkItems.json` sell list; tied to `Bot.SellJunk` (#41). **Ported** (`egui_ui/src/gui/turu/junk_items.rs`, `bot/src/junk.rs`): same `JunkItems.json` format in Turu's data folder, every control of VibeSkua's window, with its AC / category / highlight filters, quantities, Equipped / ★ / Near cap chips and quantity goals (`inventoryGoals`). | port (done) |
| 9 | Console | Diagnostics | C# snippet runner. **Ported** as a TS snippet runner (`egui_ui/src/gui/turu/console.rs`, `script::run_snippet`): result, `bot.log` lines and errors shown, Stop works. | port (done) |
| 10 | Spammer | Diagnostics | Repeat packets to server or client on an interval, queue. **Ported** (`egui_ui/src/gui/turu/spammer.rs`, `bot/src/spammer.rs`): same queue file (one packet per line); the loop runs on its own thread and also stops when a send fails. | port (done) |
| 11 | Interceptor | Diagnostics | Local TCP MITM proxy (`CaptureProxy`) logging/editing/blocking packets both ways. **Ported** (`egui_ui/src/gui/turu/interceptor.rs`, `bot/src/capture.rs`, `frontend/src/capture.rs`) in process instead of a proxy: the app wraps Ruffle's navigator and filters the game socket's packets, so Connect needs no relog (picking a server still relogs there) and Disconnect leaves the game connected. The category filter button too (`bot/src/packet_filters.rs`, `egui_ui/src/gui/turu/packet_filters.rs`). | port (done) |
| 12 | View Plugins / plugin system | Plugins | Loads `ISkuaPlugin` DLLs. Turu builds Butler and Cosmetics in; no plugin loading, and the greyed View Plugins entry is gone. | skip (for now) |
| 13 | Daily & Weekly Tracker plugin | Plugins (`Skua.Plugin.DailyTracker`) | Shows which dailies/weeklies/ultras are done. **Ported** (`bot/src/daily_tracker.rs`, `frontend/src/models/daily_tracker.rs`, `egui_ui/src/gui/turu/daily_tracker.rs`, `DailyTrackerPage.kt`): explicit logged-out/member-locked/locked-chain/unknown states, Lord of Order auto-collapse, pin/hide/custom quests persisted in `daily-tracker.json`, selectable Ultra script family (`ultraslw` / `ultrasv3`), Search Scripts script override, auto-download via `ScriptRepo`, and one-click Queue remaining into Scheduler. | port (done) |
| 14 | BotWindow (the "+" tool host) | Nav bar "+" | Tabbed host of every tool window with a search sidebar. Turu's "+" opens the Script Loader. | |
| 14a | Notification Center | Diagnostics | Feed of drops, deaths, relogins, maps, quests, sales and script starts/stops/errors with filter chips. **Ported** (`egui_ui/src/gui/turu/notifications.rs`, `bot/src/notifications.rs`, `bot/tests/notifications.rs`): collected per bot from its start; `itemSold` now carries VibeSkua's sale data. | port (done) |

## Smaller UI pieces

| # | Feature | Where | Notes | Decision |
|---|---|---|---|---|
| 15 | Auto Hunt | Auto popup | Disabled in Turu; Auto Attack works. **Ported** (`bot/src/auto.rs`, shared with Auto Attack; the popup in `egui_ui/src/gui/turu/auto.rs`). | port (done) |
| 16 | Notify Drop | Runtime > Drops helper | Beeps when a listed item drops. **Ported** (`egui_ui/src/gui/turu/notify_drop.rs`), laid out for phones too: `|`-separated names, remove / Clear all, beep count and delay, Test; not saved, as VibeSkua. The beep is `Console.Beep()`'s 800 Hz for 200 ms on a sound stream of its own (cpal on the desktop, AAudio on Android), heard while the game is muted. | port (done) |
| 17 | Stats STORAGE section | Combat > Stats | Inventory/bank use and Get space. | skip (for now) |
| 18 | Logger filter | Diagnostics > Logger | Packet filters (select all, clear, invert). **Ported** (`bot/src/packet_filters.rs`, `egui_ui/src/gui/turu/packet_filters.rs`): the "Show n / m" flyout with VibeSkua's twelve rules (Movement's length fix included); an unticked filter's packets aren't logged. | port (done) |
| 19 | Jump arrow-key cell stepping | Jump popup | | skip (for now) |
| 20 | Script Repo extras | Search Scripts | Queue (needs #1), Update dates from Git, custom scripts folder. Queue **ported** with the Scheduler; the other two not built. | |
| 21 | Game options: Optimize Players, Upgrade/Staff Name Colour | Options > Game | Not in `BotOptions`. | |
| 22 | Application > Updates switches | Options > Application | Auto/check updates for scripts (Search Scripts does this on its own), skill sets, junk items. The junk-item switches are omitted from the UI (kept in `settings.json` only): VibeSkua stores them but nothing reads them (`GetScriptsService.UpdateJunkItemsFile` is never called), and silently overwriting a user's `JunkItems.json` is unsafe. **Ported**: the script switches fetch the index / update scripts at launch (`ScriptRepo::startup`; VibeSkua never reads them), the AdvanceSkill Sets ones merge `auqw/Scripts`' `AdvancedSkills.json` into the user's sets at launch, also headless (`turu_bot::skills::startup_skill_sets`). | port (done) |
| 23 | Webhook drop screenshot | Discord webhook | Turu's drop alert has no image. | skip |
| 24 | CoreBots `[Current]` class skill entry | Options > CoreBots | `EnsureSkillEntryExists` not ported. **Ported**: picking (or reading a saved) `[Current]` while the equipped class has no skill set offers `Base` and adds VibeSkua's default set (`1 \| 2 \| 3 \| 4`, Base, use if available, 100 ms) to `UserAdvancedSkills.json` at once, like `AdvancedSkillContainer.Add` (`turu_bot::skills::ensure_skill_set`). Only `[Current]` does this in VibeSkua; named classes and scripts are unchanged. | port (done) |
| 25 | Light theme | Everywhere | VibeSkua has light and dark dictionaries. | |
| 26 | Script Loader "Report Issues" footer | Script Loader | VibeSkua's Discord link. | |

## Multi-client (tabbed host and Manager app)

| # | Feature | VibeSkua | Notes | Decision |
|---|---|---|---|---|
| 27 | Grid View | Tabbed host | See every client at once. **Ported** (`frontend/src/grid.rs`, nav bar Grid with two tabs or more): every tab in a tile, the active one at full rate and the rest at 8 FPS; clicking a tile makes it the active tab. Unchecked with real accounts; tiles keep no hover state and the nav bar stays. | port (done) |
| 28 | Start/Stop Auto-Attack for All | Tabbed host Army menu |  **Ported** to Army Control (tabs directly, launched clients through new control API routes). | port (done) |
| 29 | Army Scheduler | Tabbed host Army menu | | |
| 30 | Army Queue | Manager tab | Squads, per-squad default scripts, per-role scripts, presets, Start/Pause/Resume/Stop. | **Ported**: Army > Army Queue (`army_queue.rs`, `bot/src/army/queue.rs`), squad drag-drop and account search too. |
| 31 | Account tag editing from scripts | `Bot.Accounts` (C# uses: 3) | Get/Add/Remove/Set/Clear tags, `GetAllAccounts`. Turu has `bot.army.accounts()` (usernames only). | |
| 32 | Per-account Edit Options / Save Setup, `--script-options-storage` | Manager Accounts tab, CLI | Share script options across accounts via a storage override. Turu has `--script-options-storage` (Army Queue passes it to the clients it launches). | |
| 33 | Updater (client self-update) | Manager tab (Velopack) | **Ported** without Velopack, which only updates installed apps (Turu ships portable archives from `release.yml`): `bot/src/updates.rs` reads the GitHub releases at launch and every 6 hours (Options > Application > Updates: Check for Client Updates, Include Pre-releases; VibeSkua's Manager `CheckClientUpdates`/`CheckClientPrereleases`), and the nav bar shows "Update <version>" (never a modal) opening the Update Turu window (`egui_ui/src/gui/turu/client_update.rs`). Desktops: Download & restart (greyed while a script runs) or Update when I quit; the package is checked against `SHA256SUMS.txt`, then `self_replace` swaps the exe (Windows, Linux) or `ditto` the `Turu.app` (macOS). Android opens the APK. Headless: logged, `update` in `/status` and the monitor, `POST /update`. | port (done) |
| 34 | Manager Themes / Options / About / change log | Manager tabs | | |
| 35 | `--use-theme`, `--gh-token` | CLI | Theme flag depends on #2; token is for GitHub API rate limits. | |

## Script API (`IScriptInterface`) members with no Turu counterpart

| # | Member | C# uses | Notes | Decision |
|---|---|---|---|---|
| 36 | `Bot.Auto` (StartAutoAttack/Hunt from a script) | 0 | | |
| 37 | `Bot.Stats` | 0 | Counters exist in the engine and Stats window, not in `turu.ts`. | |
| 38 | `Bot.InvHelper` (`Check`, `HasAll`, `HasAny` with moveToInventory) | 0 | | |
| 39 | `Bot.AuraMonitor` | 0 | | |
| 40 | `Bot.GameProxy` | 0 | Needs #11. **Ported** for Rust: `bot.capture` (`CaptureProxy`: start/stop, `add_interceptor` with an `Interceptor` that edits `MessageInfo.content` or clears `send`). Not exposed to scripts: interceptors run on the player's thread, a TS callback can't (no C# script uses it). | port (done, Rust only) |
| 41 | `Bot.SellJunk()` | 0 | Needs #8. **Ported** as `bot.sellJunk()` (`junk::sell_all`). | port (done) |
| 42 | `Bot.Schedule(delay, action)` | 0 | CoreTasks covers C#'s `Task.Run` patterns. | |
| 43 | `Bot.Version` / script version gate (`version: x.y.z.w`) | 2 | Search Scripts doesn't flag scripts made for a newer `turu.ts` either. | |
| 44 | `Bot.Manager.RestartScriptAsync` | — | CoreBots' restart after a logout in windowless mode. | |
| 45 | Handlers running during one engine wait | — | VibeSkua's 20 ms timer runs handlers all the time. **Ported** (`bot/src/api/handlers.rs`, `with_hook`; `EVENT_WAITS_PROPOSAL.md` phase 5): `bot.sleep` wakes when a handler falls due, and so does every engine sleep inside a bot call (`kill.monster`'s death wait, `wait.forMapLoad`, relogins), which runs the handler through a hook back into the script and sleeps on. On the script's thread, not beside it (STATUS.md, "Differences from VibeSkua"). Still held: while `bot.showMessageBox` or the Script Options window waits for the user. Checked against fake games only, not in game yet. | port (done, but message boxes) |

## Ported but partial (from STATUS.md, for completeness)

| # | Feature | Missing part | Decision |
|---|---|---|---|
| 46 | Butler (ButlerV5) | AntiLag while following, quest bypass table, quest cloning, level fake, debug log viewer, suspend message box, offline write on close. **Ported** (`bot/src/butler/`: `quest_bypass.rs`, `antilag.rs`, `debug_log.rs`) with Unlock All Quests, Send to player (with the target history), Copy master's walking and Follow master's quests (`quest_sync.rs`), except quest cloning. | port (done, but quest cloning) |
| 47 | Cosmetics | `world.CHARS[id]` fallbacks; Copy Page doesn't apply hair. | |
| 48 | Script Options | Never opens by itself for headless, HTTP API or relogin runs (it does for `--run-script` and Army Control's Start, as in VibeSkua). **Done** as `docs/SCRIPT_OPTIONS_PROPOSAL.md` recommends: those runs say which values they use (log, monitor event, `/script/start`'s `options`), and `/script/options`, `/scheduler/options` and the web monitor set them without a window. | port (done) |
| 49 | Ultras | All of `Ultrasv3` ported but `TestZone` (old `Ultras/` engine). Boss scripts are type-checked drafts, none run in game. | |
| 50 | Scripts skipped on purpose | `Templates`, unused `Prototypes`, the generator, some Tools (`scripts/docs/PORTING.md`). | |
| 51 | Release builds | Releases use no PGO speed profile (`tools/pgo/pgo.sh` records one locally); macOS app not notarized. | |
