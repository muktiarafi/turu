# Proposal: Rewriting Turu Monitor & Control in Svelte 5

Status: **built (2026-12-24); Phases 0–5 complete** (targeting the `0.5.0` beta cycle).
Builds on `docs/MONITOR_CONTROL_PROPOSAL.md` (M0–M6 built), `docs/MONITOR_CONTROL_DESIGN.md`
("The Official Guide"), `DESIGN.md`, and `docs/HOST_SWF_PROPOSAL.md` (the prebuilt embedded-asset
pattern used by `host/` → `bot/assets/turu.swf`).

## Summary

Turu Monitor & Control started in `docs/WEB_MONITOR_PROPOSAL.md` as a single-file, read-only status
page (~1,000 lines). Through M0–M6 of `docs/MONITOR_CONTROL_PROPOSAL.md`, it grew into a full
remote-control SPA: **20 native ES modules (~5,150 lines of JS)** plus `style.css` (~690 lines)
and `index.html`, spanning 5 fleet views, 6 per-bot sections, 7 dialogs, 5 popovers, dual
desktop/phone layouts, SSE streams, on-demand reads, inline row confirmations, and bulk fleet
orchestration.

At that scale, the vanilla-JS architecture has started carrying its own hand-rolled framework:

- A custom DOM-morphing patcher (`patch()`, `data-key`, `data-live`, `data-keep` in
  `bot/assets/monitor/ui.js`) to survive 1-second SSE refreshes without losing focus or input state.
- Manual stale-response cancellation (`turn` counters and `now` snapshots in `vault.js` and
  `control.js`).
- Manual HTML string concatenation with manual `esc()` escaping on every untrusted remote string.
- No static type checking across the Rust ↔ Web API boundary (only runtime defensive coercions and
  `the_page_agrees_with_the_hub` in `bot/src/monitor/hub.rs` slicing `const <NAME> = ...;` JSON out
  of `control.js` and `model.js`).
- 21 separate JS files fetched over HTTP/1.1 (`hyper::server::conn::http1`) on cold mobile loads.

With `0.5.0` beta opening the door to much richer Monitor & Control capabilities (visual loadout
and CoreBots editors, drag-and-drop playlists/Army Queue, a web Live Cockpit grid, fleet-wide daily
tracking, virtualized cross-account vault search, and `turu-mcp` agent telemetry), this proposal
lays out a clean rewrite of the web frontend to **Svelte 5 + TypeScript + Vite**, while preserving
Turu's **zero-Node Rust builds**, **strict CSP**, **visual design**, and **existing backend API**.

---

## Goals & Non-Negotiable Constraints

### Goals

1. **Full feature and design parity first.** Reproduce every view, state, keyboard shortcut,
   notification rule, and desktop/phone layout of M0–M6 before landing new `0.5.0` UI features.
2. **Eliminate hand-rolled UI plumbing.** Replace string templates, `patch()`, `data-keep` hacks,
   manual `esc()`, and `turn` counters with Svelte 5 runes (`$state`, `$derived`, `$effect`),
   component lifecycles, `AbortController`, and automatic escaping.
3. **End-to-end type safety.** Strict TypeScript for all API payloads, store state, and components,
   plus a shared contract file replacing JS text-slicing in `bot/src/monitor/hub.rs`.
4. **Faster mobile cold load & smoother dense updates.** Bundle the 20 ES modules into one minified
   `app.js` and one `style.css`, updating individual DOM nodes directly on 1 s SSE ticks.
5. **Unlock complex `0.5.0` features cleanly.** Provide a maintainable component foundation for
   editors, virtualized tables, charts, and multi-bot live views.

### Non-Negotiable Constraints

1. **Zero-Node Rust builds across every target.** `cargo build`, `turu-headless`, `Dockerfile`,
   `Dockerfile --target protocol`, Android (`android/`), and Turu Mas (`air/`) must never require
   Node or npm. We follow the exact pattern established by `host/` (`host/as3/` →
   `bot/assets/turu.swf`, checked by `cargo run -p turu_host -- --check` in CI): commit
   deterministic built assets into `bot/assets/monitor/` and verify they match source in CI.
2. **Strict CSP (`PAGE_POLICY` in `bot/src/monitor/server.rs`).** Keep:
   ```text
   default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self';
   img-src 'self' data:; manifest-src 'self'; connect-src 'self';
   base-uri 'none'; form-action 'none'; frame-ancestors 'none'
   ```
   No inline `<script>`, no `<style>`, no `style="..."` HTML attributes, no `eval`/`new Function`,
   and no `http://` URLs inside shipped JS/CSS (`serves_the_pages_files` in `bot/tests/monitor.rs`
   continues to enforce this on every build).
