# Proposal: Headless Live Cockpit (Ruffle & Headless Lite Overlay)

Status: **Implemented (M0–M4) (2026-12-24)** — shared typed model (`M0`), desktop egui & Grid View
(`M1`), Android Compose (`M2`), parity/zero-wakeup hardening & docs (`M3`), and Vault Bag, Bank,
Equip, Save Loadout & Enhancements (`M4`) landed.

When a tab runs in **Headless Ruffle** (`Headless · Standard`) or **Headless Lite**
(`Headless · Lite`, Flashless `turu_protocol`), the game viewport is replaced by a live single-bot
cockpit instead of a sparse empty-state card. It surfaces the live information and quick controls
that Turu Monitor & Control provides—vitals, target, map/cell/server, session telemetry, combat
actions and skill bar, quick travel, in-game chat, pending drops and active quests, daily game
options, and script/session controls—in Turu's native dark UI on both desktop (egui + Grid View)
and Android (Compose), while keeping headless CPU and battery savings intact.

## Summary

* **One shared typed model**, `frontend/src/models/headless_cockpit.rs` (`HeadlessCockpitView`,
  `HeadlessCockpitAct`, adhering to `models_stay_typed`), drives both the desktop egui overlay and
  Android's native Compose overlay (via the slot control API's `/models/` route).
* **Pinned vitals + switchable cockpit panes:** the top strip always holds character identity,
  backend pill, state/warning banner, HP/MP + Target bars, location, class/level/gold, and
  primary script/session actions. Below it, desktop wide (`>= 860 px`) splits telemetry + combat/move
  controls beside a switched stream/utility pane (`Log`, `Chat`, `Vault` with `Drops & Quests` |
  `Bag` | `Bank` sub-views, `Options`); Android landscape (~700–860 × 390–430 dp after the 64 dp
  rail; since 2026-12-25 a status column beside eight tabs instead: `docs/UI.md`, "Headless
  cockpit") and narrow desktop (`< 860 px`) use a compact pinned header over a single 5-segment
  switcher (`Overview`, `Combat`, `Log`, `Chat`, `Vault & Opts` with `Drops` | `Bag` | `Bank` |
  `Opts`).
* **Grid View tiles stay compact:** non-active tiles and small rects (`< 280 px` wide or
  `< 220 px` tall) keep a lightweight, non-interactive status card with zero extra polling.
* **Adaptive refresh policy:** zero cockpit polling on hidden/background tabs or minimized/off-screen
  windows; ~1 s quick vitals/target/map/stats ticks on the visible headless tab; packet-driven
  script log, chat, and drops; lazy on-demand reads for cell monsters, 1–5 skill bar, active quests,
  and loadouts.
* **Native Turu look, not Monitor's web look:** stays inside `egui_ui/src/gui/turu/theme.rs` and
  `android/.../ShellTheme.kt` (dark panel `#11131A`, card `#181B25`, inset `#0C0D13`, edge
  `#3A3E4E`, accent `#7C6CF0`, semantic green/amber/red). Does **not** adopt Turu Monitor &
  Control's "Official Guide" section-colour bands.

## Why

Today's headless cover (`egui_ui/src/gui/turu/mod.rs::paint_headless_cover` and
`android/.../ShellScreens.kt::HeadlessCover`) shows only an icon, character name, one status line,
a backend pill, one truncated log line, and up to four buttons (`Log in`, `Scripts`, `Logs`,
`Show game`).

That leaves nearly the entire viewport blank and forces users to open multiple floating tool windows
or Android rail pages just to check HP/MP, see what the character is fighting, read game chat
(which Flash normally renders), pick up drops, or nudge the bot. For **Headless Lite** tabs—which
have no Flash stage at all—the overlay *is* the viewport. Meanwhile, Turu's engine already captures
packet-driven chat (`bot.chat`), drops, stats, logs, and world state (`Snapshot`) on both Ruffle
and Protocol hosts.

## What does not change

