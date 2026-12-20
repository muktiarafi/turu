# Proposal: Turu Monitor & Control (VibeSkua Android Control Parity)

Status: **approved; M0 to M6 built** (2026-12-20).
Builds on `docs/WEB_MONITOR_PROPOSAL.md` (phases 1–4 built), `docs/MONITOR_RESOURCES_PROPOSAL.md`
(phases 1–3 built), and `docs/ARMY_EQUIPMENT_PROPOSAL.md` (phase 3 web monitor gear).
Reference inspected: `../VibeSkua` (`Skua.App.Android/app/src/main/java/com/vibeskua/controller/*`,
`Skua.Core/Services/RemoteControlService.cs`).

## Summary

VibeSkua ships an Android remote-controller app (`skua-remote.apk`, `Skua.App.Android`) backed by
an in-process HTTP server (`RemoteControlService.cs`, port `8088`). It turns a phone into a full
remote controller for VibeSkua tabs and Manager fleets: browsing/running scripts, jumping/joining,
manual combat and skill buttons, toggling game options, managing Bag/Bank/Drops/Quests, live
in-game chat, launching saved accounts/groups, running Army Queue and playlists, focusing/closing
PC tabs, and firing per-account push notifications.

Turu already has two major advantages over VibeSkua's setup:

1. **A much stronger transport & monitoring core.** `bot/src/monitor/` serves an embedded,
   zero-dependency responsive web dashboard over SSE (`/api/events`), aggregates multiple machines
   and headless servers (`--report-to` / `POST /api/ingest`), tracks host and per-process CPU/RAM
   and container cgroups with health warnings, records 6-hour progress history and 1-hour wax-dot
   activity traces, edits Script Options, and pairs phones with a QR code and `#key=` URL fragment
   (plus Tailscale Serve). We do **not** need a separate native controller APK (Turu already
   maintains two Android game apps, `android/` and `air/` Turu Mas); making the web dashboard an
   installable PWA gives iOS and Android users an app-like experience for free.
2. **Most of the backend already exists in `turu_bot`.** Thanks to Army Control, Butler,
   Loadouts, Army Queue, and `turu-mcp` (`bot/src/control_api.rs`, `bot/src/reads.rs`,
   `bot/src/agent.rs`), ~80% of the game actions VibeSkua's `RemoteControlService` implements are
   already built and tested in Rust. Today, `bot/src/monitor/hub.rs` (`COMMANDS` / `allowed_route`)
   simply doesn't expose them to the web dashboard.

