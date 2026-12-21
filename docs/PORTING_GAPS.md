# VibeSkua features not in Turu

What VibeSkua still has that Turu doesn't (updated 2026-12-21, originally surveyed 2026-11-06 from
`docs/STATUS.md`, `docs/UI.md`, `docs/VIBESKUA_SPEC.md` and VibeSkua's source). Mark each row's
**Decision** column: `port`, `skip` (won't port) or `later`. "C# uses" counts the files in
`../Scripts` that call it.

## Client windows

| # | Feature | VibeSkua | Notes | Decision |
|---|---|---|---|---|
| 2 | Application Themes | Options > Application Themes | Accent editor, presets, user themes, backgrounds. Turu has one fixed Mugetsu palette; the greyed menu entry is gone. | skip |
| 12 | View Plugins / plugin system | Plugins | Loads `ISkuaPlugin` DLLs. Turu builds Butler, Cosmetics and Daily Tracker in; no plugin loading, and the greyed View Plugins entry is gone. | skip (for now) |
| 14 | BotWindow (the "+" tool host) | Nav bar "+" | Tabbed host of every tool window with a search sidebar. Turu's "+" opens the Script Loader; desktop rail/panel redesign is drafted in `docs/DESKTOP_WORKSPACE_PROPOSAL.md`. | |

## Smaller UI pieces

| # | Feature | Where | Notes | Decision |
|---|---|---|---|---|
| 17 | Stats STORAGE section | Combat > Stats | Inventory/bank use and Get space. | skip (for now) |
| 19 | Jump arrow-key cell stepping | Jump popup | | skip (for now) |
| 20 | Script Repo extras | Search Scripts | Update dates from Git and custom scripts folder (Queue is ported with the Scheduler). | |
| 21 | Game options: Optimize Players, Upgrade/Staff Name Colour | Options > Game | Not in `BotOptions`. | |
| 23 | Webhook drop screenshot | Discord webhook | Turu's drop alert has no image. | skip |
| 25 | Light theme | Everywhere | VibeSkua has light and dark dictionaries (Turu Monitor & Control has light/dark; desktop/Android egui stays dark). | |
| 26 | Script Loader "Report Issues" footer | Script Loader | VibeSkua's Discord link. | |

## Multi-client (tabbed host and Manager app)

| # | Feature | VibeSkua | Notes | Decision |
|---|---|---|---|---|
| 29 | Army Scheduler | Tabbed host Army menu | | |
| 31 | Account tag editing from scripts | `Bot.Accounts` (C# uses: 3) | Get/Add/Remove/Set/Clear tags, `GetAllAccounts`. Turu has `bot.army.accounts()` (usernames only). | |
| 32 | Per-account Edit Options / Save Setup | Manager Accounts tab | Share script options across accounts via a storage override (`--script-options-storage` is ported and passed by Army Queue). | |
| 34 | Manager Themes / Options / About / change log | Manager tabs | | |
| 35 | `--use-theme`, `--gh-token` | CLI | Theme flag depends on #2; token is for GitHub API rate limits. | |

## Script API (`IScriptInterface`) members with no Turu counterpart

| # | Member | C# uses | Notes | Decision |
|---|---|---|---|---|
| 36 | `Bot.Auto` (StartAutoAttack/Hunt from a script) | 0 | | |
| 37 | `Bot.Stats` | 0 | Counters exist in the engine and Stats window, not in `turu.ts`. | |
| 38 | `Bot.InvHelper` (`Check`, `HasAll`, `HasAny` with moveToInventory) | 0 | | |
| 39 | `Bot.AuraMonitor` | 0 | | |
| 42 | `Bot.Schedule(delay, action)` | 0 | CoreTasks covers C#'s `Task.Run` patterns. | |
| 43 | `Bot.Version` / script version gate (`version: x.y.z.w`) | 2 | Search Scripts doesn't flag scripts made for a newer `turu.ts` either. | |
| 44 | `Bot.Manager.RestartScriptAsync` | — | CoreBots' restart after a logout in windowless mode. | |

## Ported but partial (from STATUS.md)

| # | Feature | Missing part | Decision |
|---|---|---|---|
| 4 | Loadouts Manager | `bot.loadouts` for scripts (`ARMY_EQUIPMENT_PROPOSAL.md` phase 2). Per-account Loadouts Manager (`bot/src/loadouts.rs`) and Monitor & Control Vault army loadouts + HTTP routes (`MONITOR_CONTROL_PROPOSAL.md` M3) are ported. | partial |
| 45 | Handlers during engine waits | Handlers run during `bot.sleep` and engine waits (`EVENT_WAITS_PROPOSAL.md` phase 5), still held while `bot.showMessageBox` or Script Options waits for the user; checked against fake games only. | partial |
| 46 | Butler (ButlerV5) | Quest cloning (AntiLag, quest bypass table, debug log, Unlock All Quests, Send to player, copy walking and follow quests are all ported). | partial |
| 47 | Cosmetics | `world.CHARS[id]` fallbacks; Copy Page doesn't apply hair. | |
| 49 | Ultras | All of `Ultrasv3` ported except `TestZone` (old `Ultras/` engine). Boss scripts are type-checked drafts, none run in game. | |
| 50 | Scripts skipped on purpose | `Templates`, unused `Prototypes`, the generator, some Tools (`scripts/docs/PORTING.md`). | |
| 51 | Release builds | Releases use no PGO speed profile (`tools/pgo/pgo.sh` records one locally); macOS app not notarized. | |

## Ported since 2026-11-06 (closed)

Scheduler (#1), HotKeys (#3), Fast Travel (#5), Loader (#6), Grabber (#7), Junk Items (#8),
Console (#9), Spammer (#10), Interceptor (#11), Daily & Weekly Tracker (#13), Notification Center
(#14a), Auto Hunt (#15), Notify Drop (#16), Logger packet filter (#18), Application > Updates
switches (#22), CoreBots `[Current]` skill entry (#24), Grid View (#27), Start/Stop Auto-Attack
for All (#28), Army Queue (#30), Client Updater (#33), `Bot.GameProxy` Rust side (#40),
`Bot.SellJunk()` (#41), and headless/API Script Options (#48, `docs/archive/SCRIPT_OPTIONS_PROPOSAL.md`).
