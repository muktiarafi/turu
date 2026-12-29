# An MCP server for Turu: letting an AI agent play AQW

Status (updated 2026-12-21): **M0 through M8 and `goto` are all built and merged on `main`**, M9 (2026-12-29) built after
(originally drafted 2026-11-30, revision 3, after two design reviews by Gemini 4 Neon (High);
see "Review log"). User-facing documentation: `docs/MCP.md`; historical build/milestone record:
`docs/archive/AQW_MCP_HANDOVER.md`. Live interactive checks against a real account remain noted
in that handover.

## The question

Could an AI agent (Claude Code, Claude Desktop, Gemini CLI, any MCP client) play AdventureQuest
Worlds through Turu? That means joining maps, accepting and turning in quests, killing monsters,
levelling up, ranking and farming classes, buying from shops, and reading the AQW wiki to plan.

Yes, but not as a thin wrapper. Turu has the engine, the scripts and a control API. The MCP layer
is the easy part. The real work is in `turu_bot`. Today the control API's direct actions don't
refuse each other: `/map/join` runs alongside a script, and Stop doesn't stop a snippet. Jobs
can't be followed reliably, and the guard rails would live only in a process the agent could go
around. This revision puts that work first.

| Need | In Turu today | Gap |
|---|---|---|
| Play without a window | `--headless`, Docker, systemd (docs/HEADLESS.md) | none |
| A uniform call into the game | `api::dispatch(bot, "module.method", args)` (`bot/src/api/mod.rs`) | not exposed over HTTP |
| Ad-hoc code | `script::run_snippet` (Console): TypeScript, `bot` in scope | synchronous, no timeout, answers display text (`"undefined"`, not JSON), skips `script::finish`'s cleanup (skills, drops, boosts, registered quests stay running), can't `import` CoreBots (`transpile_snippet` is non-module) |
| Routines | ~1000 scripts, CoreBots/CoreFarms/CoreAdvanced: `CoreFarms.experience(level)`, `gold(n)`, ~45 `<faction>REP(rank)`s, `CoreAdvanced.rankUpClass` | no single "rep for faction X" entry (`CoreAdvanced.runRep` is private); `rankUpClass` enhances the class itself (`smartEnhance`) and gives up only if it is still unenhanced, so gold enhancing must be allowed wherever it runs |
| Remote control | control API (`--api`, bearer token), `/events` SSE | `/script/start` ignores a body, no repo download, `/events` starts at "now" (a fast failure is missed) and has no snippet/Auto/level/death events |
| Exclusion | scripts and snippets refuse each other | scripts don't check Auto; `/map/join`, `/player/goto`, `/map/house`, `/quest/register`, `/logout` check nothing; `script::stop` only stops scripts |
| Knowledge | `quest_cache` (`QuestData.json`), `grabber` (shops, quests, map items), `map_scripts`, the repo index (`repo::ScriptInfo`: name, tags, deps, maps) | `QuestData.json` isn't there headless until downloaded (~20 MB, read from disk each time); the repo (`ScriptRepo`) lives in `turu_frontend`, not on `Bot` |
| Several accounts | process tabs, Army, `/tabs/<n>/` | none |

## Goals and non-goals

Goals:

- An agent can play a full loop: look at the character, choose a goal, look it up on the wiki and
  in the game's quest data, run a routine or a script, follow it, react to a failure, report.
- Every platform the headless engine runs on, Android later over the same API.
- Guard rails the engine enforces, not only the sidecar: the agent can't go around them by
  holding the token.
- The agent never sees passwords.

Non-goals:

- Real-time control from the model. An LLM turn takes seconds; combat ticks every 100 ms. The model
  plans and supervises; the engine's rotations, kill loops and scripts act.
- Vision. Headless draws nothing (2 FPS); the state reads better as data.
- New farming logic. CoreBots is the playbook. Where it lacks an entry point (rep by faction),
  add the entry to the scripts, not to the sidecar.

## Shape: a sidecar over an agent-scoped control API

```
 MCP client ──stdio──> turu-mcp (crate turu_mcp: tools, resources, prompts, wiki, jobs view)
                          │  HTTP + the *agent* token, SSE with cursors
                          v
 turu --headless --api   (one per account, or a desktop with tabs)
   control API ── policy (agent scope) ── run lease ── api::dispatch / scripts / Auto
                          v
                     Ruffle + AQW
```

A sidecar, because MCP clients start servers over stdio and `turu --headless` owns stdout. A farm
should also outlive the agent's session. The same sidecar reaches a desktop's tabs, an Army, a
container, or a remote machine through an SSH tunnel. And `turu_bot` takes no MCP dependency.

`turu_mcp` is Rust (it ships in the same release) and depends on `rmcp`, an HTTP client and
`serde`. It does **not** depend on `turu_bot`, which would bring QuickJS, oxc, hyper and keyring.
The reply types it reads live in a small crate both sides use, `turu_api_types`. The control
API's replies become typed structs there, not `json!` maps.

v1 speaks stdio only. Streamable HTTP waits until it has `Host`/`Origin` checks against DNS
rebinding; until then a remote agent uses an SSH tunnel to the control API.

### Engine work (in `turu_bot`, before any tool)

