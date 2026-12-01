# AQW MCP: handover

For the next agent continuing the MCP server that lets an AI agent play AQW through Turu. The
design and the plan are in `docs/AQW_MCP_PROPOSAL.md`; this file says where the work stands,
what to read, how it was done and what to watch for. Updated 2026-12-01 (M7 built; then `goto`, and M8, hearing and following, built).

## Where it stands

| Milestone | State | Commit (on `main` unless said) |
|---|---|---|
| M0: spike and measurements | done; findings in the proposal's M0 section | (notes only) |
| M1a: events and reads | done | `c2222ee29` |
| M1b: the agent scope | done | `f58f737cf` |
| M2: read-only MCP | done; live check to do (below) | `feat: Serve read-only MCP ...`, after `f91f8780a` |
| M3a: acting, direct | done on branch `mcp-m3a`, not merged or pushed; live check to do (below) | `d265b16bc` on `mcp-m3a` |
| M3b: hunts and enhancing as runs | done on branch `mcp-m3b` (cut from `mcp-m3a`), not merged or pushed; live check to do (below) | `e86935538` on `mcp-m3b` |
| M4: routines and jobs | done on branch `mcp-m4` (cut from `mcp-m3b`), not merged or pushed; live check to do (below) | `feat: Run scripts as jobs ...` on `mcp-m4` |
| M5: the wiki | done on branch `mcp-m5` (cut from `mcp-m4`), not merged or pushed; live check to do (below) | `feat: Read the AQW Wiki ...` on `mcp-m5` |
| M6: gated tools | done on branch `mcp-m6` (cut from `mcp-m5`), not merged or pushed; live check to do (below) | `f377bbef4` on `mcp-m6` |
| M7: several accounts and packaging | done on branch `mcp-m7` (cut from `mcp-m6`), not merged or pushed; live check to do (below) | `2efb6fe31` on `mcp-m7` |
| `goto` (to another player; packet fields checked) | done on branch `mcp-goto` (from `main` after M7), not pushed; live check to do | `f1e6515ef` on `mcp-goto` |
| M8: hearing and following | done on branch `mcp-chat` (cut from `mcp-goto`), not pushed; live check to do (below) | `feat: Hear the game's chat ...` on `mcp-chat` |

turu-scripts carries the type copies of `bot/js/turu.ts`: the `levelUp` event (`64b9267`) and
M3a's `quests.abandon`, `bank.depositACMisc` and `shops.load` answering a boolean (`cb3f5cd`,
on its `main`, not pushed). `d265b16bc` points the submodule at `cb3f5cd`: push turu-scripts
first, then turu-next (the push command below checks it). M4's scripts (`agent/`,
`CoreAdvanced.farmRep`, `tools/build-core-docs.mjs`, `core-api.md`, the CI step) are
turu-scripts' `78103f4` (on its `main`, not pushed), which `mcp-m4` points the submodule at.

## What's built

- **The journal** (`bot/src/journal.rs`, `Bot::journal`): numbered news (runs, deaths,
  turn-ins, maps, items, level-ups, logins), the last 1000.
  - `/events` sends it, resumable with `since_news` and `since_log`.
  - A `gap` frame says when reading can't resume where asked.
  - `cursor` is in `/status` and in the run starts' answers.
  - A `levelUp` bot event comes from the server's packet (also `bot.events.on("levelUp")`).
- **The runs** (`bot/src/runs.rs`, `Bot::runs`): every script, snippet and Auto run has an
  `id` and a `holder` (`user` or `agent`).
  - An auto-relogin suspends the script's run and resumes the same run, only for the same
    script, never an agent's as the user's.
  - A Stop during the relogin skips the restart.
  - `runs::heal` ends a suspended run nothing can resume.
- **The agent scope** (`bot/src/agent.rs`, `control_api.rs` `agent_route`):
  - **The token.** `TURU_AGENT_TOKEN`, else `<data>/agent-token`.
  - **What it reaches.** A route allowlist, the script log only, and scripts from the scripts
    folder only.
  - **Rules.** `busy` while anything runs or an auto-relogin is under way; one agent change at a
    time; a budget; back-off after quick failures; quiet-relogin rules; limits in
    `<data>/agent.json`.
  - **`POST /stop`.** It stops the agent's runs only, and is refused while a user run goes,
    because Stop is one flag per bot.
  - **Forwarding.** The desktop shell forwards agent requests with each tab's own agent token;
    Army clients get `TURU_AGENT_TOKEN=off`.
  - **The user's Stop** (Script Loader, the web monitor, `/script/stop`) also ends the agent's
    runs.