* **Existing windows and rail pages remain the deep editors.** Full Loadout management
  (rename/delete), Search Scripts, Skills sequence editing, full Game/Application/CoreBots Options,
  Scheduler editing, Army Control (including its fleet/windowless/offline Gear window), and Raw
  Packets stay in their existing desktop windows and Android native pages. The cockpit links out to
  them when deeper work is needed.
* **Single-tab scope.** The cockpit is strictly for the active tab; fleet views remain in Army
  Control, the desktop tab strip / Grid View, Android's Tabs panel, and Turu Monitor & Control.
* **Desktop nav bar, Android rail, `TabPanel`, `EmptyShell`, and Turu Monitor & Control's
  `DESIGN.md` layout are untouched** (M4 only surfaces item enhancement names in Monitor's existing
  Bag/Bank rows via `ItemRow`).
* **UI thread safety & headless thrift.** Neither desktop nor Android ever calls `Flash::call` on
  the UI thread, and background/hidden tabs never pay cockpit polling costs.

---

## Design Brief

### 1. Audience, context, and mode
* **Audience:** AQW players running bots unattended in Headless Ruffle or Headless Lite on desktop
  or Android who check in periodically to verify farming health, read chat, or intervene.
* **Mode:** **Operate.** High scanability, tabular numerals, unambiguous state colors with words,
  and familiar Turu/VibeSkua controls.

### 2. Visual authority & component grammar
* **Desktop (egui + Turu Mas):** `egui_ui/src/gui/turu/theme.rs` and `widgets.rs` (`PANEL`
  `#11131A`, `CARD` `#181B25`, `INSET` `#0C0D13`, `EDGE` `#3A3E4E`, `ACCENT` `#7C6CF0`, `SUCCESS`
  `#34D399`, `WARNING` `#FBBF24`, `DANGER` `#EF4444`). Respect `Host::is_touch` via
  `widgets::target(...)` and `.constrain(false)` viewport bounds.
* **Android (Compose):** `ShellTheme.kt` tokens, Material 3 Expressive springs/components,
  `ConnectedChoice` for segmented panes, `>= 48 dp` touch targets, zero hover-only affordances.
* **No section-colour bands:** semantic colors mean live bot state only (running/ok, warning/paused/
  waiting, error/dead/disconnected), always paired with a word and dot.

### 3. Viewport topology

| Surface / breakpoint | Pinned top | Body layout |
|---|---|---|
| **Desktop wide** (`>= 860 px` wide, `>= 420 px` tall) | Identity + backend pill, status dot + text (or warning/error banner), Map · Cell · Pad · Server, Class/Rank · Level · Gold/AC, HP & MP bars + Target bar, Script & Session actions (`Start`/`Pause`/`Resume`/`Stop`/`Force Stop`, `Change script…`, `Relogin`/`Log out`, `Show game` on Ruffle) | Two columns below pinned strip:<br>• **Left (~42%):** Session Telemetry (runtime, kills, drops, deaths, quests, relogins, kills/hr, gold/hr & XP/hr rates) + Quick Move bar (Map/Room, Cell/Pad, House, Rest) + Quick Combat (Auto Attack / Auto Hunt, cell monsters list, 1–5 skill buttons)<br>• **Right (~58%):** Switched pane — `Log` \| `Chat` (with unread indicator) \| `Vault` (with pending counts; `Drops & Quests` \| `Bag` \| `Bank` sub-switch, Equip/Bank moves, compact Equipped strip, inline Save Loadout) \| `Options` (daily switches + equipped Class/Loadout quick-switch) |
| **Narrow desktop** (and Android before 2026-12-25: now a status column beside eight tabs, `docs/UI.md`, "Headless cockpit") (`< 860 px` wide or `< 420 px` tall, `>= 280 × 220`) | Compact pinned strip (~25–30% height): Identity + backend pill, status dot + state, compact HP/MP + Target micro-bars, Map/Cell, primary contextual action | Single full-width 5-segment switcher (`ConnectedChoice` on Android):<br>`Overview` \| `Combat` \| `Log` \| `Chat` \| `Vault & Opts` |
| **Compact / Grid View tile** (`< 280 px` wide or `< 220 px` tall, or `interactive == false`) | None (single centered card) | Icon, character name, status dot + status text, compact backend pill (`Headless` / `Lite`), and one muted map/HP summary line; no buttons, no extra polling |