3. **Zero idle cost & unchanged backend contract.** Keep `Snapshot` lean, never poll unopened
   sections, keep `Hub::run` routing and `Accept Commands` read/write separation unchanged. No
   breaking changes to `/api/*` routes.
4. **Design system & URL/storage compatibility.** Keep **The Official Guide** (`DESIGN.md`,
   `docs/MONITOR_CONTROL_DESIGN.md`), Archivo variable font, `#/` and `#/bot/<id>/<section>` hash
   routes, `#key=` fragment pairing, `manifest.webmanifest`, `sw.js`, and all `localStorage` keys
   (`turu-monitor-*`).
5. **100% offline LAN operation.** No CDN, no external fonts, no runtime network fetches outside
   Turu's own `/api/*` and `/assets/*`.

### Non-Goals

- **No SvelteKit / SSR.** Turu's embedded `hyper` server serves static files and JSON/SSE APIs;
  plain Svelte 5 + Vite SPA mode is all we need.
- **No Tailwind or CSS-in-JS.** Keep the existing flat semantic CSS custom properties from
  `DESIGN.md` and `style.css`, split cleanly into global tokens + scoped component `<style>`
  blocks extracted into a single `style.css`.
- **No History API path routing (`/bot/...`).** Hash routing (`#/bot/...`) keeps `#key=` purely
  client-side (never logged by reverse proxies or Tailscale Serve) and keeps `server.rs` free of
  catch-all HTML fallbacks that can mask 404s on `/api/*` or `/assets/*`.

---

## Architecture & Toolchain

### Stack

| Layer | Choice | Why |
|---|---|---|
| Framework | **Svelte 5** (runes mode) | Compiles templates to direct DOM mutations (no VDOM), tiny runtime (~15–25 KB gzipped), strict-CSP compatible, automatic XSS escaping, first-class `$state`/`$derived`/`$effect`. |
| Language | **TypeScript 5.9** (`strict: true`) | Matches the version already used by `scripts/` in CI; catches API and state bugs at build time. |
| Bundler | **Vite 8** (static build, Rolldown + LightningCSS) | Fast HMR with `/api/*` proxy for dev; deterministic single-chunk output for embedding. |
| Type & lint checks | `svelte-check` + `tsc --noEmit` | Verifies `.svelte` templates and `.ts` modules together. |
| Unit tests | **Vitest** | Runs pure TS logic (`news.ts`, router, formatters, model predicates) cleanly in Node 22. |
| Visual / a11y checks | `tools/monitor/detect.mjs` (existing) | Unchanged Impeccable + headless Chrome verification across all 38 views, 1440×900 & 390×844, light & dark. |

### Repository Layout