As the dashboard grows from a passive overnight status page into a full remote controller, we can
rebrand **Turu Monitor** to **Turu Monitor & Control** (see [Rebranding](#rebranding)).

---

## Findings: VibeSkua Android Control vs. Turu Monitor

### What VibeSkua Android Control (`Skua.App.Android` + `RemoteControlService.cs`) Has

VibeSkua's controller is organized into 5 bottom-nav destinations (**Home/Dashboard**, **Army/Fleet**,
**Scripts**, **Controls**, **Vault**), plus a top **Account Switcher** pill, **Broadcast to All**
toggle, **Focus PC** button, **Streamer Mode**, **Connection Settings + LAN Scan**, **App Logs**,
and **Per-Account Android Notifications**:

| Area | VibeSkua Feature | VibeSkua Endpoints | Turu Monitor Today | Turu Engine (`turu_bot` / `shell`) Readiness |
|---|---|---|---|---|
| **Scripts** | Browse/search repo & local scripts, filter by 15 categories, sort (A–Z / date / size), show downloaded state, **Load** or **Run** any script, **Update scripts** from repo | `GET /api/scripts`, `POST /api/scripts/load`, `/start` (with path), `/update` | **Missing.** `allowed_route` blocks `/script/load` and strips `path` from `/script/start`; can only restart an already-loaded script. | **Ready.** `control_api.rs` already has `GET /scripts/search`, `GET /scripts/info?download=1`, `POST /script/load?path=`, `POST /script/start` (`{path, download, options, resetOptions}`). Needs a repo index refresh route + scripts-dir path confinement. |
| **Script Options** | Not present in VibeSkua Android | — | **Built** (`GET/POST /script/options`, full form in Details > Options) | **Built.** Keep as-is and connect to the new Script Picker. |
| **Navigation** | Join Map, **Jump (Cell + Pad)**, **Goto Player**, **Rest**, Relogin | `POST /api/map/join`, `/jump`, `/goto`, `/player/rest`, `/relogin` | Has Join Map (map + cell, no pad), House, Relogin, Login/Logout. **Missing:** standalone Jump (with cell list), Goto Player, Rest. | **Ready.** `control_api.rs` already has `GET /map` (with live `cells` & `monsters`), `POST /map/join?map=&cell=&pad=`, `POST /player/goto?name=`, `POST /call` (`map.jump`, `player.rest`). |
| **Combat** | **Attack** (target or `*`), **Cancel Target**, **Skill 1–5** buttons, live target HP bar | `POST /api/combat/attack`, `/cancel-target`, `/skill/1..5` | Has Auto Attack, Stop Auto, target HP meter. **Missing:** Auto Hunt, manual Attack (monster picker), Cancel Target, Leave Combat, Skill 1–5. | **Mostly ready.** `POST /auto/hunt`, `combat.cancelTarget`, `combat.exit` exist in `control_api.rs` / `agent::CALLS`; `api::combat::attack` and `api::skills` (`useSkill`) exist in `turu_bot` and only need thin control-API routes. |
| **Game Options** | Quick live toggles: Lag Killer, Auto Relogin, Infinite Range, Headless Mode, Streamer Mode (+ backend toggles for Skip Cutscenes, Disable FX, Hide Players, Magnetise, Attack Without Target, Disable Collisions, Rest Packets, Walk Speed, FPS) | `GET /api/options`, `POST /api/options/toggle` | **Missing.** Only Script Options are exposed, not Options > Game. | **Ready.** `control_api.rs` already has `GET /game/options` and `POST /game/options`! |
| **Vault: Bag & Bank** | Unified Bag/Bank list with search, 10 category chips (All, Weapons, Classes, Armors, Helms, Capes, Pets, Misc, AC Only, Equipped), sort, persistent **Open/Load Bank** button, per-item **Equip**, **Bank (Deposit)**, **Withdraw** | `GET /api/inventory`, `/bank`, `POST /api/bank/open`, `/load`, `/inventory/equip`, `/bank`, `/unbank` | **Read-only summary only** (equipped item names + bag `used/slots`). | **Ready.** `control_api.rs` already has `GET /inventory?container=&q=`, `GET /gear`, `POST /bank/load`, `POST /equip?item=&stop=1`, `POST /call` (`inventory.toBank`, `bank.toInventory`, `bank.depositACMisc`), plus `bot/src/loadouts.rs` for named Loadouts (`ARMY_EQUIPMENT_PROPOSAL.md` phase 3). |
| **Vault: Drops & Temp** | Live pending drops list with **Pickup** and **Pickup All**; Temp Inventory list with `qty / max` | `GET /api/drops`, `/temp-items`, `POST /api/drops/pickup`, `/pickup-all` | Drops only appear as past text lines in Events; no pending drop actions or Temp Inv view. | **Ready.** `GET /inventory?container=temp` exists; `POST /call` already has `drops.current`, `drops.pickup`, `drops.pickupAll`, `drops.rejectAll`, `drops.rejectExcept`. |
| **Vault: Quests** | Active quests with requirement progress (`current / required`, `(Temp)` tag), completable badge, one-tap **Complete / Turn In** | `GET /api/quests`, `POST /api/quests/complete` | Overview shows quest names only (no progress, no actions). | **Ready.** `control_api.rs` already has `GET /quests` (full requirements + `have` + `completable`), `POST /quest/register`, and `POST /call` (`quests.accept`, `quests.complete`, `quests.abandon`). |
| **In-Game Chat** | Live chat feed + send box with channel buttons (Zone, Party `/p`, Guild `/g`, Whisper `/w`) | `GET /api/chat`, `POST /api/chat/send` | **Missing.** | **Ready.** `control_api.rs` already has `GET /chat?since=&limit=` and `/events?chat=1` SSE; `bot/src/chat.rs` + `api::send` already implement escaped, rate-limited `send.chat` and `send.whisper` (degrades gracefully when `available: false`). |
| **Packet Sender** | Raw packet input (`POST /api/packet/send`) | `POST /api/packet/send` | **Missing.** | **Ready in engine** (`send.packet` / `send.clientPacket`), but **should stay off by default** behind a dedicated opt-in switch (see [Security](#security-and-safety-rules)). |
| **Fleet / Army Deck** | Start All, Stop All, **Load Script All**, **Toggle Headless All**, Relogin All, **Broadcast toggle** mirroring any command to all tabs | `/api/fleet/start-all`, `/stop-all`, `/load-script`, `/headless`, `/relogin-all`, `X-Skua-Broadcast` | Has checkbox multi-select bar for Start, Stop, Relogin, Auto Attack, Stop Auto, Forget. **Missing:** bulk Load Script, bulk Join/Goto, bulk Headless/Lag Killer, Select All/Group/Machine. | **Ready.** Monitor already fans out commands via `Promise.all` (works across local tabs, Army clients, AND remote machines!). |
| **Account Launcher (Spawner)** | List saved accounts & groups from `accounts.json`; one-tap **Launch Account** or **Launch Group** | `GET /api/accounts`, `POST /api/accounts/launch` | **Missing.** Can only control already-running bots. | **Needs host hook.** `bot/src/accounts.rs` reads `accounts.json` (passwords stay in OS keychain, never sent to browser). `shell/src/desktop.rs` and `bot/src/army.rs` already launch accounts/groups. |
| **Script Scheduler** | Queue scripts into a playlist, Start / Stop / Clear | `/api/fleet/scheduler/start`, `/stop` | **Missing.** | **Ready.** `control_api.rs` already has complete `/scheduler` CRUD + load/save/options/start/stop routes! |
| **Army Queue** | View Manager squad steps, Start / Pause / Stop, assign script to a squad step | `/api/army/queue`, `/start`, `/pause`, `/stop`, `/step/script` | **Missing.** | **Needs host hook.** `bot/src/army/queue.rs` already implements `QueueConfig`, `Presets`, and `QueueRunner` (`start`, `pause`, `resume`, `stop`, `status`). |
| **Tab / Process Lifecycle** | **Focus Tab on PC** (bring window/tab to front), **Close Tab** | `POST /api/tabs/select`, `/focus-pc`, `/close` | **Missing** (can only forget *offline* entries). | **Needs host hook.** `shell/src/desktop.rs` already supports switching and closing tabs; `bot/src/army.rs` already supports closing and restarting Army children. |
| **Notifications** | Per-account alerts for Script Stopped, Death, Disconnected, Item Dropped, plus per-account **Mute** & **Test Notification** | Client-side polling diff + Android NotificationChannel | **Unbuilt** (explicitly noted as missing in `docs/WEB_MONITOR_PROPOSAL.md`). | **Ready (client-side).** Monitor SSE already delivers real-time `state`, `recent` events (`scriptError`, `scriptStopped`, `death`, `connectionLost`, `drop`), and machine warnings; Web Notification API needs zero backend changes. |
| **Phone Discovery & UX** | Subnet LAN scan (`performLanScan`), standalone APK, bottom nav bar | TCP port 8088 scan | QR code pairing (`#key=`) + Tailscale Serve + responsive web UI. No PWA manifest or mobile bottom nav. | **PWA manifest + mobile bottom nav** gives phone home-screen install + thumb ergonomics on both Android and iOS without a separate APK. |

### Turu-Native Strengths to Keep (and Bonus Synergies)

VibeSkua's Android controller does **not** have several things Turu Monitor already excels at — we
must preserve all of these without cluttering the default view:

- **SSE streaming** instead of heavy 2 s polling.
- **Multi-machine aggregation** (`--report-to` / `POST /api/ingest`) across desktops, headless
  Linux VPS farms, Docker containers, and phones.
- **Host & process resource telemetry** (`docs/MONITOR_RESOURCES_PROPOSAL.md`: CPU, RAM, cgroup
  limits, 1-hour memory trace, and "Needs you" health alerts).
- **1-hour wax-dot activity trace** and **6-hour progress history charts**.
- **Script Options form** (`GET/POST /script/options`).
- **Butler synergy (Turu bonus):** `control_api.rs` already implements full `/butler` routes
  (`GET /butler`, `/summon`, `/release`, `/summon-all`, `/release-all`, `/follow`, `/unfollow`),
  which slot naturally into the Fleet view alongside Army controls.
- **Loadouts synergy (`docs/ARMY_EQUIPMENT_PROPOSAL.md` phase 3):** exposing `bot/src/loadouts.rs`
  in the Vault tab completes phase 3 of the Army Equipment proposal at the same time.

### What Not to Copy from VibeSkua

- **No separate Android controller APK.** Turu's web dashboard already runs in any mobile browser
  over LAN or Tailscale Serve and supports iOS, Android, and desktop. Adding a PWA manifest and
  mobile bottom nav achieves the same ergonomics without maintaining a third Android binary.
- **No bloated 2 s status polling.** VibeSkua's `BuildStatusSnapshot()` bundles full active quests,
  pending drops, temp items, options, and 30 chat lines into every 2 s poll. Turu must keep
  `Snapshot` lean (zero extra Flash calls while idle or looking at the roster) and fetch heavy data
  (`inventory`, `quests`, `map`, `chat`, `options`, `scripts`) **only on demand when that tab is
  open** (and stream chat over SSE like `/log/stream`).
- **No implicit sticky "Broadcast" toggle.** VibeSkua's global `X-Skua-Broadcast` header makes it
  easy to accidentally mirror a single-bot action to every tab. Turu's explicit multi-select
  checkboxes + floating bulk bar (enhanced with "Select All / Machine / Group" chips) is clearer
  and safer.
- **No raw LAN port scanning.** Browsers cannot open raw TCP sockets; Turu's Phone QR Code and
  Tailscale Serve links already solve pairing cleanly and securely.
- **No passwords over HTTP.** Account launching reads `accounts.json` names/groups only; passwords
  stay in the OS keychain on the host machine.

---

## Rebranding

### Name Options

| Candidate | Pros | Cons |
|---|---|---|
| **Turu Monitor & Control** *(recommended)* | Directly signals both overnight observation and active remote control; keeps continuity with existing "Turu Monitor" docs and users. | Slightly long for narrow UI chips and phone top bars (use short form **"Monitor & Control"** in Options and collapse the subtitle on `< 640 px`, as `.brand span` already does). |
| **Turu Remote** | Short, echoes VibeSkua Remote, fits every header and chip cleanly. | Undersells local/multi-machine monitoring and resource health alerts. |
| **Turu Deck** | Short, evocative for fleet control. | New jargon to learn; clashes with "Reading the Cloth" tone. |

### Backward Compatibility & Touchpoints

Keep **all internal/machine interfaces unchanged** so existing scripts, systemd units, Docker
Compose files, and tests do not break:

- Keep CLI flags: `--monitor`, `--report-to`, `TURU_MONITOR`, `TURU_REPORT_TO`,
  `TURU_MONITOR_PUSH_KEY`.
- Keep data files & keys: `monitor.json`, `monitor-key`, `monitor-push-key`, `settings.json`
  `monitor_*` fields, `localStorage` keys (`turu-monitor-key`, etc.).
- Keep thread names (`"Turu Monitor ..."`, relied on by `frontend/src/process_memory.rs` and
  `bot/tests/servers.rs`).

Update **user-facing copy and docs**:

- `bot/assets/monitor/index.html` (`<title>`, `.brand` header, PWA manifest `name`/`short_name`)
  and `bot/tests/monitor.rs` (title test).
- `frontend/src/models/application_options.rs` (`Section::Monitor` title `"Monitor & Control"`,
  `"Enable Monitor & Control"`, updated Allow Control description) and
  `egui_ui/src/gui/turu/application_options.rs`.
- `DESIGN.md`, `PRODUCT.md`, `README.md`, `docs/HEADLESS.md`, `docs/WEB_MONITOR_PROPOSAL.md`,
  `docs/STATUS.md`, `docs/UI.md`.

---

## Design & Architecture Principles

### 1. Follow the approved design (`docs/MONITOR_CONTROL_DESIGN.md`)

The owner replaced the Nila look (2026-12-20): the design brief decides colours, sections and
layouts, and `DESIGN.md` records the page as built ("The Official Guide"). Do not port VibeSkua's
neon-green card grid.

- **Calm Roster first:** the default view stays the scannable roster + "Needs you" band + machine
  health strips.
- **Section colours say where you are, state colours how a bot is**, always paired with words.
- **Flat:** no shadows on in-flow sheets, tabular figures, inline 16 px stroke SVG icons.
- **A bot's sections:** `Overview` (with its history) · `Control` (Move, Fight, Game options) ·
  `Vault` (Bag, Bank, Drops, Quests, Loadouts) · `Scripts` (Search & Load, Script Options,
  Scheduler) · `Chat` · `Log` (with its events). A section appears with the milestone that fills it.
- **Phones (`< 760 px`):** the fleet's places along the bottom, and inside a bot its sections there
  instead, with 44 px targets. Built in M0 with the page, not last.
- Every UI milestone should run the Impeccable check (`impeccable context`, then
  `node tools/monitor/detect.mjs`: `docs/MONITOR_CONTROL_DESIGN.md`, "Checking a change")
  and be visually verified at desktop width and phone width (dark + light themes).

### 2. Zero Idle Cost & Remote Transparency

- **Thin `Snapshot`:** only add zero-Flash-cost fields already in `bot.state` (`inCombat`,
  `pendingDrops` count, `schedulerRunning`). Heavy views (`inventory`, `quests`, `map`, `chat`,
  `scripts`, `game/options`) are fetched only when the user opens that tab.
- **Single routing path via `Hub::run`:** every per-bot route added to `hub::allowed_route`
  automatically works across local tabs, desktop process-tab peers, Army child processes, and
  remote machines (`--report-to` via `POST /api/ingest`) with zero per-transport duplication.
- **Read vs. Write separation:** `push.rs` lets `GET` reads through even when `Accept Commands` is
  off, while refusing `POST` writes. Every new read endpoint (`GET /inventory`, `/quests`, `/map`,
  `/chat`, `/game/options`, `/scripts/search`, `/scripts/info`, `/scheduler`, `/butler`, `/drops`,
  `/gear`, `/loadouts`) goes in `allowed_route(false, ...)`; mutations go in
  `allowed_route(true, ...)`.
- **Host capabilities:** `/api/state` gains a `capabilities` object (`canLaunchAccounts`,
  `canFocusTabs`, `canCloseTabs`, `hasArmyQueue`, `allowRawPackets`) so headless servers, Docker
  containers, and older remote machines only show actions they actually support.

### 3. Security and Safety Rules

- **Script path confinement:** `POST /api/bots/<id>/script/load` and `POST .../script/start`
  (with `path`) MUST reject any path outside `<data>/scripts/` (matching the agent-scope check in
  `control_api.rs`), preventing arbitrary filesystem traversal from the browser.
- **No arbitrary code execution:** `/snippet`, `/script/run-source`, and `flash.*` are **never**
  exposed through Monitor & Control.
- **Raw packet sender off by default:** `POST /packet/send` (M6) requires its own dedicated
  `Allow Raw Packets` setting in Options > Application (off by default, separate from `Allow
  Control`), and is refused by reporting machines unless explicitly enabled there too.
- **Script-running guard for gear/bank:** equipping items, loading loadouts, and loading the bank
  follow `docs/ARMY_EQUIPMENT_PROPOSAL.md` Decision 1 — return 409 while a script runs and let the
  UI prompt "Stop script and equip?" (`stop=1`), rather than silently fighting CoreBots.
- **No crowded-server relogin traps:** relogin UI should default to the bot's configured Relogin
  Server or a quiet server picker, never hardcoding Twilly, Artix, or Alteon.
- **Auth unchanged:** every `/api/*` route keeps Bearer key / loopback-host checks, and every
  `POST` keeps `Allow Control` + `Origin` verification.

### 4. Asset Maintainability

`bot/assets/monitor/index.html` is already 1,607 lines (~103 KB). Adding Scripts, Controls, Vault,
Chat, Fleet, and Notifications into one inline file would push it past ~3,500 lines and make diffs
painful. In **M0**, split the source into `bot/assets/monitor/` (`index.html`, `style.css`, and
small ES modules or concatenated JS sections like `api.js`, `roster.js`, `control.js`, `vault.js`,
`fleet.js`, `notify.js`) embedded via `include_str!` and served from `/` + `/assets/...` (still
zero external dependencies, zero CDN, zero build-tool requirement, works 100% offline on a LAN,
and keeps strict CSP `'self'`).

---

## Implementation Milestones

Each milestone is independently useful, testable with `cargo test -p turu_bot` against the fake
Flash host and a local test monitor server, and shippable on its own.

### M0 — Rebrand, Modular Assets, PWA & Capability Plumbing (built 2026-12-20)

> Built with the new page, both layouts, and "No gains" and the true last hour, as the design brief
> asks. `capabilities` has `commands` and `features` (the route groups a Turu takes), not the host
> flags sketched above; each milestone adds its own.

**Goal:** Prepare the foundation and rebrand without changing existing behavior.

- **Rebrand:** Update user-facing copy to **Turu Monitor & Control** (short: **Monitor &
  Control**) across the web page, Options > Application, `DESIGN.md`, `PRODUCT.md`, `README.md`,
  `docs/HEADLESS.md`, `docs/STATUS.md`, and `bot/tests/monitor.rs`.
- **Modular embedded assets:** Split `bot/assets/monitor/index.html` into embedded static files
  (`index.html`, `style.css`, `app.js`, etc.) served by `monitor/server.rs` with strict CSP
  (`default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'`).
- **PWA support:** Add `GET /manifest.webmanifest` and embedded SVG/PNG app icon so phones can
  "Add to Home Screen" with standalone chrome and matching dark/light theme color.
- **Capabilities & route table cleanup:** Add `capabilities` to `/api/state` and refactor
  `hub::allowed_route` into explicit read/write tables with unit tests covering path traversal and
  `Accept Commands = false`.

**Verification:** `cargo test -p turu_bot monitor::`, existing Playwright/manual smoke check of
roster, details, SSE, Script Options, and machine strips unchanged; PWA installs on mobile browser.

---

### M1 — Script Browser, Load/Run & Repository Sync (built 2026-12-20)

> Built for one bot and for a selection. `capabilities.features` gained `scriptLoad`. Two things
> were added: `stop=1` on `/script/load` and `/script/start` (stop what runs first, the playlist
> too, as the page's "Stop and load"), and `confined=1`, which the hub puts on every load, start
> and search it passes on, so each machine checks its own scripts folder. Not built: Turu asking once on the host
> before wider control, which is open for launching (gear and chat need none: M3, M4). The Scheduler
> and Army Queue pickers come with M5.

**Goal:** Eliminate the biggest daily pain point — having to walk back to the PC/SSH to switch
scripts.

- **Backend (`bot/src/control_api.rs`, `bot/src/monitor/{hub,server}.rs`):**
  - Expose read routes: `GET /scripts/search`, `GET /scripts/info`.
  - Expose control routes: `POST /script/load` (confined to `<data>/scripts/`), `POST /script/start`
    accepting `{path, download, options, resetOptions}` (confined to `<data>/scripts/`), and
    `POST /scripts/refresh` (triggers `ScriptRepo` ETag index refresh, respecting shared-job locks).
- **Web UI:**
  - Reusable **Search Scripts** picker component (used everywhere a script is chosen: single bot,
    bulk load, and M5's Scheduler / Army Queue): search box, category chips derived from the index
    folders, status filter (All / Downloaded / Outdated / Local), sort (Name / Updated / Size),
    "Refresh Index" button.
  - Bot detail **Scripts** tab combining: currently loaded script bar, **Change / Load Script**
    (opens Search Scripts picker with Load vs Load & Start, auto-downloading missing scripts +
    deps), and the existing **Script Options** form underneath.
  - Bulk selection bar: **Load Script** (opens Search Scripts picker, loads onto all selected
    bots).

**Verification:** Unit tests for path-confinement rejection (`../`, absolute outside `scripts/`),
mock-repo search + download + start over both local tab and `ReportTo` remote push, and manual
check loading/starting a script from a phone.

---

### M2 — Direct Bot Controls: Navigation, Combat & Live Game Options (built 2026-12-20)

> Built for one bot (`bot/assets/monitor/control.js`) and, for the moves and two options, for a
> selection. `capabilities.features` gained `goto` (jump, go to a player, rest), `fight` and
> `gameOptions`; a Turu without them keeps Join, House and Auto Attack. What differs from the text
> below, or wasn't settled in it:
>
> * **Ten more options, not nine.** The design says ten; the tenth is Aggro Monsters, our choice.
>   `POST /game/options` from a monitor takes these fifteen only, Walk Speed 1 to 100 and Set FPS 0
>   to 240 (`OPTION_SWITCHES`, `OPTION_NUMBERS` in `hub.rs`, which a test keeps in step with the page).
> * **Own routes, no `POST /call`**: `/map/jump`, `/player/rest`, `/combat/attack`,
>   `/combat/cancel-target`, `/combat/exit`, `/skills/bar` and `/skills/use` (`bot/src/by_hand.rs`).
>   `/call` never passes through a monitor. `GET /map` passes without `items`, which can download.
> * **An attack or a skill that didn't happen says why**: 200 with `attacked` or `used` false, a
>   `reason` and a `message`.
> * **Options changed here aren't saved to disk**: they last until that Turu closes, and the page says so.
> * The selection's More menu also has Relogin, Auto Attack, Stop auto and Forget.
>
> Known limits: the game takes a monster's map ID and its monster ID alike, so with two in a cell
> whose numbers cross it may attack the other (the answer's `target` is what it did attack); the
> mana check multiplies the cost by the class's `$cmc`, which wasn't compared with the game's own
> sum on a live account; `used: true` means the game took the press, not that the skill hit.

**Goal:** Give full hands-on control over a bot's location, combat, and runtime toggles.

- **Backend (`bot/src/control_api.rs`, `bot/src/monitor/{hub,server,snapshot}.rs`):**
  - Add zero-Flash-cost `inCombat: bool` and `pendingDrops: usize` to `Snapshot` (read from
    `bot.state` / cached state).
  - Add thin control API routes (or `POST /call` pass-throughs scoped cleanly for monitor):
    - Navigation: expose `GET /map` (cells + monsters + players), `POST /player/goto`, `POST /map/jump`
      (or `POST /map/join` with `pad`), `POST /player/rest`.
    - Combat: `POST /auto/hunt`, `POST /combat/attack` (monster name/id or `*`),
      `POST /combat/cancel-target`, `POST /combat/exit`, `POST /skills/use?index=1..5` (calling
      `api::skills::use_skill`).
    - Options: expose `GET /game/options` and `POST /game/options`.
- **Web UI:**
  - Bot detail **Control** tab with three clean sections:
    1. **Navigation:** Join Map (`map-room`, `cell`, `pad`), Jump to Cell (dropdown populated from
       `GET /map`'s `cells` + pad), Goto Player, House, Rest.
    2. **Combat:** Live target HP meter, monster dropdown from `GET /map`, Attack / Cancel Target /
       Leave Combat, Auto Attack / Auto Hunt, and a compact Skill `1`–`5` action bar.
    3. **Game Options:** Instant toggles for the top 5 daily switches (Lag Killer, Auto Relogin,
       Infinite Range, Headless Mode, Streamer Mode) plus an expandable "More options" group (Skip
       Cutscenes, Disable FX, Hide Players, Magnetise, Attack Without Target, Disable Collisions,
       Rest Packets, Walk Speed, Set FPS).
  - Bulk selection bar: add **Join Map**, **Goto**, **Headless On/Off**, and **Lag Killer On/Off**.

**Verification:** `cargo test -p turu_bot` covering all new routes (including `%`/control-char
rejection, invalid skill index `0`/`6`, offline/not-logged-in 409s), remote relay test via
`POST /api/ingest`, and live check on a test account (e.g. "Questwalker" on Twig).

---

### M3 — Vault: Inventory, Bank, Loadouts, Pending Drops, Temp Items & Quests (built 2026-12-20)

> Built for one bot (`bot/assets/monitor/vault.js`, `bot/src/vault.rs`) and, for Equip loadout, for a
> selection. What differs from the text below, or wasn't settled in it:
>
> * **No question before it applies.** The one-time ask settled with the design was built and taken out
>   again (owner, 2026-12-20): a loaded script could change all of this already, and without a window
>   nobody saw the question. Allow Control and Accept Commands cover it, and their descriptions say
>   so; the release notes must too. `capabilities.features` gained `vault`.
> * **Quests by ID are looked up first** in the game's quest data, on the page and again in the bot
>   (`known=1` for Repeat): the server disconnects a character that asks for one that doesn't exist.
> * **Stopping a script is asked in the row**, and stops a running playlist too.
> * **Reject All names what was shown** (`ids`), so what fell since stays.
> * **Save current asks before it replaces** a loadout of that name. Loadouts for every account are
>   in `<data>/loadouts-army.json`; an account's of the same name wins. The Loadouts window and the
>   page change the files one at a time, each from what's on disk.
> * **Deposit AC Misc** banks at most 20 items a press, and says how many are left.
> * Also `POST /quest/unregister`, for what the page says repeats by itself.
> * The bulk summary of missing items is in the dialog, before it's sent, and per bot in the bar's list.
>
> Not done of `docs/ARMY_EQUIPMENT_PROPOSAL.md`'s phase 3: enhancements, and editing a loadout's items
> on the page.
>
> Known limits: not tried on a live account, so the timings of loading a bank and equipping are those
> of the gear code it shares; a bank that wasn't loaded this session shows wearable items only.

**Goal:** Full item, gear, drop, and quest management from the browser — also completing Phase 3 of
`docs/ARMY_EQUIPMENT_PROPOSAL.md`.

- **Backend (`bot/src/control_api.rs`, `bot/src/monitor/{hub,server}.rs`):**
  - Expose read routes: `GET /inventory`, `GET /gear`, `GET /quests`, `GET /drops` (pending drop
    stack + pickup/reject-else config), and `GET /loadouts` (account + army + CBO role loadouts
    from `bot/src/loadouts.rs`).
  - Expose control routes:
    - Bank & Gear: `POST /bank/load`, `POST /equip` (supports `stop=1`), `POST /inventory/to-bank`,
      `POST /bank/to-inventory`, `POST /bank/deposit-ac-misc`, `POST /loadout/equip`,
      `POST /loadout/save`.
    - Drops: `POST /drops/pickup`, `POST /drops/pickup-all`, `POST /drops/reject-all`.
    - Quests: `POST /quests/complete`, `POST /quests/accept`, `POST /quests/abandon`,
      `POST /quest/register`.
- **Web UI:**
  - Bot detail **Vault** tab with 4 sub-tabs (a segmented control with item counts):
    1. **Bag:** search, category chips (All, Weapons, Classes, Armors, Helms, Capes, Pets, Misc, AC,
       Equipped), sort, per-item **Equip** and **To Bank** buttons, plus a quick **Loadouts** strip
       (Account / Army / CoreBots role sets) and "Deposit AC Misc" action.
    2. **Bank:** persistent **Load Bank** button with `bankAsOf` timestamp, same search/category
       filters, per-item **Withdraw** and **Equip** (auto-withdraws) buttons. If a script is
       running, prompt with Turu's explicit "Stop script & proceed?" confirmation (`stop=1`).
    3. **Drops & Temp:** live pending drops with **Pickup** / **Pickup All** / **Reject All**, plus
       Temp Inventory items (`qty / max`).
    4. **Quests:** active quests showing ID, name, requirement progress (`have / req`, `(Temp)`
       marker), completable dye (`jade`), and **Complete** / **Abandon** buttons, plus a quick
       "Accept / Register Quest by ID" input.
  - Bulk selection bar: **Equip Loadout** (with "Stop running scripts first" checkbox and per-bot
    missing-item summary toast).

**Verification:** `cargo test -p turu_bot` covering equip/bank refusal under running script vs
`stop=1`, drop pickup/reject, quest complete/abandon, loadout listing/equip; live in-game check
verifying bank load and equip timings.

---

### M4 — Live In-Game Chat & Browser Notifications (built 2026-12-20)

> Built for one bot (`bot/assets/monitor/chat.js`, `notify.js`, `news.js`, `sw.js`). What differs
> from the text below, or wasn't settled in it:
>
> * **No question before it applies**, as for M3: a loaded script can already talk
>   (`bot.send.chat`). Allow Control and Accept Commands cover speaking, and their descriptions say
>   so; the release notes must too. `capabilities.features` gained `chat`.
> * **Not for the agent token.** `POST /chat/send` is for the owner's token and the monitor.
> * **A line isn't shown until the game shows it.** The server answers no line it dropped, so after
>   ten seconds without it the page says the likely reason (no party, player offline).
> * **One line a second** of those said from here (a script's own lines don't count): the next waits, and
>   a third gets 429.
> * **The stream's first event has every kept line**, so a page that reconnects replaces its list.
> * **Notifications are told once**: by `seq` and time (numbers start over with the bot's Turu), and
>   what was there when the page opened is never told. What you stop or log out from the page isn't
>   told either, for 30 s. "No gains" was added, and Not responding and an offline bot count as
>   disconnected. Death and drops are off at first.
> * **The per-bot Mute** is a bell in the bot's header (there's no bot More menu yet) and in the panel.


**Goal:** Real-time communication and proactive alerting when running unattended.

- **Backend (`bot/src/control_api.rs`, `bot/src/monitor/{hub,server}.rs`):**
  - Expose `GET /chat`, `GET /api/bots/<id>/chat/stream` (SSE streaming new chat lines, mirroring
    `/log/stream`), and `POST /chat/send` (accepting `{channel: "zone"|"party"|"guild"|"whisper",
    to?, text}` or `/p ` / `/g ` / `/w <user> ` shorthand, routed through `bot/src/chat.rs`
    escaping and rate limiting).
- **Web UI — Chat:**
  - Bot detail **Chat** tab: channel selector (`Zone`, `Party`, `Guild`, `Whisper`), live SSE feed
    with channel badges and timestamps, Enter-to-send composer. When `available == false`, show a
    clear empty state explaining chat requires a packet-capable host.
- **Web UI — Notifications (completing `docs/WEB_MONITOR_PROPOSAL.md` Phase 3):**
  - Notifications settings dialog (bell icon in top bar):
    - Enable browser notifications (requests `Notification.requestPermission()`), **Test
      Notification** button.
    - Trigger checkboxes (global default + per-bot overrides + per-bot **Mute**):
      1. **Script Stopped / Error**
      2. **Player Defeated (Death)**
      3. **Disconnected / Logged Out**
      4. **Item Dropped** (all drops or matching a watch filter)
      5. **Machine Health Warning** (low memory / container limit / growth / sustained high CPU)
    - Persisted in `localStorage`; deduplicated by event `seq` so reconnects never replay old
      alerts.

**Verification:** Unit tests for `/chat/send` escaping, splitting, whisper validation, and
`Accept Commands = false` blocking sends while still allowing chat reads; manual browser test of
live chat stream and notification triggers (including muted bot).

---

### M5 — Fleet Orchestration: Account Launcher, Scheduler, Army Queue, Butler & Tab Lifecycle (built 2026-12-20)

> Built across `bot/src/monitor/host.rs`, `shell/src/desktop.rs`, `app/src/shell.rs`, and
> `bot/assets/monitor/` (`launch.js`, `queue.js`, `butler.js`, `scheduler.js`). `capabilities`
> gained `canLaunchAccounts`, `canFocusTabs`, `canCloseTabs`, `hasArmyQueue`, and `features`
> gained `scheduler` and `butler`. What differs from the text below, or wasn't settled in it:
>
> * **Five fleet places in the top/bottom bar**: `Bots`, `Launch`, `Army Queue`, `Butler`,
>   `Machines`, matching `docs/MONITOR_CONTROL_DESIGN.md`. On hosts without a desktop shell
>   (headless servers), `Launch` and `Army Queue` show a clear one-line explanation.
> * **Host-level Search Scripts** (`/api/host/scripts/search`, `/info`, `/refresh`) lets Army Queue
>   choose squad and member scripts even when zero bots are online.
> * **Confinement on playlists and Army Queue**: `/scheduler/add`, `/scheduler/load`,
>   `/scheduler/save`, and `/api/host/army-queue/step-script` enforce scripts-folder and
>   playlists-folder confinement (no traversal, symlinks, or hidden `.agent` folders).
> * **Per-bot lifecycle** lives in the bot header's More menu (`Show on PC`, `Restart client`,
>   `Close tab`/`Close client`, `Mute notifications`, `Forget`); `Close` refuses the last tab.
>
> Known limits: not yet tried on a live game account or a real phone; closing or launching tabs on
> a desktop shell was verified with unit tests and the demo.

**Goal:** Full multi-account orchestration from the browser (parity with VibeSkua's Army Command
Deck + Manager Queue, plus Turu's Butler).

- **Backend (host hooks on `Hub` + `shell/src/desktop.rs` + `frontend/src/turu.rs`):**
  - **Account Spawner (`GET /api/host/accounts`, `POST /api/host/accounts/launch`):**
    - Reads saved accounts (username, display name, tags, groups — never passwords) from
      `accounts.json`.
    - Launches a single account or a group via the host's existing launch path (desktop shell tab /
      Army process; disabled cleanly on headless hosts without keychain credentials via
      `capabilities.canLaunchAccounts`).
  - **Tab & Process Lifecycle (`POST /api/bots/<id>/focus`, `/close`, `/restart`):**
    - Desktop shell hooks to switch/focus a tab's window (`focus`) or close a tab (`close`); Army
      hooks to `close` or `restart` a launched child process.
  - **Per-Bot Scheduler (`GET /scheduler`, `POST /scheduler/add|remove|move|rename|clear|load|save|start|stop`, `GET/POST /scheduler/options`):**
    - Already implemented in `control_api.rs`; wire into `hub::allowed_route`.
  - **Army Queue (`GET /api/host/army-queue`, `POST /api/host/army-queue/start|pause|resume|stop|step-script`):**
    - Expose `bot/src/army/queue.rs` `QueueRunner` state, squad steps, presets, and script
      assignment (using the shared Search Scripts picker).
  - **Butler (`GET /butler`, `POST /butler/summon|release|summon-all|release-all|follow|unfollow`):**
    - Already implemented in `control_api.rs`; wire into `hub::allowed_route`.
- **Web UI:**
  - Top-level **Fleet** view (beside `Bots | Scripts | Accounts | Resources`):
    - **Saved Accounts & Groups** launcher (one-tap Launch Account / Launch Group, shows which are
      already online).
    - **Army Queue** panel (squad list, per-step status, assign script via Search Scripts, Start /
      Pause / Stop).
    - **Butler** panel (online Butler accounts, Summon / Release / Summon All / Follow).
    - Quick-select helpers in Roster (`Select All`, `Select Machine`, `Select Group`).
  - Bot detail **Scripts** tab gains a **Scheduler** sub-tab (view/edit playlist, queue script via
    Search Scripts picker, start/stop playlist).
  - Bot detail header gains **Focus on PC** (desktop tabs), **Restart** (Army clients), and
    **Close** (with confirmation).

**Verification:** Unit tests in `turu_bot` and `turu_shell` (fake clients) for account list redaction
(verifying no passwords appear), focus/close/restart actions, scheduler CRUD, Army Queue state &
controls, and Butler routes; manual multi-tab + Army check on desktop.

---

### M6 — Mobile Navigation & Opt-In Power-User Tools (built 2026-12-20)

> Built across `bot/src/control_api.rs`, `bot/src/settings.rs`, `bot/src/updates.rs`,
> `bot/src/monitor/{host,hub,push,server}.rs`, `frontend/src/models/application_options.rs`,
> `frontend/src/turu.rs`, `protocol/src/bin/turu_headless.rs`, and `bot/assets/monitor/`
> (`api.js`, `app.js`, `control.js`, `index.html`, `style.css`, plus `"err"` classification in
> `commands.js`, `launch.js`, `queue.js`, `butler.js`, `scheduler.js`, `notify.js`).
> `capabilities` gained `allowRawPackets` (always `false` unless both `Allow Control` /
> `Accept Commands` and `Allow Raw Packets` are enabled), and `update` gained `canInstall` and
> `install` state. What differs from the text below, or wasn't settled in it:
>
> * **Single `Allow Raw Packets` setting** (`monitor_allow_raw_packets`, off by default) governs
>   both the local monitor server and reporting machines (`push.rs`), requiring `Allow Control` on
>   the hub and `Accept Commands` + `Allow Raw Packets` on the reporting machine. Never exposed to
>   the agent MCP token.
> * **Host-level self-update (`POST /api/host/update`)** updates the host serving Monitor & Control
>   (refusing nightly, `turu-headless`, already-busy installs, and running local scripts/playlists
>   unless `?stop=1` is confirmed). On viewports `<= 1300 px`, the update link and Install button
>   move into the top-bar menu so the 5 fleet tabs never overflow.
> * **Diagnostics drawer (`Recent commands`)** live-updates while open with SSE status, reconnect
>   count, host version/uptime, `All` / `Errors` / `Connection` filters, `Clear`, Streamer Mode
>   blurring of `?query` parameters, and one-tap structured `Copy report`.
>
> Known limits: not yet tried on a live game account, a real phone, or an actual self-update
> restart on a release binary; verified with unit/integration tests and the demo.

**Goal:** Polish phone ergonomics and optionally cover the remaining power-user features.

- **Mobile bottom navigation (`< 760 px`) (built in M0, as the design brief lays it out):** Persistent thumb-friendly bottom bar (`Bots`, `Fleet`,
  `Control`, `Vault`, `Scripts`) with an active-bot pill switcher in the top bar (matching VibeSkua
  Android's quick-switch ergonomics on phones while keeping the desktop layout untouched).
- **Opt-in Raw Packet Sender:** New `Allow Raw Packets` toggle in Options > Application (off by
  default, requires `Allow Control` too). When on, adds a collapsed "Raw Packet" section under
  Control (`send.packet` / `send.clientPacket`) with server/client selector and recent history.
- **Connection & Command Log drawer:** Small diagnostics sheet showing SSE connection state,
  reconnects, and recent API command results/errors (equivalent to VibeSkua Android's App Logs
  dialog) with one-tap copy for bug reports.
- **Self-update action (headless):** Where `POST /update` is supported (non-nightly, non-`turu-headless`),
  offer an "Install update" button next to the existing "Update to X.Y.Z" chip with confirmation.

---

## Open Decisions

Settled with the design (2026-12-20): 1, the name is Turu Monitor & Control; 2, one Allow Control
switch, with a one-time ask on the host before the new powers apply (not for gear and quests: M3); 3, raw packets behind their own
switch, off by default; 4, M0, M1, M2, then M3 to M6.

1. **Final name:** Confirm **Turu Monitor & Control** (short: **Monitor & Control** in Options), or
   prefer **Turu Remote**?
2. **Allow Control default & granularity:** Today `Allow Control` is **on by default** for basic
   actions (start/stop/pause/relog/join). Once M1–M5 add loading arbitrary scripts from `scripts/`,
   equipping/banking items, sending chat, and launching saved accounts, should `Allow Control` stay
   one switch (with `Allow Raw Packets` as the only separate opt-in), or split into `Allow Control`
   and `Allow Account Launch / Destructive Actions`?
3. **Raw Packet Sender:** Include behind an opt-in `Allow Raw Packets` switch (M6), or skip
   entirely in the web UI (leaving packet injection to desktop Diagnostics > Spammer)?
4. **Milestone order:** Start with **M0 -> M1 -> M2** (rebrand/modular assets -> Script Browser ->
   Direct Controls/Options), or pull **Vault (M3)** or **Notifications (M4)** earlier?
