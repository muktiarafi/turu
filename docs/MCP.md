# Turu's MCP server: an AI agent playing AQW

`turu-mcp` lets an MCP client (Claude Code, Gemini CLI, Claude Desktop, ...) look at your
character and plan through Turu (level, class and rank, bags, the map, quests and their
requirements, which scripts farm what, the AQW Wiki's pages: Turu reads the wiki, so the
sidecar needs no internet access), and play by hand: move, take and turn in quests, pick up
map items and drops, buy from shops with gold, bank, equip, use skills and boosts. It's a small program the client starts over stdio. It
talks to a running Turu's control API with the **agent token**, so Turu itself decides what the
agent may do (docs/HEADLESS.md, "Control API").

For long goals (levelling, ranking a class, a reputation, gold) it runs a script from the scripts
folder as a job and follows it: the scripts in `agent/` (`LevelTo`, `RankClass`, `FarmRep`,
`FarmGold`) are made for that.

Botting breaks AQW's rules and gets accounts banned, with or without an AI. Try it on an account
you can lose.

## Install

It comes with Turu: `turu-mcp` (`turu-mcp.exe`) beside `turu` in the release packages, inside
`Turu.app/Contents/MacOS/` on macOS, and in the Docker image (`/opt/turu/turu-mcp`, on the
`PATH`). Turu's updates replace it with Turu. Or build it from this repository:

```bash
cargo build --release -p turu_mcp
```

The program is then `target/release/turu-mcp`. It doesn't build Turu's engine, so it's quick.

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

Every tool takes `tab`: a bot's name; `<name>/<n>`, tab `n` of a desktop Turu with tabs (its
`--api` reaches them all); or a bare number, a tab of the first bot. So a bot's name has no `/`
and isn't only digits, and its `api` is a plain `http://host:port`, with no path. The first bot is used
without it. `tabs` lists what each bot holds, as `tab` names them. A question a gated tool asks
names the bot and tab it's for. Tokens stay in the environment, never in the file. The API is
plain `http://`: reach another machine through an SSH tunnel (`ssh -L 9091:127.0.0.1:9091
host`), not over the network.

A desktop forwards each tab's requests with that tab's own agent token, so every tab applies its
own rules, and its `agent.json` is the data folder's, shared by the tabs.

One agent per account is simplest. For a party (bosses that need several), the gated `army`
tool sends one action to several bots at once (below); name each of a desktop's tabs there as
`<name>/<n>`, since the bare name is its default tab.

### In Docker

`turu-mcp` reads its token from the environment, never from the data folder, so give it the
container's agent token. With the image's compose file, a client's command is:

```bash
docker compose exec -T main sh -c 'TURU_AGENT_TOKEN="$(cat /data/agent-token)" exec turu-mcp'
```

or `docker exec -i -e TURU_AGENT_TOKEN=<token> <container> turu-mcp` with a token you set as
the container's `TURU_AGENT_TOKEN`. Or run `turu-mcp` outside the container against the
published control API (`127.0.0.1:9091`).

## Tools