```text
monitor_ui/                        # Svelte 5 + TypeScript source (new)
  package.json                     # scripts: dev, build, check, test, check:bundle
  package-lock.json                # pinned lockfile
  static-assets.json               # shared map of the 9 static served routes in bot/assets/monitor/
  vite.config.ts                   # deterministic output (dist/ in Phases 0-4, ../bot/assets/monitor/dist/ in Phase 5)
  svelte.config.js
  tsconfig.json                    # browser src/ and tests/
  tsconfig.node.json               # Node config (vite.config.ts)
  scripts/
    check-bundle.mjs               # verifies determinism, CSP invariants, and served-route reachability
  src/
    main.ts                        # mounts App.svelte onto #app
    App.svelte                     # top bar, stage, bottom nav, dialogs, popovers, toasts
    styles/
      tokens.css                   # DESIGN.md light/dark palette, Archivo @font-face, typography
      base.css                     # reset, buttons, dialogs, menus, focus rings, reduced motion
    lib/
      types.ts                     # typed /api/state, Snapshot, Control, Vault, Chat, Host replies
      api.ts                       # fetch + Bearer auth + /api/events SSE + /log/stream + /chat/stream
      state.svelte.ts              # reactive SSE state store, streamer mode, derived fleet views
      router.svelte.ts             # #/... hash router, #key= pairing, unsaved-options leave guard
      commands.svelte.ts           # per-bot & bulk command runner, 3 s slow-remote timer, journal
      model.ts                     # pure predicates (applies, can, inGame, readOnly, scriptRuns, ...)
      news.ts                      # pure notification diff engine (migrated from bot/assets/monitor/news.js)
      notify.svelte.ts             # Web Notification API + service worker bridge
      format.ts                    # fmt, brief, plural, clock, short, exact, span, store
    components/
      Icon.svelte                  # <svg class="i"><use href="#i-{name}"/></svg>
      Bar.svelte                   # CSP-safe SVG progress bar (<rect width={w}>)
      Sparkline.svelte             # 1 h / 6 h / machine memory SVG charts
      Who.svelte                   # streamer-mode blur wrapper
      ConfirmDialog.svelte         # reusable <dialog> confirmation
      FillDialog.svelte            # reusable <dialog> multi-field form
      ToastStack.svelte
      ScriptPicker.svelte          # shared Search Scripts picker (bot, bulk, playlist, Army Queue)
      StartOptionsDialog.svelte    # pre-start Script Options prompt
      NotificationsDialog.svelte
      DiagnosticsDialog.svelte     # Recent commands + live SSE status
      KeyDialog.svelte
    views/
      fleet/
        NeedsBand.svelte           # "Needs you" trouble banner
        RosterView.svelte          # Status / Accounts / Totals tables + phone list
        BulkBar.svelte             # selection bar + live command progress + Retry
        LaunchView.svelte          # saved accounts & groups launcher
        QueueView.svelte           # Army Queue steps, presets, controls
        ButlerView.svelte          # Butler roster, summon/release/follow
        MachinesView.svelte        # host CPU/RAM, container cgroups, 1 h memory traces
      bot/
        BotWorkspace.svelte        # coloured header band, run strip, 6-tab edge/bottom index
        OverviewSection.svelte     # vitals, target, 1 h / 6 h charts, counters, process
        ControlSection.svelte      # Move, Fight + Skills 1-5, 15 Game Options, opt-in Raw Packet
        VaultSection.svelte        # Bag, Bank, Loadouts, Drops & Temp, Quests
        ScriptsSection.svelte      # loaded script + Script Options + Scheduler playlist
        ScriptOptionsForm.svelte   # typed Script Options editor
        SchedulerPanel.svelte      # playlist CRUD & run controls
        ChatSection.svelte         # live SSE chat feed + channel composer
        LogSection.svelte          # Events, Script log, Debug log streams
  tests/
    news.test.ts                   # migrated from tools/monitor/news.test.mjs
    router.test.ts
    model.test.ts

bot/src/monitor/contracts.json     # shared UI/Rust contract (OPTION_SWITCHES, OPTION_NUMBERS, FEATURES, FEATURES_BEFORE)
bot/assets/monitor/                # static assets kept in place (zero duplication)
  sw.js
  manifest.webmanifest
  archivo.woff2
  archivo-OFL.txt
  icon.svg, icon-192.png, icon-512.png, icon-maskable-512.png, icon-apple-180.png
  dist/                            # deterministic compiled output committed at Phase 5 cutover
    index.html
    assets/app.js
    assets/style.css
```

### Shared Rust ↔ UI Contract (`bot/src/monitor/contracts.json`)

Today, `the_page_agrees_with_the_hub` in `bot/src/monitor/hub.rs` reads
`bot/assets/monitor/control.js` and `model.js` as raw text and slices `const <NAME> = <JSON>;`
out of them (`DAILY`, `MORE`, `NUMBERS`, `BEFORE`). That breaks once JS is compiled and minified.

Instead, move those shared definitions into one static JSON file — `bot/src/monitor/contracts.json`:

- **Rust (`bot/src/monitor/hub.rs`)** validates `OPTION_SWITCHES`, `OPTION_NUMBERS`, `FEATURES`,
  and `FEATURES_BEFORE` directly against `include_str!("contracts.json")` in
  `contracts_agree_with_the_hub` (with `#[serde(deny_unknown_fields)]`), with zero JS parsing.
- **Svelte (`monitor_ui/src/lib/contracts.ts`)** imports `../../../bot/src/monitor/contracts.json`
  directly and pairs it with a literal `HUB_FEATURES` tuple checked in `tests/contracts.test.ts` so
  `HubFeature` stays a strict literal union instead of widening to `string`.

Both sides compile against the exact same source of truth.

### Deterministic Build & Embedding (`bot/src/monitor/server.rs`)