docs/HEADLESS.md documents all of it for users: the "Control API" section and the `/events`
table.

## M2, built

What M2 added (the proposal's M2 section has the choices made and what each review round found):

- **Reads** (`bot/src/reads.rs`): `/character`, `/inventory`, `/map`, `/quests`, `/quests/data`,
  `/scripts/search`, `/scripts/info`, `GET`/`POST /cbo`, on the agent's route list (`POST /cbo`
  as a change). Tests: `bot/tests/reads.rs`.
- **Types** (`api_types/`, crate `turu_api_types`): every new reply, `/status` and `/log`.
- **`turu-mcp`** (`mcp/`, crate `turu_mcp`): seven read tools and three resources; the user
  guide is docs/MCP.md. Tests: `mcp/tests/stdio.rs` runs the binary.
- **CI** formats, lints and tests both crates, and checks `turu_mcp` links neither `turu_bot`
  nor TLS. Turu Mas's own lockfile (`air/ane/rust/Cargo.lock`) has `turu_api_types` added.

Gemini reviewed it in four rounds until `VERDICT: CLEAN` (the proposal's M2 section says what
each round found).

Left for M2: the live check on a made-up account on a quiet server, through Claude Code
(`claude mcp add`, docs/MCP.md): the questions of the proposal's "Done when". Check on the way
what only the game can tell, which the tests take on trust:

- the unit of `objData.iBoost*` (`/character` lists boosts by kind until it's known);
- `iCurCP` and `iCPToRank` in `/character`'s class;
- `/map?items=1` on a map with items (the frontend's SWF reader through the hook);
- `/map`'s cells (`map::cells`), and `/quests` loading a quest and reading `reward`'s rates.

## M3a, built

- **`POST /call`** (`control_api.rs` `call`, `agent::CALLS`): one script API method of a fixed
  list, for either token. Each is `Read` (allowed while anything runs) or `Act` (the lease, the
  budget, `[agent] POST /call <method>`). The agent's access is read from the body at the top of
  `agent_route`. Nothing on the list loops (kills, hunts, waits, `ensure*`: off a script thread
  Stop can't reach them) or skips a route's guard (`map.join`, `options.set`, `servers.*`).
- **The AC rule** (`control_api.rs` `agent_buy`): the shop entry is found at the purchase,
  refused when it costs AC unless `agent.json`'s `allowAcBuy`, then bought by its IDs.
- **Reads** `GET /shop`, `GET /skills` (`reads.rs`).
- **Engine gaps**: `quests.abandon`, `bank.depositACMisc` (`inventory::deposit_ac_misc`),
  `shops.load` answers its bool, buying by name with a `shopItemId` buys that entry, `/equip`
  leaves combat first.
- **The agent's helpers** (`agent::Workers`, `Bot::agent_workers`): the skill timer, drop
  grabber and quest turn-ins it starts; its `/stop` and the user's Stop end them, a run's start
  takes over what its end stops. `Workers::around` notes what a call started,
  holding no lock across the call.
- **`turu-mcp`**: the act tools in `mcp/src/act.rs` (a second `#[tool_router]`, added to the
  reads' in `TuruMcp::new`; `#[tool_handler(router = self.tool_router)]` serves both).
- **Tests**: `bot/tests/act.rs` (the world fake from `bank_moves`' tape, behind a host that sets
  `hasInventoryCategories` and keeps purchases), `mcp/tests/stdio.rs`
  `the_act_tools_send_their_routes_and_calls`.
- **Review**: Gemini 4 Neon (High), five rounds to `VERDICT: CLEAN` (the proposal's M3a
  section says what each found).
- **Gaps**: no test of `/equip` in combat (the world fake's combat state is the tape's recorded
  snapshot); Script Loader's Stop button may not show when only the agent's helpers run (no
  run), though `/script/stop` and the agent's `stop` end them.
- **Left for M3a: the live check**, on a made-up account on a quiet server, through Claude Code
  (the proposal's M3a "Done when": a short quest chain, a gold item bought, an item banked, a
  CBO class changed). Check on the way what only the game can tell:
  - the game refuses gear changes in combat (why `/equip` leaves it), and `combat::exit` gets
    out with the skill timer paused;
  - `hasInventoryCategories` on the live client (classes not banked), and `bank.depositACMisc`
    on a real bag;
  - `world.abandonQuest` ending a quest, `shops.load`'s answer, and `bCoins`/`iCost` on an AC
    item (refused) and a free AC-flagged one (bought);
  - the act tools' summaries reading right to the model, `busy` while your own script runs.

## M3b, built

- **Snippet runs** (`bot/src/script/snippet.rs`): `snippet::start(bot, SnippetRun { source,
  what, holder, deadline, after })` claims the snippet flag (refused beside a script, a snippet
  or Auto), runs on its own thread, stops at its deadline (a watchdog on the bot's clock: outcome
  `timedOut`, no back-off), cleans up as a script does, and is panic-safe. The Console's
  `script::run_snippet` is unchanged (same thread, no deadline, no cleanup, same text).
- **Engine-written scripts** (`script::start_generated(bot, Generated { path, after }, holder)`):
  claimed before anything is loaded, the previous script put back by compare-and-set in `finish`,
  the file deleted, never suspended or restarted by an auto-relogin (`script::is_generated`), not
  in Recent Scripts.
- **Routes** (`bot/src/routines.rs`): `POST /hunt` (typed fields; the snippet counts the game's
  `monsterKilled` rewards, not calls), `POST /enhance` (CoreAdvanced's `enhanceItem`, fixed type
  list, standard gold shops), `GET /runs/result` (kept by run ID, last 16; noted inside
  `Runs::begin` via `Start::keeps_result`, filled in last, once the bot is free).
- **`turu-mcp`**: `hunt` and `enhance` (`mcp/src/act.rs` `run_and_wait`: start, then poll
  `/runs/result` within the 150 s call).
- **Review**: Gemini 4 Neon (High), four rounds to `VERDICT: CLEAN` (the proposal's M3b section).
- **Gaps**: no test kills a monster (the world fake's combat is a recording), so `hunt`'s kill
  counting and `item` mode are tested only to their deadline; no test of a generated script under
  a live auto-relogin.
- **Left for M3b: the live check** (made-up account, quiet server): hunt 5 of a drop, enhance a
  class with gold. Check on the way that `addGoldExp` with `typ: "m"` comes once per kill, that
  `kill.monster` in a cell and `hunt.monster` behave in the real game as the generated loop
  expects, and that CoreAdvanced's standard enhancement shops sell no AC-priced entries.

## M4, built

- **`POST /script/start`'s JSON body** (`control_api.rs` `prepare_start`): `{path, download,
  options, resetOptions}`, checked whole before the options file is written and the script
  loaded. The agent's scripts-folder check reads the body's `path` (and again after a download);
  the web monitor refuses a `/script/start` with a body or a `path` in its query, decoded.
- **Job results** (`runs.rs` `note_end`): every run of the agent's that ends leaves its outcome
  at `/runs/result` (noted before it leaves the runs and before the journal's `ended`); hunts
  and enhances keep their fuller result.
- **`GET /scripts/core-docs`** (`repo.rs` `core_docs`): turu-scripts' `core-api.md` at the
  index's commit, kept in `<data>/scripts-core-api.json`.
- **`turu-mcp`** (`mcp/src/jobs.rs`): `run_script`, `wait_job` (`/events` from a cursor as
  server-sent events: journal kinds move the news cursor, a `gap` resets it to `resumeAt` and
  asks for the end, an unknown job is said so), `job_status`; `hunt` past its call hands back its
  job; resource `turu://docs/core`; prompts (`mcp/src/prompts.rs`).
- **turu-scripts**: `agent/LevelTo.ts`, `RankClass.ts`, `FarmRep.ts`, `FarmGold.ts`;
  `CoreAdvanced.farmRep`; `tools/build-core-docs.mjs` and its CI check. The draft run takes
  `agent/` (`DRAFT_FILTER=agent/`).
- **Review**: Gemini 4 Neon (High) through `agy` (the proposal's M4 section has the rounds).
- **Gaps**: the world fake's player is at the caps (level 100, classes rank 10, 93 million gold),
  so `LevelTo` and `RankClass` only reach their early ends in the draft run; `hunt` handing back
  a job isn't driven end to end (its summary is tested).
- **Left for M4: the live check** (made-up account, quiet server, Relogin Server set): through
  an MCP client, `run_script` each `agent/` script with a small goal (a level or two, a class to
  rank 10, a rep rank, some gold), follow it with `wait_job` to its end, then `status`. Check on
  the way that `wait_job`'s cursor survives a `turu-mcp` restart, that a relogin during a job
  shows `relogin: true` and the job goes on, and that `turu://docs/core` answers once
  turu-scripts' `core-api.md` is pushed (it 404s until then: `fetch_failed`).

## M5, built

- **The engine reads the wiki** (`bot/src/wiki.rs`, `Bot::wiki`): `GET /wiki/page?name=&kind=`
  and `GET /wiki/search?q=`, reads for the agent token. Not in the sidecar: CI keeps `turu_mcp`
  free of TLS, and the wiki is HTTPS only.
  - Pages by exact title (`page_name`: letters and digits, the rest `-`), a disambiguation
    page's `kind` picking its page, a missing name tried again with `kind` after it.
  - Kept 7 days in `<data>/wiki/pages/`, missing pages too; one request a second and the
    back-off after 403/429 shared by every process on the data folder (`<data>/wiki/wiki.lock`
    and `pace.json`); 512 KB a page.
  - The reader is a small tokenizer: fields (bold `Label:`), sections, links to wiki pages only,
    disambiguation by heading, quest tabs' "Items Required".
- **`turu-mcp`** (`mcp/src/wiki.rs`): `wiki_page`, `wiki_search`, and `quest`'s `wiki` (a quest
  page checked against the game's data: `disagrees` true, false or `null`). Prompts and
  INSTRUCTIONS look things up on the wiki first.
- **Fixtures**: `bot/tests/wiki/` (M0's pages, CC BY-SA 3.0, with a README). `tools/mcp-spike/`
  can go now that they're copied.
- **Gaps**: no title index (`wiki_search` finds exact titles only: the crawl of
  `system:list-all-pages` is for the owner to decide, proposal's M5 notes); no live fetch was
  made in M5 (only M0's saved pages).
- **Left for M5: the live check**: through an MCP client, `wiki_page` on a class, an item and an
  NPC's quest page, `quest` with `wiki` on one of its quests, and a second read coming from the
  cache (`cached: true`); `<data>/wiki/pace.json` shows the requests a second or more apart.

## M6, built

- **The engine** (`bot/src/agent.rs`): seven switches in `agent.json` (`allowSell`,
  `allowDiscard`, `allowRelogin`, `allowPackets`, `allowFlashCalls`, `allowSnippets`,
  `allowRunGoal`), all off. `GATED_CALLS` (`shops.sellItem`, `send.packet`, `send.clientPacket`,
  `flash.*`) run through `/call` as changes; `GATED_ROUTES` (`/relogin`, `/inventory/discard`,
  `/snippet`, `/script/run-source`) are in `ROUTES` too. `agent_route` refuses either with
  `not_allowed` naming the switch, before the lease.
- **New routes**: `POST /snippet` (`routines::snippet`: M3b's snippet run, parsed first),
  `POST /script/run-source` (`routines::run_goal`: `scripts/.agent/<account>/<name>-<pid>-<n>.ts`, a
  generated script), `POST /inventory/discard` (`inventory::discard`, CoreBots' `TrashCan`). The
  agent's `/relogin` without `server` gets the Relogin Server put in the query.
  `agent_script_refusal` refuses paths in `scripts/.agent/`.
- **`turu-mcp`**: `allow` in the config (`config.rs` `Allow`); `confirm.rs` (elicitation:
  `InputRequiredResult` with the call as its state on 2026-07-28, a cancellable request before);
  `gated.rs` (the seven tools, each removed from the router unless allowed); `shop`'s AC buy in
  `act.rs` (`buy_entry`).
- **Tests**: `bot/tests/gated.rs` (switches, bad names and sources write nothing, the lease, a
  left file not run by path, a snippet's value, relogin never crowded, discard's refusals),
  `mcp/tests/stdio.rs` (listed only when allowed; only a yes to that call goes; an older session
  asked by request; each tool's question shows what it sends; AC buy).
- **Checked live, headless**: Claude Code 2.1.332 (`claude -p` with a `--mcp-config` allowing
  `sell`) gets the question and answers `cancel`; the call is refused `not_confirmed`.
- **Review**: Gemini 4 Neon (High) through `agy`, three rounds to `VERDICT: CLEAN` (the proposal's M6 notes say what each found).
- **Gaps**: no test of `discard` removing an item (the world fake doesn't take items away: it
  answers `done: false`), nor of a sale (`sellItem`'s wait). The confirmation hasn't been seen in
  an interactive client (Claude Code or `agy`).
- **Left for M6: the live check** (made-up account, quiet server, both switches on for one tool
  at a time), in an interactive client: the question's look (the code fenced), a no refusing it,
  a yes doing it: sell a junk item, discard one, relog on a quiet server, a `flash_call` `get`, a
  short `snippet`, a `run_goal` that logs and ends (its file gone afterwards), an AC item refused
  with `allowAcBuy` off.

## M7, built

- **`tab`** (`mcp/src/config.rs` `Config::bot`): a bot's name, `<name>/<n>` (tab `n` of a
  desktop) or a bare number (the first bot's tab `n`), resolved into an entry named `<name>/<n>`
  whose `api` is `<api>/tabs/<n>`: every tool reaches the tab with no change of its own, and
  gated questions name it. Tab ids are digits only. `tabs` (`mcp/src/army.rs`) lists each bot's.
- **`army`** (`mcp/src/army.rs`, gated by `allow.army` and the yes only: see the proposal's M7
  notes for why there's no `agent.json` switch): `status`, `stop`, `move_to` (map + private
  room), `run_script` on 2 to 8 bots in parallel; a split party is said first.
- **Packaging**: `release.yml` builds `turu_mcp` in its own step and ships it in the archives and
  the macOS bundle (signed before the bundle); `bot/src/updates.rs` `replace_beside` updates it
  with Turu on Linux and Windows; the `Dockerfile` builds it into `/opt/turu` with a link on the
  `PATH`; `docker/mcp-smoke-test.sh` (local programs or the image) and `.github/workflows/
  docker.yml` (pushes to `main` touching the image's files, and by hand).
- **Tests**: `config.rs` (tab resolution and what's refused), `mcp/tests/stdio.rs`
  (`a_desktops_tab_is_reached_through_its_bot`, `an_army_moves_and_starts_several_bots_on_one_yes`,
  `tabs` in the every-tool test), `bot/tests/agent_scope.rs` (a gated route through the shell is
  the tab's to refuse), `updates.rs` (`the_mcp_server_beside_turu_is_replaced_with_it`, the
  Windows zip's `turu-mcp.exe`).
- **Review**: Gemini 4 Neon (High) through `agy`, two rounds to `VERDICT: CLEAN` (the
  proposal's M7 notes say what round 1 found).
- **Checked here**: `docker/mcp-smoke-test.sh local target/debug/turu target/debug/turu-mcp`
  passes (a headless Turu with a scratch data folder, no login), and fails with a wrong token.
  The image wasn't built here (colima wasn't running).
- **Left for M7**: the live check (one agent on two made-up accounts at once, one headless and one
  a desktop tab, quiet server), the Docker workflow's first run, and a release built with
  `turu-mcp` in it (the workflow's packaging steps run only in CI).

## goto and M8, built

- **`goto`** (`mcp/src/act.rs`): `/player/goto`, then waits until your art and the map have
  loaded and the player is in your cell. The script API's join, jump and goto refuse a `%` or a
  control character (`api::packet_field`): such text would have sent packets past
  `allowPackets`.
- **Chat** (`bot/src/chat.rs`): `chatm` and `whisper` from the server's socket only
  (`Bot::on_socket`), never the host SWF's `pext`, which a script's client packet reaches too.
  The last 300 lines in memory, nowhere else. `GET /chat` and `/events?chat=1` (`News::chat`);
  the agent needs `allowChat` (`Switch::Chat`, in `GATED_ROUTES` as a read), and its chat stream
  ends once the switch is off. The reply is `turu_api_types::ChatRead`.
- **Follow** (`bot/src/routines.rs` `Follow`): a snippet run the engine writes (`what:
  "follow"`), every half second a jump to the player's cell, a goto when they aren't in the room
  (5 s apart), with `fight` an attack in their cell; fails "lost" after 4 gotos. Spaced as a
  join. A goto or follow of your own name, or a bad name, is refused before the budget
  (`agent_route`, `move_refusal`).
- **turu-mcp**: `chat` (`mcp/src/chat.rs`, listed only with `allow.chat`, no confirmation, lines
  labelled `players` with control characters stripped again) and `follow` (`act.rs`, fn
  `follow_player`: `jobs.rs` has a `follow` already).
- **Tests**: `bot/src/chat.rs`'s own, `bot/tests/chat.rs` (the gate, the socket-only source, the
  stream ending), `bot/tests/follow.rs` (on the world fake with a stand-in player, its "lost" case
  on the virtual clock), `mcp/tests/stdio.rs` (`chat_is_listed_only_when_allowed_and_reads_from_a_cursor`,
  `follow_answers_its_job_or_its_quick_end`). Each of the gate's, the stream's, the own-name and
  the join-spacing tests fails with its fix reverted.
- **Review**: Gemini 4 Neon (High) through `agy`, three rounds to `VERDICT: CLEAN` (the
  proposal's M8 notes say what round 1 found). For `agy`, say in the prompt that it can only read
  files: it tried to run a command once and printed nothing (headless mode refuses it).
- **Not checked**: the chat packets' field order against a recorded packet (none exists: tapes
  redact chat; the shapes are the Go client's, which runs live, and another loader's), and the
  live check: two made-up accounts on a quiet server, one whispers "follow me", the other follows
  it across two maps through `turu-mcp`.

## Next

Every milestone is built. Left, all for the owner or a live session:

- Merge `mcp-m3a` to `mcp-m7` (each cut from the one before), after the live checks above.
- The live checks of M2 to M7 (each section above), on made-up accounts on a quiet server, and
  the confirmation's look in an interactive client (M6).
- The open questions in the proposal: the agent badge in the web monitor and Army Control (M7
  left it for the owner), `run_goal`'s worth, the agent scope's reach on a desktop.
- Android: the sidecar over `adb forward` to a slot's API, a proposal of its own.

## Adding a route, a reply or a tool

How the pieces fit:

- **A route.** Add it to `control_api.rs`'s `ROUTES` table and its module doc table (every new
  error `Code` too: `documents_every_error_code` checks), then to `agent::ROUTES` with its
  `Access` (`Act` for anything that changes the game: the lease, the budget and the `[agent]`
  line come with it in `agent_route`). A route that's a read for the user but writes for the
  agent is special-cased at the top of `agent_route` (see `/scripts/info?download=1`). Keep
  docs/HEADLESS.md's table and its agent "Routes" bullet in step.
- **A reply.** A struct in `api_types/src/lib.rs` (camelCase, `Option` + `skip_serializing_if`
  for what only some answers carry), built by the engine and read by `turu_mcp`. Tests read
  replies back through `typed::<T>` in `bot/tests/reads.rs`, which fails when a field is lost.
- **A `/call` method.** Add it to `agent::CALLS` as `Read` only if it reads the client's own
  state with no request to the server; anything else is `Act`. Never a method that loops until
  something happens.
- **A tool.** In `mcp/src/server.rs` (reads) or `mcp/src/act.rs` (changes): an args struct (`JsonSchema`, doc comments become the
  schema), a `#[tool]` method that wraps its work in `bounded(&ctx, ...)` (150 s deadline and
  cancellation), and an answer through `answer(summary, body)` so `summary` comes first (never
  through `json!`, which sorts keys). A summary function per reply in `mcp/src/summary.rs`.
  `mcp/tests/stdio.rs` runs the binary against a fake control API: add the route to its
  `reply` and the tool to `every_tool_and_resource_answers_summary_first`.
- **The tools list.** The proposal says which tools are on by default and which are gated (M6);
  M3a's are on by default, all through the engine's agent scope.
- **A fake game for act tests.** `bot/tests/reads.rs`' `Game` is a small fake (paths, `getMany`,
  `selectArrayObjects`, quests on `world.showQuests`). For moves, buys and banking the proposal
  asks for the world fake (`bot/src/world_fake`, docs/REPLAY_TESTS_HANDOVER.md), not a tape.

## What M0 measured (decides M2's defaults)

- **Clients.** Claude Code CLI 2.1.332 and `agy` (Gemini) both open 2026-07-28 sessions and
  send no parallel tool calls.
- **Timeouts.** `agy` cancels a tool call at 180 s, and progress doesn't extend it. Claude Code
  has no limit up to 630 s. Hence `waitCap` 150 s.
- **Confirmations.** Both support confirmation through `InputRequiredResult`; headless they answer
  `cancel`.
- **Restarts.** `agy` starts the MCP server several times per session: keep the sidecar stateless.
- **Not measured.** Claude Desktop, and what a confirmation looks like interactively: that
  needs the owner at an interactive client before M6.

## How the work is done here

- **Branches.** One per milestone from `main` (`mcp-m3a`, ...). The owner merged M1a, M1b and M2
  by fast-forward to `main`. Commit only when asked; push only when asked.
- **Review loop with Gemini.** After each milestone builds, Gemini 4 Neon (High) reviews it
  through `agy` until it says `VERDICT: CLEAN` (M1a took 3 rounds, M1b 7, M2 4, M3a 5, M3b 4, M4 6, M5 7, M6 3 plus a short final one, M7 2 plus a short final one). Check every
  finding in the code before acting on it; reject the wrong ones with the evidence, and tell it
  so in the next round (M2 handed it `answersN.md` beside the diff and its last review).
  - **The command.** `agy -p "<prompt>" --model gemini-4-neon-high --mode plan --add-dir <scratch
    folder with the diff and the last review> --print-timeout 1500s`.
  - **The prompt.** Name the files it may read (never the repository root's logs or txt files),
    say "edit nothing, run no shell commands", ask for ranked findings with file:line and a last
    line `VERDICT: CLEAN` or `VERDICT: CHANGES`.
  - **The diff.** Hand it as a file. List the paths explicitly, since the owner's own work may
    be uncommitted in the same tree. `git diff` leaves out new files: `git add -N` your own new
    paths first, and `git reset -q -- <paths>` afterwards.
  - **After a clean verdict**, edits still go to a short round on just them.
  - **What to expect of it (M3b to M5).** Its findings are nearly always right, and each comes
    with file:line and a failure scenario that makes it quick to check. It re-checks each earlier
    fix and reviews the tests too (tests that pass without the fix, `all()` over an empty list).
    Its costs:
    - It finds a class of problem a few at a time over many rounds (M5's hostile-page costs took
      rounds 3 to 6), at about 10 minutes a round.
    - It labels hardening as BUG.
    - It assumes the worst threat model unless told one.
    - Its suggested code is a starting point.
  - **To get the same results in fewer rounds:**
    - **State the threat model in the prompt** (e.g. "wiki text is hostile; parsing must stay
      O(n) and every string bounded while the lock is held"; "the agent may be talked into a
      bad call, it doesn't go around the engine").
    - **Ask for whole classes in one pass:** every unbounded string, every quadratic scan,
      every lock held across I/O, every path a user's input reaches, not just the first one
      seen.
    - **Ask for severity by real impact:** BUG for what a user or agent would hit, RISK for
      hardening against a hostile input, NIT for the rest.
    - **Cap the loop at about three rounds plus a short final one,** going further only while
      a round finds a real BUG; leave RISK and NIT items that are out of the threat model for
      the owner, and say so.
  - **Read access.** Since M6 headless `agy` denies `read_file` too: pass `--settings <file>`
    with `{"permissions":{"allow":["read_file(<repo>/**)","read_file(<scratch>/**)",
    "list_dir(<repo>/**)","grep_search(<repo>/**)"]}}` (read-only tools only; not
    `--dangerously-skip-permissions`).
  - **Hidden folders.** `agy`'s read grants don't match inside `~/.cargo` (a dot folder):
    copy what it must read (rmcp's source) into the review folder and name that.
  - **Traps.** `agy -p` can return before its conversation finishes writing: wait until `agy
    conversations list` shows it idle (its title is "(untitled)" while active). Headless `agy`
    denies shell commands, file reads outside its workspace (add them with `--add-dir`) and MCP
    tools (allow one session's with `--settings '{"permissions":{"allow":["mcp(<server>/*)"]}}'`).
- **Measuring Claude Code.** Run `claude -p` with `env -i HOME="$HOME" PATH="$PATH" USER="$USER"`,
  so the desktop session's variables don't leak in. It uses `~/.claude`'s login, which the owner
  confirmed is their personal account; check `claude auth status` first, and don't use another.
- **Checks before a milestone is done.** `cargo nextest run -p turu_bot -p turu_shell -p
  turu_api_types -p turu_mcp`, `cargo test -p turu_frontend --no-default-features`, `cargo fmt
  --check` on those crates, and the clippy command in CLAUDE.md with no warnings.
- **Push.** Over HTTPS with gh's credential helper (SSH is refused in sessions), turu-scripts
  first:
  `git -c credential.helper= -c 'credential.helper=!gh auth git-credential' -c
  url.https://github.com/.insteadOf=git@github.com: push --recurse-submodules=check origin main`.

## Traps met so far

- **Search Scripts' locks.** Take `ScriptRepo`'s busy slot (`run_here`, `spawn`) before the
  `script-update` lock other processes share, never the other way round.
- **Reads that reach past the game** (downloads, quest loads) need their own throttle: the
  lease covers only changes. `/scripts/info?download=1` is answered as a change for the agent.
- **Fakes resolve less than the game.** The real `getMany` reads nested paths
  (`world.questTree.<id>.reward`); a test fake must too (`resolve` in `bot/tests/reads.rs`), or a
  read looks empty in tests only.
- **The game's quest `reward` has no names** (only `ItemID`, `iQty`, `iRate`): names come from
  `oRewards`.
- **`shared_job::run_once` stamps `.done` even when its job failed**: don't use it for something
  that must be retried.
- **Staging part of a file.** When the owner has uncommitted work in a file you also changed
  (STATUS.md), stage only your hunks, then read the staged file (`git show :docs/STATUS.md`)
  before committing. Splitting hunks with `--unidiff-zero` garbled a paragraph once.
- **`cargo fmt` re-wraps code** between your edits: re-read before patching by exact text.
- **The scripts folder** may not exist in a test bot's data folder: create it before writing
  scripts there.
- **Stop is one flag per bot** (`ScriptControl`): stopping one runner stops whatever else runs on
  that bot. The agent's `/stop` is refused while a user run goes for that reason.
- **`/events` mixes counters.** The web monitor's `event` frames carry a `seq` of their own:
  only the journal's kinds move a news cursor.
- **Check a query as the control API decodes it.** A raw `contains("path=")` let `%70ath=`
  through the web monitor; parse with `reqwest::Url` and compare decoded names.
- **The world fake's player is at the caps** (level 100, rank 10 classes, 93 million gold): a
  script that ends "already there" proves little in the draft run; give it a goal above (as
  `DRAFT_OPTIONS` does for `agent/FarmGold.ts`).
- **TLS stays out of `turu_mcp`** (CI's "Keep the MCP server off the engine"): anything that
  reaches the internet (the wiki) lives in the engine behind a control API route.
- **Wikidot numbers every tab set from 0** (`wiki-tab-0-<n>`): a tab's name is the nearest tab
  list's, not looked up by the id.
- **Known gaps (stated in the proposal).**
  - No integration test of the user's Stop ending an agent's Auto.
  - No `busy` test during a live auto-relogin or a running playlist.
  - The web monitor doesn't show whose a run is (M7's badge).

## Files outside the repository (on the owner's machine)

- **`tools/mcp-spike/`** (untracked): the M0 probe server (rmcp 3.12). Its findings are in the
  proposal, and its wiki fixtures are now `bot/tests/wiki/` (CC BY-SA 3.0, checked in M5), so it
  can go.
- **`docs/AQW_MCP_REVIEW_GEMINI.md` and `docs/AQW_MCP_REVIEW_GEMINI_2.md`** (untracked): Gemini's
  two design reviews. The proposal's review log summarizes them.
