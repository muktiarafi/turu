# Turu's MCP server: an AI agent reading AQW

`turu-mcp` lets an MCP client (Claude Code, Gemini CLI, Claude Desktop, ...) look at your
character and plan through Turu: level, class and rank, bags, the map, quests and their
requirements, and which scripts farm what. It's a small program the client starts over stdio. It
talks to a running Turu's control API with the **agent token**, so Turu itself decides what the
agent may do (docs/HEADLESS.md, "Control API").

This version only reads. Moving, quests, shops, hunts and running scripts come in later
milestones (docs/AQW_MCP_PROPOSAL.md).

Botting breaks AQW's rules and gets accounts banned, with or without an AI. Try it on an account
you can lose.

## Install

Build it from this repository:

```bash
cargo build --release -p turu_mcp
```

The program is `target/release/turu-mcp`. It doesn't build Turu's engine, so it's quick.

## Start Turu with its control API

The agent reaches Turu through `--api`. Headless, for example:

```bash
export TURU_PASSWORD='the password'
turu --headless --user Questwalker --server Yorumi --api=127.0.0.1:9091
```

Turu then has two tokens in its data folder: `api-token` (everything) and `agent-token` (the
agent's, with the rules). Give the agent **only** `agent-token`. Set `TURU_AGENT_TOKEN` when you
start Turu to choose it yourself (32 characters at least).

Set a quiet Relogin Server (Options > Game, or `reloginServer` in `/game/options`): the agent's
runs refuse to start while it's Twilly, Artix or Alteon.

## Add it to a client

Claude Code:

```bash
claude mcp add turu --env TURU_AGENT_TOKEN="$(cat "$HOME/Library/Application Support/Turu/agent-token")" -- /path/to/turu-mcp
```

The data folder is `~/Library/Application Support/Turu` on macOS, `~/.local/share/Turu` on Linux,
`%APPDATA%\Turu` on Windows, or `TURU_DATA_DIR`.

Gemini CLI (`agy`): `agy mcp add` with the same command and variable. Run headless, `agy` refuses
MCP tools unless allowed, for one session:
`--settings '{"permissions":{"allow":["mcp(turu/*)"]}}'`.

Any other client: run `turu-mcp` over stdio with `TURU_AGENT_TOKEN` set, and `TURU_API_URL` when
the API isn't at `http://127.0.0.1:9091`.

## Several accounts

`--config <file>` (or `TURU_MCP_CONFIG`) lists the Turus it may reach, each with the variable
holding its token:

```json
{ "bots": [ { "name": "main", "api": "http://127.0.0.1:9091", "tokenEnv": "TURU_AGENT_TOKEN" },
            { "name": "alt",  "api": "http://127.0.0.1:9092", "tokenEnv": "TURU_AGENT_TOKEN_ALT" } ] }
```

Every tool takes `tab`, the bot's name; the first one is used without it. Tokens stay in the
environment, never in the file. The API is plain `http://`: reach another machine through an SSH
tunnel (`ssh -L 9091:127.0.0.1:9091 host`), not over the network.

## Tools

Each answers JSON whose first field, `summary`, is the gist.

| Tool | What |
|---|---|
| `status` | Where and who: level, class and rank, HP, gold, map and cell, equipped items, factions, boosts, what runs and whose. |
| `inventory` | `container` (`inventory`, `temp`, `house`, `bank`, `all`), `q`: slots used and the items. The bank shows once it was loaded this session. |
| `map_info` | The map's cells and monsters, the player count; `players` for names, `items` for the map's items. |
| `quest` | `ids`: their state for you (in progress, ready, unlocked, done today, available) and what you have of each requirement, plus the game's quest data. `q`: the quest data by name. Neither: the quests in progress. |
| `find_scripts` | `q`, `tag`, `map`, `category`, `limit`: scripts that farm what you're after. |
| `script_info` | `path`, `download`: a script's description, maps, imports and options. |
| `logs` | The script log's last lines (`last`, 50 by default), or the lines from `since` (the `next` of an earlier answer) to page through them all. |

Resources: `turu://status`, `turu://inventory`, and `turu://api` (Turu's script API,
`bot/js/turu.ts`).

`quest` doesn't load a quest into the game while something runs (the script's quest packets come
first): ask again once it stops. A call ends after 150 s at most. The first `quest` lookup by name downloads the game's quest data (about 20 MB) when Turu doesn't
have it yet; that call can take a minute.

## What the agent can't do

Turu enforces these, whatever the agent or this program does:

- The agent token reaches only its routes; the debug and packet logs, the view models, updates
  and the scheduler aren't among them.
- It can't act while you run something (your script, Auto, playlist) or during a relogin.
- It never sees a password: logins use the one Turu has.

The limit: an agent that also has a shell running as your user can read the full `api-token`
from the data folder. To keep that out of reach, run Turu as another user or in its Docker
container, and give the agent only this server.

Text from the game (item and quest names, log lines that quote chat) reaches the model. The
server tells it such text is data, and nothing that spends, sells or runs code is on, so an
instruction hidden in it has little to reach.