Vite's build configuration emits fixed, unhashed filenames (`index.html`, `assets/app.js`,
`assets/style.css`) with `base: "/"` and `publicDir: false` (shared static assets stay in
`bot/assets/monitor/` without duplication, served during `vite dev` via a local middleware reading
`static-assets.json`; a post-build plugin prepends the Archivo SIL OFL 1.1 banner and
`url(/assets/archivo-OFL.txt)` to `assets/style.css` after LightningCSS strips comments):

```ts
// monitor_ui/vite.config.ts
export default defineConfig({
  plugins: [svelte(), turuStaticAssetsPlugin(), preserveFontLicensePlugin()],
  base: "/",
  publicDir: false,
  build: {
    outDir: "../bot/assets/monitor/dist",
    emptyOutDir: true,
    cssCodeSplit: false,
    assetsInlineLimit: 0,
    modulePreload: false,
    sourcemap: false,
    rollupOptions: {
      output: {
        entryFileNames: "assets/app.js",
        chunkFileNames: "assets/[name].js",
        assetFileNames: (info) =>
          info.names?.some((name) => name.endsWith(".css"))
            ? "assets/style.css"
            : "assets/[name][extname]",
        manualChunks: undefined,
      },
    },
  },
});
```

Key properties of this output:

1. **Fixed `ASSETS` list in `bot/src/monitor/server.rs` (at Phase 5 cutover).** Instead of 29
   entries (21 `.js` files + CSS + font + icons + `sw.js`), `server.rs` embeds 10 fixed entries
   (`dist/assets/app.js`, `dist/assets/style.css`, plus the 8 static entries in `bot/assets/monitor/`),
   alongside `dist/index.html` (`PAGE`) and `manifest.webmanifest` (`MANIFEST`).
2. **Strict CSP guaranteed.**
   - `index.html` mounts `<div id="app"></div>` and contains only
     `<link rel="stylesheet" ... href="/assets/style.css">` and
     `<script type="module" ... src="/assets/app.js"></script>` (the SVG `<symbol>` sprite is
     rendered by `IconSprite.svelte` inside `#app`, with no `<style>` or `<script>`).
   - No `style="..."` attributes are generated anywhere; progress bars continue to use SVG `<rect>`
     in `Bar.svelte`, and dynamic layout states use CSS classes or `data-*` attributes.
   - During Phases 0–4, `monitor_ui/scripts/check-bundle.mjs` enforces the strict CSP, offline, and
     served-route reachability invariants:
     - no `<style`, inline `style=`, or inline `<script>` body in `index.html`,
     - no `style="` in `app.js`, `style.css`, or `manifest.webmanifest`,
     - no `http://` in `style.css` or `manifest.webmanifest`, and in `app.js` only the four exact
       W3C DOM XML namespace identifiers required by `createElementNS`/`setAttributeNS` in Svelte
       5's runtime (`http://www.w3.org/1999/xhtml`, `http://www.w3.org/1999/xlink`,
       `http://www.w3.org/2000/svg`, `http://www.w3.org/1998/Math/MathML`),
     - every referenced asset resolves to an explicitly served route and is non-empty.
   - At Phase 5 cutover, `serves_the_pages_files` in `bot/tests/monitor.rs` is updated with the
     same 4-namespace allowlist for `.js` files (matching its existing `.svg` exception) so Rust
     integration tests enforce the exact same guarantee against the live HTTP server.
3. **Deterministic across platforms.** Disable source maps in committed artifacts and verify
   `npm run build` produces byte-identical output on macOS and Linux (same pinned Vite/Svelte
   versions in `package-lock.json`).
4. **Optional compression follow-up.** Once bundled into a single `app.js` + `style.css`, `server.rs`
   can optionally serve pre-compressed `.gz` / `Content-Encoding: gzip` with `Cache-Control:
   no-cache` + `ETag` (derived from `env!("TURU_VERSION")` or asset hash) for instant mobile loads
   over Tailscale.

### Local Development Workflow

During UI development, Vite runs a local dev server with HMR and proxies `/api/*` to either a live
Turu instance (`turu --monitor=127.0.0.1:9021`) or the fake-data demo server
(`cargo run -p turu_bot --example monitor_demo`):

```bash
# Terminal 1: start demo server with realistic bots & events
cargo run -p turu_bot --example monitor_demo -- --port 9021 --eventful

# Terminal 2: start Svelte HMR dev server proxying /api -> 127.0.0.1:9021
cd monitor_ui && npm run dev
```