### 4. States & edge cases
* **Starting / Loading:** Muted placeholder vitals, live state (`Starting…`, `Logging in…`), action
  buttons disabled with concise reason.
* **Logged out / Disconnected:** Calm centered recovery layout (preserving today's clarity) with
  prominent **Log in** / **Log in again**, last error line (if any), `Scripts`, `Logs`, and (on
  Ruffle) `Show game`. In-game-only combat/chat/vault panes stay hidden until logged in.
* **Waiting for you:** Amber banner in the pinned header naming what waits (script message box or
  script options prompt) with a direct action to open/answer it.
* **In game — Idle / Running / Paused / Auto / Script Error / Dead:**
  * Running script shows script name, elapsed clock, and Pause/Stop (`Force Stop` after 1.5 s).
  * Script error shows an inline danger banner with the first error line and one click to jump to
    the `Log` pane.
  * `Dead` highlights HP `0` in danger tint with respawn/rest feedback.
* **Backend differences:** **Show game** appears only on Ruffle (`Headless · Standard`). Headless
  Lite (`Headless · Lite`) omits it cleanly rather than rendering a disabled button.
* **Streamer Mode (`streamer_mode`):** Masks character name (`Tab N`), strips room numbers from map
  (`battleon`, not `battleon-12345`), masks/hides Gold and AC, and masks chat sender and whisper
  target names—matching `docs/UI.md` and `DESIGN.md`.

### 5. Interaction, safety, and ranges
* **Inline feedback (no toast spam):** Every action (Move, Skill cast, Equip loadout, Chat send,
  Drop pickup, Relogin) surfaces a short inline outcome line beside its control (e.g., `"Radiant
  Guard isn't ready yet"`, `"Joined battleon-1"`, `"Equipped Legion Revenant"`) that clears after a
  few seconds; only failures render in danger tint.
* **Safe confirmations:**
  * Stopping a running script or logging out uses an inline confirmation step (never a blocking
    system dialog).
  * Equipping a loadout while a script runs presents an inline **"Stop script & equip"** prompt
    (matching Loadouts Manager's rule).
  * Turning **Private Rooms** off uses Turu's shared `models::game_options::PUBLIC_ROOMS`
    confirmation.
* **Search Scripts everywhere:** **Change script…** on the cockpit opens **Search Scripts**
  (`script_repo` window on desktop, `Page.Search` on Android), never only Script Loader.
* **Relogin server rule:** Relogin uses the bot's configured Relogin Server (or a quiet server like
  `Twig` in tests/examples), never hardcoding crowded servers (`Twilly`, `Artix`, `Alteon`).
* **Android keyboard behavior:** When a text box in `Chat` or `Overview` Quick Move takes focus in
  landscape, the tabs step aside (`imePadding`; the status column stays, `docs/UI.md`, "Headless
  cockpit") so the input field and Send/Join
  button remain clear above the soft keyboard.
* **Realistic data bounds:** Character/script/map names up to 60+ chars (ellipsized in place, full
  on hover/tap); 0–50 pending drops; 0–25 active quests; 0–15 cell monsters; 100 recent chat lines
  (from the 300-line engine buffer); 120 recent script log lines (from the 500-line engine log);
  tabular numerals for HP/MP, gold, rates, and run clock.

---

## Architecture & Adaptive Refresh Policy

### Shared typed model (`frontend/src/models/headless_cockpit.rs`)
Per `AGENTS.md` and `docs/NATIVE_UI_PROPOSAL.md`:
* All state read by desktop and Android flows through a typed view struct (`HeadlessCockpitView`)
  and all mutations flow through a single typed action enum (`HeadlessCockpitAct`). No `json!` or
  raw `Value` bodies—checked by `models_stay_typed`.
* Desktop calls the model locally (reading cached state on the UI thread; background worker handles
  refreshes and `spawn_action` runs mutations).
* Android reads and acts through `ModelClient.kt` over the slot's local HTTP control API
  (`/models/headless-cockpit`), with zero new JNI surface needed.

### Three-tier adaptive refresh (preserving headless CPU/battery savings)
1. **Zero work when not visible:** If the tab is hidden (`hidden_tab`), covered/minimized, on a
   non-active Grid View tile, or the Android app is off-screen, the cockpit poller is idle (0
   Flash/bridge calls).
2. **Tier 0 — Packet-driven (zero Flash cost, immediate):**
   * Script log tail (`bot.logs.script`)
   * Live chat feed (`bot.chat`: Zone, Party, Guild, Whisper)
   * Pending drops (`bot.state.drops`)
   * Session counters (`bot.state.stats`: kills, deaths, drops, quests, relogins, run clock,
     `gameplay` rates)
   * Script status, Auto status, Waiting prompt, Streamer Mode, backend kind (`Ruffle` vs `Protocol`)
3. **Tier 1 — Fast background tick (~1 s while visible & in game):**
   * Runs off the UI thread, reusing `Snapshot::read` quick fields: HP/MP, combat state, target
     monster (name, HP/max HP), map/room/cell/pad, server, level, gold, AC, XP.
4. **Tier 2 — Lazy / on-demand reads (only when the relevant pane is open or on class change /
   manual Refresh):**
   * **Combat pane open:** cell monsters list + 1–5 active skill bar (`world.actions.active`,
     re-read on class change rather than every tick—no skill cooldown polling loop).
   * **Drops & Quests / Vault pane open:** active quests list & completion progress.
   * **Options / Vault pane open:** equipped class name, saved loadouts summary, and current values
     for the 5–6 daily `BotOptions` switches (Infinite Range, Provoke/Aggro Monsters, Skip
     Cutscenes, Lag Killer, Auto Relogin, Private Rooms).

---

## Milestones

### M0 — Shared typed cockpit model & adaptive poller (`frontend/`, `bot/`)
* **Deliverables:**
  * Add `frontend/src/models/headless_cockpit.rs` with typed `HeadlessCockpitView`, pane-scoped
    lazy snapshots (`CockpitCombat`, `CockpitVault`, `CockpitOptions`), `HeadlessCockpitAct`, and
    inline action outcome state.
  * Implement the 3-tier adaptive background poller gated on tab visibility and active pane, with
    explicit manual `Refresh` action.
  * Wire actions to existing engine/control API paths: script Start/Pause/Resume/Stop/Force Stop,
    Log in/Relogin/Log out, Join map / Jump cell+pad / Go to house / Rest, Target monster / Attack /
    Auto Attack / Auto Hunt / Cancel target / Leave combat / Use skill 1–5, Send chat
    (Zone/Party/Guild/Whisper), Pick up / Pick up all / Reject all drops, Turn in quest, Toggle
    daily `BotOptions` (including `PUBLIC_ROOMS` guard), Equip loadout (with running-script stop
    guard), and Show game (Ruffle only).
  * Apply Streamer Mode masking inside the model so desktop and Android stay identical.
  * Register the model route on the control API for Android's `ModelClient`.
* **Verification:**
  * `cargo test -p turu_frontend` — unit tests covering `models_stay_typed`, logged-out vs. in-game
    states, Streamer Mode masking (using `"Questwalker"`), Protocol vs. Ruffle `can_show_game`,
    lazy pane gating, and inline error/outcome handling.
  * `cargo test -p turu_bot` and workspace `cargo clippy` clean with zero warnings.

### M1 — Desktop egui cockpit & Grid View (`egui_ui/`)
* **Deliverables:**
  * Extract the headless cover from `egui_ui/src/gui/turu/mod.rs` into
    `egui_ui/src/gui/turu/headless.rs`.
  * Build the wide (`>= 860 px`) two-column cockpit, narrow (`< 860 px`) 5-segment cockpit,
    logged-out recovery card, and compact Grid View tile (`show_headless_tile` / small rect).
  * Wire window launchers (`Change script…` -> Search Scripts, `Full logs` -> Logs, `All options…`
    -> Game Options, `Loadouts…` -> Loadouts Manager) and keep `Show game` toggling `headless_mode`
    on Ruffle tabs only.
  * Honor `widgets::target` touch sizing (Turu Mas) and `.constrain(false)` bounds.
* **Verification:**
  * Keep and expand existing tests (`show_game_button_on_headless_screen_turns_headless_mode_off`,
    `show_headless_rect_stays_in_tile_and_clears_headless_mode`) plus new tests for wide, narrow,
    logged-out, Streamer Mode, and Protocol (no `Show game`) renders.
  * Inspect offscreen renders at desktop wide (`1280x760`), narrow (`720x520`), and Grid View tile
    (`340x240`) sizes for clipping, wrapping, and contrast.

### M2 — Android Compose cockpit (`android/`)
* **Deliverables:**
  * Read `android/AGENTS.md` before touching Kotlin/Compose.
  * Extract `HeadlessCover` from `android/app/src/main/kotlin/com/muktiarafi/turu/ShellScreens.kt`
    into a dedicated `HeadlessCockpit.kt` wired to `ModelClient.kt` (passing the active pane so
    only open lazy panes refresh).
  * Implement the landscape-first layout: compact pinned vitals strip + `ConnectedChoice` 5-segment
    switcher (`Overview`, `Combat`, `Log`, `Chat`, `Vault & Opts`), `>= 48 dp` targets, `imePadding`
    header collapse while typing in Chat/Move, inline confirmations, and `Change script…` ->
    `Page.Search`.
* **Verification:**
  * Android build + Kotlin/Rust checks per `android/AGENTS.md`.
  * Visual verification on the Android emulator across states (logged out, in-game running script,
    combat + skill bar, chat + soft keyboard, Drops & Quests, Options, Streamer Mode, and both
    Headless Ruffle and Headless Lite tabs) using made-up accounts only.

### M3 — Parity polish, performance check & documentation
* **Deliverables:**
  * Verify Ruffle vs. Headless Lite parity across all states (relogin on a quiet server such as
    `Twig`, disconnect/auto-relogin recovery, script error banner -> Log jump, Waiting prompt
    banner, long names, rapid tab switching).
  * Confirm zero extra CPU/Flash wakeups on background headless tabs and minimized windows.
  * Format all touched crates (`cargo fmt` per `AGENTS.md`), clear every clippy/build warning, and
    update `docs/UI.md` (and `docs/STATUS.md` if user-facing behavior changed).

### M4 — Vault Bag, Bank, Equip, Save Loadout & Enhancements (`api_types/`, `bot/`, `frontend/`, `egui_ui/`, `android/`)
* **Why:** `Loadouts Manager` saves currently worn gear, and **Headless Lite** has no Flash stage
  for AQW's inventory/bank UI (while Headless Ruffle would otherwise force waking Flash via
  `Show game`). Exposing Bag/Bank browsing, single-item Equip, Bank moves, and inline Save Loadout
  inside the cockpit closes that loop natively on both desktop and Android, while surfacing item
  enhancement names (`Lv 100 Dauntless`, `Lv 100 Vainglory`, `Lv 100 Lucky`, …) in both the
  cockpit and Turu Monitor & Control.
* **Design brief (confirmed 2026-12-24):**
  * **Shared enhancement data (`api_types/`, `bot/`):**
    * Add `enhancement: String` to `turu_api_types::ItemRow` and populate it in `reads::item_row`
      via `turu_bot::loadouts::enhancement_name(item.enhancement_pattern_id, item.proc_id)`
      whenever enhanced (omitting `"Unknown"`). Carry it on cached gear entries (`gear.rs`) so
      unloaded bank previews and Army Control's Gear picker can show enhancement names too.
    * Match `enhancement` names in `reads::inventory` search (`q`) alongside item name and ID so
      server-side searches over large banks (`> 300` items) find gear by enhancement.
  * **Turu Monitor & Control (`bot/assets/monitor/vault.js`):**
    * Display enhancement name + level in Bag and Bank rows (e.g. `Sword · Lv 100 Dauntless · AC`;
      falls back to `Lv 100` when no pattern/proc name is known, omitted when unenhanced) and
      include `enhancement` in Bag/Bank search. Keep Monitor's `DESIGN.md` layout untouched.
  * **Cockpit navigation & layout (Desktop egui wide/narrow + Android Compose):**
    * Desktop wide (`>= 860 × 420`): right-hand top switcher stays 4 chips (`Log` | `Chat` |
      `Vault` | `Options`, renaming `Drops & Quests` -> `Vault` with the pending drops + ready
      quests badge); inside `Vault`, a compact 3-way sub-switch selects **`Drops & Quests`**
      (default) | **`Bag` (`used/slots`)** | **`Bank` (`used/slots` or `Not loaded`)**.
    * Desktop narrow (and Android before 2026-12-25, which now has all eight on one row): top-level
      switcher stays 5 segments (`Overview` |
      `Combat` | `Log` | `Chat` | `Vault & Opts`); inside `Vault & Opts`, a compact 4-way
      sub-switch selects **`Drops & Quests` | `Bag` | `Bank` | `Opts`** so daily switches and
      loadouts stay 1 tap away without scrolling past long item lists on 390 dp screens.
  * **Bag & Bank features:**
    * Search input (name, numeric ID, or enhancement; Android collapses `PinnedHeader` + top
      switcher via `imePadding` while typing) + category chips (`All`, `Wearable`, `Class`,
      `Weapon`, `Gear`, `AC`, plus `Equipped` in Bag).
    * Item rows show name (ellipsized; full on hover on desktop), category, enhancement tag
      (`Lv 100 Dauntless`), stack `qty/max`, `AC` / `Member` / `Equipped` pills, **Equip** on
      wearable items in Bag *or* Bank (`gear::equip` auto-withdraws from bank and invalidates the
      1–5 skill bar), and **To Bank** / **To Bag** (`vault::move_item`, disabled with reason on
      equipped or non-bankable classes).
    * Utility bar: explicit on-demand **Load bank** / **Reload bank** (never auto-loaded; shows
      calm "Bank not loaded" prompt or cached bank wearables until loaded) and one-tap **Bank AC
      misc** (`vault::deposit_ac_misc`).
    * Compact **Equipped** strip + inline **Save loadout…** form (`vault::save_loadout`: name,
      `This account` / `Army` scope toggle, inline overwrite confirmation if name exists, zero
      blocking modals).
  * **Explicit anti-goals & safety:**
    * No **Sell** or **Discard**, no **Temp** / **House** containers, no quest accept/abandon by
      ID, and no Loadout delete/rename in the cockpit.
    * **On-demand thrift (zero background polling):** Bag and Bank read only when the user opens
      the `Bag` or `Bank` sub-view, after a mutation, or on manual **Refresh**. Cap serialized rows
      at `Container::MAX_ITEMS` (300) per container with server-side `SetVaultSearch` fallback when
      `total > shown` (banks with 1,000–3,000+ AC items).
    * **Running-script guard:** Equip, To Bank/Bag, Load bank, and Bank AC misc reuse the inline
      danger confirmation strip (350–400 ms tap guard) when a script or Scheduler playlist runs.
    * **Streamer Mode:** scrubs character names/rooms from vault/loadout outcomes and clears
      unsaved loadout-name drafts on enable.
    * **Turu Mas (`air` feature):** desktop egui changes honor `widgets::target(...)` and compile
      cleanly under `--no-default-features --features air`.
* **Verification:**
  * Unit tests across `turu_api_types`, `turu_bot`, `turu_frontend` (`models_stay_typed`, on-demand
    gating, large-bank search, enhancement labels, running-script guards, Streamer Mode),
    `turu_egui` (wide/narrow Vault sub-views, Equipped + Save Loadout overwrite flow), and Android
    `HeadlessCockpitTest.kt` + `turuTypes` + `compose-design-check.py`.
  * Visual verification on desktop and Android emulator (`turu_api36`, including IME collapse while
    searching Bag/Bank or naming a loadout) and Monitor `vault.js` check.
  * Independent read-only Gemini 4 Neon (High) review loop until `VERDICT: CLEAN`.