Each answers JSON whose first field, `summary`, is the gist. The rows of long lists (items, a
shop's entries, the quest data) leave out fields that are false, empty or none. What didn't happen
is a tool error that says why (`reason`), in Turu's words. Tools that only read say so to the
client (MCP's `readOnlyHint`), so it can run them side by side, or without asking.

| Tool | What |
|---|---|
| `status` | Where and who: level, class and rank, HP, gold, map and cell, equipped items, factions, boosts, what runs and whose. |
| `inventory` | `container` (`inventory`, `temp`, `house`, `bank`, `all`), `q`, `limit` (100 items of each container; up to 300): slots used and the items; `matched` counts them all. The bank shows once it was loaded this session. |
| `map_info` | The map's cells and monsters, the player count; `players` for names, `items` for the map's items, `shops` for the shops it opens, `quests` for the quests it opens. |
| `quest` | `ids`: their state for you (in progress, ready, unlocked, done today, available) and what you have of each requirement, plus the game's quest data. `q`: the quest data by name. Neither: the quests in progress. An ID the quest data doesn't have comes back in `unknownIds` and isn't asked of the game, whose server disconnects a client that asks for a quest that doesn't exist. `wiki`: a wiki quest page (an NPC's, as "Lorentz's Quests") each quest is checked against: `disagrees` true or false, `null` where the page hasn't that quest; the game is right. |
| `find_scripts` | `q`, `tag`, `map`, `category`, `limit`: scripts that farm what you're after. |
| `script_info` | `path`, `download`: a script's description, maps, imports and options. |
| `wiki_page` | `name`, `kind`: a page of the AQW Wiki (community-edited: data, and the game's data wins), by its exact title: fields (Location, Price, Requirements...), sections, links, a "usually refers to" page's choices by kind, a quest page's quests and what each needs. Kept 7 days, read at one request a second. |
| `wiki_search` | `q`: the wiki's pages for a name (the page by that name, or the pages its "usually refers to" page lists). The wiki's own search is off, so only exact titles are found. |
| `logs` | The script log's last lines (`last`, 50 by default), or the lines from `since` (the `next` of an earlier answer) to page through them all. |
| `move_to` | `map` (with `cell`, `pad`) to join, `cell` alone to jump in this map, or `house`. |
| `login` | `server` (the Relogin Server): log in when logged out, with the login Turu has. Nothing happens when it's playing already; never on Twilly, Artix or Alteon. |
| `goto` | `player`, `wait` (s, 10; 1 to 30): go to another player on this server (the game's `/goto`) and wait until the map has loaded and they're in your cell. Spaced as a join; your own name is refused. |
| `follow` | `player`, `fight`, `timeout` (s, 600; 10 to 3600): keep with another player on this server, as a job: a jump to their cell when they change cell, a goto when they leave the room, and with `fight` an attack on the monsters in their cell with the class's skill set. Ends at `timeout`, at `stop`, or "lost" after 4 gotos that didn't find them (which doesn't back the agent off). While it follows, other changes answer `busy`: `stop`, act, follow again. Spaced as a join. |
| `quests` | `action`: `active`, `accept`, `complete` (`count`, `reward`), `abandon`, `register` (turned in in the background), `unregister`; `id`. Accepting or registering an ID the quest data doesn't have is refused. |
| `drops` | `action`: `list`, `pickup` (`items`, else all), `reject` (all but `keep`), `whitelist` (picked up as they drop), `clear`. `pickup` and `reject` say what became of each drop, and why one stayed. |
| `get_map_item` | `id`, `quantity`: pick up a map item (`map_info` with `items` lists them). |
| `equip` | `item`: an item or class, from the bank if needed, out of combat first. |
| `loadouts` | `action`: `list` the gear sets the user saved (the account's, the army's, CoreBots Options' roles) and where each item is, `equip` one (`name`: its `id`, as `account:Farm`, or its name). It can't save or change one. |
| `bank` | `action`: `load`, `deposit` or `withdraw` an `item`, `deposit_ac_misc` (bank unused AC notes, items, resources and quest items, 20 at most). |
| `shop` | `action`: `view`, `load` (`id`; `map_info` with `shops` lists the map's. Unlike quests, nothing checks it: a shop that doesn't exist gets the character disconnected), `buy` (`item`, `quantity`, `shop_item_id`). |
| `skills` | `action`: `list` the skill sets, `start` (`class`, `mode`; `equip` puts the class on first), `stop`. |
| `combat` | `action`: `bar` (the action bar's skills, mana and cooldowns), `attack` (`monster` in your cell: a name, a `mapId`, or `*`), `use_skill` (`slot`, 1 to 5), `cancel_target`. One press at a time, each one of the 20 changes a minute: farm with `hunt`. `stop` doesn't end an attack; `cancel_target` or `exit_combat` does. |
| `boosts` | `action`: `status`, `use` (`kind`: Gold, Experience, Reputation, Class; from the inventory: withdraw one from the bank first). |
| `settings` | `action`: `game`, `set_game`, `cbo`, `set_cbo` (`values`). |
| `hunt` | `monster`; `map`, `cell` (kill there, else hunt through the map), `item` with `quantity` (and `temp`) or `count`, `timeout` (s, 60; 5 to 1800): starts the class's skill set, picks the item up, waits for the end and says what it got. Turu stops it at `timeout`. A hunt still going when the call's time is up comes back as a job to follow with `wait_job`. |
| `enhance` | `item`, `type` (`Fighter`, `Thief`, `Hybrid`, `Wizard`, `Healer`, `SpellBreaker`, `Lucky`): a gold enhancement through CoreAdvanced (needs the scripts), then what the item has. |
| `rest`, `exit_combat` | |
| `tabs` | The configured Turus and their tabs, as `tab` names them (`desk/2`). |
| `stop` | Stop what the agent started: its run, the skills, the drop grabber, registered quests. Never yours. |
| `run_script` | `path`, `options` (by name, as `script_info` lists them), `reset_options`, `download`: start a script as a job. Answers `job` and `cursor`; a wrong option starts nothing. |
| `wait_job` | `job`, `cursor`, `until` (`death`, `level`, `item` with `name` and `quantity`, `log`: text in a log line), `timeout` (s, 130 at most): waits until the job ends or something in `until` happens, then says why, with the new log lines and the next `cursor`. Call it again with that cursor while the job runs. |
| `job_status` | `job`: running, done (and how it ended), or unknown to Turu (it keeps the last 16 of the agent's runs until it restarts). |

### Gated tools

Off unless you turn them on, in **both** places (`army` in `turu-mcp`'s only: it sends each bot
what a single tool would, under that bot's own rules, so Turu has nothing more to allow): `turu-mcp`'s config (`allow`, below) lists the
tool, and Turu's `<data>/agent.json` lets it through (docs/HEADLESS.md, "Gated tools"). Then the
client asks you to confirm **every** call, showing what it will do in full (the packet, the Flash
call, the code). A "no", a cancel, or nobody there to answer (a headless client answers cancel)
refuses the call; so does a client that can't ask (it declared no form elicitation).

| Tool | `allow` | `agent.json` | What |
|---|---|---|---|
| `shop` `buy` of an AC item | `acBuy` | `allowAcBuy` | Buy an entry that costs Adventure Coins; the entry you confirmed (by its `shopItemId`) is the one bought. |
| `sell` | `sell` | `allowSell` | `item`, `quantity` (1; -1 for all): sell to the loaded shop. |
| `discard` | `discard` | `allowDiscard` | `item`, `quantity` (all): destroy an inventory item (not an AC or equipped one). |
| `relogin` | `relogin` | `allowRelogin` | `server` (the Relogin Server): log out and in again, never on Twilly, Artix or Alteon. |
| `send_packet` | `sendPacket` | `allowPackets` | `packet`, `type` (`String`, `Xt`): a raw packet to the game's server. |
| `flash_call` | `flashCall` | `allowFlashCalls` | `action` (`get`, `set`, `call`, `call_game_function`), `target`, `args`, `value`. |
| `snippet` | `snippet` | `allowSnippets` | `source`, `timeout` (s, 60; 5 to 1800): TypeScript as the Console takes it; answers its value, or a job. |
| `run_goal` | `runGoal` | `allowRunGoal` | `name`, `source`: a script of the agent's (importing `../../core/CoreBots`), run as a job and deleted when it ends. |
| `send_chat` | `sendChat` | `allowSendChat` | `channel` (`zone`: everyone in the room, `party`, `guild`, `whisper`), `to` (the player, for `whisper`), `text` (one line, up to 300 characters): say something in the game as your character. |
| `army` | `army` | (none: each bot's own rules) | `bots` (2 to 8, as `tab` names them), `action`: `status`, `stop`, `move_to` (`map`, `room`, `cell`, `pad`: one map and private room for all), `run_script` (`path`, `options`: a job on each, followed with `wait_job` and that bot's `tab`). Moves and starts ask you, naming every bot. When some fail, the party is split: the summary says so first. |

```json
{ "bots": [ { "name": "main", "api": "http://127.0.0.1:9091" } ],
  "allow": { "sell": true, "snippet": true } }
```

A Flash call, a snippet or a script of the agent's can do anything a script can, your login
included: turn those on only for an agent you'd trust with your account, and read the code before
you say yes.

### Chat

`chat` reads what the game's chat says to the bot's client: zone, party and guild lines and
whispers (the last 300 Turu keeps, from the server's own packets). It's off unless you turn it on
in both places, `"chat": true` in `turu-mcp`'s `allow` and `"allowChat": true` in Turu's
`agent.json`, and it isn't confirmed each call: it's a read, and turning it on is your
confirmation. Chat is text anyone in the game can write, so an agent that reads it can be talked
at by anyone; give such an agent only the tools you'd let a stranger reach.

Speaking is apart from reading: `send_chat` ("Gated tools") needs `"sendChat": true` in `allow` and
`"allowSendChat": true` in `agent.json`, and shows you each message, whole, and who will read it
before it goes. Like any change it's refused while something runs (a script, a hunt, a `follow`)
and counts against the 20 a minute. The game doesn't say whether a message arrived (a whisper to
someone offline, a party you aren't in): with `chat` on too, your own line shows up there.

| Tool | `allow` | `agent.json` | What |
|---|---|---|---|
| `chat` | `chat` | `allowChat` | `since` (an earlier answer's `cursor`), `wait` (s, 0; up to 30, with `since`), `limit` (20; up to 100), `region` (`zone`, `party`, `guild`, `whisper`), `from`: the lines (`seq`, `at`, `region`, `sender`, `to` for a whisper the bot sent, `text`, `mine`, `map`), labelled `"source": "players"`, and the next `cursor`. Without `since`, the latest lines. `gap` says lines were dropped before they were read (or Turu restarted). |

Resources: `turu://status`, `turu://inventory`, `turu://api` (Turu's script API,
`bot/js/turu.ts`), and `turu://docs/core` (CoreBots', CoreFarms' and CoreAdvanced's entry points,
generated in the scripts repository as `core-api.md`).

Prompts: `play_session` (`goal`), `level_to` (`level`), `rank_class` (`class`) and `farm_item`
(`item`, `quantity`): the play loop, with a goal.

A job's number is Turu's run number, so a client that restarts `turu-mcp` (some do, mid-session)
finds its jobs again with `job_status` or `wait_job`.

The quest data (`QuestData.json`) is downloaded once, when it's missing. A quest newer than it is
unknown to `quest`, `accept` and `register` until you update it (Turu's Loader, "Add missing"). If it can't be
downloaded, `quest` asks the game for the IDs as they are and says so in `dataError`.

`quest` doesn't load a quest into the game while something runs (the script's quest packets come
first): ask again once it stops. A call ends after 150 s at most. The first `quest` lookup by name downloads the game's quest data (about 20 MB) when Turu doesn't
have it yet; that call can take a minute.

## What the agent can't do

Turu enforces these, whatever the agent or this program does:

- The agent token reaches only its routes; the debug and packet logs, the view models, updates
  and the scheduler aren't among them.
- It can't act while you run something (your script, Auto, playlist) or during a relogin, and
  its `stop` never stops yours. Your Stop ends what it started.
- It makes at most 20 changes a minute, joins 3 s apart (`<data>/agent.json`).
- It doesn't buy anything that costs Adventure Coins, sell, discard, relog, send packets, speak in
  chat, reach Flash or run code of its own, unless you turn that tool on in both places and confirm each call
  ("Gated tools"). It never relogs on Twilly, Artix or Alteon.
- It never sees a password: logins use the one Turu has. (A Flash call, a snippet or a script of
  its own, once you turn them on and confirm one, can read what the game holds, the login
  included.)

The limit: an agent that also has a shell running as your user can read the full `api-token`
from the data folder. To keep that out of reach, run Turu as another user or in its Docker
container, and give the agent only this server.

Text from the game (item and quest names, log lines that quote chat) reaches the model. The
server tells it such text is data, and nothing that spends AC, sells or runs code is on unless you
turn it on, and then each call waits for your yes, so an instruction hidden in it has little to
reach.