When ready to test inside Turu or commit:

```bash
cd monitor_ui && npm run check && npm test && npm run build
cargo test -p turu_bot monitor::
node tools/monitor/detect.mjs
```

### CI Integration (`.github/workflows/ci.yml`)

Add a dedicated `monitor-ui` job beside `host` (which checks `turu.swf`):

```yaml
monitor-ui:
  name: Monitor UI
  runs-on: ubuntu-24.04
  steps:
    - uses: actions/checkout@v7
    - uses: actions/setup-node@v5
      with:
        node-version: 22
        cache: npm
        cache-dependency-path: monitor_ui/package-lock.json
    - name: Install dependencies
      working-directory: monitor_ui
      run: npm ci
    - name: Type-check and Svelte check
      working-directory: monitor_ui
      run: npm run check
    - name: Run unit tests
      working-directory: monitor_ui
      run: npm test
    - name: Verify deterministic CSP-clean bundle matches committed assets
      working-directory: monitor_ui
      run: |
        npm run check:bundle
        git diff --exit-code -- ../bot/assets/monitor/dist
        untracked=$(git ls-files --others -- ../bot/assets/monitor/dist)
        if [ -n "$untracked" ]; then
          echo "::error::Untracked files in bot/assets/monitor/dist: $untracked"
          exit 1
        fi
```

The existing `test` job's `node --test tools/monitor/news.test.mjs` step is superseded by
`npm test` in `monitor-ui` (which runs the migrated `tests/news.test.ts` plus router/model tests),
while `cargo nextest` continues to run `bot/tests/monitor.rs` and `hub.rs` contract tests without
needing Node.

---

## Key Svelte 5 Design Patterns for Turu

### 1. SSE State Store (`src/lib/state.svelte.ts`)

Instead of calling a global `render()` that rebuilds every visible section's HTML string on every
SSE tick:

- `api.ts` streams `/api/events` and updates reactive `$state` fields (`app.state`, `app.link`,
  `app.heard`).
- Derived slices (`bots`, `needs`, `machineTrouble`, `botById`) use `$derived`.
- Each table cell or card binds directly to its bot's fields; when one bot's HP or gold changes,
  only that text node updates.

### 2. On-Demand Section Fetches with `AbortController`

In the vanilla codebase, `control.js` and `vault.js` keep a `shown` boolean, a `now` object, and
per-read `turn` counters to avoid applying responses from a previous bot or closed tab.

In Svelte 5:
- A section component (`ControlSection.svelte`, `VaultSection.svelte`, `ChatSection.svelte`,
  `LogSection.svelte`) mounts **only when that section is active** and unmounts immediately when
  closed.
- Per-bot reads run inside `$effect`, passing an `AbortSignal` to `fetch` and returning
  `() => ac.abort()` as cleanup.
- Streamed sections (`ChatSection`, `LogSection`) open their SSE `fetch` in `$effect` and abort the
  stream automatically on bot switch or unmount.
- The `READ_GAP_MS` (5 s) throttle in `VaultSection` stays, keyed cleanly to reactive `$derived`
  invalidation triggers (`inventory.used`, `pendingDrops`, `questsCompleted`, `equipment`).

### 3. Inline Confirmations & Unsaved State