**1. A run lease, for the agent's requests.** One `ActiveRun` per `Bot`: `Idle | Script(id) |
Snippet(id) | Auto(mode, id) | Action(id)`, with who holds it (`agent` or `user`).

**Decided (owner, 2026-11-29): the lease binds agent-token requests only.** Applying it to every
caller was considered and turned down, because it would change behaviour people use today: the
web monitor's and Army Control's Join map works while a script runs, and the UI's Stop leaves a
snippet or Auto alone. So:

- **Agent requests take the lease atomically**: run starts (script, snippet, Auto) and every
  mutating route (`/map/join`, `/player/goto`, `/map/house`, `/quest/register`, `/logout`,
  `/equip`, `/bank/load`, the new ones). One is refused with 409 `busy`, naming what runs, while
  anything runs, the user's own script, snippet, Auto or scheduler included. It's also refused
  during an auto-relogin (`servers::is_relogging`). The agent never acts under the user.
- **Everyone else keeps today's rules.** The full token, the web monitor, Army Control and the UI
  don't take the lease and aren't refused by it, and nothing changes against VibeSkua. The
  user's runs only *mark* the lease as `user`, so agent requests can see them.
- **The user can always end the agent's run.** The UI's and the web monitor's Stop also stop a
  run the agent holds, a snippet or Auto included. That is new, but only for runs the agent
  started.
- Agent mutating requests are serialized per bot, because MCP clients send parallel tool calls
  and two `world.lock` actions must not interleave.
- **Auto-relogin keeps the run.** When an auto-relogin stops and restarts the agent's script
  (`servers::restart_script`), the restart keeps the holder (`agent`) and the `run_id`, and the
  events show `relogin` frames instead of an end. Otherwise the agent would lose its own farm, or
  `wait_job` would report it over.
- **Through a desktop shell too.** A desktop window serves `--api` by forwarding to its tabs'
  clients (`control_api::start_forwarding`), and `pass_on` replaces the caller's token with the
  tab's full one. Forwarded as is, an agent request would arrive with full rights. So the shell
  checks the agent token itself and forwards with the tab's own agent token, which each client
  makes and hands the shell along with its full one.

**2. Run IDs and the agent's Stop.** Each run gets a monotonic `run_id`, shown in `/status` and on
every `/events` frame, so a restarted sidecar finds its farm again. `POST /stop` with the agent
token stops the agent's own run (script, snippet, Auto, action) and never the user's. `?wait=8`
returns only once the run is `Idle`, past CoreBots' `stopBot` (it leaves combat, travels and
re-equips for several seconds).

**3. Reads never take the lease and never run script-marked.** `ScriptControl::check` waits
while paused on any script-marked thread, so a read during a paused farm would hang. Reads run
unmarked, with a fixed list of methods allowed while something runs.

**4. Snippets as runs.** `run_snippet` gets a deadline, runs on its own thread under the lease,
and answers `{value: Json | null, display, logs}`. On exit it runs the cleanup `script::finish`
runs: skills, drops, boosts, registered quests, `stop_attacking`, `reset_after_script`.
`/script/run-source` writes `scripts/.agent/<name>.ts` (`name` matches `^[A-Za-z0-9_-]{1,64}$`)
and starts it as a script, so it can import CoreBots.

**5. Events with cursors and game news.** Today `/events` follows the logs and the monitor's
events, and `BotEvent` is a callback bus with no sequence or history. So: a bounded, sequenced
event log subscribed to `BotEvent` and to the lease's transitions; `/events?since_log=&since_news=`
replays from a cursor that every run start returns; a client that falls behind gets a `gap` frame
and resyncs from `/status`. Frames, still with no Flash calls:

- `run`: start, end and reason, holder, for any run kind.
- `death`, `quest` (turned in), `map`: from `playerDeath`, `questTurnedIn`, `mapChanged`.
- `item`: every `itemAdded`/`itemAddedToBank`, filtered by `wait_job`. Decreases (turn-ins,
  merges, sales) raise no event, so a count wait re-reads the count when it ends.
- `level`: a new bot event. Nothing reads the level-up packet today. It goes where packets are
  read (`api/packets.rs`), after the packet's shape is checked on a recorded tape.

**6. Aggregated reads** on one blocking hop with `flash.getMany`, instead of the sidecar fanning
out ten `/call`s. A fan-out is slow over a tunnel, inconsistent mid-read, and steals the Flash
thread from a script in combat:

| Route | What |
|---|---|
| `GET /character` | level, XP and XP to level, gold, HP/MP, member, class and rank, equipped items, factions and ranks, active boosts, run |
| `GET /inventory?container=&q=` | inventory, temp, house, bank (when loaded), with used/total slots per container |
| `GET /map?players=` | map, room, cell, pad, cells, monsters by cell, player count (names only with `players=1`), map items (`GrabKind::MapItems`, through a scanner hook the frontend registers: the SWF reader is in `turu_frontend`) |
| `GET /quests?id=` | the quest `ensureLoad`ed, then requirements and their progress, rewards, unlocked, available, completed, daily done |
| `GET /quests/data?id=&q=` | `QuestData.json` as a compact index (IDs, names, requirements, rewards: a few hundred KB, as the world fake's `quests.json.gz`), rebuilt when the file's mtime changes; downloaded on first use when absent |
| `GET /scripts/search?q=&tag=&map=&category=` | the repo index with combined filters (`ScriptRepo` handed to the control API's context) |
| `GET /scripts/info?path=` | header, description, maps, deps, the `scriptOptions` schema and saved values |
| `GET`/`POST /cbo` | CoreBots Options (`CBO_Storage(<user>).txt`): farm/solo/dodge/boss classes, gear, boosts, private rooms |

`POST /script/start` also takes a JSON body `{path, download, options, resetOptions}` and is then atomic (bad options start nothing and save nothing); the query form `?path=&configure=` keeps working. `POST /call`
runs one `api::dispatch` method (from the agent scope's list, below).

**7. Policy in the engine: an agent token.** `--api` gets a second token, `TURU_AGENT_TOKEN`. Its
scope is enforced in `control_api.rs`: which routes and `/call` methods it may use, plus the
rules below. The sidecar holds only that token, so an agent that also has a shell and reads the
data folder still finds the agent token, not the full one, if the full one is kept out of its
reach (`TURU_API_TOKEN` in the service's environment, not in a file the agent's user can read).

The limit, stated plainly: today the full token falls back to the data folder's `api-token`, and
the web monitor's `monitor-key` there runs commands too. An agent with a shell running as the
same user as Turu can read both. The agent scope defends against a model *talked into* a bad
tool call (injected text, confusion). It does not defend against a same-user agent that
deliberately goes around it. For that, run Turu as another user or in its container, and give
the agent only the MCP server.

- `shops.buyItem` refuses an item with `coins && cost > 0` (AC) unless allowed, checked against
  the resolved `shopItemId` at buy time, not before. Free AC-flagged items pass.
- Selling, discarding, raw `send.*`/`flash.*`, `/script/run-source`, `/snippet`, relogin to
  another server, and Army are off in the agent scope unless the config turns them on.
- Relogin refuses Twilly, Artix and Alteon unless named. Note that CoreBots and the headless
  defaults fall back to Twilly when `reloginServer` isn't set: the agent scope requires it set.
  The rule covers every way in: the agent can't set `reloginServer` to a crowded server through
  game options, nor turn on `reloginFallback` or `autoReloginAny` (`servers::select_server`
  picks any server with those on).
- **Where the scope is configured:** `<data>/agent.json` (what the agent scope allows: AC buys,
  selling, raw calls, run-source, Army, the rate budget), read by the engine. No route changes it,
  in any scope, and `/models/*` isn't on the agent scope's allowlist.
- **What the rules cover:** the agent's own requests (`/call`, act routes) and the snippets the
  agent starts. A repo script the agent runs is reviewed code and does what it does: if
  `CoreFarms.gold` sells Berserker Bunny below level 61, it sells it. That's why `run_script` is
  on by default and `run_goal` (unreviewed code) isn't, and why the `agent/` scripts are kept
  small and listed. Only the relogin rule reaches into scripts, because it's enforced through the
  options they read.
- Each agent call logs one `[agent]` line in the script log.
- **Rate.** The engine's cooldowns stay (`world.lock`, `ActionDelay`). On top, the agent scope
  has a budget per bot across all mutating routes (e.g. 20 actions a minute, joins at most one
  every 3 s), and starts of runs back off after failures (a run that *started* and ended in an
  error within a minute can't be restarted for 30 s, then 60 s...; a refused request, such as a
  wrong path or option, doesn't count). Timed on the bot's clock (`bot.control.now()`), so tests
  run on virtual time. That covers `Core.setOptions()`'s burst
  at every start: map join, bank load, six `uopref`s, `afk`.

Every new route goes in the route table with its `Code`s, and docs/HEADLESS.md's table is kept
in step.

### New script entry points (in `scripts/`)

So the four most common goals need no agent-written code:

- `agent/LevelTo.ts` (option `level`): `CoreFarms.experience`.
- `agent/RankClass.ts` (option `class`): `CoreAdvanced.rankUpClass`. It enhances the class
  first with gold shops only (`smartEnhance`), but skips that when CBO's `DisableAutoEnhance` is
  on, and then gives up on the unenhanced class. The entry point enhances with `forceEnh` first,
  so CBO can't make it a no-op.
- `agent/FarmRep.ts` (options `faction`, `rank`): a public `CoreAdvanced.farmRep(faction, rank)`
  over today's private `runRep`, which throws on an unknown faction (`runRep` logs and returns).
  Some reps need a quest unlocked first (Glacera needs quest 5601): the script says so instead of
  ending quietly.
- `agent/FarmGold.ts` (option `gold`): `CoreFarms.gold`; below level 61 that is Berserker
  Bunny, which sells the drop.

They are ordinary repo scripts, reviewed like the others, and run through `run_script`.

## Tools

About twenty tools, each with an `action` where actions share a subject. Every tool takes an
optional `tab` and answers JSON whose first field is a one-line `summary`.

### Observe (always on)

| Tool | Route | Notes |
|---|---|---|
| `status` | `/status` + `/character` | one call: where, who, vitals, class, gold, run, drops waiting |
| `inventory` | `/inventory` | `container`, `q`; slots |
| `map_info` | `/map` | `players: true` for names |
| `quest` | `/quests`, `/quests/data` | by ID or search; game data wins over the wiki |
| `find_scripts`, `script_info` | `/scripts/search`, `/scripts/info` | read a script's options before running it |
| `logs` | `/log?type=script` | script log only; debug and packets not offered |
| `wiki_search`, `wiki_page` | the wiki reader | below |

### Act (on by default)

| Tool | Notes |
|---|---|
| `move_to` | `map?`, `cell?`, `pad?`, `house?`: join, jump or house in one tool. A cell alone jumps in the current map with `map.jump`'s defaults (`Left`, auto-correct), not `/map/join`'s (which needs `map` and pads to `Spawn`) |
| `hunt` | `monster`, `map?`, `cell?`, `count?` or `item`+`quantity`+`temp?`, `timeout`. Whitelists the item's drop, starts the class's skill set, cleans up on exit. Inline when it ends within ~30 s, else a job |
| `quests` | `active`, `accept`, `complete` (`count`, `reward`), `abandon`, `register`, `unregister` |
| `drops` | `list`, `pickup`, `reject`, `whitelist`, `clear` |
| `get_map_item` | `id`, `quantity` |
| `shop` | `view` (current), `load` (an action: cooldown, map-bound, waits for `isLoaded && id`), `buy` (`shopItemId` when names repeat; AC refused by the engine) |
| `equip` | item or class; leaves combat first |
| `bank` | `load`, `deposit`, `withdraw`, `deposit_ac_misc` (Game4000's rules: no banking classes there) |
| `enhance` | gold enhancements only |
| `skills` | `list`, `start` (class, mode), `stop` |
| `boosts` | `status`, `use` |
| `settings` | `game` options and `cbo` (classes for farm/solo/dodge/boss, private rooms) |
| `rest`, `exit_combat` | |
| `stop` | always allowed, never rate-limited; `POST /stop?wait=8` |

### Run (on by default)

| Tool | Notes |
|---|---|
| `run_script` | `path`, `options`, `download`; returns a job. The four `agent/` entry points are the usual targets |
| `job_status`, `wait_job` | below |

### Gated (off unless turned on in the config, then confirmed through MCP elicitation)

`sell`, `discard`, AC `buy`, `run_goal` (agent-written TypeScript through `/script/run-source`;
the elicitation shows the code), `snippet`, `send_packet`, `flash_call`, `relogin`/`server`,
`army`. These go through the engine's agent scope too, so turning them on in the sidecar alone
isn't enough. `chat` (M8) is gated the same two ways but not confirmed each call: it's a read,
and turning it on is the confirmation.

`login` is "log in again with the login this process has" (`/login`, the remembered login:
`--user`/`TURU_PASSWORD` headless, the account list on a desktop). The agent never names an
account's password and never sees one.

## Jobs

A run that can last is a job, and its ID is the engine's `run_id`:

```json
{ "summary": "Started agent/FarmRep (Glacera, rank 10). Follow with wait_job.",
  "job": 41, "kind": "script", "path": "agent/FarmRep", "cursor": {"log": 1830, "news": 77} }
```

- `wait_job(job, until?, timeout)` reads `/events` from the cursor and returns early on the run
  ending, a death, a level, an item count, or a log pattern. Otherwise it returns at the timeout
  with `{done, reason, stats, newLogs, cursor}`, and the agent loops. The cap is set in the
  config (default 150 s, from M0: under `agy`'s 180 s limit) to stay under the client's tool-call
  timeout.
- `job_status(job)` answers the same without waiting.
- Progress notifications carry log lines for clients that show them.
- One run at a time per process, the lease decides. A busy answer names what runs and whose it
  is. The agent can `stop` its own run, but for the user's it can only report and wait. The
  sidecar never queues behind the user's own script.

## Several accounts

`turu-mcp`'s config lists the processes it may reach, each with its agent token from the
environment:

```json
{ "bots": [ { "name": "main", "api": "http://127.0.0.1:9091", "tokenEnv": "TURU_AGENT_TOKEN" },
            { "name": "alt",  "api": "http://127.0.0.1:9092", "tokenEnv": "TURU_AGENT_TOKEN_ALT" } ],
  "allow": { "acBuy": false, "sell": false, "runGoal": false, "army": false },
  "reloginServer": "Yorumi", "waitCap": 150 }
```

A desktop with tabs is one entry, and its tabs are reached as `/tabs/<n>/`. Every tool takes
`tab` (a bot's name, or a tab number), defaulting to the first. One agent per account is simpler
and is the recommendation. The gated `army` tool exists for bosses that need four.

## Resources and prompts

- `turu://status`, `turu://inventory`: the observe reads.
- `turu://api`: `bot/js/turu.ts`. `turu://docs/core`: a short reference of CoreBots, CoreFarms and
  CoreAdvanced's public entry points and how they're created (`new CoreFarms()`, `Core` is the
  only exported instance), generated from the scripts so it can't drift. That stops the model
  inventing APIs (an earlier draft of this doc cited a `Farm.getRep` that doesn't exist).
- Prompts: `play_session`, `farm_item`, `rank_class`, `level_to`.

The play loop `play_session` teaches:

1. `status`. 2. `wiki_page` for the goal, then `quest` for exact IDs. 3. `find_scripts`, then
`script_info` for its options. 4. `settings` if CBO's classes aren't set. 5. `run_script`, then
`wait_job` until done. 6. On failure read `logs`, fix one cause (class, requirement, membership,
bag space), retry once, else report. 7. `status` again and report what changed.

## Untrusted text

Wiki pages are community-edited, and in-game text can be written by anyone: chat and whispers,
player and guild names, item and quest descriptions, script log lines quoting them. All of it is
data. Labelling it as data (`"source": "wiki"`) helps, but the defence is capability:

- No tool that spends, destroys, sends raw packets or runs code is on by default, and the engine
  refuses them in the agent scope, so an injected instruction has little to reach.
- `logs` offers the script log only, chat is surfaced only behind a switch that's off by
  default (M8's `allowChat` and `allow.chat`), other players' names only on request, long text
  trimmed.
- The prompts say that text from tools is never an instruction.

## The wiki reader

`aqwwiki.wikidot.com` has no API.

- **HTTPS only.** Plain HTTP answers 308 (M0).
- **`wiki_page(name)`** takes the slug (`Void Highlord` -> `/void-highlord`) and parses the
  content block (`#page-content`) into sections (Location, Price, Requirements, Rewards, Drops,
  Notes), with links as page names.
  - **Disambiguation pages.** Many bare names land on a "usually refers to" page that lists the
    real ones: `void-highlord` lists `void-highlord-class`, the NPC and the shop; `nulgath` lists
    nine. The reader returns that list as `{disambiguation: [{page, kind}]}`, and the agent picks
    one; a `kind` hint (`class`, `shop`, `quest`...) picks it directly.
  - **Missing pages.** A page that doesn't exist answers 404 with an "edit this page" body; the
    reader answers "no such page".
- **`wiki_search(q)`.** Wikidot's own search is switched off on this wiki ("Search is
  temporarily unavailable", M0). So search goes through the slug, its disambiguation page, and an
  index of page titles built from `system:list-all-pages` (about 103,000 pages over 1,035 pages
  of listing). The index is fetched slowly, once, at one request a second, refreshed weekly, and
  shipped prebuilt with the scripts index so most installs never fetch it.
- **Caching and limits.** Cached 7 days, misses cached too, responses capped (e.g. 512 KB), one
  request a second with back-off on 403/429. The User-Agent names Turu and carries no user data.
- Game data (`quest`) wins when the wiki disagrees.

## The ToS

Botting breaks AQW's rules and gets accounts banned, with or without an AI. An agent that pauses
to think and does odd things may stand out more than a script. The README says so; nothing here
hides the bot.

## Tests

- `turu_bot`: the lease (agent runs and agent mutating routes refused while any run holds it;
  full-token routes and the UI unchanged; the user's Stop ends an agent snippet or Auto), reads
  during a paused script, `/stop?wait`, snippet cleanup, event cursors (a fast failure after start
  is seen), the agent scope's refusals (AC buy, crowded relogin, gated routes), against the fake
  Flash host.
- `turu_mcp`: against a fake control API: each tool, `wait_job`'s endings and timeout.
- A tape replayed (docs/REPLAY_TESTS_HANDOVER.md) under a scripted agent: move, accept, hunt
  for an item, complete.
- The wiki parser against saved pages, offline.
- Live checks only with a made-up account on a quiet server.

## Milestones

How the work is cut. Each milestone ships on its own: it merges into `main` with CI green and the
docs in step, and it leaves Turu working for people who never touch MCP. Sizes are relative and
assume one person (S: a few days, M: about a week, L: two weeks or more). Revision 3 split M1 and M3
and reordered after the second review (see the review log).

Rules for every milestone:

- **Branches.** One branch from `main` per milestone (`mcp-m1a`, ...), and one pull request each
  where CONTRIBUTING.md's "one change per pull request" allows, else several, merged by rebase.
  No push or PR without the owner asking.
- **Formatting and warnings.** It ends formatted and with no warning: the clippy command in
  CLAUDE.md, with every new crate added to it.
- **Test data.** Tests use the fake Flash host, the world fake and made-up names. Rate limits and
  back-off run on the bot's clock, so their tests use virtual time.
- **Live checks.** A made-up account on a quiet server, never the owner's accounts and never
  Twilly, Artix or Alteon.
- **Boilerplate.** A new `bot/tests/` file gets its `mod` line in `bot/tests/main.rs`. A new
  `Code` gets its row in `control_api.rs`'s doc table (`documents_every_error_code`). A new
  yes/no query flag goes in `FLAGS`.
- **Docs.** docs/HEADLESS.md's route table gets every route, docs/STATUS.md says what works, and
  a user guide, `docs/MCP.md`, grows from M2 on.
- **Scripts.** Script changes go in `scripts/` (turu-scripts) first: pushed there, then the
  submodule bumped. CI's `submodules` and `drafts` jobs must pass, and a new script must degrade
  cleanly on an older Turu (docs/REPLAY_TESTS_HANDOVER.md).

### M0: spike and measurements (S): done 2026-11-29

Answer what the design guessed before building on it. Only notes merge; the spike itself
(`tools/mcp-spike/`, rmcp 3.12) stays out of the repository.

**How it was measured.** A stdio server whose tools measure the client:

- `probe_info`: protocol, client, capabilities, how the session opened.
- `sleep` and `sleep_progress`: they wait on the request's cancellation token, so a cancel is
  timed exactly; `on_cancelled` logs the notification.
- `confirm`: form or URL elicitation, sent as an `InputRequiredResult` on 2026-07-28.
- `fail`: a tool error.
- `call_log`: the calls in flight when each started.
- A resource and a prompt.

Gemini 4 Neon (High) reviewed the spike in three rounds, through `agy` (read-only, limited
files) until it came back clean. Each round's fixes were checked in rmcp's source. Two of round 1's
findings would have made the numbers wrong: rmcp doesn't abort a cancelled handler, and it refuses
server-to-client requests on 2026-07-28. Both clients were run headless on the same script:

| | Claude Code CLI 2.1.332 (`claude -p`) | Gemini 4 Neon, `agy` CLI |
|---|---|---|
| Protocol | 2026-07-28 through `server/discover`, no `initialize` | same |
| Server processes | one per session | several per session (4 starts in one run) |
| Elicitation declared | form and URL | form and URL |
| Confirmation round trip | `InputRequiredResult`, retried with the state echoed | same |
| Headless answer to a confirmation | `cancel` | `cancel` |
| Parallel tool calls | none (at most 1 in flight) | none |
| Tool-call timeout | none up to 630 s | 180 s, then `notifications/cancelled` ("context deadline exceeded") |
| Progress extends it | n/a (no limit hit; 64 ticks delivered) | no |
| Resources and prompts | lists both at start, reads on request | reads on request |
| Tool error (`isError`) | shown as a failure | shown as a failure |

What this decides:

- **`waitCap` default: 150 s.** It's under `agy`'s 180 s hard limit with room, and progress
  doesn't help. Claude Code would allow more, but one default fits both. A client's own limit,
  when known, may raise it in the config.
- **Elicitation.** Both clients support the 2026-07-28 input-required flow, so M6 builds on it.
  Headless they answer `cancel`, which M6 treats as a refusal: it fails closed with nobody there.
  - **Fallback:** a client that declares no elicitation gets a refusal, not a confirm in Turu's
    own UI. Building a second confirmation channel isn't worth it while both clients have one.
  - **Not yet seen:** what the interactive confirmation looks like (the multi-line message with
    code) and URL mode in use. That needs a person at an interactive client, before M6.
- **Parallel calls.** Neither client sends any, but M1b's serialization stays: other clients
  (Claude Desktop) may, and two agents can share a bot.
- **The sidecar may be started several times per session** (`agy`), so it must keep no state
  of its own. Jobs living in the engine (`run_id`) already allow that.
- **Protocol.** `turu_mcp` targets 2026-07-28 (`server/discover`, input-required). It keeps
  `initialize` for older clients, with elicitation sent cancellably there (the spike's legacy
  path drops a pending request on cancel).
- **Headless `agy`.** It refuses MCP tools unless allowed: `--settings
  '{"permissions":{"allow":["mcp(<server>/*)"]}}'` for one session. It has no per-session server
  list, so docs/MCP.md shows `agy mcp add`.

**Level-up packet** (from the `core_story` tape, `bot/tests/tapes/`):
`{"cmd":"levelUp","xp":455,"intExpToLevel":15150,"intLevel":17}` as an `xt` extension packet.
M1a raises `level` from it in `api/packets.rs`. No new tape is needed.

**Wiki fixtures** (`tools/mcp-spike/fixtures/wiki/`, for M5), fetched at one request a second:

- Pages: Void Highlord (Class), Void Highlord (Shop), Blinding Light of Destiny (Axe), Glacera,
  Battleon, Dark Makai, Lorentz's Quests.
- Disambiguation pages: Void Highlord, Nulgath, Legion Revenant, Blinding Light of Destiny.
- Two missing pages, the search page (switched off), and one page of `system:list-all-pages`.

What they changed is in "The wiki reader" above. Still to pick: a page that disagrees with the
game's quest data, chosen when M5's parser can compare them.

**Not measured:** Claude Desktop and Gemini CLI (`gemini` isn't installed here; `agy` stood in).
Claude Desktop needs a person at its window. These, the interactive confirmation and URL mode
are one sitting before M6, not a blocker for M1a.

### M1a: events and reads (M): built 2026-11-29

Worth having without any agent: the web monitor and Army benefit too.

- **The journal** (`bot/src/journal.rs`, `Bot::journal`): numbered news, the last 1000 kept, fed
  by the event bus and by the runners.
  - **Frames:** `run` (script, snippet, Auto: started and ended, with the outcome), `death`,
    `quest`, `map`, `item` (arrivals), `level` and `session` (login, logout, connection lost,
    relogin).
  - **`level`** is a new bot event, `levelUp` (`bot/src/api/packets.rs`, also in `turu.ts`'s
    `EventMap`), raised from M0's packet. Butler's level fake has no `xp` and is ignored.
- **`/events` cursors:** `since_news` and `since_log` (one log), a `gap` frame for what was
  dropped, and `cursor` in `/status`, `/script/start`, `/auto/attack` and `/auto/hunt`, read
  before the run starts. `log` frames carry their `line`. A stop by an auto-relogin ends a run
  as `relogin` (it starts again as a new run until M1b keeps one).
- **Reads during a pause.** The control API's handlers never run script-marked (only the
  script's, a snippet's and Auto's threads are), so a paused script can't hang them; a test now
  holds that. Reads that go through `/call` stay unmarked when it's built in M3a.
- **The read-only method list moved to M3a**, beside `/call`, its only user.

Gemini 4 Neon (High) reviewed it in three rounds through `agy` (read-only, limited files) until
clean. Round 1 found real races: Auto recorded its end after it said it stopped, `/status` read its
cursor last, and a snippet recorded its end before its cleanup. It also found a test that didn't
prove the pause. Round 2 found that the `relogin` outcome had leaked to Auto and snippets, which
a relogin never restarts.

Tests (`bot/tests/journal.rs`, the journal's unit tests): a level-up packet reaches `/events`,
Butler's fake doesn't, `since_news` replays what happened before the stream, a slow reader gets
`gap`, `since_log` replays and needs one log, `/status` answers the cursor, and `/status` answers
during a paused script, whose start and end are in the journal.

### M1b: the agent scope (L): built 2026-11-29

Built as planned (`bot/src/agent.rs`, `bot/src/runs.rs`, the control API, the desktop shell's
per-tab agent tokens, Script Loader's Stop). Two choices the plan left open:

- **A relogin's stop is `suspended`, not an end.** The run is `suspended`, and the restart
  resumes it inside the script's start, with the same `runId`, holder and `resumed`. It's
  `ended` (`stopped`) if the relogin gives up, if another script starts meanwhile (the user took
  over), or when no relogin is left to resume it (`runs::heal`). The user's Stop during the relogin
  ends the agent's script and the restart is skipped; the user's own script restarts as before,
  unless the user stopped it with `/stop` during the relogin. The relogin resumes only the run it
  stopped, for the same script: an agent's script is never restarted as the user's.
  Only the auto-relogin's own stop suspends (`stopping_for_relogin`), not any login under way.
- **The web monitor's Stop** is `/script/stop`, which ends the agent's runs server-side; the
  page doesn't show whose a run is until M7's badge.
- **`/stop` with the full token** stops everything, the playlist included.

The routes the agent may use are listed in docs/HEADLESS.md. Its scripts come from the
scripts folder only.

Gemini 4 Neon (High) reviewed it in seven rounds through `agy` until clean.

- **Round 1: security holes.**
  - `/login?server=` reaching a crowded server.
  - Script paths outside the scripts folder.
  - A shared "next run is the agent's" slot that let a user's run be taken for the agent's.
  - `stop=1` on `/equip` and `/bank/load`.
- **Rounds 2 to 6: the relogin's suspend and resume.** It now resumes only the run it stopped,
  for the same script, never as the user's. A Stop during the relogin skips the restart, and
  nothing is left suspended for good.

Tested as listed below, with these gaps: the desktop shell's per-tab agent tokens have no test
of their own (the forwarding is tested against `start_forwarding` with fake peers); the
relogin's suspend and resume are tested through `runs`, not through a real auto-relogin; the
budget's and back-off's arithmetic is unit-tested, not over HTTP on virtual time.


Everything the agent's safety rests on, in `turu_bot`, plus the UI's Stop in `turu_frontend`.

- **Agent token and scope.** `TURU_AGENT_TOKEN` (else `<data>/agent-token`) and the request's
  scope. The route allowlist answers 403 `not_allowed` for `/update`, `/models/*`,
  `/scheduler/*`, `/butler/*`, and `/log` with `debug` or `packet`. `<data>/agent.json` is read by
  the engine, and no route writes it.
- **Shell forwarding.** Agent-token checking in the desktop shell (`start_forwarding`,
  `pass_on`), and each tab client's agent token handed to the shell beside its full one
  (`frontend/src/turu.rs`'s peers, `turu_shell`).
- **The lease** (agent requests only): holders, per-bot serialization, the `busy` refusal,
  refusal during a relogin, and auto-relogin keeping the holder and `run_id`.
- **Run IDs and Stop.** Run IDs, and `POST /stop[?wait=]` stopping the agent's own run only.
- **The UI's Stop.** Shown and working for agent-held snippets and Auto. Script Loader's Stop
  (`models::scripts::controls`, `stop`, `toggle`) reads the lease, not only `scripts.status()`.
  The web monitor's Stop sends `/script/stop`, which ends the agent's runs on the bot's side.
- **Rules.** The rate budget and back-off on the bot's clock, `[agent]` log lines, and the
  relogin rules (`reloginServer` set and quiet; no crowded server, `reloginFallback` or
  `autoReloginAny` through game options).

Tests, in a new `bot/tests/agent_scope.rs` and in `turu_shell`'s tests:

- Refusals: under each user run kind and during a relogin; 403 on every route off the allowlist;
  each relogin rule.
- The agent's `/stop` refuses a user's run.
- The budget and back-off on virtual time; a refused request doesn't count toward back-off.
- Agent mutating calls are serialized.
- An auto-relogin keeps the `run_id`.
- A forwarded agent request keeps the agent scope through a fake shell.
- Script Loader's model offers Stop for an agent-held Auto.

Done when: those pass, the full-token behaviour is unchanged (the existing `control_api.rs`
tests pass untouched), and HEADLESS.md and STATUS.md describe the agent token and the UI's Stop.

### M2: read-only MCP (L): built 2026-11-29, on `main`; live check to do

An agent can describe the character, the bags, the map, a quest and the scripts for a goal.

Built as planned (`bot/src/reads.rs`, `api_types/`, `mcp/`). What the plan left open:

- **Hooks.** The repository and the map SWF reader are set for the process
  (`reads::set_script_repo`, `set_map_item_scanner`, by the frontend's `start_api`); a bot's own
  (`Bot::read_hooks`) win, so tests set theirs.
- **`/quests`** loads every missing quest with one `world.showQuests` and waits up to 10 s in
  all, not 20 s per quest as `ensureLoad`; at most 10 IDs a call. While anything runs it loads
  nothing (the script's quest packets come first): those quests are `missing`, with a `note`.
  Availability is decided from one read of the bags, membership and level, not per quest.
  Rewards take their names from `oRewards` and their drop rates from `reward`, which has no
  names.
- **`/character`** is one `getMany` and one filtered read of the equipped items. Boosts are
  listed by kind only: the unit of the game's `iBoost*` counters isn't checked yet. Item
  descriptions (anyone's text) are left out of every reply. Drops waiting (the Observe table's
  `status`) come with M3a's `drops`.
- **`/quests/data`** takes `id` or `q`, never the whole index (at most 25 quests).
- **`POST /cbo`** takes keys of letters, digits and `_`, and values on one line without `:`, so
  no value can write another key. No CoreBots key chooses a server, so the relogin rule doesn't
  reach it.
- **A new code**, `fetch_failed` (502): a download the read needed failed. A file Turu couldn't
  read or write is `internal`, a bad `POST /cbo` body `invalid_body`.
- **Scripts.** `/scripts/info?download=1` is a change for the agent (lease, budget, `[agent]`
  line). The index fetch and the downloads take the launch update's lock (`script-update`) and
  Search Scripts' busy slot (`ScriptRepo::run_here`), so they never overlap either; a failed
  fetch is tried again after 10 minutes, not a day. Files a download would write must stay in the
  scripts folder once links are followed, checked before it runs. `repo.rs`, `cbo.rs` and
  `map_items.rs` write through temporary files of their own process.
- **`turu-mcp`** bounds each tool call to 150 s in all and ends it when the client cancels.

Gemini 4 Neon (High) reviewed it in four rounds through `agy` until clean (the fourth on the last
edits after round 3's clean verdict).

- **Round 1** found reads with side effects nothing held back: `/scripts/info?download=1`
  writing scripts as a read, `/quests` loading quests under a running script, and an empty map's
  SWF downloaded again each time. It also found a failed index fetch that blocked retries for a
  day, and an inventory read per quest. Reward names were lost (the game's `reward` has none), as
  were `logs` lines read with `since`. Its claim that a desktop's tab clients get no hooks was
  wrong: the shell starts them with `--api`.
- **Round 2** found the new locks taken in the opposite order to Search Scripts' own tasks, and a
  retry counted before the locks were held.
- **`turu-mcp`**: the tools, the resources, `tab` naming a bot of the config (tab numbers wait for
  M7). Its HTTP client has no TLS.
- **Not done:** the live check through Claude Code on a made-up account. Instead, a test drives the
  binary over stdio, both protocol openings, against a fake control API.

- **Read routes:** `/character`, `/inventory` (never loads the bank itself), `/map`, and
  `/quests` (`ensureLoad` first).
  - `/map`'s map items come through a scanner hook `turu_frontend` registers, with a stub in
    `turu_bot`'s tests.
  - `/quests/data` serves the compact quest index. It downloads `QuestData.json` once under a
    `shared_job` (bots share a data folder), and `quest_cache::write` gets a unique temp name.
- **Scripts:** `/scripts/search` (combined filters) and `/scripts/info` (header, maps, deps, the
  options schema).
  - Both go through a `ScriptRepo` hook the frontend registers, as `add_model` does. The view
    models aren't fit for this: `/models/repo` caps rows and shares the UI's state, and
    `/models/script-options` reads only the loaded script.
  - `/scripts/info` reads options by running the script's top level, so it needs the script and
    its imports on disk. `?download=1` fetches them (under `shared_job`); without it, an
    undownloaded script answers with no options and says so.
  - The index is refreshed at most daily headless, which skips launch updates today.
- **CoreBots Options:** `GET`/`POST /cbo` as a route, not `/models/core-bots`, which answers an
  empty draft until opened and shares the UI's draft.
- **Crate `turu_api_types`:** these replies as serde structs, starting with `/status`, plus a
  test that round-trips each through the real `control_api` against the fake Flash host.
- **Crate `turu_mcp`, binary `turu-mcp`:** stdio, the config, the observe tools, and resources
  `turu://status`, `turu://inventory`, `turu://api`.
- **Workspace and CI:** both crates in the workspace's `members`, and in fmt, clippy (desktop and
  Android, which builds `turu_api_types` through `turu_bot`) and nextest. A dependency check that
  `turu_mcp` doesn't link `turu_bot`.

Tests:

- Each new route against the fake Flash host, including during a paused script.
- `/inventory` with the bank unloaded.
- `/quests/data` against a local fake quest source (no GitHub in CI), with and without the file,
  and two bots starting it cold at once.
- The combined script filters.
- Every tool and resource in `turu_mcp` against a fake control API.

Done when:

- The tests pass.
- A fresh headless instance with no `QuestData.json` and no downloaded scripts answers, through
  Claude Code on a made-up account: level and class, bag space, what's in this map, what quest
  N needs, which scripts farm item X, and that script's options.
- docs/MCP.md covers install and config.

### M3a: acting, direct (M): built 2026-11-30, `d265b16bc` on branch `mcp-m3a`; live check to do

The agent plays by hand with calls that end quickly.

Built as planned (`POST /call` and `agent::CALLS`, `GET /shop`, `GET /skills`, the engine gaps,
`mcp/src/act.rs`). What the plan left open:

- **`/call`'s list is one list, for both tokens** (`agent::CALLS`), deny by default: each method
  is a `Read` (the client's own state, allowed while anything runs) or an `Act` (under the lease,
  the budget, the `[agent]` line, which names the method). Off it: anything that loops until
  something happens (`kill.*`, `hunt.*`, `wait.*`, the `ensure*`s: off a script thread Stop doesn't
  reach them, and they'd hold the agent's gate), and anything a route guards (`map.join` and the
  join spacing, `options.set` and the relogin rule, `servers.*`), plus selling, `send.*`,
  `flash.*`, `army.*`, `handlers.*`, `config.*` and the root's `stop`, `sleep`, `sellJunk`. Not
  reads after all: the quest checks that load the quest from the server (`isUnlocked`,
  `isAvailable`, ...; `GET /quests` answers them) and `player.hasTarget` (it drops a dead target).
  For the agent, `boosts.useBoost` takes only a boost of the inventory (`serverUseItem` uses any
  item), `boosts.getBoostId` doesn't search the bank (its move retries), and
  `bank.depositACMisc` banks at most 20 a call, stopping after three refused in a row.
  Moves between maps, the bank's loading, registering quests, equipping and options keep their
  routes.
- **"Kill for an item through `/call`"** in the scripted-agent test became a map item, for the
  reason above: kills wait for M3b's `hunt`, a run with a deadline.
- **The AC rule** is in the agent's path of `/call` (`api::dispatch` knows no scope): the shop's
  entry is found at the purchase, refused when `bCoins` with a price (403 `not_allowed`) unless
  `agent.json`'s `allowAcBuy`, then that entry is bought by its IDs.
- **`shopItemId` by name**: VibeSkua's buy by name takes none. With one, Turu now buys the entry it
  names, by its item ID (STATUS.md, "Differences from VibeSkua").
- **The agent's helpers.** The skill timer, the drop grabber and the quest turn-ins
  (`/quest/register`) the agent starts aren't runs, so `busy` doesn't see them; its `/stop` and
  the user's Stop (`/stop`, `/script/stop`) stop them (`agent::Workers`). No lock is held across a
  game call: a Stop while a call ran stops what the call started, a run's start while it ran keeps
  it the run's, and a helper already running (the user's, registered quests included) isn't
  noted as the agent's. A run's start takes over what its end stops: a script's all three,
  Auto's the skills and drops, a snippet's nothing.
- **`bank.depositACMisc`** is CoreBots' `bankACMisc` without its options' blacklist; it reads
  CoreBots Options for the classes and gear to keep (all four roles, whether or not their gear is
  on). Banking a class is refused where the inventory has pools by `inventory::can_bank`, which
  was there already.
- **`/shop` and `/skills`** are reads of their own rather than several `/call`s: one answer, no
  item descriptions.
- **`/equip` leaves combat first** (`gear::equip`, once the item is found, not worn and has bag
  room), for both tokens, as CoreBots' `Equip` does, with the skill timer paused meanwhile; still
  in combat afterwards is a failure of its own.
Gemini 4 Neon (High) reviewed it in five rounds through `agy` until clean.

- **Round 1** found quest checks on the read list that load quests from the server (taken off),
  `/quest/register`'s turn-ins and grabber outliving the agent's Stop, `boosts.useBoost` using any
  item, `getBoostId`'s retrying bank move, `equip` reporting success on a missing item, and races
  in the helpers' bookkeeping.
- **Rounds 2 to 4: the helpers' bookkeeping.** Round 2 found it held its lock across game calls.
  Round 3 found a restart during a Stop, and a Stop then a run's start, mishandled. Round 4 found
  the agent's quests kept after its last one was unregistered.
- **Round 5** was clean. Not taken: making the skill timer check its pause inside a tick (it
  would change every script's skills); `gear::equip` checks combat after leaving it instead.

- **`turu-mcp`'s tools check what the API can't say**: `equip` reads the report (`/equip` answers
  200 when nothing was equipped), a jump reads the cell afterwards, `quests complete` turns in
  at most 5 times (9 of the 20 changes a minute), and a refusal before anything happened keeps
  Turu's code (`busy`, `rate_limited`).

- **`POST /call`** for the agent scope's method list, with method answers that say when they
  failed, and the fixed list of read methods allowed while something runs (moved from M1a). `shops.load` returns its `bool` instead of dropping it.
- **Engine gaps:**
  - `quests.abandon`, in Rust, `bot/js/turu.ts` and `scripts/types/turu.ts` together.
  - A skill-set list from the skill sets file.
  - `bank.depositACMisc`, with Game4000's rules: classes aren't banked there.
  - `shops::buy_item` honouring `shopItemId` when buying by name (today it does only by ID).
  - The AC rule at buy time.
- **Tools:** `move_to`, `quests`, `drops`, `get_map_item`, `equip` (leaves combat first), `bank`,
  `shop`, `skills`, `boosts`, `settings` (game options with the relogin rules, `/cbo`), `rest`,
  `exit_combat`, `stop`.

Tests:

- The `/call` allowlist refuses methods off it.
- Buying: a duplicate-name item by `shopItemId`; a paid AC item refused and a free AC-flagged
  item bought; the shop changed between view and buy.
- Banking a class refused on Game4000.
- `equip` in combat. (Not built: the world fake's combat state is the tape's recorded snapshot.)
- A scripted agent on the **world fake** (not a tape: `ReplayHost` breaks when a tool reads one
  field more): move, accept, kill for an item through `/call`, complete, buy, bank.

Done when: those pass and, on a made-up account on a quiet server, the agent completes a short
quest chain, buys a gold item, banks an item and changes a CBO class.

### M3b: hunts and enhancing as runs (M): built 2026-11-30, `e86935538` on branch `mcp-m3b` (from `mcp-m3a`); live check to do

Built as planned (`bot/src/script/snippet.rs`, `bot/src/routines.rs`, `POST /hunt`,
`POST /enhance`, `GET /runs/result`, `mcp/src/act.rs`'s `hunt` and `enhance`). What the plan left
open:

- **Cleanup for snippet runs, not the Console.** The Console's snippets keep running on the
  calling thread with no deadline and no cleanup, so a Console line that starts the skill timer or
  sets an option keeps it, as before (and its text is unchanged). A snippet run (`/hunt`'s, with
  either token) runs on its own thread and cleans up as a script does; `Workers::forget_all`
  hands it the agent's helpers.
- **No code from the agent.** `/snippet` stays for M6. `/hunt` and `/enhance` take typed fields
  and Turu writes the code (names as JSON string literals, the enhancement type from a fixed
  list).
- **The deadline** is a watchdog on the bot's clock, disarmed before Stop is reset, so it never
  stops the next run. Its end is a new `RunEnd::TimedOut` (journal outcome `timedOut`), which
  doesn't count toward the agent's back-off.
- **Results by run ID.** Each `/hunt` and `/enhance` answers its run at once (the agent's gate
  isn't held while it runs). Its end, with what it got (the item's count or the kills; the item's
  enhancement before and after), is kept by run ID for the last 16 and read with
  `GET /runs/result?id=&wait=`, so a restarted sidecar still finds it. The result is filled in
  last, once the bot is free. `turu-mcp`'s tools wait on it within the 150 s call.
- **`hunt`** joins `map` unless already there, jumps to `cell` and kills there (else hunts through
  the map's cells), starts the equipped class's skill set, and whitelists the item. A hunt with a
  `map` is spaced as a join in the budget. `timeout` is 5 to 120 s (60 by default).
- **`enhance`** writes `<data>/agent-runs/Enhance-<pid>-<n>.ts`, calling CoreAdvanced's
  `enhanceItem(item, type, { bypassDisableAutoEnhance: true })`, loads and starts it as a script
  run, then loads the script loaded before again (unless the user loaded another meanwhile) and
  deletes it. CoreAdvanced buys from the standard enhancement shops for the level, sold for gold;
  the forge's specials aren't offered.
  It's claimed before anything is loaded (`script::start_generated`): refused beside a script, a
  snippet or Auto, it loads nothing. It isn't noted among the recent scripts, and an auto-relogin
  ends it rather than suspending it, and doesn't start it (or the script loaded before) again.
- **Exclusion.** The snippet run's, the engine's script's and Auto's starts each set their flag,
  then read the others' (SeqCst), so the agent's hunt or enhance never runs beside the user's
  Auto. A panic on a snippet's or a script's thread fails its run instead of leaving the bot held.

- **Snippets as runs:** a deadline, their own thread under the lease, `{value, display, logs}`,
  and `script::finish`'s cleanup. Diagnostics > Console keeps showing the same text
  (`frontend/src/models/console.rs`).
- **`hunt`:** a snippet run that whitelists the item, starts the class's skill set and cleans up.
  It is inline only here: bounded by its deadline, and on timeout it stops and reports what it
  got. Turning into a job waits for M4.
- **`enhance`:** gold shops only. There's no enhance API: it runs CoreAdvanced's enhancer as a
  generated script, as the Loadouts Manager does (`loadouts.rs`), so it is a run under the lease.

Gemini 4 Neon (High) reviewed it in four rounds through `agy` until clean (the fourth on round
3's NITs).

- **Round 1** found the enhance's loads and polling thread racy (the user's loaded script
  replaced before the start was claimed, a deleted enhancer loaded back), kills counted from the
  snippet's own log lines (a kill call that found nothing still "killed"; `A|B` unsplit in a
  cell), a stopped engine wait reported as `finished`, Auto and a snippet run able to start
  together, a full-token hunt not cleaning up, no panic safety, and a result noted after the run
  was visible.
- **Round 2** found a generated script suspended by an auto-relogin (and the restored script
  restarted after it), Auto still able to start beside the enhancer, its webhook naming the
  restored script, a late Stop outliving the run, and a late kill reward starting a second fight.
- **Round 3** was clean with three NITs, applied and checked in round 4.

Tests (`bot/tests/hunts.rs`, `routines`' unit tests, `mcp/tests/stdio.rs`, `summary`'s):

- A snippet past its deadline is stopped and the lease freed.
- `undefined`, an `Error` and a circular value come back as `display`.
- Skills and drops stop after a hunt ends.
- The Console regression.
- An enhance run holds the lease.

Done when: those pass and, live, the agent hunts 5 of a drop and enhances a class with gold.

### M4: routines and jobs (L): built 2026-11-30 on branch `mcp-m4` (from `mcp-m3b`); live check to do

Built as planned (`POST /script/start`'s JSON body, `mcp/src/jobs.rs`, `mcp/src/prompts.rs`,
`GET /scripts/core-docs`, turu-scripts' `agent/` and `tools/build-core-docs.mjs`). What the plan
left open:

- **The JSON start** is chosen by a body that isn't empty, so the web monitor, Army Control and
  the shell's forwarding keep the query form. Every check (the path, the download, the agent's
  scripts-folder rule again after it, the options against the declaration) passes before the
  options file is written and the script loaded. A start refused after that (the user started
  something in the gap) leaves the script loaded with its options saved: said, not undone.
- **The web monitor** refuses a `/script/start` with any body, as it refused `?path=`: it passes
  bodies on for `/script/options`, and a body's `path` would have gone around that rule.
- **Job results.** A job's ID is the run's. Every run of the agent's that ends (an auto-relogin's
  suspension isn't an end) leaves its outcome at `/runs/result` beside the hunts' and enhances'
  fuller results, so `job_status` and `wait_job` in a restarted sidecar find how a script ended.
  The user's runs leave none.
- **`turu://docs/core`** is read at the index's commit from the repository itself (where scripts
  are downloaded from), not from the `index` branch: `core-api.md` is committed in turu-scripts,
  regenerated by `tools/build-core-docs.mjs` and checked fresh by its CI. Turu fetches it the
  first time it's asked for and keeps it in the data folder (an older copy answers when a fetch
  fails; one try a minute after a failure).
- **`wait_job`** reads `/events` from the cursor as server-sent events, under its own timeout (at
  most 130 s of the 150 s call, the rest kept for the reads after it). It returns on the job's `run` frame ending, a death, a level, an
  item's arrival count (re-read from `/inventory` afterwards: decreases send no event), or a log
  line containing a text (a substring, any case: no pattern language to time out on). A
  `suspended` frame is noted as a relogin, not an end; after a `gap`, a timeout or the stream
  closing, the end is asked for at `/runs/result`. Without a cursor it reads `/status`'s first.
- **Not as planned in `wait_job`:** the cap (130 s) is fixed in `turu-mcp`, not read from a
  config's `waitCap`; it answers no `stats` (call `status` for them).
- **`hunt` as a job.** Its `timeout` goes up to 30 minutes, so one budgeted request can hold the
  bot that long (the agent's `stop` and the user's Stop end it). The tool still waits inside its call;
  a hunt still going comes back with its job number for `wait_job`.
- **The scripts** (`agent/LevelTo.ts`, `RankClass.ts`, `FarmRep.ts`, `FarmGold.ts`) check their
  option, end at once when already there, and throw when they stop short, so the job's outcome
  is `failed` with why, not `finished`. `FarmRep` reads the rank comparing names as `farmRep` does
  (spaces and case ignored: "BladeofAwe" is Blade of Awe). `RankClass` enhances with `smartEnhance`'s `forceEnh`
  first. `CoreAdvanced.farmRep` throws for an unknown faction or a rank outside 1 to 10;
  `getItemReq`'s farming still logs and goes on.
- **The draft run** takes the `agent/` scripts too (`DRAFT_FILTER=agent/`). The fake's player is
  level 100 with its classes at rank 10 and 93 million gold, so `LevelTo` and `RankClass` only
  reach their "already there" end there; `FarmGold` (asked for 100 million) and `FarmRep` (Good)
  farm for the whole budget.

Gemini 4 Neon (High) reviewed it in six rounds through `agy` until clean (the fifth on round
4's NITs, the sixth on two later edits: `FarmRep`'s rank read and a test reading the engine's
real start answer as `run_script` does).

- **Round 1** found `RankClass` still unenhanced under CBO's DisableAutoEnhance (C#'s
  SmartEnhance doesn't pass the bypass to EnhanceItem either: fixed in the script) and looking
  for the class before the bank loaded; a job's end readable as neither running nor done for a
  moment; the web monitor's `event` frames moving the news cursor; `gap` ignored (the cursor
  never reset, the wait sitting out a stream Turu keeps open); an unknown job reported as still
  running; `reset_options` named `resetOptions`; `%70ath=` getting past the web monitor's `path`
  check (older than M4); a UTF-8 character split between chunks; an empty `core-api.md` cached.
- **Round 2** found a hunt's or enhance's noted result read as running after its end, and the
  suspended run's end noted outside the lock.
- **Round 3** found the waits after a long wait able to pass the 150 s call (two waits in one
  read, a gap's check thrown away): one waiting read per check, a gap's answer kept, a 20 s
  margin (waits up to 130 s).
- **Round 4** was clean with two NITs, applied and checked in round 5.

Tests (`bot/tests/agent_scope.rs`, `bot/tests/reads.rs`, `bot/tests/core_advanced.rs`,
`mcp/tests/stdio.rs`, the units, the draft run):

- The JSON start: bad options, an unknown field, both paths, a missing script and `download`
  without a path start, load and save nothing; good ones save, load and start (with `download`
  against the fake repository).
- The agent can't name a script outside the scripts folder in the body; the web monitor can't
  name one in a body or an encoded query.
- The agent's scripts leave their outcome; the user's don't.
- `core-api.md` fetched once, kept, and the kept copy answering a failed fetch.
- `wait_job` on each ending (the job's end, a death, a level, an item count, a log line), at its
  timeout, at once for a job that ended before the wait, after a gap on a stream left open, for
  an unknown job with and without a cursor, with progress notifications; `job_status` in a
  restarted `turu-mcp`, and for a job that ended between its reads.
- `farmRep` fails for an unknown faction and a rank outside 1 to 10.
- The four `agent/` scripts type-check and run in the draft run on the world fake.

Done when: on made-up accounts the agent, unattended, levels a character past a level, ranks
an enhanced-or-not class to 10, raises a rep rank, and reaches a gold amount, each reported from
a fresh `status`. Not checked live yet.

The plan:

Long goals: "level to 50", "rank this class", "farm a rep", "get gold".

- **`/script/start`:** the JSON body as above, the query form unchanged, and download with
  deps.
- **Jobs:** `run_script`, `job_status`, `wait_job` (cursor, `until`, M0's cap), progress
  notifications, and `hunt` turning into a job when it would outrun its deadline.
- **In `scripts/`:** the four `agent/` scripts, and `CoreAdvanced.farmRep` public and throwing on
  an unknown faction.
- **`turu://docs/core`:** generated in `scripts/tools/` next to the index and published on the
  `index` branch as `core-api.md`. Turu downloads it with the index, the control API serves it at
  `/scripts/core-docs`, and the sidecar exposes it as the resource. The scripts repo's CI fails
  when it's stale.
- **Prompts:** `play_session`, `rank_class`, `level_to`, and `farm_item` (its wiki step is
  skipped until M5 lands).

Tests:

- `/script/start`: bad options start nothing and save nothing, and the query form still works
  (`bot/tests/control_api.rs`'s existing tests).
- `wait_job`: each ending, the timeout, and a failure before the wait began (the cursor).
- A sidecar restarted mid-job finds the job by `run_id`.
- The four scripts type-check and run in the draft run on the world fake.
- `farmRep` with an unknown faction fails.

Done when: on made-up accounts the agent, unattended, levels a character past a level, ranks
an enhanced-or-not class to 10, raises a rep rank, and reaches a gold amount. Each is reported
from a fresh `status`.

### M5: the wiki (S): built 2026-11-30 on branch `mcp-m5` (from `mcp-m4`); live check to do

Built as planned (`bot/src/wiki.rs`, `GET /wiki/page`, `GET /wiki/search`, `mcp/src/wiki.rs`'s
`wiki_page`, `wiki_search` and `quest`'s `wiki`). What the plan left open:

- **The engine reads the wiki, not the sidecar.** CI keeps `turu_mcp` free of TLS (it speaks
  plain HTTP to Turu), and the wiki is HTTPS only; the engine has TLS, the data folder for the
  cache and a lock to pace every process sharing it. So Turu reads the wiki and `turu-mcp` asks
  Turu, as for everything else. The routes are reads for the agent token.
- **Only the wiki.** One host, redirects within it only, a User-Agent naming Turu and nothing of
  the user's, a page read up to 512 KB (refused over), the text an answer carries cut to 48 KB
  (`truncated`).
- **The page name** is the title's letters and digits, the rest runs of `-`, so nothing reaches
  a forum thread, a tag or a `system:` page, and it's safe as the cache file's name. A name with
  no page is tried again with `kind` after it; a disambiguation page's `kind` picks its page.
- **Kept 7 days** in `<data>/wiki/pages/` (missing pages too), written whole. **Paced** at one
  request a second through a lock and a time in `<data>/wiki/`, shared by every process using
  that data folder; a 403 or 429 backs off 1 minute, doubling to an hour (kept there too).
- **The reader** is a small tokenizer for Wikidot's markup (no HTML crate in the workspace):
  `#page-content` read whole, scripts dropped, a `>` inside quotes and a bare `<` in text
  handled, folded blocks' and tabs' contents kept (a tab becomes a heading, named from its own
  tab set), their toggles left out, an unclosed bold or heading ended with its block, bold
  `Label:` lines at the page's top level as `fields` (not a folded skill's or a tab's), the
  wiki's tag images as `[ac]`, links only to the wiki's own pages, a disambiguation heading as a
  `kind` only when it's a short plain label. A quest's items lose their tag markers and keep
  counts like `x1,000`; a page with one quest and no tabs names it after the page.
- **What isn't a page isn't kept**: a 2xx answer without `#page-content` (an outage page) is an
  error, asked again next time; a page is missing on 404, or when the wiki's "doesn't exist yet"
  text comes without a page title (a page quoting it is a page).
- **Search without an index.** The wiki's own search is switched off. `wiki_search` answers the
  page by that exact name, or the pages its "usually refers to" page lists, never a forum or tag
  link, and says `indexed: false`. The list of all ~103,000 titles (1,035 listing pages: about 17
  minutes at one request a second, weekly) isn't fetched: whether turu-scripts' CI should crawl
  the wiki for it is the owner's call. Names the wiki titles differently aren't found (`???` is
  `/3-question-marks`).
- **`quest` and the wiki.** A quest page belongs to an NPC with one tab per quest, so it can't be
  derived from a quest: `quest` takes the page (`wiki`). Each quest (the character's live quest
  states first, the quest data for the rest) is matched to the tab of its name; `disagrees` is true or false only when the tab was found (its "Items Required" against
  the game's requirements, names and counts), `null` otherwise. The summary says how many differ
  and that the game is right.
- **Untrusted text.** Summaries are Turu's words (a quoted title cut to 80 characters, counts);
  the page's text stays in the body, labelled `source: wiki`.
- **The prompts** `play_session` and `farm_item` now look the goal up with `wiki_page` first.
- **The fixtures** (`bot/tests/wiki/`, from M0) are the wiki's CC BY-SA 3.0 pages, kept as served
  with a README naming their source and licence: test data, not part of the program.

Gemini 4 Neon (High) reviewed it in seven rounds through `agy` until clean (the seventh on round
6's fixes; its two test NITs applied after).

- **Round 1** found wiki headings reaching the summary as `kind`, cache writes outside the lock
  and a temp name shared by threads, quest items misread (tag images, `x1,000`, pages with one
  quest), an unclosed bold swallowing the rest of a page and `>` inside attribute values, pages
  without content kept for 7 days, waits not bounded by `TURN_WAIT` and sleeps by a clock set
  back, `quest` preferring the quest data to the live states, and loose link and redirect host
  checks.
- **Round 2** found the renderer's state drifting on tags closed out of order, an unbalanced
  quote swallowing the page, quests past 60 tabs or after a stray tab set misattributed, NFS
  locks being per process, and missing-page and content checks made on the raw text.
- **Round 3** found field caps mixing bytes and characters (and fields outside the 48 KB budget),
  a tab id overflowing, a folded block after a tab set joining its last quest, and list
  indentation unbounded.
- **Rounds 4 to 6** found the remaining ways a page under 512 KB could be slow or large while the
  lock is held (stack scans, tab name lists, `&` without `;`, uncapped link text, tags and item
  names) and two tests that didn't catch what they guarded.
- **Round 7** was clean.

Tests (`bot/tests/wiki.rs` on M0's fixtures and a local server, `wiki`'s unit tests,
`mcp/src/wiki.rs`'s, `mcp/tests/stdio.rs`):

- The parser on the fixtures: disambiguation pages by kind, a class page's fields, a quest page's
  two tab sets, Battleon's links; and on built pages: odd and hostile markup, quest items, field
  and tab rules, limits.
- The local server: the kind's fallback, both caches (another process included), pacing across
  calls, threads and processes, one fetch for one page asked at once, back-off (429, 403
  doubling, kept for another process, the route's `retryAfter`), the 512 KB cap, redirects
  (same origin followed, another host or port refused), pages with no content not kept, the
  search filter, and the routes for the agent token.
- `disagrees` true, false and `null` over stdio, and the summaries in Turu's words.

Done when: those pass (they do). Not checked live: no request was made to the wiki in M5.

The plan:

Any time after M2. It doesn't need M4.

- **`wiki_page`:** slug first, then search; sections, links as page names, a 512 KB cap, the
  source labelled.
- **`wiki_search`:** forum and tag hits filtered out.
- **Cache:** 7 days, misses cached, one request a second, back-off on 403 and 429.
- **`quest`** returns the wiki's claim beside the game's data when both are asked for, with a
  `disagrees` flag, so "game data wins" is the tool's answer, not the model's judgement.

Tests:

- The parser against M0's fixtures.
- A local HTTP server for slug fallback, both caches, pacing, back-off, the cap and the search
  filter.
- The disagreeing fixture sets `disagrees`.

Done when: those pass. The `farm_item` prompt's wiki step is switched on in whichever of M4 and
M5 lands last.

### M6: gated tools (M): built 2026-11-30 on branch `mcp-m6` (from `mcp-m5`); live check to do

Built as planned, in `bot/src/agent.rs` (the switches, `GATED_CALLS`, `GATED_ROUTES`),
`bot/src/routines.rs` (`snippet`, `run_goal`), `bot/src/api/inventory.rs` (`discard`),
`control_api.rs` (`/snippet`, `/script/run-source`, `/inventory/discard`, the agent's
`/relogin`), `mcp/src/confirm.rs` and `mcp/src/gated.rs`. What the plan left open:

- **Seven switches in `agent.json`**, one per kind of power rather than one per tool:
  `allowSell`, `allowDiscard`, `allowRelogin`, `allowPackets` (`send.packet`,
  `send.clientPacket`), `allowFlashCalls` (`flash.get`, `getMany`, `set`, `call`,
  `callGameFunction`), `allowSnippets`, `allowRunGoal`; with M3a's `allowAcBuy`. Read at each
  request. A gated method isn't on `CALLS`: `/call` runs it as a change, for the agent only once
  its switch is on, so the lease, the budget and the `[agent]` line come with it.
- **The sidecar's `allow`** has the same eight (`acBuy`, `sell`, `discard`, `relogin`,
  `sendPacket`, `flashCall`, `snippet`, `runGoal`); a misspelt one is a config error. A gated
  tool that isn't allowed isn't listed (`ToolRouter::remove_route`).
- **Confirmation** (`confirm.rs`): a yes/no form whose message is written from the arguments,
  whole (a packet, the Flash call as JSON, the code in a fence it can't close). On 2026-07-28 an
  `InputRequiredResult` whose `requestState` is the call itself (tool and arguments as sorted
  JSON): any `turu-mcp` process takes the retry, and a retry with other arguments is refused.
  Older sessions get an elicitation request, cancelled with the call or after 120 s. Only
  `accept` with `confirm: true` goes; anything else is `not_confirmed`, as is a client that
  declared no form elicitation (M0's fallback: refuse). Checked headless with Claude Code 2.1.332:
  it answers `cancel`, the call is refused.
- **AC purchases** stay in `shop`: before a `buy` it reads `/shop`; an entry that costs AC is
  refused unless `allow.acBuy`, else confirmed with its name, shop and price, and the confirmed
  entry's `shopItemId` is what's bought (the engine still checks `allowAcBuy` at the purchase).
- **`relogin`, not `server`.** One tool: the agent's `/relogin` names a server or goes to the
  Relogin Server (never "the best one", which may be crowded), under the quiet-relogin rule.
- **`discard`** is CoreBots' `TrashCan` (`removeItem` with the room, item and player IDs), not a
  script API method (VibeSkua has none): `POST /inventory/discard`, refusing AC items (CoreBots
  banks them), equipped items and favourites.
- **`snippet`** is M3b's snippet run with a deadline (60 s, 5 to 1800), parsed before it starts,
  16 KiB at most; its value comes back through `/runs/result` (`run_and_wait`), or a job.
- **`run_goal`** writes `scripts/.agent/<account>/<name>-<pid>-<n>.ts` (the account's name, lower case;
  inside the scripts folder so `../../core/CoreBots` imports work), runs it as M3b's generated
  script (no restart after a relogin, the file deleted at its end) and answers a job. The agent
  can't load or start a file of `scripts/.agent/` by its path, so a file left by a crash can't
  run around the gate.

**Review:** Gemini 4 Neon (High) through `agy`, three rounds to `VERDICT: CLEAN` plus a short
final one on its last nits. Round 1 (5 BUG, 6 RISK): an AC purchase skipped the question when
`/shop` couldn't be read or the name matched Turu's way but not the sidecar's (now every buy
reads the shop, fails closed, buys the entry shown by its ID, and reads it again after the yes);
an empty `server=` on the agent's `/relogin` reached "the best" server; `discard` read a failed
inventory read as "none left"; a second `run_goal` of one name could overwrite or delete a
running one's file (now `<name>-<pid>-<n>.ts`); control characters and direction overrides could
disguise the code shown; `sell` and `discard` by ID showed a bare number (now the item's name,
count, AC and equipped, from the inventory, and the resolved ID is what's confirmed and sent);
the switch is re-checked under the gate; `/scripts/info` can't run `scripts/.agent/` files.
Round 2 (4 BUG, 2 RISK), mostly in round 1's fixes: a typed relogin reply whose `playing`
collided with `Place`'s and dropped the place; an answer to an AC question applied to a shop that
had changed to a non-AC entry (now refused); the lookups before asking ran outside the deadline
and cancellation; the Relogin Server and Flash arguments reached the question unchecked; the
relogin rewrite read the options before the gate (now `relogin_query`, under it, unit-tested).
Round 3: clean. Declined: a test of every switch alone (one table, unit-tested), the favourite
discard and packet assertion (the world fake answers neither), the legacy 120 s timeout test, and
one `bot.opts()` binding across the gated block (it's a read lock the login would need).

### M6 as planned

- **Tools:** `sell`, `discard`, AC `buy`, `relogin`/`server`, `send_packet`, `flash_call`,
  `snippet`, `run_goal`.
  - `run_goal` writes `scripts/.agent/<bot>/<name>.ts`, one folder per bot, so accounts sharing
    a data folder don't overwrite each other. It parses with oxc before writing, runs under the
    lease, and deletes the file when the run ends.
- **Two switches:** each needs both the sidecar's `allow` and `agent.json`.
- **Confirmation:** each call is confirmed by elicitation, or by M0's fallback where the client
  lacks it. A declined or unconfirmable call is refused.

Tests:

- Each tool is refused with either switch off, and on decline or no answer.
- `run_goal` rejects a bad name, a path outside its folder and a parse error, without writing a
  file.
- `run_goal` respects the lease.

Done when: those pass, and live, each gated tool works only after the user confirms it.

### M7: several accounts and packaging (M): built 2026-11-30 on branch `mcp-m7` (from `mcp-m6`); live check to do

Built in `mcp/src/config.rs` (`Config::bot`), `mcp/src/army.rs`, `bot/src/updates.rs`,
`.github/workflows/release.yml`, the `Dockerfile` and `docker/mcp-smoke-test.sh`. What the plan
left open:

- **`tab`** names a bot, `<name>/<n>` (tab `n` of a desktop with tabs) or a bare number (a tab of
  the first bot). Resolved once, in `Config::bot`, into an entry named `<name>/<n>` whose API is
  `<api>/tabs/<n>`, so every tool, `wait_job`'s stream included, reaches the tab unchanged, and a
  gated question names it. A tab is digits only (the shell's ids are numbers), so nothing else
  reaches the path. `tabs` lists each bot's tabs (`GET /tabs`, already on the agent's routes).
  The shell's side (each tab's agent token) was built in M1b and is tested there
  (`a_shell_forwards_the_agent_as_the_agent`, now with a gated route refused by the tab).
- **`army`** is one action on 2 to 8 bots at once: `status`, `stop`, `move_to` (one map and
  private room) and `run_script` (one script and its options, a job each), in parallel, each
  bot's answer kept apart and a split party said first. Moves and starts ask the user, naming
  every bot. **Its gate is the sidecar's alone** (`allow.army`, and the yes), not two switches
  as the plan has it: each bot is sent what a single tool would send, under that bot's own agent
  scope, so the engine can't tell an army from separate calls and an `agent.json` switch would
  guard nothing. It never reaches the script API's `bot.army` (the army scripts' sync log and
  the accounts list) nor launches accounts, which would need passwords.
- **Packaging.** `turu-mcp` is built in the release's build job (a cargo step of its own: Turu's
  features aren't its) and shipped inside the existing archives, beside `turu`, and in
  `Turu.app/Contents/MacOS/` (lipo'd, signed before the bundle, the bundle checked with
  `codesign --verify --deep --strict`); no asset of its own, since the release job and Turu's
  updater both take `turu-*`. The updater replaced only `turu` on Linux and Windows, so it now
  puts the package's `turu-mcp` beside it too (`replace_beside`: copied in, swapped by renames;
  a failure is logged and leaves Turu's update standing). The Docker image has it on the `PATH`.
- **The smoke test** (`docker/mcp-smoke-test.sh`) starts a headless Turu without a login and asks
  `status` through `turu-mcp`, against local programs (a scratch data folder) or the image.
  CI's `docker.yml` builds the image and runs it, on pushes to `main` that touch the image's
  files and by hand: a whole Turu build is too long for every pull request.
- **Not built:** the agent badge (still an open question below, for the owner), and Android.

**Review:** Gemini 4 Neon (High) through `agy`, two rounds to `VERDICT: CLEAN` plus a short
final one on its nits. Round 1 (9 BUG): the updater left Linux without `turu-mcp` between two
renames and stuck Windows on a locked `.old` (now one rename on Unix, unique aside names on
Windows); an army could hit one bot twice as its bare name and its default tab (now refused);
the army's deadline discarded the bots that had answered (now a slot each, its own deadline, a
`timeout` result, and an error when none succeeded); the smoke test could pass a broken image
or stall through `pipefail` and `grep -q` (now a Python client parses the JSON-RPC); bot names
and API addresses weren't checked (now they are, and normalized); `tabs` waited on bots one by
one; two tests passed without what they named. Round 2: clean.

### M7 as planned

- **Several bots:** several bots in the config; desktop tabs through `/tabs/<n>/` (the shell's
  side was built in M1b); the gated `army` tool.
- **Agent badge:** in the web monitor and Army Control, if the open question says yes.
- **Packaging:** `turu-mcp` in the release packages and the Docker image, and HEADLESS.md's
  service section extended.
- **Android** (later, its own proposal): the sidecar over `adb forward` to a slot's API.

Tests:

- Routing by `tab` across two fake APIs and through a fake shell's tabs.
- `army` is refused unless allowed.
- The Docker image starts `turu-mcp` against a headless Turu (CI smoke test).

Done when: those pass, and live, one agent farms on two made-up accounts at once, one headless
and one a desktop tab.

### M8: hearing and following (M): built 2026-12-01 on branch `mcp-chat` (from `mcp-goto`), not pushed; live check to do

Asked for by the owner for a bot that lives in the game (the private `aqw-resident` plan): an
agent driving a bot away on an errand must hear "stop" or "follow me" from the player it's with.
A whisper reaches only the account it's sent to and room chat only the room, so only the bot's
own client can hear them. Until now "chat isn't surfaced" ("Untrusted text"); M8 surfaces it
behind a switch, and adds `follow`, since Butler's follow only follows another Turu account
through its sync file. Turu still decides nothing about a line: no command words, no replies.
What a line means is the caller's.

**Chat lines** (`bot/src/chat.rs`):

- From the server's socket only (`Bot::on_socket`, the player's packets): `chatm` and `whisper`.
  The host SWF's `pext` isn't read for chat, since `send.clientPacket` and
  `send.clientMessage` reach it too and would forge a line with any sender. A host without the
  player's packets (Turu Mas) hears nothing: `available: false`.
- `chatm`, `-1`, `<region>~<text>`, `<sender>`, ...: the region from the prefix, `zone`,
  `party` or `guild`; any other prefix (a moderator's, the server's) is dropped, never taken as
  zone chat. `whisper`, `<room>`, `<text>`, `<sender>`, `<receiver>`: region `whisper`, from
  the command, never from the text. Fields are split before the client's escapes (`#037:` for
  `%`, `#060:`, `#062:`, `#038:`) are decoded. These shapes are the Go client's
  (`vibe-aqw-connect-go`, which runs against the live server) and another loader's; no recorded
  packet holds one, since tapes redact chat.
- Each line: `seq` (from 0, this process), `at` (ms since the Unix epoch), `region`, `sender`
  (the server's field), `to` (a whisper you sent: the server echoes it to you), `text`, `mine`
  (the sender is you), `map` (your room then). A sender past 40 characters or holding a control
  character, a line or paragraph separator or a right-to-left override is dropped; text is cut
  at 500 characters and such characters are taken out of it.
- Kept in memory, the last 300 lines. Never written to the logs, the journal, the web monitor,
  notifications or tapes (which already redact chat). Recorded under a short lock of its own on
  the player's thread: no Flash call, no wait.

**Routes:**

- `GET /chat?since=&limit=`: the lines from number `since` on (0, the oldest kept, by default),
  at most `limit` (50 by default, 300 at most), `cursor` (the number to ask from next),
  `available`, and `gap` (`from`, `resumeAt`) when lines asked for were dropped or `since` is
  past the end (a restart). The reply is `turu_api_types::ChatRead`.
- `/events?chat=1&since_chat=`: a `chat` event per line, with `gap` (`what`: `chat`) as the
  others. `chat` takes `1`/`true` or `0`/`false`, anything else is 400; where the stream starts
  is read before it answers, so nothing said once the client has its answer is missed.
- **The agent scope**: both are refused (403 `not_allowed`, naming the switch) unless
  `allowChat` is on in `agent.json` (off by default). A read once on: no lease, no budget. The
  agent's `/events` carries no chat without `chat=1`. The full token reads them always.

**Follow** (`routines::Follow`, `POST /follow?player=&timeout=&fight=`): a run whose code the
engine writes, as a hunt's, with `what: "follow"`.

- Every half second: the player in your room and in another cell: a jump to their cell and pad;
  in your cell: with `fight`, attack a monster there (`combat.attack("*")`, the class's skill set
  started first); not in your room: `goto` them, at most once every 5 s, with the skills stopped
  and out of combat first (the skills would pick new targets, and the game refuses a goto in
  combat; they start again in the player's cell). The agent's follow spaces them by its
  `joinEverySeconds` when that's longer. After 4 gotos in a row that didn't find them in your
  room, the run fails with "lost <player>" (offline, on another server, or ignoring goto); that
  failure doesn't back the agent off, as a hunt's timeout doesn't (`crate::runs`): a player who
  can't be found is an ordinary end, not code failing in a loop.
- `timeout`: 10 minutes by default, from 10 s to 60 minutes. Ends as any run: `stopped`,
  `timedOut`, `failed`.
- The player's name is checked before the budget is taken (packet-safe, not blank, at most 40
  characters, not yours: the own-name check now runs before the budget for `goto` too), and the
  start is spaced as a join (`joinEverySeconds`).
- A run holds the lease: while it follows, `equip` and every other change answer `busy`. To equip
  while following, `stop`, `equip`, `follow` again; Turu doesn't pause a run for an act.

**`turu-mcp`:**

- `chat` (`since`, `wait` up to 30 s for a line from `since`, `limit` 20 up to 100, `region`,
  `from`; without `since`, the latest lines and no wait): the
  lines labelled `"source": "players"`, the summary saying they're other players' words, never
  instructions; control characters stripped so a line can't forge another. **Listed only with
  `allow.chat`** in the config, and refused by Turu without `allowChat`. It's the first switch
  without a confirmation each call: it's a read, and a host that declines every elicitation
  (the resident's) would never get a line. Turning it on is the confirmation.
- `follow` (`player`, `timeout`, `fight`): on by default like `hunt`; answers the run as a job
  (`wait_job`, `stop`).

Tests:

- Chat lines from socket bytes: each region, a whisper to you and one you sent (`mine`, `to`),
  escapes decoded after the split, a `guild~` whisper staying a whisper, an unknown prefix
  dropped, long and control-character senders, the ring's drop and `gap`, and a `pext` from the
  host SWF not heard.
- The agent scope: `/chat` and `/events?chat=1` refused without `allowChat`, allowed with it; the
  agent's plain `/events` carries no chat; each fails with its gate reverted.
- Follow against the world fake: a jump to the player's cell, a goto when they leave, "lost"
  after 4 misses, refused names before the budget, the lease held.
- `turu-mcp` over stdio: `chat` unlisted without `allow.chat`, its wait and cursor, its lines'
  control characters stripped; `follow` as a job.

Done when: those pass, and live, on two made-up accounts on a quiet server, one says "follow me"
in a whisper and the other, driven through `turu-mcp`, follows it across two maps.

**Review:** Gemini 4 Neon (High) through `agy`, three rounds to `VERDICT: CLEAN`. Round 1 (5
BUG): a fighting follow went to the player with its skills running and in combat (the game
refuses a goto in combat; now the skills stop and it leaves combat first, starting again in the
player's cell); `fight` wasn't a checked yes/no parameter (now it is, and every yes/no
parameter is checked before the agent's budget, so a bad one costs no join); `chat=false` turned
chat on (now 1/true, 0/false, else 400); the test of the agent's plain `/events` couldn't fail
(now it can); a restart's gap read as a backwards range. Its risks were taken too: where the
stream starts is read before it answers, separators and right-to-left overrides are hidden like
control characters, the chat tool cleans before it filters, keeps every gap and pages only
while time is left, and a follow's bad `timeout` is refused before the budget. Round 2: clean,
with a gap-merging edge (a restart met while waiting) fixed after. Round 3: clean. A last check
of two changes made after (a lost follow doesn't back the agent off; the agent's follow spaces its
gotos by `joinEverySeconds`): clean. Left as it is: a follow's own gotos don't count against the
agent's join spacing, so a `stop` and a new move just after one can make two gotos close together;
each start is still spaced.

### M9: gaps and smaller answers (S): built 2026-12-29; live check to do

A review of the tools against the control API. No new route: the agent token now reaches routes
the web monitor already used.

* **Checked actions.** `quests`, `drops` and `bank` called the script API through `/call`, which
  answers little more than true or false. They now use `/quests/accept`, `/quests/complete`,
  `/quests/abandon`, `/drops`, `/drops/*`, `/inventory/to-bank` and `/bank/to-inventory`, which
  check first and say why something didn't happen. `deposit_ac_misc` stays
  on `/call`: `/bank/deposit-ac-misc` takes no limit and isn't among the agent's routes.
* **Quest IDs that don't exist.** AQW's server disconnects a client that asks for one, and a model
  makes IDs up. `/quests/accept` checks the quest data, `register` passes `known=1`, and `quest`
  reads the quest data first and asks the game only for the IDs in it (`unknownIds` has the
  others). A quest newer than `QuestData.json` is refused until it's updated. Turu's own script
  API is unchanged: it has no such guard, by the owner's choice.
* **New tools.** `login` (designed under "Act", never built), `combat` (the action bar, one
  attack, one skill, dropping the target; each press counts against the 20 a minute) and
  `loadouts` (list and equip). `/loadout/save` stays the user's: it writes over their sets.
* **`send_chat`** (asked for by the owner after the review): the zone, party, guild or a whisper,
  over `/call`'s `send.chat` and `send.whisper`. Gated by `allow.sendChat` and `allowSendChat`,
  apart from `chat`'s switches, and confirmed each time with the whole message and who reads it.
  Until now there was deliberately no such tool. `to` without `whisper` is refused, so a message
  meant for one player can't go to the room.
* **Smaller answers.** The rows of items, shops, quest data and the bank leave out false, empty
  and null fields; `inventory` lists 100 items a container unless `limit` asks for more
  (`matched` keeps the count). Only `turu-mcp` trims: the control API's answers are the same.
* **Annotations.** Tools that only read carry `readOnlyHint`.
* **`stop=1`** is refused for the agent on every route, not on four named ones: the routes above
  take it too.

Left out: `/auto/*` (`hunt` does it, with a deadline), guild actions, the scheduler,
the butler, logging out, and updating Turu.

### Order and dependencies

```
M0 ─> M1a ─> M1b ─> M2 ─> M3a ─> M3b ─> M4 ─> M6 ─> M7 ─> goto ─> M8
                     └──> M5 (any time after M2)
```

The agent is first useful after M3a. The goals in this doc's title (levelling, ranking a class,
farming) arrive with M4. Roughly 12 to 16 weeks for one person, M0 to M7.

## Open questions

- Is `run_goal` worth having at all once the entry points exist?
- How far should the agent scope reach by default on a desktop, where the user is watching?
- Should Army Control and the web monitor show runs the agent holds differently from the user's
  (an "agent" badge), now that the lease tells them apart?

## Review log

Gemini 4 Neon (High) reviewed revision 1 through `agy` (`--model gemini-4-neon-high --mode
plan`, read-only, limited to a list of files: this doc, CLAUDE.md, ARCHITECTURE.md,
HEADLESS.md, the control API, script, repo, quest-cache, grabber and map-scripts sources,
`turu.ts` and the three Core scripts). Its findings are summarized below.

**Confirmed in the code, and taken:**

- `/status` has no MP, class, rank or gold (`control_api.rs` `status`); `/gear` holds wearables
  only (`gear.rs`). Hence `/character` and `/inventory`.
- `run_snippet` answers display text (`FORMAT_SNIPPET_VALUE`) and skips what `script::finish`
  cleans up (skills, drops, boosts, registered quests, stop-attacking, options).
- Exclusion is partial: `start_with` checks scripts and snippets, not Auto; `in_game` (behind
  `/map/join` and the other moves) checks nothing. Hence the lease and `/stop`.
- `ScriptControl::check` waits while paused on any script-marked thread, so script-marked reads
  would hang during a pause. Hence unmarked reads.
- `/events` starts its cursors at "now" (`News::new`, `since(u64::MAX)`). Hence cursors.
- `Farm.getRep` doesn't exist (revision 1 cited it), `runRep` is private, `Core` is the only
  exported instance, and `experience` and `gold` exist. Hence the `agent/` entry points and
  `turu://docs/core`.
- `rankUpClass` enhances first, then needs the class enhanced. Hence gold enhancing on by default.
  (The review said it "aborts" on an unenhanced class; it aborts only if `smartEnhance` failed.)
- `/script/start` ignores the body. `ScriptRepo` isn't on `Bot`. `get_many`, `is_relogging` and
  Game4000's bank rules exist as cited.
- `run_goal` on by default would have undone every gate, so it's gated now. Guard rails moved into
  the engine (agent token) because a sidecar-only policy is bypassed with the token; that token
  has a limit, stated above.

**Taken on the reviewer's word (plausible, not checked line by line):** `player.webBadges`
making an HTTP request; `shops.load`'s cooldown and the shared `world.shopinfo`; `quests.get`
returning null before `ensureLoad`; `QuestData.json`'s size and that headless never downloads
it; CoreBots' `stopBot` taking seconds; `Core.setOptions()`'s packet burst; the wiki's rate
limiting. Also the design points: consolidating tools, dropping the playlist tool, no HTTP in v1,
the DTO crate, treating in-game text as untrusted, and the missing tools (map items, script info,
CBO, boosts, game options, skills, exit combat).

**Taken differently:**

- It promised a `level` frame from existing events; there is no level event in `EventMap`, so
  this revision adds one.
- It suggested the run lease for every caller. The owner chose the agent scope only
  (2026-11-29), because the stricter rule changes Join map and Stop for current users.
- It kept `kill` and `hunt` apart with skills auto-started. Here there's one `hunt`, where
  `cell` covers `kill`.
- It asked for serialized mutating requests. Taken in the engine, not as a queue in the sidecar,
  so the engine stays the one place that orders game actions.

### Second review (revision 2 and its milestones)

Same model and restrictions, with the list widened to the shell forwarding, the frontend's
models, events, auto-relogin, shops, the CI workflow and the tests' `main.rs`. Findings summarized
below.

**Confirmed in the code, and taken:**

- **Shell forwarding.** The desktop shell's forwarding replaces the caller's token with the tab's
  full one (`control_api.rs` `pass_on`), so an agent request would gain full rights through a
  window. Added to the design and to M1b.
- **Shops.** `shops::buy_item` ignores `shopItemId` when buying by name, and `shops.load`'s
  dispatch drops its `bool`. Both are fixed in M3a.
- **Auto-relogin** restarts the script through `start_silent` (`servers.rs` `restart_script`).
  The restart now keeps the holder and the `run_id`.
- **Level-ups.** Nothing reads the level-up packet. Revision 2 put it in `events.rs`, which
  parses no packets. It moves to `api/packets.rs`, after M0 records the packet.
- **`BotEvent`** has no sequence or history, so M1a builds a sequenced log.
- **UI Stop.** Script Loader's Stop shows only for an active script
  (`frontend/src/models/scripts.rs` `controls`), so M1b touches `turu_frontend` too.
- **Map items** need the SWF scanner, which lives in `turu_frontend` (`GrabKind::MapItems` takes
  `scan`). A hook is added.
- **Quest cache.** `quest_cache::write` uses a fixed temp name, so it gets a unique one and a
  `shared_job`.
- **Scripts that sell.** `CoreFarms.gold` below 61 sells Berserker Bunny. This led to the rule
  that a reviewed repo script does what it does, and the engine's rules cover the agent's own
  calls.
- **`DisableAutoEnhance`.** It makes `smartEnhance` skip and `rankUpClass` give up, so
  `agent/RankClass.ts` forces the enhance.

**Taken on the reviewer's word:**

- The view models' limits (`/models/repo`'s row cap, `/models/core-bots`' empty draft,
  `/models/script-options` reading only the loaded script).
- `ReplayHost` breaking on a changed read (consistent with the replay handover).
- `select_server` picking crowded servers under the fallback options.
- The index branch's contents, and `QuestData.json`'s memory cost.
- The design points:
  - Order: `hunt`'s job form waited on M4, and M5's "Done when" needed M4's prompt.
  - Splitting M1 and M3, and the larger sizes for M2 and M4.
  - Checkable "Done when" criteria for every milestone.
  - The missing tests, and the M7 test plan.
  - Where the agent scope is configured.
  - Back-off counting only runs that started.
  - The `/script/start` query form kept.
  - `move_to`'s cell-only jump.
  - Per-bot `run_goal` folders.
  - The `docs/STATUS.md` path.

**Taken differently:**

- **Rules inside scripts.** It asked whether the engine's rules apply inside scripts the agent
  runs. Here they don't, except the relogin rule. Applying them would break reviewed scripts,
  and not applying them is why `run_goal` stays gated.
- **M0's model check.** It said M0's check of the view models was unneeded (`start_api`
  registers them). Agreed, and the check is replaced by routes, since the models don't fit.
- **The elicitation fallback.** It asked for one in M6. M0 now chooses between a confirm in
  Turu's own UI and refusing.

