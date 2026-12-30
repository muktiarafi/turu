# Running Turu without a window

Run Turu on a Linux server, or any machine you don't sit at: no display, GPU or Xvfb needed.
It logs in, runs a script or a playlist, and you watch and steer it over HTTP. The same flags
work on macOS and Windows.

> **Status:** windowless runs have logged in, farmed for hours and relogged after a drop
> (`docs/STATUS.md`). Watch your first runs.

Measuring Turu itself (`TURU_PERF_LOG`, memory, farmrun, tapes, PGO) is `docs/DIAGNOSTICS.md`.

## Quick start

Unpack `turu-<version>-linux-x86_64.tar.gz` from
[Releases](https://github.com/muktiarafi/turu/releases), e.g. into `/opt/turu`, and install
the libraries it needs (Debian/Ubuntu; on Ubuntu 24.04 use `libasound2t64`):

```bash
sudo apt install libasound2 libudev1 libssl3 libfontconfig1 libfreetype6
ldd /opt/turu/turu | grep "not found"     # should print nothing
```

Then:

```bash
export TURU_PASSWORD='your password'      # not --password: other users can read a command line
/opt/turu/turu --headless --user YourName --server Twig --run-script farm/GoldFarm
```

It logs in once the game has loaded, then starts the script; the log goes to the terminal.
Ctrl+C stops the script, logs out and quits. `--server` is also where relogins go for this run: pick a quiet server, so a
relogin finds room (without it, Twilly).

### Backends: `ruffle` (default) vs `protocol` (`turu-headless`)

`--headless` supports two host backends (as tabs in the app, they are called **Hidden Game** and
**No Flash**):

| | `ruffle` (default) | `protocol` (`--backend=protocol` / `turu-headless`) |
|---|---|---|
| **How it runs** | Ruffle AVM2 VM + null renderer at 2 FPS | Native Rust AQW wire-protocol client (`turu_protocol`), no Flash/Ruffle |
| **Runtime libs (Linux)** | `libasound2`, `libudev1`, `libssl3`, `libfontconfig1`, `libfreetype6` | `libssl3`, `ca-certificates` only |
| **Typical RSS / account** | ~250–450 MB | ~15–40 MB (target; measure on your workload with `TURU_PERF_LOG`) |
| **Docker build target** | Default (`docker build -t turu .`) | Slim (`docker build --target protocol -t turu-headless .`) |
| **When to use** | Default; full ActionScript fidelity for custom map SWF scripts | High-density VPS/Docker farms, low-RAM servers, faster builds |

You can switch backends either on the main binary or by running the standalone `turu-headless` binary (which links no Ruffle, GPU, audio, or font libraries at all):

```bash
# Using the main binary with the wire-protocol backend:
/opt/turu/turu --headless --backend=protocol --user YourName --server Twig --run-script farm/GoldFarm

# Or using the standalone slim binary (no Ruffle/audio/font deps):
/opt/turu/turu-headless --user YourName --server Twig --run-script farm/GoldFarm

# Or building the slim Docker image:
docker build --target protocol -t turu-headless .
```

All flags (`--user`, `--server`, `--run-script`, `--run-playlist`, `--api`, `--monitor`, `--report-to`, `--record-tape`, `--exit-on-script-stop`), Butler, and `turu-mcp` work the same on both backends. Maps that rely on custom ActionScript hooks can be extended in `<data>/map-hooks.json` (the format: `docs/PROTOCOL_HOST_HANDOVER.md`). Skills on the `protocol` backend reach any monster in your cell, so Infinite Range makes no difference there: it doesn't know where monsters stand. Note that `turu-headless` (and the slim `protocol` Docker image) refuses in-place `POST /update` — update by rebuilding or replacing the binary.

**When the connection drops**, both backends carry the session on as the game does, if the server allows it: Turu connects again, each side sends what the other didn't get, and scripts keep running with no relogin. The server sets how long that may take (two minutes at most); if it doesn't give the session back, auto-relogin takes over as after any disconnect. On `protocol`:

- No skills are cast and no monsters are pulled until the connection is back.
- A purchase, a sale or a map item that a script tries again while a lost connection holds the first up isn't sent twice. Anything else it repeats meanwhile (turn-ins, joins, accepting quests) is kept and sent all at once when the connection is back, as the game does.
- The debug log says during the login when the server allows it (no line means it doesn't), when the connection dropped, and when it came back with how many messages sent again.
- Not tried on the live servers yet: it follows the game client's code and is tested on a fake server.

Everything Turu keeps is in its data folder (or `TURU_DATA_DIR`): `~/.local/share/Turu` on
Linux, `~/Library/Application Support/Turu` on macOS, `%APPDATA%\Turu` on Windows.

## Scripts, options and playlists

**Script paths** (`--run-script`, `--load-script`, playlist entries) are absolute, or relative
to the data folder's `scripts` folder, then the working folder; `.ts` is optional. A relative
path that Search Scripts lists is downloaded or updated, with what it imports, before the game
starts; scripts you edited are kept. Offline, clone
[turu-scripts](https://github.com/muktiarafi/turu-scripts) and pass absolute paths.

**Options:** there's no Script Options window, so a script runs with its saved options or its
defaults, and its log says which (`Script Options not shown (no window): ...`); with the defaults
the web monitor shows an event too, and `--run-script` warns at startup. Set them without a
desktop in the web monitor (a bot's Scripts section) or with the control API:

```bash
curl -H "$T" localhost:9091/script/options        # the loaded script's options and values
curl -H "$T" -X POST -d '{"UseBoost": true, "Group": {"Count": 5}}' localhost:9091/script/options
curl -H "$T" -X POST "localhost:9091/script/options?reset=1"     # back to the defaults
curl -H "$T" "localhost:9091/scheduler/options?id=<entry id>"    # a playlist entry's (GET or POST)
```

Or copy these from a desktop's data folder to the server's:

| File | What |
|---|---|
| `options/<storage>.cfg` | A script's options. |
| `options/Queue_<script>_<id>.cfg` | A playlist entry's options. |
| `options/CBO_Storage(<username>).txt` | Options > CoreBots for that character. |
| `options.json` | Options > Game. CoreBots scripts turn Auto Relogin on themselves; for others set `autoRelogin`. |
| `UserAdvancedSkills.json` | Your skill sets. At launch the community's new classes and modes are added unless Options > Application turns off an AdvanceSkill Sets switch. |
| `settings.json` | Options > Application: webhooks (they work without a window), relogin delay. |
| `butler.json` | Butler's options. |

**Playlists:** build one in Scripts > Scheduler on a desktop, set each entry's options, Save
it (scripts in the scripts folder are saved relative to it), and copy it with its
`options/Queue_*.cfg` files. Then:

```bash
/opt/turu/turu --headless --user YourName --server Twig --run-playlist ~/playlists/daily.json
```

Its scripts are downloaded like `--run-script`'s; entries whose script isn't found are left
out (the log says how many loaded). The file is VibeSkua's playlist JSON
(`[{"Path", "Id", "Name"}]`, `Id` any GUID), so you can also write one by hand.

## Stopping and restarting

What holds for every way of running it (systemd and Docker below):

* A restart starts the script, or the playlist, again from the top.
* `--exit-on-script-stop` logs out and exits with status 0 when the script or playlist ends (not
  when auto-relogin stops it). `Restart=on-failure` (Docker's `restart: on-failure`) then leaves
  it stopped; use `Restart=always` (`restart: always`) to loop.
* An update (`POST /update`, under "Updates") exits with status 75, so "on failure" starts the
  new binary.
* A signal (`systemctl stop`, `docker compose stop`, Ctrl+C) quits cleanly: it stops the
  playlist and the script (waiting up to 3 s), logs out, closes Butler and the tapes, and exits
  with status 0. A second signal, or 8 s without it ending (under `docker stop`'s 10 s), quits at
  once with status 1.

## Run it as a service

One systemd instance per account, restarted after a crash, logging to journald. Create a user
(`sudo useradd -r -m -d /var/lib/turu turu`) and `/etc/systemd/system/turu@.service`:

```ini
[Unit]
Description=Turu (%i)
Wants=network-online.target
After=network-online.target

[Service]
User=turu
EnvironmentFile=/etc/turu/%i.env
StateDirectory=turu
Environment=TURU_DATA_DIR=/var/lib/turu
ExecStart=/opt/turu/turu --headless --user ${TURU_USER} --server ${TURU_SERVER} \
    --run-playlist /var/lib/turu/playlists/%i.json --api=${TURU_API} $TURU_ARGS
Restart=on-failure
RestartSec=30

[Install]
WantedBy=multi-user.target
```

Each account gets `/etc/turu/<account>.env`, readable by root only
(`sudo install -m 600 /dev/null /etc/turu/main.env`):

```bash
TURU_USER=YourName
TURU_PASSWORD=your password
# A quiet server, so relogins find room
TURU_SERVER=Twig
# The control API's address: the unit passes it, so it can't be empty
TURU_API=127.0.0.1:9091
# The control API token: 32 characters at least, e.g. from `openssl rand -hex 32`
TURU_API_TOKEN=a long random string
# Extra flags, e.g. --monitor=127.0.0.1:9021 (systemd reads no comments after a value)
TURU_ARGS=
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now turu@main
journalctl -u turu@main -f
```

An AI agent on that machine reaches it through `turu-mcp` (docs/MCP.md), shipped beside `turu`:
give the agent's client `/opt/turu/turu-mcp`, with `TURU_API_URL` `http://` and the account's
`TURU_API` (`http://127.0.0.1:9091`) and
`TURU_AGENT_TOKEN` its agent token (`/var/lib/turu/agent-token`, or one you set in the env file).
Keep `TURU_API_TOKEN` and the env file out of the agent's reach: the agent's user shouldn't be
`turu` (see "Control API", the agent token's limit). For several accounts, list each instance's
API in a `turu-mcp` config (docs/MCP.md, "Several accounts").

## Docker

The `Dockerfile` builds Turu from this checkout (with the `ruffle` submodule checked out) and
runs it with `--headless` as user `turu`, on Debian slim; it builds for the machine's own
architecture (x86_64 or arm64). The data folder is `/data`, a volume.

```bash
git submodule update --init ruffle
cp docker/turu.env.example docker/main.env      # fill it in; git ignores docker/*.env
docker compose up -d --build
docker compose logs -f main
```

The first build takes a while (the `dist` profile, as the release packages, with LTO); later
ones reuse BuildKit's cargo cache. `--build-arg PROFILE=release` builds faster,
`--build-arg TURU_VERSION=0.4.0` sets the version Turu reports and compares with its releases.

`docker/entrypoint.sh` turns the env file into flags: `TURU_USER`, `TURU_SERVER`, `TURU_BACKEND`
(`ruffle` or `protocol`), `TURU_RUN_SCRIPT` / `TURU_LOAD_SCRIPT`, `TURU_RUN_PLAYLIST` /
`TURU_LOAD_PLAYLIST`, `TURU_API` (the image sets `0.0.0.0:9091`; empty turns it off),
`TURU_MONITOR`, `TURU_REPORT_TO`; `TURU_PASSWORD`, `TURU_API_TOKEN` and the other variables
(Reference, below) are read as they are.
Arguments after the image name are added last, so they win:

```bash
docker run --rm --env-file docker/main.env -v turu-data:/data turu --exit-on-script-stop
```

* `compose.yaml` publishes the control API and the web monitor on the host's loopback only.
  Requests come through Docker's network, so the web monitor asks for its key
  (`http://localhost:9021/#key=<key>`, the key from `docker compose exec main cat /data/monitor-key`);
  the control API wants its token as always.
* With a memory limit (`docker run --memory=1g`, or `mem_limit` in `compose.yaml`), the web
  monitor's machine strip shows the container's use of it ("Container 0.4 GB of 1.0 GB"), read from
  the cgroup: the free memory beside it is the host's.
* Several accounts: one service each, all on the `turu-data` volume (as "Several accounts"
  below), each with its own env file and host port; the others report to the first one's
  monitor with `TURU_REPORT_TO=http://main:9021` (the push key comes from the shared volume).
  Containers don't share a network, so the automatic choice below doesn't reach across them.
  `compose.yaml` has one commented out.
* Settings, options and playlists go in the volume: `docker compose cp daily.json
  main:/data/playlists/` (then `TURU_RUN_PLAYLIST=/data/playlists/daily.json`), or the control
  API and the web monitor as below.
* `restart: on-failure`, as the service above ("Stopping and restarting"). `POST /update`
  replaces the binary inside the container, which lasts until the container is recreated;
  rebuild the image to keep a new version.
* `turu-mcp`, the MCP server an AI agent uses (docs/MCP.md), is in the image:
  `docker compose exec -T main sh -c 'TURU_AGENT_TOKEN="$(cat /data/agent-token)" exec turu-mcp'`
  is an MCP client's command for it. `docker/mcp-smoke-test.sh docker turu` checks the two
  answer each other (CI's Docker workflow runs it).

## Several accounts

Run one instance per account, all with **one data folder** (as above) and each with **its own
`TURU_API` port** (`9091`, `9092`, ...). The shared folder is how clients find each other:
Butler's sync files, army scripts' sync logs and their private room number
(`bot.army.roomNumber()`, a hash of the folder's path) all live there. They can start at the
same time: one downloads the scripts while the others wait for it.

**The web monitor** (Monitor & Control): turn on Enable Monitor & Control in the shared
`settings.json` (Options > Application > Monitor & Control, or `"monitorEnabled": true`). The first instance to start serves it on
that port; the others report to it, with the data folder's push key, and one takes over as soon
as it stops. Or give one instance `--monitor=127.0.0.1:9021` (it serves whatever the setting
says, and the others with the setting on report to it). Start that one first: started while
another instance serves, it serves too but the others keep reporting to the first until that one
stops (on the same port it can't serve until then). An instance given `--report-to` reports where
it says; without `TURU_MONITOR_PUSH_KEY` it uses the data folder's `monitor-push-key`.
The data folder must be on a local disk or a volume of one host: the election is a file lock
(`jobs/monitor.lock`), which network shares (NFS, SMB) may not keep.

The reporters all show under the machine's name, one row per client (each run reports with
an id of its own, so sharing the name and settings is fine). Machines shows the
machine once with every process on it; so it does for containers on one host, which share the
kernel's boot id. "Needs you" says when a script runs but gained nothing for 20 minutes, a machine is almost out of memory, a
container is near its limit, the CPU has been over 90% for 5 minutes, or a Turu process keeps
growing (over 100 MB an hour).

**Army:** Army > Accounts and Army Control need a window. On a server the systemd unit is the
launcher, and the web monitor covers most of Army Control (Start / Stop / Relog / Join map on
one bot or several). Army scripts run one per account as on a desktop. Scripts that call
`bot.army.login` read passwords from the system keychain, which a server usually doesn't run,
so they fail there.

**Butler** works between clients sharing the data folder, so on one machine only. A follower
obeys summons as it does with a window; if a script starts while it follows, it stays
suspended until the script stops. A master summons with the control API (below). Turn Obey
Summons off in `butler.json` for the account you play by hand.

## Watching and steering it

**Log:** stdout, so `journalctl -u turu@main -f` under systemd. `RUST_LOG=warn,turu=debug`
shows more. Text layout's "Fallback font not found" errors are left out (no device fonts are
loaded without a window, and nobody sees the text); a `RUST_LOG` of your own brings them back.

**Web monitor** (`--monitor=127.0.0.1:9021`), Turu Monitor & Control: each bot's state, last hour,
logs, history, Script Options, Scheduler playlist and commands (moving it, attacking, its skills, and fifteen of
Options > Game, until that Turu closes; its bag, bank, loadouts, drops and quests), its chat, read and answered,
Butler summoning and following, Search Scripts to load or start another script on one
bot or several (downloaded first, from the scripts folder only), saved account launching and Army Queue on desktop hosts, opt-in raw packet sending (behind `Allow Raw Packets`, off by default), live connection/command diagnostics, in-place self-update where supported (not nightly or `turu-headless`), and the machines: CPU, free memory, and each Turu
process's CPU (a share of one core, as `top` shows it) and memory, with the last hour of it.
The open page can also notify you of what happens (its bell): over HTTPS or on `localhost` only.
Keep it on loopback and use a tunnel, which needs no key:

```bash
ssh -L 9021:127.0.0.1:9021 you@server     # then open http://localhost:9021
```

From anywhere else (Tailscale Serve, a proxy, `--monitor=0.0.0.0:9021`) open
`http://<address>:9021/#key=<key>` with the key from the data folder's `monitor-key`. Anyone with
the key can run commands on your bots.

**Report to your desktop instead:** on the desktop, Options > Application > Monitor & Control:
Enable Monitor & Control, Allow Other Devices, Copy Report Settings. On the server, `--report-to
http://<desktop>:9021` with the push key in `TURU_MONITOR_PUSH_KEY`. The server's bots show on
the desktop's page and take its commands.

**Frame rate:** nothing is drawn, so in game the client runs at 2 FPS, as a hidden tab does
(the login screen keeps full speed); the bot plays as fast. Options > Game's Set FPS doesn't
change that.

### Control API

`--api` serves it; every request needs the token (`TURU_API_TOKEN`, else the data folder's
`api-token`).

```bash
T="Authorization: Bearer $TURU_API_TOKEN"
curl -H "$T" localhost:9091/status
curl -H "$T" "localhost:9091/log?since=0"
curl -H "$T" -X POST "localhost:9091/script/start?path=farm/GoldFarm"
curl -H "$T" -X POST localhost:9091/script/stop      # with a playlist: moves on to the next
curl -H "$T" -X POST --data-binary @daily.json localhost:9091/scheduler/load
curl -H "$T" -X POST localhost:9091/scheduler/start
curl -H "$T" -X POST "localhost:9091/butler/summon?user=MyAlt"
curl -N -H "$T" "localhost:9091/events?logs=script,debug"       # follow it, instead of polling
```

| Route | Parameters | What |
|---|---|---|
| `GET /status` | | Connected, server, map and cell, the player (level, health), the run's kills, quests, deaths and relogins, the script, `runs` (what runs, and whose), `butlerFollowing` (this client follows another account as its Butler, which is no run), `cursor` (for `/events`), `update`. Asks the game each time. |
| `GET /log` | `since`, `type` (`script`, `debug`, `packet`) | Log lines after `since`, and the next `since`. |
| `GET /events` | `logs` (as `type`, comma-separated); `since_log`, `since_news`; `chat`, `since_chat` | Server-sent events (below). |
| `GET /chat` | `since` (0), `limit` (50; 1 to 300) | What the game's chat says to this client: zone, party and guild lines and whispers, from the server's packets only (a client packet a script makes isn't heard), the last 300 kept in memory and nowhere else. `lines` (`seq` from 0, `at` in ms, `region`, `sender`, `to` for a whisper you sent, `text`, `mine`, `map`), `cursor` (ask from it next), `available` (false on a host without the player's packets, which hears nothing) and `gap` (`from`, `resumeAt`) when lines asked for were dropped or `since` is past the end. Gated for the agent token (`allowChat`). |
| `POST /chat/send` | body: `{channel, to, text}` | Say `text` in the game: `channel` is `zone`, `party`, `guild` or `whisper` (with `to`). Without a `channel`, `/p`, `/g`, `/w <name>` and `/z` at its start say where, anything else is for the zone, and another `/command` is refused. Answers the `channel` and `to` it went to; the game doesn't say whether anyone got it: your line in `GET /chat` does. A line waits until the server would take it, up to about 10 s after several others; while one waits, another answers 429 `rate_limited`. Not for the agent token. |
| `GET /snapshot` | `since`, `slow` | What the web monitor polls: its sample, events, the process. |
| `POST /update` | `stop` | Install the new release (below). |
| `POST /script/load`, `/script/start` | `path`, `download`, `stop`, `confined`; `configure` for start | Load / start a script. `/script/start` also takes a JSON body `{path, download, options, resetOptions}` (no `path` in the query then): one step that downloads `path` with what it imports (`download`), saves `options` for it (as `POST /script/options` takes them; `resetOptions` puts the rest to their defaults first), loads and starts it. A bad path, download or option starts, loads and saves nothing. With `stop=1` what runs is stopped first, once the script is found and downloaded: for load a script, for start a snippet or Auto too, and a playlist either way (not for the agent token). `download=1` fetches `path` first, as the body's `download`. `confined=1` refuses a script outside the scripts folder, as the web monitor always does. |
| `POST /script/stop`, `/script/pause`, `/script/resume` | | Stop also ends a snippet or Auto the agent holds, the agent's script an auto-relogin holds (not started again), and the skill timer, drop grabber and quest turn-ins the agent started. |
| `POST /stop` | `wait` (seconds, at most 30) | Stop what runs (the playlist too); with the agent token, only the agent's runs. Either way also the skill timer, drop grabber and quest turn-ins the agent started (`helpers`). With `wait`, answers once they've ended. |
| `GET`/`POST /script/options` | body: values; `reset` | The loaded script's options. |
| `GET`/`POST /game/options` | body: values | Options > Game. |
| `POST /login`, `/relogin`, `/logout` | `server` | Log in if not logged in / log in again / log out. For the agent token, `/relogin` is gated (below) and goes to `server` or else the Relogin Server, never a crowded one. |
| `POST /map/join` | `map`, `cell` (Enter), `pad` (Spawn) | Join a map, or jump in the one you're in. A `map`, `cell` or `pad` holding `%` or a control character is refused (it would go into the game's packet as more than one field). |
| `POST /player/goto` | `name` | Go to a player. A name holding `%` or a control character, blank or over 64 characters, is refused (it would go into the game's packet as more than a name), and so is your own. |
| `POST /map/jump` | `cell`, `pad` (Spawn for the cell Enter, else Left) | Jump to a cell of the map you're in, at that pad or the nearest one the cell has. Refused as `/map/join` is, and when blank or over 64 characters. |
| `POST /map/house` | | Join your house. |
| `POST /player/rest` | | Rest, once the last rest's cooldown is over (at most 4 s); doesn't wait until HP and mana are full. |
| `POST /quest/register`, `/quest/unregister` | `id`, `reward`, `known` | Register a quest to accept and turn in, or stop that. `known=1` refuses an ID the quest data doesn't have, and while logged out. |
| `POST /quests/accept`, `/quests/complete`, `/quests/abandon` | `id`; `reward` to complete | Accept a quest of the quest data (the server disconnects a client that asks for another), turn in or give up one in progress: `done`, or a `reason` and a `message`. |
| `GET /gear`, `POST /bank/load` | `stop` for the bank | Inventory and bank. |
| `GET /character` | | The character in two game calls: level, XP, gold, HP and MP, member, class and rank, equipped items, factions, boosts on, `runs`. |
| `GET /inventory` | `container` (`inventory`, `temp`, `house`, `bank`, `all`), `q` (name or ID) | Each container's slots, used, items (at most 300, or all with `full=1`) and how many matched. The bank's items only once it was loaded this session: this never loads it; its `asOf` says when. |
| `GET /map` | `players`, `items`, `shops`, `quests` | The map and room, your cell and pad, the cells, the monsters by cell, the player count; the names with `players=1`; with `items=1` the map's items, with `shops=1` the shops it opens (`id`, and the `name` of one a client on this data folder has loaded), and with `quests=1` the quests it opens (`id`, and `name` from `world.questTree` or `QuestData.json` when known), read from its file (downloaded once if the game hasn't it). |
| `GET /quests` | `id` (up to 10, comma-separated) | Those quests, loaded into the game first when nothing runs (up to 10 s; else `note` says why some are `missing`), else the quests in progress: in progress, completable, unlocked, done before, done today, available, and what you have of each requirement. |
| `GET /quests/data` | `id` or `q` | The game's quest data (`QuestData.json`) by ID or name: up to 25, with rewards and rates, gold, XP, what's needed to accept. Downloads the file the first time it's missing (about 20 MB, one bot at a time). |
| `GET /scripts/search` | `q`, `tag`, `map`, `category`, `status` (`downloaded`, `outdated`, `local`), `sort` (`name`, `updated`, `size`), `limit` (20, at most 100), `offset`, `details`, `confined` | Search Scripts' scripts passing every filter. `confined=1` (the web monitor's; always on for the agent token) leaves out links that lead outside the scripts folder. With `details=1` also each one's size and date, and the folders to choose a `category` from. Fetches the index when it's over a day old. |
| `POST /scripts/refresh` | | Fetch the scripts' index now, when it changed. |
| `GET /wiki/page` | `name`, `kind` | A page of the AQW Wiki (aqwwiki.wikidot.com; community-edited, so its text is data), found by its exact title (`Void Highlord (Class)`) or address name (`void-highlord-class`): its `fields` (`Location`, `Price`, ...), `sections`, `links`, a "usually refers to" page's `disambiguation` (each page with its `kind`: `kind=class` picks one), a quest page's `quests` (each tab with its required items). A name with no page is tried again with `kind` after it. Kept 7 days in `<data>/wiki/` (missing pages too); fetched at one request a second for everything sharing the data folder, backed off after the wiki answers 403 or 429 (`rate_limited`); over 512 KB refused. 404 `no_page`. |
| `GET /wiki/search` | `q` | The wiki's pages for a name: the page by that name, or the pages its "usually refers to" page lists. The wiki's own search is switched off, so only exact titles are found (`indexed: false`). |
| `GET /scripts/core-docs` | | The scripts repository's reference of CoreBots', CoreFarms' and CoreAdvanced's entry points (`core-api.md`, Markdown: `commit`, `text`), fetched at the commit of the scripts' index the first time and kept in the data folder (`scripts-core-api.json`); an older copy answers when a fetch fails. |
| `GET /scripts/info` | `path`, `download` | One script: header, maps, imports, its Script Options (read by running only its top level, in a runtime of its own where bot calls fail); `download=1` downloads it with what it imports first (for the agent token, a change: under its lease and budget). |
| `GET`/`POST /cbo` | body: `{"Key": value}` (`null` removes it) | The logged-in character's CoreBots Options (`options/CBO_Storage(<user>).txt`). Values are one line without `:`. |
| `POST /equip` | `item` (name or ID), `stop` | Equip an item, out of combat first. |
| `POST /inventory/to-bank`, `/bank/to-inventory` | `item` (name or ID), `stop` | Move one item between the bag and the bank: `moved`, or a `reason` (`no_item`, `equipped`, `not_bankable`, `bank_full`, `bag_full`, `refused`) and a `message`. |
| `POST /bank/deposit-ac-misc` | `stop` | Bank the bag's AC notes, items, resources and quest items, at most 20 at once: `banked`, `left`. |
| `GET /loadouts` | | The loadouts this character can put on, of the account, the army and CoreBots' roles, with where each item is. |
| `POST /loadout/equip` | `name`, `stop` | Put one on: the account's, else the army's; `account:`, `army:` or `cbo:` before the name picks one. 404 `no_loadout`. |
| `POST /loadout/save` | `name`, `to` (`account`, `army`), `replace` | Save what's worn. One that exists is replaced only with `replace=1`. |
| `GET /drops` | | What lies on the ground, and what picks it up or rejects it. |
| `POST /drops/pickup`, `/drops/pickup-all`, `/drops/reject-all` | `id` or `ids` to pick up; `ids` to reject only those | Pick up one drop, several or all, or reject them: `picked`, `rejected`, `left` with each reason. |
| `POST /call` | body: `{"method": "module.method", "args": [...]}` | One script API method (`bot/js/turu.ts`'s names) from a fixed list (`CALLS` in `bot/src/agent.rs`), for either token: reads of the client's own state, and changes that end within seconds (a jump, a map item, accept, turn in, abandon, drops, load a shop and buy, bank, start the skills, a boost, rest, leave combat). Nothing that loops until something happens, sells, sends packets or sets options. The gated methods (`GATED_CALLS`: `shops.sellItem`, `send.packet`, `send.clientPacket`, `flash.get`, `flash.getMany`, `flash.set`, `flash.call`, `flash.callGameFunction`, `send.chat`, `send.tryChat`, `send.whisper`) run as changes, for the agent token only once `agent.json` turns them on. `send.chat` (`["zone"\|"party"\|"guild", text]`) and `send.whisper` (`[name, text]`) say something in the game as this character: `%`, `<`, `>` and `&` escaped as the game client does, control characters dropped, a long line split into packets of 150 characters (at most 4; longer text, or a name that can't be a player's, is refused). Both wait until the server would take the line: 0.9 s between packets and at most 4 in 10.5 s, counting everything the bot says, so allow the call 30 s or more. `send.tryChat` (as `send.chat`, one packet's text) says it now, or answers `false` without waiting. Answers `method`, `value`, and `failed` when a change answered `false`. |
| `GET /shop` | | The shop the client has loaded: its items with price, AC, member, requirements, and whether you own each. |
| `GET /skills` | `class` | The skill sets file's classes (name contains `class`) and their modes; whether the skill timer runs. |
| `GET /skills/bar` | | The action bar, slots 1 to 5 (5 is the potion): `slot`, `empty`, `name`, `mana`, `cooldown` (ms), `usable`, `target` (`self`, `friendly`, `hostile`). |
| `POST /skills/use` | `index` (1 to 5) | Use that slot's skill once: `slot`, `name`, `used`; when it wasn't, a `reason` (`empty_slot`, `loading`, `dead`, `unavailable`, `no_target`, `no_mana`, `not_ready`) and a `message`. `used: true` means the game took the press, not that it hit; `no_mana` counts the class's cost multiplier. |
| `POST /combat/attack` | `monster` (name or a part of it, map ID, `*`), or `maps` (map IDs `1,2`: the first alive) | Attack one monster in your cell: `attacked`, the `target`; when nothing was, a `reason` (`loading`, `dead`, `held`, `no_monster`, `monster_dead`) and a `message`. The game takes a map ID and a monster ID alike, so look at `target` for the one it picked. |
| `POST /combat/cancel-target` | | Stop the auto attack and drop the target; `target` is `null`, or what a script targeted again since. |
| `POST /combat/exit` | | Leave combat by jumping in place, then wait up to 1 s more; `inCombat` says whether it's still going. |
| `POST /snippet` | body: `{"source": "...", "timeout": seconds}` | TypeScript as the Console takes it (`bot` in scope, 16 KiB at most), run as a snippet run with a deadline (60 s; 5 to 1800: outcome `timedOut`) that cleans up as a script does. Not started when it doesn't parse (400). Answers `run`, `cursor` and `deadline`; its end and last value at `/runs/result`. Gated for the agent token (`allowSnippets`). |
| `POST /script/run-source` | body: `{"name": "...", "source": "..."}` | A script (16 KiB at most) written to `scripts/.agent/<account>/<name>-<pid>-<n>.ts`, run once as a script and deleted when it ends; a bad name (letters, digits, `-`, `_`) or a source that doesn't parse writes nothing (400). An auto-relogin doesn't start it again. Answers `run` and `cursor`. Gated for the agent token (`allowRunGoal`). |
| `POST /inventory/discard` | `item`, `quantity` (all) | Throw an inventory item away as CoreBots' `TrashCan` does (out of combat, then the game's `removeItem` packet); not an AC item (bank it), an equipped one or a favourite (400). Answers `id`, `name`, `discarded`, `quantityNow`, `done`. Gated for the agent token (`allowDiscard`). |
| `POST /auto/attack`, `/auto/hunt`, `/auto/stop` | `class`, `mode` (Base), `maps` | Auto Attack / Hunt. |
| `POST /follow` | `player`, `fight`, `timeout` (s, 600; 10 to 3600) | Follow a player on your server as a snippet run Turu writes: a jump to their cell when they change cell, a goto when they leave the room (5 s apart, the skills stopped and out of combat first), and with `fight` an attack on the monsters in their cell with the class's skill set. Fails with "lost <player>" after 4 gotos that didn't find them (not counted as a quick failure for the agent's back-off); stopped at `timeout` (`timedOut`). The agent's gotos are spaced by `joinEverySeconds` when that's longer than 5 s. Your own name, or one holding `%` or a control character, blank or over 40 characters, is refused. Answers as `/hunt` does. |
| `POST /hunt` | `monster`, `map`, `cell`, `pad`, `item`, `quantity`, `temp`, `count`, `timeout` (s, 60; 5 to 1800) | Kill `monster` (`A\|B`, `*`) `count` times (1), or until you have `quantity` (1) of `item`, as a snippet run Turu writes: join `map` unless you're in it, jump to `cell` and kill there (else hunt through the map's cells), start the class's skill set, take the item's drops. Stopped at `timeout` (outcome `timedOut`), then cleaned up as a script is (skills, drops, options). A `map`, `cell` or `pad` holding `%` or a control character is refused. Answers `run`, `cursor` and `deadline` at once; the end is at `/runs/result`. |
| `POST /enhance` | `item`, `type` (`Fighter`, `Thief`, `Hybrid`, `Wizard`, `Healer`, `SpellBreaker`, `Lucky`) | Enhance one inventory item with a gold enhancement through CoreAdvanced's enhancer (the scripts' `core/`; `no_script` without them), as a script run, even with CoreBots Options' DisableAutoEnhance on; the script loaded before is loaded again afterwards. Answers `run` and `cursor`; the end is at `/runs/result`. |
| `GET /runs/result` | `id`, `wait` (s, at most 30) | How a run ended (the last 16 of the agent's and the last 16 of yours kept; scripts too, by outcome, once ended: a script an auto-relogin stopped hasn't), so a restarted `turu-mcp`, or a program that started a script and missed its `run` frame, finds how it ended: `what`, `done`, `outcome` (`finished`, `stopped`, `timedOut`, `failed`), `error`, `logs`, and `hunt` (`kills`, `item`, `quantity` now, `wanted`) or `enhance` (level and pattern before and after, `enhanced`). 404 `no_result` for other runs; the agent token reads only the agent's. |
| `GET /guild` | | Your character's guild and its members, from the server's socket only (your login's own `initUserData`, then each `updateGuild`): `available` (false on a host without the player's packets), `received` (the roster came this session: it's cleared at each login, logout and lost connection), `guild` (its name; `null` in no guild, or before `received`), `members` (`name`, `rank`: 3 leader, 2 officer, 1 member; `server`, `Offline` when logged out). Not for the agent token. |
| `GET /scheduler` | | The playlist. |
| `POST /scheduler/add`, `/remove`, `/move`, `/rename`, `/clear` | `path`; `id`; `id`, `by` (-1, 1); `id`, `name` | Edit it. |
| `POST /scheduler/load`, `/scheduler/save` | `path`, or the playlist as the body for load | Load / save a playlist file. |
| `GET`/`POST /scheduler/options` | `id`, body, `reset` | A playlist entry's options. |
| `POST /scheduler/start`, `/scheduler/stop` | | |
| `GET /butler` | | Online accounts, who can be summoned. |
| `POST /butler/summon`, `/release`, `/summon-all`, `/release-all` | `user` | As a master. |
| `POST /butler/follow`, `/unfollow` | `master` | As a follower. |
| `POST /manual/hold` | `stop` | Hold the bot to play it by hand: a run of kind `manual`, so a program that starts jobs when nothing runs leaves it alone, and the agent's changes answer 409 `busy`. It stops nothing and refuses none of your own commands; with `stop=1` the script, snippet, Auto or playlist is stopped first. Answers `manualHold` and `run`; holding again answers the same run. `POST /stop` ends it too, `/script/stop` doesn't, and it doesn't outlive Turu. Not for the agent token. |
| `POST /manual/release` | | End the hold, if there is one. Not for the agent token. |
| `GET /tabs`, any route under `/tabs/<n>/` | | With a window: the tabs, and a route for one tab. |

`bot/src/control_api.rs` has the full list of failure codes with their statuses.

**The agent token** (`TURU_AGENT_TOKEN`, else the data folder's `agent-token`, made the first
time) is for an AI agent, through Turu's MCP server (docs/AQW_MCP_PROPOSAL.md). The engine
holds it to rules the full token doesn't have (`bot/src/agent.rs`):

- **Routes.** Only these: `/status`, `/log` and `/events` (the script log only), `/gear`, the
  reads (`/character`, `/inventory`, `/map`, `/quests`, `/quests/data`, `/scripts/search`,
  `/scripts/info`, `/scripts/core-docs`, `/wiki/page`, `/wiki/search`, `GET /cbo`), `GET` and `POST` `/game/options` and `/script/options`,
  `POST /cbo`, `/script/load`, `/script/start`, `/login`, `/map/join`, `/player/goto`,
  `/map/house`, `/quest/register`, `/equip`, `/bank/load`, `/auto/attack`, `/auto/hunt`, `/hunt`,
  `/follow`, `/enhance`, `GET /runs/result`, `/stop`, `/tabs`, `GET /shop`, `GET /skills`,
  `GET /skills/bar`, `/skills/use`, `/combat/attack`, `/combat/cancel-target`, `GET /drops`,
  `/drops/pickup`, `/drops/pickup-all`, `/drops/reject-all`, `/quests/accept`,
  `/quests/complete`, `/quests/abandon`, `/inventory/to-bank`, `/bank/to-inventory`,
  `GET /loadouts`, `/loadout/equip` (not `/loadout/save`: it writes over your sets) and
  `POST /call`, and the gated `/relogin`, `/inventory/discard`, `/snippet`, `/script/run-source`
  and `GET /chat` (with `/events?chat=1`) (below). The reads answer any time, a paused
  script's included; `POST /cbo` and `/scripts/info?download=1` (it writes scripts) are changes.
  A `/call` is a read or a change by its method (the list marks which). Anything else answers 403 `not_allowed`, and
  so does `stop=1` on any of them. Its scripts come from the scripts folder only
  (`path` in the query or in `/script/start`'s JSON body, checked again after a download, or
  the loaded script `/script/start` would run), and `configure=1` is ignored: no Script Options
  window.
- **Nothing under you.** A request that changes the game answers 409 `busy` while anything runs
  (your script, snippet, Auto or playlist, or the agent's own run), and during an auto-relogin.
  Such requests are handled one at a time. Your own requests keep today's rules.
- **A budget.** 20 such requests a minute and joins 3 s apart (429 `rate_limited`, with
  `retryAfter`): `/map/join`, `/player/goto`, `/map/house`, `/follow` and a `/hunt` that names
  a map all count as joins. A move refused for its text, a goto or follow of your own name, a
  follow's bad `timeout`, or a yes/no parameter that's neither is refused before the budget, so
  it costs no join. After one of the agent's runs fails within a minute, no run starts for 30 s, then
  60 s, up to 10 min (429 `backing_off`).
- **Quiet relogins.** Its runs and logins need a Relogin Server other than Twilly, Artix or
  Alteon, with Relogin Fallback and Auto Relogin Any off, and `/login?server=` can't name one of
  them. Through `/game/options` it can't set those, nor turn Auto Relogin on while they're set
  (409 `relogin_server`). The default Relogin Server is Twilly, so set one first.
- **Its own Stop.** `/stop` ends only the agent's runs. It answers 409 `not_yours` while a run of
  yours goes, its own or not: Stop is one flag for the whole bot, so it would stop yours too. Your
  Stop (Script Loader's, the web monitor's, `/script/stop`) also ends the agent's runs, its script
  an auto-relogin holds included (that one isn't started again).
- **No AC.** A shop item that costs Adventure Coins (`bCoins` with a price) is refused at the
  purchase with 403 `not_allowed` unless `agent.json`'s `allowAcBuy`: the shop's entry is read
  then, not when the agent looked. A free item flagged AC is bought.
- **Boosts and banking.** It uses only boosts of the inventory (`boosts.useBoost` refuses any
  other item: the game's `serverUseItem` uses whatever it's given), looks for them in the
  inventory only, and banks at most 20 misc AC items a call.
- **Its hunts and enhances.** `/hunt` and `/enhance` are runs whose code Turu writes from their
  fields; the agent can't send code of its own. A hunt that names a map counts as a join for the
  budget. A hunt stopped by its own `timeout` doesn't count as a failure for the back-off. When the
  agent's hunt ends, its skills, drops, registered quests and options are cleaned up as after a
  script; your own Console snippets keep what they start, as before. A hunt may run up to 30
  minutes: past one tool call, `turu-mcp` hands it back as a job.
- **Gated tools.** Selling (`shops.sellItem`), discarding (`/inventory/discard`), relogging
  (`/relogin`), packets (`send.packet`, `send.clientPacket`), Flash calls (`flash.*`), snippets
  (`/snippet`), scripts of its own (`/script/run-source`) and saying something in chat
  (`send.chat`, `send.tryChat`, `send.whisper`) answer 403 `not_allowed` unless `agent.json`
  turns their switch on: `allowSell`, `allowDiscard`, `allowRelogin`, `allowPackets`, `allowFlashCalls`,
  `allowSnippets`, `allowRunGoal`, `allowSendChat` (all off; `allowChat` only reads). The game's chat
  (`GET /chat`, `/events?chat=1`) is gated the same way by `allowChat` (off), but once on it's a
  read: no lease, no budget, no confirmation; a chat stream the agent opened ends once the switch
  is off again. The agent's plain `/events` never carries chat. Once on, each of the others is
  a change under the rules above (snippets and its scripts are runs, with the back-off and the
  quiet-relogin rule), and `turu-mcp` asks you to confirm every call of its tools (docs/MCP.md).
  Its tool for `send.chat` and `send.whisper` is `send_chat`; an agent that calls `POST /call`
  itself, with `allowSendChat` on, isn't asked. A Flash
  call, a snippet or a script of the agent's can do anything a script can, reading your login
  included: turn those on only for an agent you'd trust with it. The agent can't load or start
  a file of `scripts/.agent/` by its path.
- **Its helpers.** The skill timer, the drop grabber and the quest turn-ins the agent starts
  (`/call`, `/quest/register`) aren't runs: its `/stop` stops them, as your Stop does. A script
  started afterwards takes them over (Auto, the skills and drops).
- **Logged.** Each request that changes the game logs `[agent] <method> <route>` in the
  script log (`/call` with its method).

`<data>/agent.json` changes the limits: `{"actionsPerMinute": 20, "joinEverySeconds": 3,
"allowCrowdedServers": false, "allowAcBuy": false, "allowSell": false, "allowDiscard": false,
"allowRelogin": false, "allowPackets": false, "allowFlashCalls": false, "allowSnippets": false,
"allowRunGoal": false, "allowChat": false, "allowSendChat": false}`. No route writes it, and it's read at each request. The scope defends against a model talked
into a bad call, not against an agent with a shell running as Turu's own user: that one can read
`api-token`. Run Turu as another user, or in its container, for that.

`/status` lists what runs in `runs`: each with its `id` (kept across an auto-relogin), `kind`
(`script`, `snippet`, `auto`, `manual`), `holder` (`user`, `agent`) and `what`. Run starts answer theirs in
`run`, and `/events`' `run` frames carry `runId` and `holder`. An auto-relogin's stop is a `run`
`suspended`, then the same run `started` again with `resumed`. It's `ended` (`stopped`) instead
if the relogin gives up, if another script starts meanwhile, or if nothing is left to resume it.

**Replies:** a command answers with what it changed: the script for `/script/*`, `/status` for
the logins, where the player is for the moves, the playlist for `/scheduler/*`. A failure is
`{"error": "...", "code": "..."}`: script on `code` (`not_logged_in`, `script_running`,
`login_under_way`, `game_not_running`, `game_timeout`, ...), not on the message. A refused
command answers 409, 503 means the game isn't running (still loading, or closing), 504 that it
didn't answer in time, and a wrong method 405 with an `Allow` header. Yes/no parameters (`stop`,
`configure`, `reset`, `slow`, `players`, `items`, `download`, `temp`) take `1` or `true`. Playlist paths in `/scheduler/load?path=` and
`/scheduler/save?path=` are relative to the data folder's `playlists` folder, or absolute inside
the data folder.

**`/events`** sends server-sent events: `script` (path, status, running) when it changes, `log`
for each new line of the logs you ask for (`script` by default), `event` for each web monitor
event, `chat` for each chat line with `chat=1` (as `GET /chat`'s `lines`; `since_chat` resumes
from a `/chat` cursor, and `gap` with `what: chat` says lines were dropped), `guild` (as
`GET /guild`) when it opens and each time the guild roster changes (not on the agent token's
streams), and a comment every 15 s. It reads the bot's state, never the game, so it costs nothing
while idle.

It also sends the bot's news, each with its number (`seq`) and time (`at`, ms):

| Event | Fields |
|---|---|
| `run` | `runId`, `kind` (`script`, `snippet`, `auto`, `manual`), `holder` (`user`, `agent`), `state` (`started`, `suspended` by an auto-relogin, `ended`), `what` (the script's file name, the Auto mode, `hunt` for the agent's hunt, `null` for a Console snippet), `resumed` (started again after a relogin), and once ended `outcome` (`finished`, `stopped`, `timedOut`: a hunt's deadline, `failed`) and `error` (its first line) |
| `death` | |
| `quest` | `questId` (turned in) |
| `map` | `map` |
| `item` | `id`, `name`, `quantityNow`, `temp`, `bank`: an item arrived (nothing is sent when one goes) |
| `level` | `level`, `expToLevel` |
| `session` | `what`: `login` (with `username`), `logout`, `connectionLost`, `relogin` (with `wasKicked`) |

**Resuming.** Everything starts from now, unless you pass a cursor:

- `since_news=<n>` replays the news from number `n` (the last 1000 are kept).
- `since_log=<n>` replays the log you ask for from line `n`, with exactly one log in `logs`
  (each log numbers its own lines; `log` events carry theirs as `line`).

`/status` answers `cursor` (`log`: the script log, `news`), and so do `/script/start`,
`/auto/attack`, `/auto/hunt`, `/hunt` and `/enhance`, read before the run starts: open
`/events?since_log=<log>&since_news=<news>` with it and you miss nothing the run does, even if it
ends at once. A `gap` event (`what`: `news`, or `log` with its `type`; `from`, `resumeAt`) says
reading can't resume where you asked: some were dropped before you could read them, or the
cursor is from before a restart.

```bash
c=$(curl -s -H "$T" -X POST "localhost:9091/script/start?path=farm/GoldFarm" | jq -r .cursor)
curl -N -H "$T" "localhost:9091/events?since_log=$(jq -r .log <<<"$c")&since_news=$(jq -r .news <<<"$c")"
```

### Updates

It checks Turu's releases at launch and every 6 hours (Options > Application > Check for Client
Updates in the shared `settings.json`) and only tells you: a log line
(`Update available: Turu X (you have Y): <release page>`), `update` in `/status` (version,
current, url, download, prerelease; `null` when up to date) and in the web monitor's summary.

```bash
curl -H "$T" localhost:9091/status | jq .update
curl -H "$T" -X POST localhost:9091/update            # ?stop=1 while a script runs
```

`POST /update` (409 while a script runs, unless `?stop=1`) downloads the package, checks it
against the release's `SHA256SUMS.txt`, replaces the program and exits with status 75, which
`Restart=on-failure` restarts on the new binary. The service's user must be able to write the
program's folder (`/opt/turu` above is root's: `chown` it to that user, or update by hand).
`SHA256SUMS.txt` proves the download is intact, not who published it. A nightly build (the
`nightly` release, `0.4.0-nightly.<date>`) never checks: `update` stays `null` and
`POST /update` refuses (`not_supported`). Replace it by hand.

## Reference

| Flag | What |
|---|---|
| `--headless` | No window. |
| `--backend=<ruffle\|protocol>` | Which `--headless` backend to run (`ruffle` default, or `protocol` for the Flashless wire-protocol host). |
| `--user <name>`, `--password <password>` | Log in once the game has loaded (password better in `TURU_PASSWORD`). |
| `--server <name>` | The server to log in on (default Twilly), and the one relogins go back to for this run (Relogin Server; not saved). |
| `--run-script <path>` / `--load-script <path>` | Start the script after the login, once the player has loaded (up to 20 s) / only load it. |
| `--run-playlist <file>` / `--load-playlist <file>` | The same for a playlist (wins over a script). |
| `--exit-on-script-stop` | Log out and quit when the script, or the playlist, ends (not when auto-relogin stops it). |
| `--api[=<address>]` | The control API, default `127.0.0.1:9091`. |
| `--monitor[=<address>]` | The web monitor; without an address, Options > Application's port. |
| `--report-to <url>` | Report to another machine's web monitor. |
| `--proxy <url>` | Outbound proxy URL (`socks5://`, `socks5h://`, or `http://`, with explicit port 1–65535) for the `protocol` backend's login/HTTP requests, game TCP socket, and game file downloads. `socks5://` is promoted to `socks5h://` for HTTP so DNS stays on the proxy. Prefer `TURU_PROXY` when passing credentials (command-line args are visible in `ps`). Fails closed: never falls back to a direct connection or ambient `HTTP_PROXY`/`HTTPS_PROXY` variables. |
| `--record-tape <file or folder>` | Record a tape (`docs/DIAGNOSTICS.md`). |

The window's own flags (`--shell`, `--client`) are in `docs/ARCHITECTURE.md`, "Processes".

| Variable | What |
|---|---|
| `TURU_PASSWORD` | The password for `--user`. |
| `TURU_DATA_DIR` | The data folder. |
| `TURU_API_TOKEN` | The control API token (32+ characters); else the data folder's `api-token`. |
| `TURU_AGENT_TOKEN` | The control API's agent token (32+ characters, not the API token's), for an AI agent; else the data folder's `agent-token`. `off`: no agent scope. One that isn't fit turns the agent scope off, not the API. |
| `TURU_MONITOR_PUSH_KEY` | The key `--report-to` uses. |
| `TURU_PROXY` | Outbound proxy URL when `--proxy` is not given. |
| `TURU_SCRIPTS_REPO` | Another scripts repository (`owner/name`). |
| `TURU_RELEASES_URL` | Where to check for new Turu releases (GitHub's releases API format; default Turu's). |
| `TURU_HTTP_CACHE` | `0`: don't keep the game's files on disk (`<data>/cache/gamefiles`); every one is downloaded again. |
| `TURU_HTTP_CACHE_MB` | How large that folder may grow (default 1024); the files used longest ago go first. |
| `RUST_LOG` | What the log shows. |

Variables for measuring Turu (`TURU_PERF_LOG`, `TURU_PACKET_LOG`, `TURU_TAPE`, ...) are in
`docs/DIAGNOSTICS.md`.

## Troubleshooting

| Symptom | Cause |
|---|---|
| `Script ...: isn't in the scripts folder` | Not in Search Scripts' index and not on disk, or no network. |
| `Loaded 0 script(s) from the playlist` | None of its paths were found in the scripts folder. |
| `--user without --password` | `TURU_PASSWORD` isn't set where Turu runs. |
| `--api=: ... expected an address` | `TURU_API` is empty in the systemd env file. |
| Butler doesn't list the other accounts | They don't share the data folder, aren't logged in, or Butler is off. |
| Army clients wait in different rooms | They don't share the data folder. |
| `Web monitor: ...` address in use | Another program has the port, or two instances were given `--monitor` with one port. |
| `Control API: ...` | The port is taken, or the token is under 32 characters. |
| `Couldn't install Turu ...: couldn't replace ...` | The service's user can't write the program's folder. |
| Clients overwrite each other's Ruffle log | It's one file per user (`~/.cache/ruffle/log`): use journald. |