- Inline questions (e.g., Vault's *"Stop the script and equip Void Highlord?"* or *"Choose a quest
  reward"*) become local `$state` inside the item/quest component — no global `question` map or
  `data-act` string encoding.
- `ScriptOptionsForm.svelte` holds a local draft `$state` copy and exposes `isDirty` to
  `router.svelte.ts` for the *"Leave without saving?"* guard.

### 4. Preserving `tools/monitor/detect.mjs` Selectors

`tools/monitor/detect.mjs` drives **38 automated visual & accessibility views** across desktop
(1440×900) and phone (390×844), light and dark themes, using selectors such as:

- `#list [data-open]`, `#botBody`, `#botMenuBtn`, `#botMenu .item`
- `[data-tab=overview|control|vault|scripts|chat|log]`
- `[data-skill="1"]`, `.more-options`, `[data-do=raw-packet]`, `#rawPacket`
- `[data-vault-tab=bank|drops|quests]`, `[data-act="equip 1001"]`, `.stops`
- `#pickerList`, `[data-do=picker]`, `[data-do=picker-start]`
- `#startOptionsDialog`, `#startOptionsForm .option`, `#notify`, `#notifyOn`, `#journalMeta .state`
- `#launch`, `#queue`, `[data-queue=start]`, `#butler`, `#machines`, `#pickMenuBtn`, `#bulkMoreButton`

Keeping these semantic IDs and `data-*` attributes in the Svelte components allows us to run the
**exact existing `detect.mjs` suite** against the rewritten page and compare before/after
screenshots pixel-by-pixel for regressions.

---

## Phased Migration Plan

Perform the rewrite on a dedicated branch (or a sequence of rebased PRs) so **parity is achieved
and verified before any new `0.5.0` UI features are added**.

### Phase 0 — Toolchain, Shared Contract & CI Skeleton

- Create `monitor_ui/` (`package.json`, Svelte 5, TypeScript 5.9, Vite, Vitest).
- Extract `OPTION_SWITCHES`, `OPTION_NUMBERS`, and `BEFORE` into `bot/src/monitor/contracts.json`
  and update `bot/src/monitor/hub.rs` tests to read it.
- Port `bot/assets/monitor/news.js` → `monitor_ui/src/lib/news.ts` and `tools/monitor/news.test.mjs`
  → `monitor_ui/tests/news.test.ts` (all existing test cases passing under Vitest).
- Configure deterministic Vite output into a staging check (`--outDir` or feature branch
  `bot/assets/monitor/`), verify CSP compliance with `serves_the_pages_files`, and wire up the
  `monitor-ui` CI job.

**Exit criteria:** `npm run check`, `npm test`, and `npm run check:bundle` succeed cleanly
(deterministic build, strict CSP clean, no external `http://` URLs beyond the four W3C DOM XML
namespaces in `app.js`); `hub.rs::contracts_agree_with_the_hub` passes against `contracts.json`.

### Phase 1 — Core Shell, Fleet Roster, Overview & Log

- Implement `lib/api.ts`, `lib/state.svelte.ts`, `lib/router.svelte.ts`, `lib/commands.svelte.ts`,
  `lib/model.ts`, `lib/format.ts`.
- Port `tokens.css` & `base.css` (The Official Guide light/dark palette, Archivo font, responsive
  desktop/between/phone breakpoints, reduced motion).
- Build `App.svelte` (top bar, mobile bottom nav, live status badge, update chip/install, streamer
  toggle, menu popover, key notice & `KeyDialog`, `ConfirmDialog`, `FillDialog`, `ToastStack`,
  `DiagnosticsDialog`).
- Build `NeedsBand.svelte`, `RosterView.svelte` (Status / Accounts / Totals views + phone list +
  sorting + filtering + keyboard navigation), and `BulkBar.svelte` (multi-select, quick-pick menu,
  live progress + Retry).
- Build `BotWorkspace.svelte` (coloured header band, switcher popover, bot More menu, run strip,
  6-section index), `OverviewSection.svelte` (vitals, target, 1 h / 6 h `Sparkline`, counters,
  process), and `LogSection.svelte` (Events, Script log, Debug log SSE streams + Copy).

**Exit criteria:** Opening `monitor_demo` renders the complete fleet roster, Overview, Log,
diagnostics, and bulk actions on desktop and phone.

### Phase 2 — Scripts, Search Scripts Picker, Script Options & Scheduler

- Build `ScriptPicker.svelte` (search debounce, folder chips, status filter, sort, pagination,
  script details preview, Load / Load & Start, custom picker mode for playlists & Army Queue,
  history Back integration on phone).
- Build `ScriptsSection.svelte`, `ScriptOptionsForm.svelte` (boolean/number/string/enum/group
  fields, dirty tracking, Reset Defaults, Save), `StartOptionsDialog.svelte`, and
  `SchedulerPanel.svelte` (playlist add/remove/move/rename/clear/load/save/options/start/stop).

**Exit criteria:** `detect.mjs` views `scripts`, `scripts-playlist`, `picker`, `start-options`,
`question`, and `several` pass cleanly.

### Phase 3 — Direct Control & Vault

- Build `ControlSection.svelte` (Move: join/jump/cell list/pad/goto/house/rest; Fight: target HP,
  monster list, Attack/Hunt/Cancel/Leave combat, Skills 1–5 with refusal feedback; 5 daily + 8
  more switch Game Options + Walk Speed & Set FPS = 15 total; opt-in collapsed Raw Packet sender
  with history).
- Build `VaultSection.svelte` (Bag with search/10 category chips/sort/Equip/To Bank/Deposit AC Misc
  + Loadouts strip + Save loadout; Bank with cached age + Load Bank + Withdraw/Equip; Drops & Temp
  with Pick up / Pick up all / Reject all; Quests with progress, Turn in + reward selector,
  Abandon, Repeat toggle, Accept by ID lookup; inline "Stop script and …?" confirmation rows).

**Exit criteria:** `detect.mjs` views `control*` and `vault*` pass cleanly; bulk Equip Loadout and
bulk Join Map dialogs match existing behavior.

### Phase 4 — Chat, Notifications & Remaining Fleet Pages

- Build `ChatSection.svelte` (SSE chat stream, Zone/Party/Guild/Whisper channels, `/p`/`/g`/`/w`
  shorthand, click-to-whisper, scroll-to-latest pill, 10 s unconfirmed send hint, unavailable/offline
  empty states).
- Build `lib/notify.svelte.ts` and `NotificationsDialog.svelte` (permission & HTTPS/localhost
  honesty banner, test notification, per-trigger toggles, watch-list drops, per-bot Mute/Own
  overrides, `sw.js` click-to-focus integration).
- Build `LaunchView.svelte`, `QueueView.svelte`, `ButlerView.svelte`, and `MachinesView.svelte`
  (host CPU/RAM, container cgroups, 1 h memory traces).

**Exit criteria:** Every single one of the 38 views in `tools/monitor/detect.mjs` passes with exit
code 0 (no new Impeccable findings) at both 1440×900 and 390×844, light and dark.

### Phase 5 — Cutover, Verification & Documentation

- Switch `monitor_ui/vite.config.ts` `outDir` to `../bot/assets/monitor/dist`, commit the
  compiled output (`index.html`, `assets/app.js`, `assets/style.css`), remove the legacy vanilla
  `index.html`, `style.css`, and 20 JS modules from `bot/assets/monitor/`, and update `ASSETS` in
  `bot/src/monitor/server.rs`.
- Remove the legacy `the_page_agrees_with_the_hub` test in `bot/src/monitor/hub.rs` (keeping
  `contracts_agree_with_the_hub`), remove `tools/monitor/news.test.mjs` (superseded by
  `monitor_ui/tests/news.test.ts`), and update `serves_the_pages_files` in `bot/tests/monitor.rs`
  with the 4-namespace W3C DOM XML allowlist for `.js` files.
- Update the `monitor-ui` CI job to verify `git diff --exit-code -- ../bot/assets/monitor/dist`.
- Verify:
  - `cargo test -p turu_bot` (especially `monitor::` and `hub::` tests, including
    `serves_the_pages_files` CSP/MIME/offline checks).
  - `cd monitor_ui && npm run check && npm test && npm run build`.
  - `node tools/monitor/detect.mjs` (all 38 views, light + dark, desktop + phone) + manual visual
    comparison against pre-rewrite screenshots in `tools/monitor/out/`.
  - Manual checks: keyboard navigation (`/`, arrows, Enter, Esc), Streamer Mode blurring across
    every view, locked/read-only/older remote machine flags (`--demo=--locked`, `--older`,
    `--read-only`), and a real phone over Tailscale Serve (PWA install + notifications).
- Update `docs/ARCHITECTURE.md`, `CONTRIBUTING.md`, `DESIGN.md`, `docs/MONITOR_CONTROL_DESIGN.md`,
  and `docs/STATUS.md`.

---

## Post-Migration `0.5.0` Roadmap (Unlocked by Svelte)

Once parity is verified, Svelte's component model and reactivity directly enable the next wave of
`0.5.0` features — most of which already have Rust backend support in `turu_bot`:

1. **Visual Loadout & Enhancement Builder** — Completes Phase 3 of
   `docs/ARMY_EQUIPMENT_PROPOSAL.md`: slot-by-slot gear picker with bag+bank autocomplete,
   Forge/gold enhancement selection, Account vs. Army loadout diffing, and squad missing-item
   previews.
2. **Headless CoreBots Options (`CBO_Storage`) & Butler Config Editor** — Uses existing
   `GET`/`POST /cbo` and `butler.json` to configure Solo/Farm/Dodge/Boss role gear and follower
   settings on headless VPS/Docker accounts without opening a desktop window.
3. **Drag-and-Drop Scheduler & Army Queue Builder** — Reorder playlist entries and Army Queue steps
   visually, edit per-step Script Options inline, and track squad sync barriers live.
4. **Web Live Cockpit Grid (Multi-Bot Split View)** — Brings desktop's Headless Live Cockpit,
   Player HUD, Monster HUD, and Target Auras (taunt/focus timers for Ultra bosses) to a second
   monitor or tablet, watching 4–12 bots simultaneously.
5. **Fleet-Wide Daily / Weekly / Ultra Matrix** — Built on `bot/src/daily_tracker.rs`: a
   *quests × accounts* completion matrix with one-click *"Run script on incomplete accounts."*
6. **Virtualized Cross-Account Vault Search & Shop/Quest/Wiki Explorer** — Instant search across
   1,000+ bank items × many accounts, plus interactive inspection of `/shop`, `/quests/data`, and
   `/wiki/page`.
7. **AI Agent (`turu-mcp`) Visibility & Controls** — Surfaces `holder: user | agent` run badges
   (the open M7 gap in `docs/STATUS.md`), rate-limit/budget state, `/runs/result` summaries, and
   one-tap Stop from a phone.
8. **Interactive Farm & Memory Charts + Command Palette (`Cmd/Ctrl+K`)** — Zoomable multi-bot
   Gold/h, XP/h, and RAM growth curves (to catch VPS leaks early), plus instant keyboard command
   access across the whole fleet.

---

## Risks & Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| **CSP regressions from Svelte/Vite output** (e.g., inline `<style>`, `style="..."`, or `http://` strings inside third-party libs) | Page breaks silently under `PAGE_POLICY` in browsers. | Keep runtime dependencies minimal (Svelte 5 only at parity). `serves_the_pages_files` in `bot/tests/monitor.rs` already fails `cargo test` if any `<script>`, `<style`, `style="`, or `http://` slips into built JS/CSS. |
| **Merge conflicts on committed `bot/assets/monitor/dist/` bundles** on rebase-only PRs | Annoying rebase friction when two PRs touch UI. | Never hand-edit `bot/assets/monitor/dist/assets/app.js` or `style.css`; after rebasing `monitor_ui/`, re-run `npm run build` (the exact same workflow as `cargo run -p turu_host` for `bot/assets/turu.swf`). |
| **Embedded binary size bloat** | Larger `turu`, `turu-headless`, and Android APK binaries. | Track bundle sizes in Phase 5. Current vanilla JS + CSS is ~360 KB uncompressed; a minified Svelte 5 bundle should be smaller (target `< 150 KB` JS + `< 50 KB` CSS uncompressed). |
| **Visual, responsive, or accessibility regressions during rewrite** | Broken phone layout, contrast drops, or lost keyboard focus. | Preserve `detect.mjs` selectors and gate Phase 5 cutover on `node tools/monitor/detect.mjs` exiting 0 across all 38 views + side-by-side screenshot diff against vanilla baseline. |
| **Non-deterministic build diffs between macOS and Linux CI** | CI `git diff --exit-code` fails unexpectedly. | Pin exact versions in `package-lock.json`, disable sourcemaps and content-hash filenames, and verify byte-identical builds across macOS and Ubuntu 24.04 in Phase 0. |

---

## Open Decisions

Settled with the owner (2026-12-24): all five recommendations accepted.

1. **Source directory location:** Top-level `monitor_ui/` (alongside `host/`, `android/`,
   `scripts/`).
2. **Package manager:** `npm` (ships with Node 22, zero extra setup in CI or contributor machines).
3. **Embedding strategy:** Commit deterministic compiled output (`index.html`, `app.js`,
   `style.css`) into `bot/assets/monitor/dist/` at Phase 5 cutover — keeping static files
   (`archivo.woff2`, `icon*`, `sw.js`, `manifest.webmanifest`) in `bot/assets/monitor/` without
   duplication — verified by a CI check job (mirroring `host/` → `bot/assets/turu.swf`, keeping
   Cargo/Docker/Android builds Node-free). During Phases 0–4, Vite builds to gitignored
   `monitor_ui/dist/` and `npm run check:bundle` verifies determinism, CSP, and asset resolution
   without disturbing the active vanilla page.
4. **Rust ↔ TS API types:** Hand-written `monitor_ui/src/lib/types.ts` + shared
   `bot/src/monitor/contracts.json` for `hub.rs` invariants; evaluate codegen once `0.5.0`
   endpoints expand.
5. **Rollout style:** Pure parity milestone (Phases 0–5) first so `tools/monitor/detect.mjs` gives
   an apples-to-apples verification gate, then `0.5.0` features on top.
