# AQW MCP: handover

For the next agent continuing the MCP server that lets an AI agent play AQW through Turu. The
design and the plan are in `docs/AQW_MCP_PROPOSAL.md`; this file says where the work stands,
what to read, how it was done and what to watch for. Updated 2026-11-29.

## Where it stands

| Milestone | State | Commit (on `main`) |
|---|---|---|
| M0: spike and measurements | done; findings in the proposal's M0 section | (notes only) |
| M1a: events and reads | done | `c2222ee29` |
| M1b: the agent scope | done | `f58f737cf` |
| **M2: read-only MCP** | **next** | |
| M3a, M3b, M4, M5, M6, M7 | not started | |

turu-scripts carries the `levelUp` type copy (`64b9267`, on its `main`).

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

## Next: M2

Read the proposal's M2 section; it is the plan. In short:

- **Read routes.** Add `/character`, `/inventory`, `/map`, `/quests`, `/quests/data`,
  `/scripts/search`, `/scripts/info` and `/cbo`, and put each on `agent::ROUTES` (`Access::Read`,
  or `Act` for `POST /cbo`).
- **The `ScriptRepo` and map-item scanner hooks.** Both live in `turu_frontend` and need
  registering into the control API.
- **New crates.** `turu_api_types` and `turu_mcp` (binary `turu-mcp`, stdio, `rmcp` 3.12, the
  official SDK from github.com/modelcontextprotocol/rust-sdk). Add both to the workspace and
  to CI's fmt, clippy and nextest, plus a check that `turu_mcp` doesn't link `turu_bot`.
- **Protocol.** Target 2026-07-28 (`server/discover`, `InputRequiredResult`); keep `initialize`
  for older clients.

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

- **Branches.** One per milestone from `main` (`mcp-m2`, ...). The owner merged M1a and M1b by
  fast-forward to `main`. Commit only when asked; push only when asked.
- **Review loop with Gemini.** After each milestone builds, Gemini 4 Neon (High) reviews it
  through `agy` until it says `VERDICT: CLEAN` (M1a took 3 rounds, M1b 7). Check every finding
  in the code before acting on it.
  - **The command.** `agy -p "<prompt>" --model gemini-4-neon-high --mode plan --add-dir <scratch
    folder with the diff and the last review> --print-timeout 1500s`.
  - **The prompt.** Name the files it may read (never the repository root's logs or txt files),
    say "edit nothing, run no shell commands", ask for ranked findings with file:line and a last
    line `VERDICT: CLEAN` or `VERDICT: CHANGES`.
  - **The diff.** Hand it as a file. List the paths explicitly, since the owner's own work may
    be uncommitted in the same tree.
  - **Traps.** `agy -p` can return before its conversation finishes writing: wait until `agy
    conversations list` shows it idle (its title is "(untitled)" while active). Headless `agy`
    denies shell commands, file reads outside its workspace (add them with `--add-dir`) and MCP
    tools (allow one session's with `--settings '{"permissions":{"allow":["mcp(<server>/*)"]}}'`).
- **Measuring Claude Code.** Run `claude -p` with `env -i HOME="$HOME" PATH="$PATH" USER="$USER"`,
  so the desktop session's variables don't leak in. It uses `~/.claude`'s login, which the owner
  confirmed is their personal account; check `claude auth status` first, and don't use another.
- **Checks before a milestone is done.** `cargo nextest run -p turu_bot`, `-p turu_shell`, `cargo
  test -p turu_frontend --no-default-features`, `cargo fmt --check` on the three crates, and the
  clippy command in CLAUDE.md with no warnings.
- **Push.** Over HTTPS with gh's credential helper (SSH is refused in sessions), turu-scripts
  first:
  `git -c credential.helper= -c 'credential.helper=!gh auth git-credential' -c
  url.https://github.com/.insteadOf=git@github.com: push --recurse-submodules=check origin main`.

## Traps met so far

- **Staging part of a file.** When the owner has uncommitted work in a file you also changed
  (STATUS.md), stage only your hunks, then read the staged file (`git show :docs/STATUS.md`)
  before committing. Splitting hunks with `--unidiff-zero` garbled a paragraph once.
- **`cargo fmt` re-wraps code** between your edits: re-read before patching by exact text.
- **The scripts folder** may not exist in a test bot's data folder: create it before writing
  scripts there.
- **Stop is one flag per bot** (`ScriptControl`): stopping one runner stops whatever else runs on
  that bot. The agent's `/stop` is refused while a user run goes for that reason.
- **Known gaps (stated in the proposal).**
  - No test of the desktop shell's per-tab agent tokens.
  - No integration test of the user's Stop ending an agent's Auto.
  - No `busy` test during a live auto-relogin or a running playlist.
  - The web monitor doesn't show whose a run is (M7's badge).

## Files outside the repository (on the owner's machine)

- **`tools/mcp-spike/`** (untracked): the M0 probe server (rmcp 3.12) and the wiki fixtures
  M5 needs (`fixtures/wiki/*.html`).
  - Its findings are in the proposal, so the spike itself can go.
  - The fixtures are AQW Wiki pages: check the wiki's licence before committing them as test
    data, else fetch them again at one request a second (the slugs are in the proposal's M0
    section).
- **`docs/AQW_MCP_REVIEW_GEMINI.md` and `docs/AQW_MCP_REVIEW_GEMINI_2.md`** (untracked): Gemini's
  two design reviews. The proposal's review log summarizes them.
