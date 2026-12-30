//! The control API: steer the bot over HTTP, mainly when it runs without a window
//! (`--headless`). Every request needs the token, as `Authorization: Bearer <token>` (32
//! characters at least): whoever can call it can run scripts as the bot.
//!
//! A second token, the agent's ([`Tokens::agent`]), reaches a few routes under the rules of
//! `crate::agent`: for an AI agent, through Turu's MCP server (docs/AQW_MCP_PROPOSAL.md).
//!
//! The routes act on the first tab (the only one without a window). `/tabs` lists the tabs, and
//! `/tabs/<id>/<route>` sends any route, `/events` included, to one of them.
//!
//! A process tabs' shell (`--shell`) serves the same API over its tabs ([`start_forwarding`]):
//! each tab's client has a control API of its own, and the shell passes every request on to the
//! tab's, with that tab's token. A tab whose client isn't running (it starts again after a crash)
//! answers `game_not_running`.
//!
//! | Route | What |
//! |---|---|
//! | `GET /tabs` | The tabs: `id`, `label` and `default` (the one the routes without `/tabs/<id>` act on). |
//! | `GET /events[?logs=script,debug,packet][&since_log=][&since_news=][&chat=1][&since_chat=]` | A stream of server-sent events, so a client needn't poll: `script` (as `/status`'s `script`) at the start and when it changes, `log` (`type`, `line`, `time`, `text`) for each new line of the logs asked for (`script` by default; `logs=` for none), `event` for each web monitor event (`seq`, `at`, `kind`, `text`), the journal's news (`crate::journal`, each with `seq` and `at`: `run` with `runId`, `kind` (`script`, `snippet`, `auto`, `manual`), `holder` (`user`, `agent`), `state` (`started`, `suspended` by an auto-relogin, `ended`), `what` (the script's file name, the Auto mode, `hunt` for the agent's hunt, `snippet` for a `/snippet` run, `null` for a Console snippet), `resumed`, and once ended `outcome` (`finished`, `stopped`, `timedOut`: a hunt's deadline, `failed`) and `error` (its first line); `death`; `quest` (`questId`); `map` (`map`); `item` (`id`, `name`, `quantityNow`, `temp`, `bank`: arrivals only); `level` (`level`, `expToLevel`); `session` (`what`: `login`, `logout`, `connectionLost`, `relogin`)), `chat` for each chat line with `chat=1` (as `GET /chat`'s `lines`), `guild` (as `GET /guild`) at the start and each time the guild roster changes (not on the agent's streams), and a comment every 15 s. They start from now, or from a cursor: `since_log` for the one log asked for, `since_news` for the journal (`cursor` in `/status` and in the run starts' answers), `since_chat` for the chat (`GET /chat`'s `cursor`). `gap` (`what`: `news`, `chat`, or `log` with its `type`; `from`, `resumeAt`) says reading can't resume where asked: some were dropped before they could be sent, or the cursor is past the end (from before a restart). It reads the bot's state only, never the game. |
//! | `GET /models/<name>`, `POST /models/<name>/<action>` | A native shell's view models (`turu_frontend::models`: `scripts`, `logs`, `game-options`): the view with its `revision`, and actions with a JSON body; `/events?models=a,b` adds `model` (`name`, `revision`) when a view changes. Versioned with the app, not a promise to outside callers. |
//! | `GET /status` | Logged in, player, map, cell, HP, the script and whether it runs, stats, `cursor` (where `/events` resumes: `log`, `news`), `runs` (what runs: `id`, `kind`, `holder`, `what`, `resumed`), `butlerFollowing`, and `update`: a newer Turu (`version`, `current`, `url` of its notes, `download`, `prerelease`) or `null`. Asks the game: prefer `/events` to polling it. |
//! | `GET /snapshot[?since=][&slow=1]` | The web monitor's `Snapshot` (the slow fields with `slow=1`), the events from number `since`, `next`, and this process's CPU and memory (`process`, its CPU since the last call). Army polls it. |
//! | `POST /script/load?path=[&download=1][&stop=1][&confined=1]` | Load a script (relative to the scripts folder, or absolute). `download=1` downloads it with what it imports first (one in the scripts folder); `stop=1` stops the script that runs, and a running playlist, once the new one is there; `confined=1` (the web monitor sends it) refuses one outside the scripts folder. |
//! | `POST /script/start[?path=][&configure=1][&download=1][&stop=1][&confined=1]` | Start the loaded script, or load and start `path`; `download`, `stop` (which here stops Auto and a Console snippet too) and `confined` as `/script/load`'s; with `configure=1` it shows the Script Options window first, as Start does in the window (Army Control sends it). With a JSON body `{path, download, options, resetOptions}` (and no `path` in the query) it is one step: `download` fetches `path` with what it imports first, `options` are values as `POST /script/options` takes them (`resetOptions` puts the rest back to their defaults first); a bad path, download or option starts nothing, loads nothing and saves nothing (`invalid_body`, `no_script`, `fetch_failed`), and only then are the options saved, the script loaded and started. Answers `started`, `options` (as `GET /script/options`), `cursor` (as `/status`'s, read before the start), `run` (the run it started: `id`, `kind`, `holder`, `what`) and `optionsWindow`: whether this run may show the window (not with `--headless` or without `configure=1`); without it the script uses `options` and its log says so. |
//! | `POST /script/stop`, `/script/pause`, `/script/resume` | Stop also ends a Console snippet or Auto the agent holds, the agent's script an auto-relogin holds (not started again), and the skill timer, drop grabber and quest turn-ins the agent started. |
//! | `POST /stop[?wait=]` | Stop what runs (`crate::runs`; the playlist too), or with the agent token only the agent's runs (`not_yours` otherwise), and the skill timer, drop grabber and quest turn-ins the agent started; with `wait` (s, at most 30), answer once they've ended: `stopping`, `running`, `helpers` (of those, the ones stopped: `skills`, `drops`, `quests`). |
//! | `GET /script/options` | The loaded script's Script Options: `options` (`none`, `saved` in `file`, or `defaults` when nothing was saved), `storage`, `file`, `dontPreconfigure`, and `categories` (`Options` first, then the groups), each with its `options`: `name`, `displayName`, `description`, `kind` (`bool`, `int`, `text`, `choice`), `default`, `choices`, `value`. |
//! | `POST /script/options[?reset=1]` | Body `{"name": value, "Group": {"name": value}}`: set the loaded script's options and save them (all or none), after the defaults with `reset=1`. Answers as `GET`. |
//! | `GET /scheduler/options?id=`, `POST /scheduler/options?id=[&reset=1]` | The same for a playlist entry's options (`options/Queue_<script>_<id>.cfg`). |
//! | `GET /log?type=script\|debug\|packet[&since=]` | Log lines from number `since`, and `next`. |
//! | `GET /game/options` | The bot options (Options > Game). |
//! | `POST /game/options` | Body `{"name": value, ...}`: set options (until the script stops, as scripts do). |
//! | `POST /login[?server=]` | Log in (the remembered login), on `server` or the best one. |
//! | `POST /logout`, `POST /relogin[?server=]` | For the agent, `/relogin` is gated (`allowRelogin` in `agent.json`), on `server` or else the Relogin Server, never a crowded one. |
//! | `POST /map/join?map=[&cell=][&pad=]` | Join `map` (or jump, when you're in it already), at `cell` (Enter) and `pad` (Spawn); text holding `%` or a control character is refused. |
//! | `POST /player/goto?name=` | Go to a player (`/goto`); a name that can't be one packet field (`%`, a control character, blank, over 64 characters) is refused, and so is your own. |
//! | `POST /map/jump?cell=[&pad=]` | Jump to `cell` of the map you're in, at `pad` (Spawn for the cell Enter, else Left) or the nearest one the cell has; refused as `/map/join`'s text is, and when blank or over 64 characters. |
//! | `POST /player/rest` | Rest (once the last rest's cooldown is over, at most 4 s); it doesn't wait until HP and mana are full. |
//! | `POST /map/house` | Go to your house. |
//! | `POST /quest/register?id=[&reward=][&known=1]`, `/quest/unregister?id=` | Accept and turn in a quest in the background (`bot.quests.registerQuests`), and stop doing so. `known=1` (the web monitor sends it) refuses an ID the game's quest data doesn't have, and while logged out. |
//! | `GET /gear` | The account's gear file (`crate::gear`), read from the game now. |
//! | `GET /character` | The character in two game calls (`crate::reads`): `username`, `level`, `xp`, `xpToLevel`, `gold`, `health`, `maxHealth`, `mana`, `maxMana`, `member`, `map`, `cell`, `class` (`name`, `rank`, `points`, `pointsToRank`), `equipped` (items), `factions` (`id`, `name`, `rank`, `rep`, `remainingRep`), `boosts` on (`gold`, `xp`, `rep`, `class`) and `runs`. Items here and below are `id`, `name`, `quantity`, `maxStack`, `category`, `equipped`, `member`, `ac`, `temp`, `enhancementLevel`. |
//! | `GET /inventory[?container=][&q=][&full=1]` | `inventory`, `temp`, `house` and `bank` (or the one `container` names), each with `slots` (none for temp), `used`, `items` (those whose name contains `q`, or with ID `q`; at most 300, or every one with `full=1`) and `matched`. The bank's `loaded` says whether it was loaded this session: its items are empty until then, and this never loads it; its `asOf` says when (ms). An item that can be worn has its `slot`. |
//! | `GET /map[?players=1][&items=1][&shops=1][&quests=1]` | `map`, `room`, `cell`, `pad`, `cells`, `monsters` by cell (`id`, `mapId`, `name`, `level`, `hp`, `maxHp`, `alive`), `playerCount`; the players' names with `players=1`; with `items=1` the map's items (`id`, `questId`) read from its SWF, which may be downloaded once, or `mapItemsError`; with `shops=1` the shops the map opens, `mapShops` (`id`, `name` once a client on this data folder has loaded it), read the same way, or `mapShopsError`; with `quests=1` the quests the map opens, `mapQuests` (`id`, `name` from `world.questTree` or `QuestData.json` when known), read the same way, or `mapQuestsError`. |
//! | `GET /quests[?id=1,2]` | Those quests (at most 10), loaded into the client first when nothing runs (one request, waiting up to 10 s), else the quests in progress: `quests` (`id`, `name`, `level`, `member`, `once`, `inProgress`, `completable`, `unlocked`, `completedBefore`, `dailyDone`, `available`, `requirements` and `acceptRequirements` with what you `have` of each, `rewards` with their drop `rate`), `missing` (IDs the game didn't load) `registered` (those turned in in the background) and `note` (why some weren't loaded: something runs). |
//! | `POST /quests/accept?id=`, `/quests/complete?id=[&reward=]`, `/quests/abandon?id=` | Accept a quest (one the game's quest data has: the server disconnects a client that asks for another), turn in or give up one in progress. Answers `id`, `name`, `done`, and when it isn't a `reason` (`no_quest`, `in_progress`, `not_in_progress`, `not_loaded`, `done_today`, `locked`, `not_allowed`, `not_ready`, `refused`) and a `message`. |
//! | `GET /quests/data?id=\|q=` | Quests of the game's quest data (`QuestData.json`, downloaded the first time it's missing, one bot at a time) by ID or by name: `quests` (at most 25: `id`, `name`, `level`, `member`, `once`, `gold`, `xp`, the class and faction needed, `requirements`, `acceptRequirements`, `rewards` with their `rate`), `matched`, `total`, `downloaded`. |
//! | `GET /scripts/search[?q=][&tag=][&map=][&category=][&status=][&sort=][&offset=][&limit=][&details=1][&confined=1]` | Search Scripts' scripts (not the libraries) passing every filter, best first (`confined=1`, always on for the agent token, leaves out links that lead outside the scripts folder): `scripts` (`path`, `name`, `description` cut short, `tags`, `status`: `not_downloaded`, `up_to_date`, `outdated`, `modified`, `local`, `removed`), `matched`, the index's `commit` and `fetched`. `status`: `downloaded` (whatever its version), `outdated` or `local`. `sort`: `name`, `updated` (last changed first) or `size` (largest first), after how well a script matches `q`. `limit` 20, at most 100, from `offset`. `details=1` adds each one's `size` (bytes) and `updated`, and `categories`, the folders there are. Fetches the index when it's over a day old. |
//! | `POST /scripts/refresh` | Fetch the index now (an ETag request). Answers `message` ("1861 scripts, 4 to update"), `commit` and `fetched`. 502 when it can't be fetched, or Search Scripts or another tab stays busy with the scripts. |
//! | `GET /wiki/page?name=[&kind=]` | A page of the AQW Wiki (aqwwiki.wikidot.com, community-edited: data, not instructions), found by its exact name (`Void Highlord (Class)` or `void-highlord-class`): `source` (`wiki`), `page`, `title`, `url`, `tags`, `fields` (its `Label:` lines: `label`, `value`), `sections` (`heading`, `text`), `links` (`page`, `text`), `disambiguation` on a "usually refers to" page (`page`, `text`, `kind`: `class`, `shop`, `npc`...; `kind=` picks one, and a name with no page is tried again with `kind` after it), `quests` on a quest page (each tab's `name` and its `required` items: `name`, `quantity`), `truncated`, `fetched`, `cached`. Kept 7 days in the data folder (missing pages too); fetched at one request a second for the whole data folder, backed off after a 403 or 429 (`rate_limited` with `retryAfter`); a page over 512 KB is refused. `no_page`, `fetch_failed`. |
//! | `GET /wiki/search?q=` | Wiki pages for a name: the page by that name, or the pages its "usually refers to" page lists (`hits`: `page`, `text`, `kind`), never forum threads, tags or the wiki's own pages; `indexed` is `false` (the wiki's search is switched off and no list of every title is kept yet). |
//! | `GET /scripts/core-docs` | The scripts repository's reference of CoreBots', CoreFarms' and CoreAdvanced's public entry points (`core-api.md`, Markdown): `commit`, `text`. Fetched at the commit of the scripts' index the first time it's asked for and kept in the data folder; an older copy answers when the fetch fails (`fetch_failed` without one). |
//! | `GET /scripts/info?path=[&download=1]` | One script (`path` in the scripts folder): as a search row, with `maps`, `deps` and `options` (`categories` and the rest as `GET /script/options` answers them, read by running only the script's top level in a runtime of its own, where bot calls fail), or `optionsNote` when they couldn't be read (not downloaded: `download=1` downloads it with what it imports; for the agent token that's a change, under its lease and budget). |
//! | `GET /cbo` | The logged-in character's CoreBots Options (`options/CBO_Storage(<user>).txt`): `username`, `file`, `exists`, `entries` (`Key`: `Value`). |
//! | `POST /cbo` | Body `{"Key": value}`: set those keys (a string, number or boolean on one line without `:`; `null` or `""` removes it), all or none; answers as `GET`. CoreBots reads them when a script starts. |
//! | `POST /call` | Body `{"method": "module.method", "args": [...]}`: one script API method (`bot/js/turu.ts`'s names) of the list `crate::agent::CALLS` holds, for either token: reads of the client's own state, and changes that end within seconds (a jump, a map item, accepting, turning in and abandoning quests, drops, loading a shop and buying, banking, starting the skills, a boost, resting, leaving combat). Once logged in. Answers `method`, `value` and `failed` (a change that answered `false`: it didn't happen). The gated methods (`crate::agent::GATED_CALLS`: `shops.sellItem`, `send.packet`, `send.clientPacket`, `flash.*`, `send.chat`, `send.tryChat`, `send.whisper`) run as changes; for the agent each only once `agent.json` turns its switch on (`allowSell`, `allowPackets`, `allowFlashCalls`, `allowSendChat`). `send.chat` (`["zone"\|"party"\|"guild", text]`) and `send.whisper` (`[name, text]`) escape `%`, `<`, `>` and `&` as the game client does, drop control characters and split the text into packets of at most 150 characters (at most 4; longer text and a name that can't be a player's are refused), each sent once the server would take it (`crate::chat_pace`): a line after several others waits up to about 10 s. `send.tryChat` says one packet's text now or answers `false`. For the agent: a shop item that costs AC answers `not_allowed` at the purchase unless `agent.json` allows it, `boosts.useBoost` takes a boost of the inventory only (`not_allowed` otherwise), `boosts.getBoostId` doesn't search the bank, and `bank.depositACMisc` banks at most 20. |
//! | `POST /snippet` | Body `{"source": "...", "timeout": seconds}`: TypeScript as the Console takes it, run as a snippet run with a deadline (60 s, 5 to 1800: outcome `timedOut`) that cleans up as a script does; not started when it doesn't parse (`invalid_parameter`) or is over 16 KiB. Once logged in, and not while a script, a snippet or Auto runs (`script_refused`). Answers `run`, `cursor` and `deadline`; its end and value at `/runs/result`. Gated for the agent (`allowSnippets`). |
//! | `POST /script/run-source` | Body `{"name": "...", "source": "..."}`: a script (`export default function main()`, importing the Core libraries) written to `scripts/.agent/<account>/<name>-<pid>-<n>.ts`, run as a script run and deleted when it ends; a bad name (letters, digits, `-`, `_`), a source that doesn't parse or is over 16 KiB writes nothing. An auto-relogin doesn't start it again, and the agent can't load or start a file of `scripts/.agent/` by its path. Answers `run` and `cursor`; its outcome at `/runs/result`. Gated for the agent (`allowRunGoal`). |
//! | `POST /inventory/discard?item=[&quantity=]` | Throw `quantity` (all) of an inventory item away, as CoreBots' `TrashCan` (out of combat, then `removeItem`); not an AC item (bank it), an equipped one or a favourite (`invalid_parameter`). Answers `id`, `name`, `discarded`, `quantityNow`, `done`. Gated for the agent (`allowDiscard`). |
//! | `GET /shop` | The shop the client has loaded: `loaded`, `id`, `name`, `items` (`id`, `shopItemId`, `name`, `quantity`, `maxStack`, `category`, `cost`, `ac`, `member`, `requirements`, `owned`). |
//! | `GET /skills[?class=]` | The skill sets file's classes (those whose name contains `class`, at most 100) with their `modes`, `matched`, and whether the skill timer is `running`. |
//! | `GET /skills/bar` | The action bar: `slots` 1 to 5 (`slot`, `empty`, `name`, `mana`, `cooldown` in ms, `usable`, `target`: `self`, `friendly` or `hostile`), 1 to 4 the class's skills and 5 the potion. The auto attack (0) isn't listed. |
//! | `POST /skills/use?index=1..5` | Use that slot's skill once: `slot`, `name`, `used`, and when it wasn't a `reason` (`empty_slot`, `loading`, `dead`, `unavailable`, `no_target`, `no_mana`, `not_ready`) and a `message` (`crate::by_hand`). |
//! | `POST /combat/attack[?monster=][&maps=]` | Attack one monster in your cell: a name (or a part of it), a map ID, or `*` (the default) for any; the game picks a living one with the least HP. Or `maps`, map IDs "1,2": the first of them alive in the cell. Answers `attacked`, the `target`, and when nothing was attacked a `reason` (`loading`, `dead`, `held`, `no_monster`, `monster_dead`) and a `message`. |
//! | `POST /combat/cancel-target` | Stop the auto attack and drop the target. Answers `target`: `null`, or what a script or Auto targeted again since. |
//! | `POST /combat/exit` | Leave combat as scripts do: drop the target, jump in place twice (each with the Action Delay), and wait up to 1 s more for it to end; `inCombat` says whether it did. |
//! | `POST /equip?item=[&stop=1]` | Put an item on (name or ID), from the bank if needed, out of combat first: the `EquipReport`. |
//! | `POST /bank/load[?stop=1]` | Load the bank into the gear file. |
//! | `POST /inventory/to-bank?item=[&stop=1]`, `/bank/to-inventory?item=[&stop=1]` | Move one item (name or ID) between the bag and the bank, loaded first when it isn't yet: `moved`, `item`, and when it wasn't a `reason` (`no_item`, `equipped`, `not_bankable`, `bank_full`, `bag_full`, `refused`) and a `message`. |
//! | `POST /bank/deposit-ac-misc[?stop=1]` | Bank the bag's AC notes, items, resources and quest items, as CoreBots' `bankACMisc`: `banked`, and how many are `left` (at most 20 at once). |
//! | `GET /loadouts` | The gear sets this character can put on (`crate::loadouts`): `loadouts` (`id`, `name`, `source`: `account`, `army` or `cbo`, CoreBots Options' gear for a role; `overridesArmy`, `worn`, `items` with each one's `slot`, `name` and `place`: `worn`, `bag`, `bank`, `missing`, `unknown`) and `problems` (files that couldn't be read). |
//! | `POST /loadout/equip?name=[&stop=1]` | Put a loadout on: the `EquipReport` with its `name` and `source`. A name is looked up in the account's, then the army's; `account:`, `army:` or `cbo:` before it picks one (`cbo:Solo`). |
//! | `POST /loadout/save?name=[&to=account\|army][&replace=1]` | Save what's worn, for this account or every one: `saved`, or a `reason` (`exists`: not replaced without `replace=1`; `nothing_worn`) and a `message`. |
//! | `GET /drops` | What lies on the ground (`items`, and the IDs of those the server `refused`) and what picks it up: the loop (`running`, `names`, `ids`, `rejectElse`) and the options it follows (`acceptAll`, `acceptAc`, `rejectAll`). |
//! | `POST /drops/pickup?id=` (or `?ids=1,2`), `/drops/pickup-all`, `/drops/reject-all[?ids=1,2]` | Pick up one drop, those `ids` names or all, or reject them (with `ids`, only those: what fell since stays). Answers `picked`, `rejected` and `left` (`item`, `reason`). |
//! | `POST /auto/attack[?class=][&mode=][&maps=]`, `/auto/hunt` (same) | Start Auto Attack or Auto Hunt (`crate::auto`): `class`'s skills in `mode` (Base), else the equipped class; `maps`: monster map IDs "1,2" in priority order. Answers `auto`, `cursor` (as `/status`'s, read before the start) and `run`. |
//! | `POST /auto/stop` | Stop Auto Attack or Auto Hunt. |
//! | `GET /chat[?since=][&limit=]` | What the game's chat says to this client (`crate::chat`): zone, party and guild lines and whispers, from the server's socket only, the last 300 kept in memory. `lines` (`seq`, `at` in ms, `region`, `sender`, `to` for a whisper you sent, `text`, `mine`, `map`) from number `since` (from the oldest kept), at most `limit` (50, up to 300); `cursor` (the number to ask from next); `available` (false on a host without the player's packets, which hears nothing); `gap` (`from`, `resumeAt`) when lines asked for were dropped or `since` is past the end. The agent needs `allowChat` in `agent.json`. |
//! | `POST /chat/send` | Body `{"channel": "zone"\|"party"\|"guild"\|"whisper", "to": "...", "text": "..."}`: say a line in the game's chat (`crate::api::send`), `to` naming whom a whisper is to. Without `channel` the text's own shorthand picks it (`/p`, `/g`, `/w <name>`, `/z`; else the zone), and another `/word` is refused. Escaped and split as the game client does, at most 4 packets, each once the server would take it (`crate::chat_pace`: everything the bot says counts). Answers `channel` and `to` once the game took it: it doesn't say whether it was delivered. Not for the agent token (`send.chat` through `/call`, under `allowSendChat`). |
//! | `GET /guild` | This character's guild and its members (`crate::guild`), from the server's socket only (the login's own `initUserData`, then each `updateGuild`): `available` (false on a host without the player's packets), `received` (the roster came this session: it's cleared at each login, logout and lost connection), `guild` (its name; `null` in no guild or before `received`), `members` (`name`, `rank`: 3 leader, 2 officer, 1 member; `server`, `Offline` when logged out). Not for the agent token. |
//! | `POST /follow?player=[&fight=1][&timeout=]` | Follow `player` on your server as a Console snippet run (`crate::routines`): a jump to their cell when they change cell, a goto when they leave the room (5 s apart, or the agent's `joinEverySeconds` when longer; the skills stopped and out of combat first), and with `fight` an attack on the monsters in their cell with the class's skill set. Fails with "lost <player>" after 4 gotos that didn't find them; stopped after `timeout` seconds (600, 10 to 3600: `timedOut`). Not your own name. Answers as `/hunt` does. |
//! | `POST /hunt?monster=[&map=][&cell=][&pad=][&item=][&quantity=][&temp=1][&count=][&timeout=]` | Kill `monster` ("A\|B", "*") as a Console snippet run (`crate::routines`): join `map` unless you're in it, jump to `cell` and kill there (else hunt through the map's cells), start the class's skill set, then kill `count` (1) or until you have `quantity` (1) of `item` (its drops taken, `temp` for the temp inventory). Stopped after `timeout` seconds (60, 5 to 1800: outcome `timedOut`). It cleans up as a script does (skills, drops, options). Once logged in, and not while a script, a snippet or Auto runs (`script_refused`). Answers `run`, `cursor` and `deadline` at once; its end is at `/runs/result`. |
//! | `POST /enhance?item=&type=` | Enhance one inventory item with a gold enhancement: `type` is `Fighter`, `Thief`, `Hybrid`, `Wizard`, `Healer`, `SpellBreaker` or `Lucky`, through CoreAdvanced's enhancer (the standard enhancement shops) as a script run, past CoreBots Options' DisableAutoEnhance; the script loaded before is loaded again afterwards. Needs the scripts' `core/CoreAdvanced.ts` (`no_script`). Answers `run` and `cursor` at once; its end is at `/runs/result`. |
//! | `GET /runs/result?id=[&wait=]` | How a run ended (the last 16 of the agent's and the last 16 of the user's kept: `/hunt`s and `/enhance`s, and the outcome of the other runs, scripts included, once ended; a run an auto-relogin suspended hasn't; the agent token reads only the agent's), waiting up to `wait` seconds (at most 30) for it: `runId`, `kind`, `what`, `done`, `outcome` (`finished`, `stopped`, `timedOut`, `failed`), `error`, a snippet's `value` (JSON) and `display` (text), its `logs` (`bot.log` lines), and `hunt` (`kills`, `item`, `quantity` now, `wanted`) or `enhance` (`level` and `pattern`, before and after, `enhanced`). `no_result` for another run. Reads the bot only. |
//! | `GET /scheduler` | The Scheduler's playlist: whether it runs, the summary, the current entry and each entry (id, name, path, status, seconds). |
//! | `POST /scheduler/add?path=` | Add a script at the end (found as `/script/load` finds it). |
//! | `POST /scheduler/remove?id=`, `/scheduler/move?id=&by=-1\|1`, `/scheduler/rename?id=&name=`, `/scheduler/clear` | Edit the playlist. |
//! | `POST /scheduler/load[?path=]` | Replace the playlist: the playlist's JSON in the body, or the file at `path`. |
//! | `POST /scheduler/save?path=` | Save the playlist to a file. |
//! | `POST /scheduler/start`, `/scheduler/stop` | Start queue, Stop queue. |
//! | `GET /butler` | Butler: whether it's on, this account, whom it follows and summons, the suspend question, and the other online accounts (each with why it can't be summoned now). |
//! | `POST /butler/summon?user=`, `/butler/release?user=` | Summon or release one account (`user` must be online with Butler to summon). |
//! | `POST /butler/summon-all`, `/butler/release-all` | Summon every available account; release them all. |
//! | `POST /butler/follow?master=`, `/butler/unfollow` | Follow an account from this client; stop following (declining a summon). |
//! | `POST /manual/hold[?stop=1]`, `/manual/release` | Hold the bot to play it by hand, a run of kind `manual` (`manualHold`, `run`), so outside drivers and the agent leave it alone; end the hold. `stop=1` stops the script, snippet, Auto or playlist first. |
//! | `POST /update[?stop=1]` | Download the newer Turu, check it against `SHA256SUMS.txt`, put it in place and exit with status 75, so a service manager restarts the new one (`--headless`; with a window it starts the new one itself). 409 while a script runs unless `stop=1`, or when there's no update. |
//! | `GET /debug/perf` | The Flash calls this client made and its player's ticks, since it started (`crate::perf::PerfSnapshot`). |
//!
//! Answers are JSON. A command answers with the state it changed: the `/script/*` commands with
//! the script (`path`, `status`, `running`, `scheduler`: as `/status`'s `script`), `/login`,
//! `/relogin` and `/logout` with `/status` (the logins add `playing`), the moves (`/map/join`,
//! `/map/jump`, `/map/house`, `/player/goto`, `/player/rest`, `/combat/exit`) with where the
//! player is now (`map`, `cell`, `pad`),
//! `/auto/*` with `auto` (the mode running now, or `null`; `/auto/stop` adds the mode it
//! `stopping`), the `/scheduler/*` and `/butler/*` commands with `/scheduler` and `/butler`.
//!
//! The yes/no parameters (`stop`, `confined`, `details`, `configure`, `reset`, `slow`, `players`, `items`, `shops`, `quests`, `download`, `temp`, `full`, `known`, `replace`,
//! `fight`, and `/events`' `chat`) take `1` or `true`, `0` or `false`; anything else, like a number
//! parameter that isn't one, answers 400.
//!
//! A failure is `{"error": "<for people>", "code": "<for programs>"}`:
//!
//! | Code | Status | When |
//! |---|---|---|
//! | `missing_parameter` | 400 | A parameter the route needs isn't there. |
//! | `invalid_parameter` | 400 | A parameter isn't a number, a log, a flag, ... |
//! | `invalid_body` | 400 | The body isn't the JSON the route takes, or a value in it is wrong. |
//! | `unauthorized` | 401 | No `Authorization: Bearer` token, or the wrong one. |
//! | `path_outside_data` | 403 | A playlist `path` outside the data folder. |
//! | `not_allowed` | 403 | The agent token can't use this route, log or tab (`crate::agent`); `/call` with a method off its list, the agent buying an item that costs AC, a gated tool whose switch is off in `agent.json`, or a script of `scripts/.agent/` by its path; with `confined=1`, a script outside the scripts folder. |
//! | `no_route` | 404 | No such route. |
//! | `unknown_tab` | 404 | No tab with that id. |
//! | `no_script` | 404 | No script at that path. |
//! | `no_entry` | 404 | No playlist entry with that id. |
//! | `no_page` | 404 | `/wiki/page`: the wiki has no page by that name (found by exact name only). |
//! | `no_loadout` | 404 | There's no loadout of that name. |
//! | `no_result` | 404 | `/runs/result`: no result is kept for that run (a script still running, an old one, or for the agent token not one of the agent's runs). |
//! | `wrong_method` | 405 | The route takes another method; `Allow` says which. |
//! | `not_logged_in` | 409 | The route needs a character in game. |
//! | `script_running` | 409 | A script runs (`stop=1` stops it first, where the route takes it). |
//! | `no_script_running` | 409 | Pause or resume with no script running. |
//! | `script_wont_stop` | 409 | `stop=1`, but the script didn't stop in time. |
//! | `script_refused` | 409 | The script couldn't start (none loaded, one runs, ...). |
//! | `login_under_way` | 409 | A login (yours, or an auto-relogin) is under way. |
//! | `options_refused` | 409 | The script's options couldn't be saved now. |
//! | `options_unreadable` | 409 | The script's options couldn't be read. |
//! | `scheduler_refused` | 409 | The playlist runs (it can't be edited), is empty, ... |
//! | `butler_refused` | 409 | Butler is off, this account follows someone, a script runs, ... |
//! | `auto_refused` | 409 | Auto Attack/Hunt can't start: a script, a Console snippet or Auto runs. |
//! | `no_update` | 409 | `/update` with no newer Turu. |
//! | `update_failed` | 409 | The update couldn't be downloaded, checked or put in place. |
//! | `busy` | 409 | Agent token: something runs (`runs`: what, and whose), a playlist runs, or an auto-relogin is under way. |
//! | `not_yours` | 409 | Agent token: `/stop`, but what runs is the user's. |
//! | `relogin_server` | 409 | Agent token: the Relogin Server is crowded or unset, or Relogin Fallback or Auto Relogin Any is on (or the body would set one). |
//! | `body_too_large` | 413 | The body is over 64 KiB. |
//! | `rate_limited` | 429 | Agent token: over its budget of game changes; or the wiki asked Turu to slow down (`/wiki/*`, any token); or `/chat/send` while the last line is still going out. `retryAfter`, seconds. |
//! | `backing_off` | 429 | Agent token: its last run failed quickly; no run starts before `retryAfter` seconds. |
//! | `game_error` | 500 | The game call failed. |
//! | `internal` | 500 | Something failed in Turu (a file it couldn't write, ...). |
//! | `fetch_failed` | 502 | What the route reads couldn't be downloaded (the quest data, a script, the scripts' index, a wiki page). |
//! | `not_supported` | 501 | This client can't do it (update itself). |
//! | `game_not_running` | 503 | The game isn't running: not loaded yet, or the app is closing. |
//! | `no_tabs` | 503 | There's no tab. |
//! | `game_timeout` | 504 | The game didn't answer in time. |
//!
//! `/equip`, `/bank/*`, `/inventory/to-bank` and `/loadout/equip` answer 409 while a script runs,
//! unless `stop=1`: then the script (and the playlist that started it) is stopped first and stays stopped. `/auto/attack` and `/auto/hunt` answer 409 while a
//! script, a Console snippet or Auto Attack/Hunt runs, or when not logged in.
//!
//! The playlist can't be changed while it runs (409; renaming can). `/script/stop` is Stop
//! Script: with the playlist running, the next entry starts; `/scheduler/stop` stops the
//! playlist. `/scheduler/load` and `/scheduler/save` take a `path` relative to the data
//! folder's `playlists` folder, or an absolute one inside the data folder.
//!
//! The Army window sends these to the clients it launched (`crate::army`), and to its own
//! client through [`local`].

use crate::agent::{self, Access, CallAccess, Scope};
use crate::api::{combat, map, player, send, servers};
use crate::auto::{self, AutoMode};
use crate::by_hand::{self, Wanted};
use crate::host::HostError;
use crate::journal::RunKind;
use crate::log::LogKind;
use crate::monitor::hub::{PeerSource, Peers, Source, Sources};
use crate::script::options::ScriptOptions;
use crate::script::{OptionsSource, ScriptOptionsState};
use crate::vault::{self, MoveTo};
use crate::{Bot, BotError, butler, gear, loadouts, reads};
use http_body_util::channel::Channel;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    ALLOW, AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_TYPE, HOST, HeaderMap, HeaderValue,
    TRANSFER_ENCODING,
};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// The shortest token accepted: 128 bits of hex. Made ones are 64 characters ([`new_token`]).
pub const MIN_TOKEN: usize = 32;
/// Bodies larger than this are refused.
const MAX_BODY: usize = 64 * 1024;
/// How often `/events` looks for news.
const EVENTS_EVERY: Duration = Duration::from_millis(250);
/// How often `/events` sends a comment when nothing happens (so proxies keep it open, and a
/// client that left is noticed).
const EVENTS_PING: Duration = Duration::from_secs(15);

type Body = BoxBody<Bytes, Infallible>;

/// A view model's view (docs/NATIVE_UI_PROPOSAL.md, L2): one feature's state as plain data.
pub type ModelView = Box<dyn Fn(&Arc<Bot>) -> Value + Send + Sync>;

/// A view model's action: the JSON body in, an answer (or why not) out. It returns at once.
pub type ModelAction = Box<dyn Fn(&Arc<Bot>, &Value) -> Result<Value, String> + Send + Sync>;

/// The view models a client added (`turu_frontend::models::register`): `GET /models/<name>`
/// answers `{revision, view}`, `POST /models/<name>/<action>` runs an action, and
/// `/events?models=a,b` sends `model` (`name`, `revision`) when a view changes. Versioned with
/// the app, not promised to outside callers as the routes above are.
struct Models {
    views: Vec<(&'static str, ModelView)>,
    actions: Vec<(&'static str, &'static str, ModelAction)>,
}

static MODELS: std::sync::RwLock<Models> = std::sync::RwLock::new(Models {
    views: Vec::new(),
    actions: Vec::new(),
});

/// Adds (or replaces) model `name`'s view, for every control API in this process.
pub fn add_model(name: &'static str, view: ModelView) {
    let mut models = MODELS.write().unwrap_or_else(|e| e.into_inner());
    models.views.retain(|(n, _)| *n != name);
    models.views.push((name, view));
}

/// Adds (or replaces) model `name`'s `action`.
pub fn add_model_action(name: &'static str, action: &'static str, run: ModelAction) {
    let mut models = MODELS.write().unwrap_or_else(|e| e.into_inner());
    models
        .actions
        .retain(|(n, a, _)| (*n, *a) != (name, action));
    models.actions.push((name, action, run));
}

/// The models added: those with a view, and each `(model, action)`.
pub fn added_models() -> (Vec<&'static str>, Vec<(&'static str, &'static str)>) {
    let models = MODELS.read().unwrap_or_else(|e| e.into_inner());
    (
        models.views.iter().map(|(n, _)| *n).collect(),
        models.actions.iter().map(|(n, a, _)| (*n, *a)).collect(),
    )
}

/// Model `name`'s view and its revision: a hash of the view, so equal views have equal
/// revisions and a model needs no bookkeeping.
fn model_view(bot: &Arc<Bot>, name: &str) -> Option<(u64, Value)> {
    let models = MODELS.read().unwrap_or_else(|e| e.into_inner());
    let (_, view) = models.views.iter().find(|(n, _)| *n == name)?;
    let view = view(bot);
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    view.to_string().hash(&mut hasher);
    Some((hasher.finish(), view))
}

/// `GET /models/<name>` and `POST /models/<name>/<action>`.
fn model_route(bot: &Arc<Bot>, method: &str, rest: &str, body: &[u8]) -> Reply {
    match (method, rest.split_once('/')) {
        ("GET", None) => match model_view(bot, rest) {
            Some((revision, view)) => ok(json!({ "revision": revision.to_string(), "view": view })),
            None => error(Code::NoRoute, "no such model"),
        },
        ("POST", Some((name, action))) => {
            let body: Value = if body.is_empty() {
                Value::Null
            } else {
                match serde_json::from_slice(body) {
                    Ok(body) => body,
                    Err(e) => {
                        return error(Code::InvalidParameter, format!("the body isn't JSON: {e}"));
                    }
                }
            };
            let models = MODELS.read().unwrap_or_else(|e| e.into_inner());
            match models
                .actions
                .iter()
                .find(|(n, a, _)| (*n, *a) == (name, action))
            {
                Some((_, _, run)) => match run(bot, &body) {
                    Ok(answer) => ok(answer),
                    Err(e) => error(Code::InvalidParameter, e),
                },
                None => error(Code::NoRoute, "no such model action"),
            }
        }
        (_, None) => wrong_method("GET"),
        (_, Some(_)) => wrong_method("POST"),
    }
}

/// The tokens a control API takes: the full one, and the agent scope's (`crate::agent`), if
/// any. A plain token is the full one alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub full: String,
    pub agent: Option<String>,
}

impl From<String> for Tokens {
    fn from(full: String) -> Self {
        Self { full, agent: None }
    }
}

impl From<&str> for Tokens {
    fn from(full: &str) -> Self {
        full.to_owned().into()
    }
}

impl Tokens {
    /// Who the request speaks for: the full token, the agent's, or neither (`None`).
    fn scope(&self, headers: &HeaderMap) -> Option<Scope> {
        if authorized(headers, &self.full) {
            Some(Scope::User)
        } else if self
            .agent
            .as_deref()
            .is_some_and(|a| authorized(headers, a))
        {
            Some(Scope::Agent)
        } else {
            None
        }
    }
}

/// Listens on `addr` on its own thread, for `bot` alone; returns the address it listens on.
pub fn start(
    bot: &Arc<Bot>,
    addr: SocketAddr,
    token: impl Into<Tokens>,
) -> Result<SocketAddr, String> {
    // Hold a weak reference so the API thread and its listener stop once the Bot is dropped
    // (keeps tests in one process from leaking threads and file descriptors).
    let weak = Arc::downgrade(bot);
    let alive = weak.clone();
    let tabs: Sources = Arc::new(move || {
        weak.upgrade()
            .map(|bot| {
                vec![Source {
                    id: "tab:0".into(),
                    label: "Tab 1".into(),
                    bot,
                }]
            })
            .unwrap_or_default()
    });
    listen(
        addr,
        token.into(),
        move || alive.strong_count() > 0,
        move |tokens, request| handle(tabs.clone(), tokens, request),
    )
}

/// Listens on `addr` on its own thread, for the tabs `tabs` gives (the first is the default);
/// returns the address it listens on.
pub fn start_tabs(
    tabs: Sources,
    addr: SocketAddr,
    token: impl Into<Tokens>,
) -> Result<SocketAddr, String> {
    listen(
        addr,
        token.into(),
        || true,
        move |tokens, request| handle(tabs.clone(), tokens, request),
    )
}

/// A process tabs' shell's control API: listens on `addr` on its own thread and passes each
/// request on to a tab's own control API (`peers`: the shell's tabs, the first the default), as
/// `/tabs/<id>/<route>` or the first tab's, with the tab's token instead of `token`. The answer,
/// `/events`' stream included, comes back as the tab gave it; a tab whose client doesn't answer
/// is `game_not_running`. Returns the address it listens on.
pub fn start_forwarding(
    peers: Peers,
    addr: SocketAddr,
    token: impl Into<Tokens>,
) -> Result<SocketAddr, String> {
    listen(
        addr,
        token.into(),
        || true,
        move |tokens, request| forward(peers.clone(), tokens, request),
    )
}

/// Binds `addr` (so that a port in use is an error for the caller) and serves each request with
/// `handler` on a thread of its own, after checking the token's length.
fn listen<A, F, Fut>(
    addr: SocketAddr,
    tokens: Tokens,
    alive: A,
    handler: F,
) -> Result<SocketAddr, String>
where
    A: Fn() -> bool + Send + 'static,
    F: Fn(Arc<Tokens>, Request<Incoming>) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Response<Body>, Infallible>> + Send + 'static,
{
    if tokens.full.len() < MIN_TOKEN {
        return Err(format!(
            "the API token must be at least {MIN_TOKEN} characters"
        ));
    }
    if let Some(agent) = &tokens.agent {
        if agent.len() < MIN_TOKEN {
            return Err(format!(
                "the agent token must be at least {MIN_TOKEN} characters"
            ));
        }
        if *agent == tokens.full {
            return Err("the agent token must differ from the API token".into());
        }
    }
    let listener =
        std::net::TcpListener::bind(addr).map_err(|e| format!("couldn't listen on {addr}: {e}"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("Turu API".into())
        .spawn(move || runtime.block_on(serve(listener, Arc::new(tokens), alive, handler)))
        .map_err(|e| e.to_string())?;
    Ok(local)
}

async fn serve<A, F, Fut>(
    listener: std::net::TcpListener,
    tokens: Arc<Tokens>,
    alive: A,
    handler: F,
) where
    A: Fn() -> bool + Send + 'static,
    F: Fn(Arc<Tokens>, Request<Incoming>) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Response<Body>, Infallible>> + Send + 'static,
{
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(e) => {
            tracing::error!("Control API: {e}");
            return;
        }
    };
    loop {
        let stream = match tokio::time::timeout(Duration::from_millis(50), listener.accept()).await
        {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(e)) => {
                // Out of file descriptors and the like: don't spin.
                tracing::debug!("Control API accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            Err(_) => {
                if !alive() {
                    return;
                }
                continue;
            }
        };
        let (handler, tokens) = (handler.clone(), tokens.clone());
        tokio::spawn(async move {
            let service = service_fn(move |request| handler(tokens.clone(), request));
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

/// A random token, 32 bytes as hex.
pub fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The token in `path`, or a new one written there, readable by its owner only.
///
/// Turu: several Turus on one data folder may start at once, each finding no token: the new one
/// is written whole to a file of this process's own and linked into place only if nobody did
/// first; the others read the one that was. (Writing in place, two could each keep a token of
/// their own: a web monitor and the reporters on its folder disagreeing on the push key.)
pub fn saved_token(path: &Path) -> Result<String, String> {
    let read = || {
        std::fs::read_to_string(path)
            .ok()
            .map(|token| token.trim().to_owned())
            .filter(|token| token.len() >= MIN_TOKEN)
    };
    if let Some(token) = read() {
        return Ok(token);
    }
    let token = new_token()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}.{}.tmp", std::process::id(), &token[..8]));
    let temp = std::path::PathBuf::from(temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&temp)
        .and_then(|mut file| std::io::Write::write_all(&mut file, token.as_bytes()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("{}: {e}", temp.display()));
    }
    let linked = std::fs::hard_link(&temp, path);
    let result = match linked {
        Ok(()) => Ok(token),
        // Another process was first: its token, unless the file is one to replace (too short).
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match read() {
            Some(theirs) => Ok(theirs),
            None => replace_with(&temp, path).map(|()| token),
        },
        // A file system without hard links: in place, as before.
        Err(_) => replace_with(&temp, path).map(|()| token),
    };
    let _ = std::fs::remove_file(&temp);
    result
}

/// Puts `temp` at `path`, over what's there.
fn replace_with(temp: &Path, path: &Path) -> Result<(), String> {
    std::fs::rename(temp, path).map_err(|e| format!("{}: {e}", path.display()))
}

struct Reply {
    status: u16,
    body: Value,
    /// The `Allow` header of a 405.
    allow: Option<&'static str>,
}

fn ok(body: Value) -> Reply {
    Reply {
        status: 200,
        body,
        allow: None,
    }
}

/// Why a request failed: `code` in the error's body, for clients to act on (the `error` text is
/// for people), and its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Code {
    MissingParameter,
    InvalidParameter,
    InvalidBody,
    Unauthorized,
    PathOutsideData,
    NoRoute,
    UnknownTab,
    NoScript,
    NoEntry,
    NoResult,
    NoPage,
    NoLoadout,
    WrongMethod,
    NotLoggedIn,
    ScriptRunning,
    NoScriptRunning,
    ScriptWontStop,
    ScriptRefused,
    LoginUnderWay,
    OptionsRefused,
    OptionsUnreadable,
    SchedulerRefused,
    ButlerRefused,
    AutoRefused,
    NoUpdate,
    UpdateFailed,
    BodyTooLarge,
    GameError,
    Internal,
    NotSupported,
    GameNotRunning,
    NoTabs,
    GameTimeout,
    NotAllowed,
    Busy,
    NotYours,
    ReloginServer,
    RateLimited,
    BackingOff,
    FetchFailed,
}

impl Code {
    /// Every code, for the test that the table above lists each.
    #[cfg(test)]
    const ALL: [Code; 40] = [
        Code::MissingParameter,
        Code::InvalidParameter,
        Code::InvalidBody,
        Code::Unauthorized,
        Code::PathOutsideData,
        Code::NoRoute,
        Code::UnknownTab,
        Code::NoScript,
        Code::NoEntry,
        Code::NoResult,
        Code::NoPage,
        Code::NoLoadout,
        Code::WrongMethod,
        Code::NotLoggedIn,
        Code::ScriptRunning,
        Code::NoScriptRunning,
        Code::ScriptWontStop,
        Code::ScriptRefused,
        Code::LoginUnderWay,
        Code::OptionsRefused,
        Code::OptionsUnreadable,
        Code::SchedulerRefused,
        Code::ButlerRefused,
        Code::AutoRefused,
        Code::NoUpdate,
        Code::UpdateFailed,
        Code::BodyTooLarge,
        Code::GameError,
        Code::Internal,
        Code::NotSupported,
        Code::GameNotRunning,
        Code::NoTabs,
        Code::GameTimeout,
        Code::NotAllowed,
        Code::Busy,
        Code::NotYours,
        Code::ReloginServer,
        Code::RateLimited,
        Code::BackingOff,
        Code::FetchFailed,
    ];

    fn status(self) -> u16 {
        match self {
            Code::MissingParameter | Code::InvalidParameter | Code::InvalidBody => 400,
            Code::Unauthorized => 401,
            Code::PathOutsideData | Code::NotAllowed => 403,
            Code::NoRoute
            | Code::UnknownTab
            | Code::NoScript
            | Code::NoEntry
            | Code::NoResult
            | Code::NoPage
            | Code::NoLoadout => 404,
            Code::WrongMethod => 405,
            Code::NotLoggedIn
            | Code::ScriptRunning
            | Code::NoScriptRunning
            | Code::ScriptWontStop
            | Code::ScriptRefused
            | Code::LoginUnderWay
            | Code::OptionsRefused
            | Code::OptionsUnreadable
            | Code::SchedulerRefused
            | Code::ButlerRefused
            | Code::AutoRefused
            | Code::NoUpdate
            | Code::UpdateFailed
            | Code::Busy
            | Code::NotYours
            | Code::ReloginServer => 409,
            Code::BodyTooLarge => 413,
            Code::RateLimited | Code::BackingOff => 429,
            Code::GameError | Code::Internal => 500,
            Code::FetchFailed => 502,
            Code::NotSupported => 501,
            Code::GameNotRunning | Code::NoTabs => 503,
            Code::GameTimeout => 504,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Code::MissingParameter => "missing_parameter",
            Code::InvalidParameter => "invalid_parameter",
            Code::InvalidBody => "invalid_body",
            Code::Unauthorized => "unauthorized",
            Code::PathOutsideData => "path_outside_data",
            Code::NoRoute => "no_route",
            Code::UnknownTab => "unknown_tab",
            Code::NoScript => "no_script",
            Code::NoEntry => "no_entry",
            Code::NoResult => "no_result",
            Code::NoPage => "no_page",
            Code::NoLoadout => "no_loadout",
            Code::WrongMethod => "wrong_method",
            Code::NotLoggedIn => "not_logged_in",
            Code::ScriptRunning => "script_running",
            Code::NoScriptRunning => "no_script_running",
            Code::ScriptWontStop => "script_wont_stop",
            Code::ScriptRefused => "script_refused",
            Code::LoginUnderWay => "login_under_way",
            Code::OptionsRefused => "options_refused",
            Code::OptionsUnreadable => "options_unreadable",
            Code::SchedulerRefused => "scheduler_refused",
            Code::ButlerRefused => "butler_refused",
            Code::AutoRefused => "auto_refused",
            Code::NoUpdate => "no_update",
            Code::UpdateFailed => "update_failed",
            Code::BodyTooLarge => "body_too_large",
            Code::GameError => "game_error",
            Code::Internal => "internal",
            Code::NotSupported => "not_supported",
            Code::GameNotRunning => "game_not_running",
            Code::NoTabs => "no_tabs",
            Code::GameTimeout => "game_timeout",
            Code::NotAllowed => "not_allowed",
            Code::Busy => "busy",
            Code::NotYours => "not_yours",
            Code::ReloginServer => "relogin_server",
            Code::RateLimited => "rate_limited",
            Code::BackingOff => "backing_off",
            Code::FetchFailed => "fetch_failed",
        }
    }
}

fn error(code: Code, message: impl Into<String>) -> Reply {
    Reply {
        status: code.status(),
        body: json!({ "error": message.into(), "code": code.name() }),
        allow: None,
    }
}

/// [`error`], with more fields in the body.
fn error_with(code: Code, message: impl Into<String>, extra: Value) -> Reply {
    let mut reply = error(code, message);
    if let (Value::Object(body), Value::Object(extra)) = (&mut reply.body, extra) {
        body.extend(extra);
    }
    reply
}

fn wrong_method(allow: &'static str) -> Reply {
    Reply {
        allow: Some(allow),
        ..error(Code::WrongMethod, format!("this route takes {allow}"))
    }
}

/// A failed bot call: what went wrong with the game, not a bug here.
fn bot_error(e: BotError) -> Reply {
    let code = match &e {
        BotError::Host(HostError::Timeout) => Code::GameTimeout,
        BotError::Host(HostError::NoPlayer | HostError::Closed) => Code::GameNotRunning,
        BotError::InvalidArgument(_) => Code::InvalidParameter,
        BotError::Stopped => Code::ScriptRefused,
        _ => Code::GameError,
    };
    error(code, e.to_string())
}

fn gear_error(e: gear::GearError) -> Reply {
    let code = match &e {
        gear::GearError::ScriptRunning(_) => Code::ScriptRunning,
        gear::GearError::NotLoggedIn => Code::NotLoggedIn,
        gear::GearError::WontStop(_) => Code::ScriptWontStop,
        gear::GearError::Game(_) => Code::GameError,
    };
    error(code, e.to_string())
}

fn json_response(reply: Reply) -> Response<Body> {
    let mut builder = Response::builder()
        .status(reply.status)
        .header(CONTENT_TYPE, "application/json");
    if let Some(allow) = reply.allow {
        builder = builder.header(ALLOW, allow);
    }
    builder
        .body(Full::new(Bytes::from(reply.body.to_string())).boxed())
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::from_static(b"{}")).boxed()))
}

async fn handle(
    tabs: Sources,
    tokens: Arc<Tokens>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    let Some(scope) = tokens.scope(request.headers()) else {
        return Ok(json_response(error(
            Code::Unauthorized,
            "missing or wrong API token",
        )));
    };
    let path_and_query = request
        .uri()
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_owned();
    let (bot, path_and_query) = match pick_tab(&tabs, request.method(), &path_and_query) {
        Ok(picked) => picked,
        Err(reply) => return Ok(json_response(reply)),
    };
    let (path, query) = path_and_query
        .split_once('?')
        .unwrap_or((&path_and_query, ""));
    if path == "/events" {
        return Ok(match *request.method() {
            Method::GET => match agent_events_refusal(&bot, scope, query) {
                Some(refused) => json_response(refused),
                None => events(&bot, scope, query),
            },
            _ => json_response(wrong_method("GET")),
        });
    }
    let (parts, body) = request.into_parts();
    let reply = match Limited::new(body, MAX_BODY).collect().await {
        Err(_) => error(Code::BodyTooLarge, "the body is too large or was cut off"),
        // Bot calls block (a relogin for up to a minute): off the runtime's thread.
        Ok(body) => tokio::task::spawn_blocking(move || {
            route_as(
                &bot,
                scope,
                parts.method.as_str(),
                &path_and_query,
                &body.to_bytes(),
            )
        })
        .await
        .unwrap_or_else(|e| error(Code::Internal, e.to_string())),
    };
    Ok(json_response(reply))
}

/// The tab a request is for and the route left for it: `/tabs/<id>/<route>`, else the first
/// tab. Answers `GET /tabs` itself.
fn pick_tab(
    tabs: &Sources,
    method: &Method,
    path_and_query: &str,
) -> Result<(Arc<Bot>, String), Reply> {
    pick(
        tabs(),
        |source| (&source.id, &source.label),
        method,
        path_and_query,
    )
    .map(|(source, route)| (source.bot, route))
}

/// [`pick_tab`] over any list of tabs, each with its id (`tab:<n>`, `<n>` in the routes) and label.
fn pick<T>(
    list: Vec<T>,
    names: impl Fn(&T) -> (&String, &String),
    method: &Method,
    path_and_query: &str,
) -> Result<(T, String), Reply> {
    let path = path_and_query.split('?').next().unwrap_or_default();
    let short = |tab: &T| {
        let id = names(tab).0;
        id.strip_prefix("tab:").unwrap_or(id).to_owned()
    };
    if path == "/tabs" {
        if method != Method::GET {
            return Err(wrong_method("GET"));
        }
        let tabs: Vec<Value> = list
            .iter()
            .enumerate()
            .map(|(i, tab)| json!({ "id": short(tab), "label": names(tab).1, "default": i == 0 }))
            .collect();
        return Err(ok(json!({ "tabs": tabs })));
    }
    if let Some(rest) = path_and_query.strip_prefix("/tabs/") {
        let (id, route) = match rest.find(['/', '?']) {
            Some(at) if rest[at..].starts_with('/') => (&rest[..at], &rest[at..]),
            _ => {
                return Err(error(
                    Code::NoRoute,
                    "no route after the tab: /tabs/<id>/<route>",
                ));
            }
        };
        let route = route.to_owned();
        return list
            .into_iter()
            .find(|tab| short(tab) == id)
            .map(|tab| (tab, route))
            .ok_or_else(|| error(Code::UnknownTab, format!("no tab {id}")));
    }
    match list.into_iter().next() {
        Some(tab) => Ok((tab, path_and_query.to_owned())),
        None => Err(error(Code::NoTabs, "there's no tab")),
    }
}

/// How long the shell waits for a tab's client to take the connection.
const FORWARD_CONNECT: Duration = Duration::from_secs(3);

/// [`start_forwarding`]'s requests: checked here, then passed on to the tab's own control API.
async fn forward(
    peers: Peers,
    tokens: Arc<Tokens>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    let Some(scope) = tokens.scope(request.headers()) else {
        return Ok(json_response(error(
            Code::Unauthorized,
            "missing or wrong API token",
        )));
    };
    let path_and_query = request
        .uri()
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_owned();
    let (peer, route) = match pick(
        peers(),
        |peer: &PeerSource| (&peer.id, &peer.label),
        request.method(),
        &path_and_query,
    ) {
        Ok(picked) => picked,
        Err(reply) => return Ok(json_response(reply)),
    };
    // The tab's client checks the agent's rules itself: an agent request goes on with the tab's
    // agent token, never the full one.
    let token = match scope {
        Scope::User => peer.token.clone(),
        Scope::Agent => match &peer.agent_token {
            Some(token) => token.clone(),
            None => {
                return Ok(json_response(error(
                    Code::NotAllowed,
                    format!("{} takes no agent token", peer.label),
                )));
            }
        },
    };
    Ok(match pass_on(&peer, &token, request, &route).await {
        Ok(response) => response,
        Err(e) => json_response(error(
            Code::GameNotRunning,
            format!(
                "{}'s client isn't answering ({e}): it may be starting again",
                peer.label
            ),
        )),
    })
}

/// Sends `request` to `peer`'s control API as `route`, with its token, and streams its answer
/// back; dropped (and the tab's connection with it) when the caller goes.
async fn pass_on(
    peer: &PeerSource,
    token: &str,
    request: Request<Incoming>,
    route: &str,
) -> Result<Response<Body>, String> {
    let stream = tokio::time::timeout(FORWARD_CONNECT, tokio::net::TcpStream::connect(peer.api))
        .await
        .map_err(|_| "it didn't take the connection".to_owned())?
        .map_err(|e| e.to_string())?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| e.to_string())?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let (mut parts, body) = request.into_parts();
    parts.uri = route.parse().map_err(|e| format!("{route}: {e}"))?;
    let bearer = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| e.to_string())?;
    parts.headers.insert(AUTHORIZATION, bearer);
    let host = HeaderValue::from_str(&peer.api.to_string()).map_err(|e| e.to_string())?;
    parts.headers.insert(HOST, host);
    let response = sender
        .send_request(Request::from_parts(parts, body))
        .await
        .map_err(|e| e.to_string())?;
    let (mut parts, mut answer) = response.into_parts();
    // This side frames the body itself.
    parts.headers.remove(TRANSFER_ENCODING);
    parts.headers.remove(CONNECTION);
    let (mut tx, body) = Channel::<Bytes, Infallible>::new(16);
    tokio::spawn(async move {
        while let Some(Ok(frame)) = answer.frame().await {
            // Fails once the caller has gone; the tab's connection ends with `answer`.
            if let Ok(data) = frame.into_data()
                && tx.send_data(data).await.is_err()
            {
                return;
            }
        }
    });
    Ok(Response::from_parts(parts, body.boxed()))
}

/// `Authorization: Bearer <token>` (the scheme in any case, RFC 9110).
pub(crate) fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get_all(AUTHORIZATION)
        .iter()
        .filter_map(|v| {
            let (scheme, given) = v.to_str().ok()?.trim().split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then_some(given)
        })
        .any(|given| same(given.trim().as_bytes(), token.as_bytes()))
}

/// Compares in a time that doesn't depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `GET /events`: server-sent events until the client goes (or the tab's bot does).
fn events(bot: &Arc<Bot>, scope: Scope, query: &str) -> Response<Body> {
    let mut kinds = vec![LogKind::Script];
    let mut models = Vec::new();
    let (mut since_log, mut since_news, mut since_chat) = (None, None, None);
    let mut chat = false;
    let url = reqwest::Url::parse(&format!("http://turu/?{query}"));
    for (name, value) in url.iter().flat_map(reqwest::Url::query_pairs) {
        if name == "chat" {
            chat = match &*value {
                "1" | "true" => true,
                "0" | "false" | "" => false,
                _ => {
                    return json_response(error(
                        Code::InvalidParameter,
                        "chat is 1 or true, 0 or false",
                    ));
                }
            };
            continue;
        }
        if name == "since_log" || name == "since_news" || name == "since_chat" {
            let Ok(number) = value.parse::<u64>() else {
                return json_response(error(
                    Code::InvalidParameter,
                    format!("{name} must be a number"),
                ));
            };
            match &*name {
                "since_log" => since_log = Some(number),
                "since_news" => since_news = Some(number),
                _ => since_chat = Some(number),
            }
            continue;
        }
        if name == "models" {
            models = value
                .split(',')
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(|m| (m.to_owned(), None))
                .collect();
            continue;
        }
        if name != "logs" {
            continue;
        }
        kinds.clear();
        for kind in value.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            match log_kind(kind) {
                Some(kind) => kinds.push(kind),
                None => {
                    return json_response(error(
                        Code::InvalidParameter,
                        format!("no log named {kind}"),
                    ));
                }
            }
        }
    }
    if since_chat.is_some() && !chat {
        return json_response(error(Code::InvalidParameter, "since_chat goes with chat=1"));
    }
    if since_log.is_some() && kinds.len() != 1 {
        return json_response(error(
            Code::InvalidParameter,
            "since_log needs exactly one log in logs= (each log counts its own lines)",
        ));
    }
    // Where it starts, read now: what happens once the client has its answer is sent.
    let mut news = News::new(&Arc::downgrade(bot), kinds, since_log, since_news);
    news.models = models;
    news.agent = scope == Scope::Agent;
    if chat {
        news.chat = Some(since_chat.unwrap_or_else(|| bot.chat.end()));
    }
    let bot = Arc::downgrade(bot);
    let (mut tx, body) = Channel::<Bytes, Infallible>::new(16);
    tokio::spawn(async move {
        let mut quiet = Duration::ZERO;
        loop {
            let Some(frames) = news.read(&bot) else {
                return;
            };
            let frames = if !frames.is_empty() {
                quiet = Duration::ZERO;
                frames
            } else if quiet >= EVENTS_PING {
                quiet = Duration::ZERO;
                ": ping\n\n".to_owned()
            } else {
                String::new()
            };
            // Fails once the client has gone.
            if !frames.is_empty() && tx.send_data(Bytes::from(frames)).await.is_err() {
                return;
            }
            tokio::time::sleep(EVENTS_EVERY).await;
            quiet += EVENTS_EVERY;
        }
    });
    Response::builder()
        .status(200)
        .header(CONTENT_TYPE, "text/event-stream")
        .header(CACHE_CONTROL, "no-cache")
        .body(body.boxed())
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
}

/// What `/events` has sent so far.
struct News {
    script: Option<Value>,
    /// The models asked for and the revision last sent.
    models: Vec<(String, Option<u64>)>,
    logs: Vec<(LogKind, u64)>,
    events: u64,
    /// The next journal entry to send (`crate::journal`).
    journal: u64,
    /// With `chat=1`: the next chat line to send (`crate::chat`).
    chat: Option<u64>,
    /// The agent opened it: chat lines only while `agent.json` still allows them.
    agent: bool,
    /// The guild roster's revision and `available` last sent (`crate::guild`); `None` before the
    /// first, which goes out at the start. The user's streams only.
    guild: Option<(u64, bool)>,
}

impl News {
    /// From now on, or from the cursor given: `since_log` for the (one) log asked for,
    /// `since_news` for the journal. Web monitor events always start from now.
    fn new(
        bot: &Weak<Bot>,
        kinds: Vec<LogKind>,
        since_log: Option<u64>,
        since_news: Option<u64>,
    ) -> Self {
        let bot = bot.upgrade();
        let next_line = |kind| {
            since_log.unwrap_or_else(|| {
                bot.as_ref()
                    .map_or(0, |b| b.logs.get(kind).since(u64::MAX).1)
            })
        };
        Self {
            script: None,
            models: Vec::new(),
            logs: kinds
                .into_iter()
                .map(|kind| (kind, next_line(kind)))
                .collect(),
            events: bot
                .as_ref()
                .map_or(0, |b| b.monitor.events_since(u64::MAX).1),
            journal: since_news.unwrap_or_else(|| bot.as_ref().map_or(0, |b| b.journal.next())),
            chat: None,
            agent: false,
            guild: None,
        }
    }

    /// The frames for what changed since the last call; `None` once the bot is gone.
    fn read(&mut self, bot: &Weak<Bot>) -> Option<String> {
        let bot = bot.upgrade()?;
        let mut frames = String::new();
        let script = script_state(&bot);
        if self.script.as_ref() != Some(&script) {
            push_frame(&mut frames, "script", &script);
            self.script = Some(script);
        }
        for (name, sent) in &mut self.models {
            if let Some((revision, _)) = model_view(&bot, name)
                && *sent != Some(revision)
            {
                *sent = Some(revision);
                let event = json!({ "name": name, "revision": revision.to_string() });
                push_frame(&mut frames, "model", &event);
            }
        }
        for (kind, next) in &mut self.logs {
            let (lines, after) = bot.logs.get(*kind).since(*next);
            let first = after - lines.len() as u64;
            // A number past the end (from before a restart), or the oldest asked for dropped
            // before this read: say where reading resumes.
            if *next > after || first > *next {
                let gap = json!({
                    "what": "log",
                    "type": log_name(*kind),
                    "from": *next,
                    "resumeAt": first.min(after),
                });
                push_frame(&mut frames, "gap", &gap);
            }
            *next = after;
            for (number, line) in (first..).zip(lines) {
                let line = json!({
                    "type": log_name(*kind),
                    "line": number,
                    "time": line.time.to_rfc3339(),
                    "text": line.text,
                });
                push_frame(&mut frames, "log", &line);
            }
        }
        let news = bot.journal.since(self.journal);
        if let Some(first) = news.gap_until {
            let gap = json!({ "what": "news", "from": self.journal, "resumeAt": first });
            push_frame(&mut frames, "gap", &gap);
        }
        self.journal = news.next;
        for entry in news.entries {
            let data = serde_json::to_value(&entry).unwrap_or(Value::Null);
            push_frame(&mut frames, entry.kind, &data);
        }
        if let Some(from) = self.chat {
            let read = bot.chat.since(from, crate::chat::KEPT);
            if !read.lines.is_empty() || read.gap_until.is_some() {
                // `allowChat` turned off since the stream opened: it ends, sending nothing more.
                if self.agent && !agent_config(&bot).allow_chat {
                    return None;
                }
                if let Some(resume_at) = read.gap_until {
                    let gap = json!({ "what": "chat", "from": from, "resumeAt": resume_at });
                    push_frame(&mut frames, "gap", &gap);
                }
                self.chat = Some(read.next);
                for line in read.lines {
                    let data = serde_json::to_value(line.into_api()).unwrap_or(Value::Null);
                    push_frame(&mut frames, "chat", &data);
                }
            }
        }
        if !self.agent {
            let (revision, roster) = bot.guild.read();
            let available = bot.flash.player_packets();
            if self.guild != Some((revision, available)) {
                self.guild = Some((revision, available));
                let data = roster.into_api(available);
                push_frame(
                    &mut frames,
                    "guild",
                    &serde_json::to_value(data).unwrap_or(Value::Null),
                );
            }
        }
        let (events, next) = bot.monitor.events_since(self.events);
        self.events = next;
        for event in events {
            push_frame(
                &mut frames,
                "event",
                &serde_json::to_value(event).unwrap_or(Value::Null),
            );
        }
        Some(frames)
    }
}

/// One server-sent event (JSON has no raw newlines, so `data` is one line).
fn push_frame(frames: &mut String, event: &str, data: &Value) {
    frames.push_str(&format!("event: {event}\ndata: {data}\n\n"));
}

fn log_kind(name: &str) -> Option<LogKind> {
    match name {
        "script" => Some(LogKind::Script),
        "debug" => Some(LogKind::Debug),
        "packet" => Some(LogKind::Packet),
        _ => None,
    }
}

fn log_name(kind: LogKind) -> &'static str {
    match kind {
        LogKind::Script => "script",
        LogKind::Debug => "debug",
        LogKind::Packet => "packet",
    }
}

/// Answers a request without HTTP (for this process's own bot): the status and the body.
/// Blocks as long as the route does (a login up to a minute).
pub fn local(bot: &Arc<Bot>, post: bool, path_and_query: &str, body: &[u8]) -> (u16, Value) {
    local_as(bot, Scope::User, post, path_and_query, body)
}

/// [`local`], as `scope` would ask it (the agent scope's rules apply to [`Scope::Agent`]).
pub fn local_as(
    bot: &Arc<Bot>,
    scope: Scope,
    post: bool,
    path_and_query: &str,
    body: &[u8],
) -> (u16, Value) {
    let method = if post { "POST" } else { "GET" };
    let reply = route_as(bot, scope, method, path_and_query, body);
    (reply.status, reply.body)
}

/// A request, for a route's handler.
struct Req<'a> {
    bot: &'a Arc<Bot>,
    /// Who asks: `/stop` stops only the agent's runs for the agent.
    scope: Scope,
    url: reqwest::Url,
    post: bool,
    body: &'a [u8],
}

impl Req<'_> {
    /// A query parameter; empty counts as missing.
    fn query(&self, name: &str) -> Option<String> {
        self.url
            .query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    }

    /// `name=1` or `name=true` ([`route`] refuses other values of [`FLAGS`]).
    fn flag(&self, name: &str) -> bool {
        matches!(self.query(name).as_deref(), Some("1" | "true"))
    }

    /// A number parameter: `None` when missing, 400 when it isn't one.
    fn number<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>, Reply> {
        match self.query(name) {
            None => Ok(None),
            Some(value) => value.parse().map(Some).map_err(|_| {
                error(
                    Code::InvalidParameter,
                    format!("{name} must be a number, not {value}"),
                )
            }),
        }
    }

    /// A parameter that names one of a few things: `None` when missing, 400 when it names none.
    fn choice<T>(&self, name: &str, parse: fn(&str) -> Option<T>) -> Result<Option<T>, Reply> {
        match self.query(name) {
            None => Ok(None),
            Some(value) => parse(&value)
                .map(Some)
                .ok_or_else(|| error(Code::InvalidParameter, format!("{name} can't be {value}"))),
        }
    }
}

type Handler = fn(&Req) -> Reply;

/// The yes/no parameters: `1` or `true`, `0` or `false` (the module's doc lists them).
const FLAGS: [&str; 16] = [
    "stop",
    "confined",
    "details",
    "configure",
    "reset",
    "slow",
    "players",
    "items",
    "shops",
    "quests",
    "download",
    "temp",
    "fight",
    "full",
    "known",
    "replace",
];

/// A yes/no parameter ([`FLAGS`]) whose value is neither: 400. Checked by [`route`], and by
/// [`agent_route`] before the budget is taken.
fn flag_refusal(url: &reqwest::Url) -> Option<Reply> {
    let (name, value) = url.query_pairs().find(|(name, value)| {
        FLAGS.contains(&name.as_ref())
            && !matches!(value.as_ref(), "" | "0" | "1" | "false" | "true")
    })?;
    Some(error(
        Code::InvalidParameter,
        format!("{name} is 1 or true, 0 or false, not {value}"),
    ))
}

/// A path and what answers each method on it.
struct Route {
    path: &'static str,
    get: Option<Handler>,
    post: Option<Handler>,
}

impl Route {
    const fn get(path: &'static str, get: Handler) -> Self {
        Self {
            path,
            get: Some(get),
            post: None,
        }
    }

    const fn post(path: &'static str, post: Handler) -> Self {
        Self {
            path,
            get: None,
            post: Some(post),
        }
    }

    const fn both(path: &'static str, get: Handler, post: Handler) -> Self {
        Self {
            path,
            get: Some(get),
            post: Some(post),
        }
    }

    /// The `Allow` header.
    fn allow(&self) -> &'static str {
        match (self.get.is_some(), self.post.is_some()) {
            (true, true) => "GET, POST",
            (true, false) => "GET",
            _ => "POST",
        }
    }
}

/// Every route: what answers, and from that which methods a path takes.
static ROUTES: &[Route] = &[
    Route::get("/status", |r| ok(status(r.bot))),
    Route::get("/snapshot", |r| {
        let since = match r.number("since") {
            Ok(since) => since.unwrap_or(0),
            Err(e) => return e,
        };
        let snapshot = crate::monitor::sample(r.bot, r.flag("slow"));
        let (events, next) = r.bot.monitor.events_since(since);
        // The client's own process, for the web monitor (its CPU since the last poll).
        let process = crate::monitor::resources::this_process();
        ok(json!({ "snapshot": snapshot, "events": events, "next": next, "process": process }))
    }),
    Route::post("/update", update),
    Route::get("/debug/perf", |r| {
        ok(serde_json::to_value(r.bot.flash.perf().snapshot()).unwrap_or(Value::Null))
    }),
    Route::post("/script/load", |r| match r.query("path") {
        Some(path) => {
            load(r, &path, &[RunKind::Script]).map_or_else(|e| e, |()| ok(script_state(r.bot)))
        }
        None => error(Code::MissingParameter, "path is missing"),
    }),
    Route::post("/script/start", start_script),
    Route::both(
        "/script/options",
        |r| script_options(r.bot.scripts.loaded().as_deref(), r.bot.scripts.options()),
        set_script_options,
    ),
    Route::post("/script/stop", |r| {
        crate::script::stop(r.bot);
        crate::runs::stop_agents_extra(r.bot);
        ok(script_state(r.bot))
    }),
    Route::post("/stop", stop_runs),
    Route::post("/script/pause", |r| pause(r, true)),
    Route::post("/script/resume", |r| pause(r, false)),
    Route::get("/log", log),
    Route::both(
        "/game/options",
        |r| ok(serde_json::to_value(&*r.bot.opts()).unwrap_or(Value::Null)),
        |r| set_options(r.bot, r.body),
    ),
    Route::post("/login", |r| login(r, true)),
    Route::post("/relogin", |r| login(r, false)),
    Route::post("/logout", |r| match servers::logout(r.bot) {
        Ok(()) => ok(status(r.bot)),
        Err(e) => bot_error(e),
    }),
    Route::post("/map/join", |r| {
        if let Some(refused) = move_refusal("/map/join", |name| r.query(name)) {
            return refused;
        }
        let Some(map) = r.query("map") else {
            return error(Code::MissingParameter, "map is missing");
        };
        let cell = r.query("cell").unwrap_or_else(|| "Enter".into());
        let pad = r.query("pad").unwrap_or_else(|| "Spawn".into());
        in_game(r.bot, |bot| join_or_jump(bot, &map, &cell, &pad))
    }),
    Route::post("/player/goto", |r| {
        if let Some(refused) = move_refusal("/player/goto", |name| r.query(name)) {
            return refused;
        }
        let name = r.query("name").unwrap_or_default();
        let name = name.trim();
        in_game(r.bot, |bot| {
            if player::username(bot)?.trim().eq_ignore_ascii_case(name) {
                return Err(crate::error::BotError::InvalidArgument(
                    "that's you: goto another player".into(),
                ));
            }
            player::goto(bot, name)
        })
    }),
    Route::post("/map/jump", |r| {
        if let Some(refused) = move_refusal("/map/jump", |name| r.query(name)) {
            return refused;
        }
        let cell = r.query("cell").unwrap_or_default();
        let cell = cell.trim();
        let pad = r.query("pad").unwrap_or_else(|| {
            let enter = cell.eq_ignore_ascii_case("Enter");
            if enter { "Spawn" } else { "Left" }.into()
        });
        in_game(r.bot, |bot| map::jump(bot, cell, pad.trim(), true, false))
    }),
    Route::post("/player/rest", |r| {
        in_game(r.bot, |bot| player::rest(bot, false))
    }),
    Route::post("/map/house", |r| in_game(r.bot, join_house)),
    Route::post("/quest/register", |r| {
        let (id, reward) = match (r.number::<i64>("id"), r.number("reward")) {
            (Ok(Some(id)), Ok(reward)) => (id, reward.unwrap_or(-1)),
            (Ok(None), _) => return error(Code::MissingParameter, "id is missing"),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        if r.flag("known") {
            match player::logged_in(r.bot) {
                Ok(true) => {}
                Ok(false) => return error(Code::NotLoggedIn, "not logged in"),
                Err(e) => return bot_error(e),
            }
            match vault::known_quest(r.bot, id) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    let message = vault::no_such_quest(id).message.unwrap_or_default();
                    return error(Code::InvalidParameter, message);
                }
                Err(e) => return read::<()>(Err(e)),
            }
        }
        let register = || {
            r.bot.quests.register(r.bot, &[(id, reward)]);
            Ok::<(), ()>(())
        };
        let _ = if r.scope == Scope::Agent {
            r.bot
                .agent_workers
                .around(r.bot, "quests.register", register)
        } else {
            register()
        };
        ok(json!({ "registered": r.bot.quests.registered() }))
    }),
    Route::get("/gear", |r| match gear::refresh(r.bot) {
        Ok(Some(file)) => ok(serde_json::to_value(file).unwrap_or(Value::Null)),
        Ok(None) => error(Code::NotLoggedIn, "not logged in"),
        Err(e) => bot_error(e),
    }),
    Route::post("/equip", |r| {
        let Some(item) = r.query("item") else {
            return error(Code::MissingParameter, "item is missing");
        };
        changes_gear(r, |stop| {
            gear::equip(r.bot, &[gear::name_or_id(&item)], stop)
        })
    }),
    Route::post("/bank/load", |r| {
        changes_gear(r, |stop| {
            let (file, stopped) = gear::load_bank(r.bot, stop)?;
            Ok(json!({ "gear": file, "stoppedScript": stopped }))
        })
    }),
    Route::post("/inventory/to-bank", |r| move_item(r, MoveTo::Bank)),
    Route::post("/bank/to-inventory", |r| move_item(r, MoveTo::Bag)),
    Route::post("/bank/deposit-ac-misc", |r| {
        changes_gear(r, |stop| vault::deposit_ac_misc(r.bot, stop))
    }),
    Route::get("/loadouts", |r| read(vault::loadouts(r.bot))),
    Route::post("/loadout/equip", equip_loadout),
    Route::post("/loadout/save", |r| {
        let Some(name) = r.query("name") else {
            return error(Code::MissingParameter, "name is missing");
        };
        let to = |text: &str| match text {
            "account" => Some(loadouts::Source::Account),
            "army" => Some(loadouts::Source::Army),
            _ => None,
        };
        match r.choice("to", to) {
            Ok(to) => read(vault::save_loadout(
                r.bot,
                &name,
                to.unwrap_or(loadouts::Source::Account),
                r.flag("replace"),
            )),
            Err(e) => e,
        }
    }),
    Route::get("/drops", |r| read(vault::drops(r.bot))),
    Route::post("/drops/pickup", |r| {
        match (r.number::<i64>("id"), drop_ids(r)) {
            (Ok(Some(id)), Ok(None)) => read(vault::pickup(r.bot, id)),
            (Ok(None), Ok(Some(ids))) => read(vault::pickup_ids(r.bot, &ids)),
            (Ok(None), Ok(None)) => error(Code::MissingParameter, "id or ids is missing"),
            (Ok(Some(_)), Ok(Some(_))) => error(Code::InvalidParameter, "give id or ids, not both"),
            (Err(e), _) | (_, Err(e)) => e,
        }
    }),
    Route::post("/drops/pickup-all", |r| read(vault::pickup_all(r.bot))),
    Route::post("/drops/reject-all", |r| match drop_ids(r) {
        Ok(ids) => read(vault::reject_all(r.bot, ids.as_deref())),
        Err(e) => e,
    }),
    Route::post("/quests/accept", |r| {
        quest_act(r, |id| vault::accept_quest(r.bot, id))
    }),
    Route::post("/quests/complete", |r| {
        let reward = match r.number("reward") {
            Ok(reward) => reward,
            Err(e) => return e,
        };
        quest_act(r, |id| vault::complete_quest(r.bot, id, reward))
    }),
    Route::post("/quests/abandon", |r| {
        quest_act(r, |id| {
            let abandon = || vault::abandon_quest(r.bot, id);
            match r.scope {
                Scope::User => abandon(),
                // The agent's quests end once none is left registered.
                Scope::Agent => r.bot.agent_workers.around(r.bot, "quests.abandon", abandon),
            }
        })
    }),
    Route::post("/quest/unregister", |r| match r.number::<i64>("id") {
        Ok(Some(id)) => {
            r.bot.quests.unregister(&[id]);
            ok(json!({ "registered": r.bot.quests.registered() }))
        }
        Ok(None) => error(Code::MissingParameter, "id is missing"),
        Err(e) => e,
    }),
    Route::get("/character", |r| read(reads::character(r.bot))),
    Route::get("/inventory", |r| {
        let which = r.query("container").unwrap_or_default();
        let Some(which) = reads::Which::parse(&which) else {
            return error(
                Code::InvalidParameter,
                format!("container is inventory, temp, house, bank or all, not {which}"),
            );
        };
        read(reads::inventory(
            r.bot,
            &which,
            r.query("q").as_deref(),
            r.flag("full"),
        ))
    }),
    Route::get("/map", |r| {
        read(reads::map(
            r.bot,
            r.flag("players"),
            r.flag("items"),
            r.flag("shops"),
            r.flag("quests"),
        ))
    }),
    Route::get("/quests", |r| match ids(r) {
        Ok(ids) => read(reads::quests(r.bot, &ids)),
        Err(e) => e,
    }),
    Route::get("/quests/data", |r| match ids(r) {
        Ok(ids) => read(reads::quest_index(
            &r.bot.paths,
            &crate::quest_cache::HttpSource::from_env(),
            &ids,
            r.query("q").as_deref(),
        )),
        Err(e) => e,
    }),
    Route::get("/scripts/search", |r| {
        let limit = match r.number::<usize>("limit") {
            Ok(limit) => limit.unwrap_or(turu_api_types::ScriptSearch::DEFAULT_LIMIT),
            Err(e) => return e,
        };
        let offset = match r.number::<usize>("offset") {
            Ok(offset) => offset.unwrap_or(0),
            Err(e) => return e,
        };
        let status = match r.choice("status", reads::ScriptStatusFilter::parse) {
            Ok(status) => status,
            Err(e) => return e,
        };
        let sort = match r.choice("sort", reads::ScriptSort::parse) {
            Ok(sort) => sort.unwrap_or_default(),
            Err(e) => return e,
        };
        let filter = reads::ScriptFilter {
            q: r.query("q"),
            tag: r.query("tag"),
            map: r.query("map"),
            category: r.query("category"),
            status,
            sort,
            offset,
            limit,
            details: r.flag("details"),
            confined: r.scope == Scope::Agent || r.flag("confined"),
        };
        read(reads::script_search(r.bot, &filter))
    }),
    Route::post("/scripts/refresh", |r| read(reads::refresh_scripts(r.bot))),
    Route::get("/scripts/core-docs", |r| read(reads::core_docs(r.bot))),
    Route::get("/wiki/page", wiki_page),
    Route::get("/wiki/search", wiki_search),
    Route::get("/scripts/info", |r| match r.query("path") {
        Some(path) => {
            if r.scope == Scope::Agent {
                if let Some(refused) = preflight_agent_script(r.bot, &path) {
                    return refused;
                }
            } else if r.flag("confined")
                && let Some(refused) = preflight_confined_script(r.bot, &path, "the monitor")
            {
                return refused;
            }
            read(reads::script_info(r.bot, &path, r.flag("download")))
        }
        None => error(Code::MissingParameter, "path is missing"),
    }),
    Route::both(
        "/cbo",
        |r| read(reads::cbo(r.bot)),
        |r| read(reads::set_cbo(r.bot, r.body)),
    ),
    Route::post("/call", call),
    Route::get("/shop", |r| read(reads::shop(r.bot))),
    Route::get("/skills", |r| {
        ok(
            serde_json::to_value(reads::skills(r.bot, r.query("class").as_deref()))
                .unwrap_or(Value::Null),
        )
    }),
    Route::get("/skills/bar", |r| read(by_hand::skill_bar(r.bot))),
    Route::post("/skills/use", |r| match r.number::<i64>("index") {
        Ok(Some(slot)) if by_hand::SLOTS.contains(&slot) => read(by_hand::use_skill(r.bot, slot)),
        Ok(Some(slot)) => error(
            Code::InvalidParameter,
            format!("index is a skill slot, 1 to 5, not {slot}"),
        ),
        Ok(None) => error(Code::MissingParameter, "index is missing"),
        Err(e) => e,
    }),
    Route::post("/combat/attack", |r| {
        if let Some(maps) = r.query("maps") {
            let ids = auto::parse_map_ids(&maps);
            if ids.is_empty() {
                return error(Code::InvalidParameter, "maps is monster map IDs: 1,2");
            }
            return read(by_hand::attack(r.bot, Wanted::MapIds(&ids)));
        }
        let monster = r.query("monster").unwrap_or_else(|| "*".into());
        if let Some(refused) = short_text("monster", &monster) {
            return refused;
        }
        read(by_hand::attack(r.bot, Wanted::Monster(monster.trim())))
    }),
    Route::post("/combat/cancel-target", |r| {
        match by_hand::cancel_target(r.bot) {
            Ok(target) => ok(json!({ "target": target })),
            Err(e) => read::<()>(Err(e)),
        }
    }),
    Route::post("/combat/exit", |r| {
        let mut reply = in_game(r.bot, combat::exit);
        if reply.status == 200 {
            match player::in_combat(r.bot) {
                Ok(fighting) => reply.body["inCombat"] = json!(fighting),
                Err(e) => return bot_error(e),
            }
        }
        reply
    }),
    Route::post("/auto/attack", |r| start_auto(r, AutoMode::Attack)),
    Route::post("/auto/hunt", |r| start_auto(r, AutoMode::Hunt)),
    Route::post("/hunt", start_hunt),
    Route::post("/follow", start_follow),
    Route::get("/chat", chat),
    Route::post("/chat/send", say),
    Route::post("/packet/send", send_packet),
    Route::get("/guild", |r| {
        let roster = r.bot.guild.roster();
        ok(json!(roster.into_api(r.bot.flash.player_packets())))
    }),
    Route::post("/snippet", start_snippet),
    Route::post("/script/run-source", start_goal),
    Route::post("/inventory/discard", discard),
    Route::post("/enhance", start_enhance),
    Route::get("/runs/result", run_result),
    Route::post("/auto/stop", |r| {
        let stopping = r.bot.auto.mode().map(AutoMode::label);
        auto::stop(r.bot);
        ok(json!({ "auto": r.bot.auto.mode().map(AutoMode::label), "stopping": stopping }))
    }),
    Route::get("/scheduler", |r| ok(scheduler(r.bot))),
    Route::post("/scheduler/add", |r| {
        let Some(path) = r.query("path") else {
            return error(Code::MissingParameter, "path is missing");
        };
        if r.bot.scheduler.is_running() {
            return error(
                Code::SchedulerRefused,
                "Cannot add scripts while the playlist is running.",
            );
        }
        let found = match script_at(r, &path, r.flag("download")) {
            Ok(found) => found,
            Err(e) => return e,
        };
        edited(r.bot, r.bot.scheduler.add(&found))
    }),
    Route::post("/scheduler/remove", |r| match r.query("id") {
        Some(id) => edited(r.bot, r.bot.scheduler.remove(&id)),
        None => error(Code::MissingParameter, "id is missing"),
    }),
    Route::post("/scheduler/move", |r| {
        let (Some(id), Ok(Some(by))) = (r.query("id"), r.number::<isize>("by")) else {
            return error(
                Code::MissingParameter,
                "id or by is missing (by: -1 moves up, 1 down)",
            );
        };
        edited(r.bot, r.bot.scheduler.move_by(&id, by.signum()))
    }),
    Route::post("/scheduler/rename", |r| {
        let (Some(id), Some(name)) = (r.query("id"), r.query("name")) else {
            return error(Code::MissingParameter, "id or name is missing");
        };
        r.bot.scheduler.rename(&id, &name);
        ok(scheduler(r.bot))
    }),
    Route::post("/scheduler/clear", |r| {
        edited(r.bot, r.bot.scheduler.clear())
    }),
    Route::post("/scheduler/load", load_playlist),
    Route::post("/scheduler/save", |r| {
        let Some(path) = r.query("path") else {
            return error(Code::MissingParameter, "path is missing");
        };
        let confined = r.flag("confined");
        let file = match playlist_file(r.bot, &path, confined) {
            Ok(file) => file,
            Err(e) => return e,
        };
        if confined {
            if let Err(e) = std::fs::create_dir_all(r.bot.paths.playlists_dir()) {
                return error(
                    Code::Internal,
                    format!("couldn't make playlists folder: {e}"),
                );
            }
            if let Err(e) = confined_playlist(r.bot, &file) {
                return e;
            }
        } else if let Some(dir) = file.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            return error(
                Code::Internal,
                format!("couldn't make {}: {e}", dir.display()),
            );
        }
        match r.bot.scheduler.save(&file, &r.bot.paths.scripts_dir()) {
            Ok(()) => {
                let mut state = scheduler(r.bot);
                state["saved"] = json!(file);
                ok(state)
            }
            Err(e) => error(Code::SchedulerRefused, e),
        }
    }),
    Route::both("/scheduler/options", entry_options, entry_options),
    Route::post("/scheduler/start", |r| match r.bot.scheduler.start(r.bot) {
        Ok(()) => ok(scheduler(r.bot)),
        Err(e) => error(Code::SchedulerRefused, e),
    }),
    Route::post("/scheduler/stop", |r| {
        r.bot.scheduler.stop(r.bot);
        ok(scheduler(r.bot))
    }),
    Route::get("/butler", |r| ok(butler_state(r.bot))),
    Route::post("/butler/summon", |r| match r.query("user") {
        Some(user) => butler_reply(r.bot, butler::summon(r.bot, &user)),
        None => error(Code::MissingParameter, "user is missing"),
    }),
    Route::post("/butler/release", |r| match r.query("user") {
        Some(user) => butler_reply(r.bot, butler::release(r.bot, &user)),
        None => error(Code::MissingParameter, "user is missing"),
    }),
    Route::post("/butler/summon-all", |r| {
        butler_reply(r.bot, butler::summon_all(r.bot))
    }),
    Route::post("/butler/release-all", |r| {
        butler::release_all(r.bot);
        butler_reply(r.bot, Ok("Released all followers.".into()))
    }),
    Route::post("/butler/follow", |r| match r.query("master") {
        Some(master) => {
            let result =
                butler::start_follow(r.bot, &master).map(|()| format!("Following {master}."));
            butler_reply(r.bot, result)
        }
        None => error(Code::MissingParameter, "master is missing"),
    }),
    Route::post("/butler/unfollow", |r| {
        butler::stop_follow(r.bot);
        butler_reply(r.bot, Ok("Stopped following.".into()))
    }),
    Route::post("/manual/hold", |r| {
        if r.flag("stop")
            && let Err(e) = make_way(r.bot, &EVERY_RUN)
        {
            return e;
        }
        let run = r.bot.runs.of(RunKind::Manual).unwrap_or_else(|| {
            crate::runs::started(r.bot, RunKind::Manual, Some("manual"), holder_of(r.scope))
        });
        ok(json!({ "manualHold": true, "run": run }))
    }),
    Route::post("/manual/release", |r| {
        crate::runs::ended(r.bot, RunKind::Manual, &crate::journal::RunEnd::Finished);
        ok(json!({ "manualHold": false }))
    }),
];

/// A request for `scope`: the agent's go through [`agent_route`] first.
fn route_as(
    bot: &Arc<Bot>,
    scope: Scope,
    method: &str,
    path_and_query: &str,
    body: &[u8],
) -> Reply {
    match scope {
        Scope::User => route(bot, Scope::User, method, path_and_query, body),
        Scope::Agent => agent_route(bot, method, path_and_query, body),
    }
}

/// Why the agent may not open `/events` with `query`: the debug or packet log, the view models,
/// or the chat while `agent.json` doesn't allow it. `None` for the user, or when it may.
fn agent_events_refusal(bot: &Bot, scope: Scope, query: &str) -> Option<Reply> {
    if scope == Scope::User {
        return None;
    }
    let url = reqwest::Url::parse(&format!("http://turu/?{query}")).ok()?;
    for (name, value) in url.query_pairs() {
        if ((name == "chat" && matches!(&*value, "1" | "true")) || name == "since_chat")
            && let Some(why) = agent::gate_refusal(agent::Switch::Chat, &agent_config(bot))
        {
            return Some(error(Code::NotAllowed, format!("/events?chat=1: {why}")));
        }
        if name == "models" && !value.is_empty() {
            return Some(error(
                Code::NotAllowed,
                "the agent token can't follow the view models",
            ));
        }
        if name == "logs" {
            let wrong = value
                .split(',')
                .map(str::trim)
                .find(|k| !k.is_empty() && !agent::log_allowed(k));
            if let Some(kind) = wrong {
                return Some(error(
                    Code::NotAllowed,
                    format!("the agent token reads the script log only, not {kind}"),
                ));
            }
        }
    }
    None
}

/// The agent scope's rules (`crate::agent`), then the route as the user's.
fn agent_route(bot: &Arc<Bot>, method: &str, path_and_query: &str, body: &[u8]) -> Reply {
    let Ok(url) = reqwest::Url::parse(&format!("http://turu{path_and_query}")) else {
        return error(Code::InvalidParameter, "bad URL");
    };
    let path = url.path().to_owned();
    let Some(access) = agent::access(method, &path) else {
        return error(
            Code::NotAllowed,
            format!("the agent token can't use {method} {path}"),
        );
    };
    let given = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    // A read that downloads scripts into the scripts folder changes what runs next: under the
    // lease and the budget, as a change.
    let access =
        if path == "/scripts/info" && matches!(given("download").as_deref(), Some("1" | "true")) {
            Access::Act
        } else {
            access
        };
    // The gated tool's switch, if this is one (re-checked under the gate).
    let mut switch: Option<agent::Switch> = None;
    // `/call`'s access is its method's.
    let mut called = String::new();
    let access = if path == "/call" {
        let call = match call_body(body) {
            Ok(call) => call,
            Err(e) => return e,
        };
        let call_access = match (
            agent::call_access(&call.method),
            agent::gated_call(&call.method),
        ) {
            (Some(access), _) => access,
            (None, Some(gate)) => {
                if let Some(why) = agent::gate_refusal(gate, &agent_config(bot)) {
                    return error(Code::NotAllowed, format!("{}: {why}", call.method));
                }
                switch = Some(gate);
                CallAccess::Act
            }
            (None, None) => {
                return error(
                    Code::NotAllowed,
                    format!("/call doesn't run {}", call.method),
                );
            }
        };
        called = format!(" {}", call.method);
        match call_access {
            CallAccess::Read => Access::Read,
            CallAccess::Act => Access::Act,
        }
    } else {
        access
    };
    // Checked here, and again under the gate below with the agent.json read there.
    if switch.is_none() {
        switch = agent::gated_route(method, &path);
    }
    if let Some(switch) = switch
        && let Some(why) = agent::gate_refusal(switch, &agent_config(bot))
    {
        return error(Code::NotAllowed, format!("{method} {path}: {why}"));
    }
    if path == "/log"
        && let Some(kind) = given("type")
        && !agent::log_allowed(&kind)
    {
        return error(
            Code::NotAllowed,
            format!("the agent token reads the script log only, not {kind}"),
        );
    }
    // `/script/start`'s path in the query or in its JSON body (checked again after a download).
    let script_path = match path.as_str() {
        // `/scripts/info` runs a script's top level to read its options.
        "/script/load" | "/scripts/info" => given("path"),
        "/script/start" => match start_body(body) {
            Ok(Some(start)) => start
                .path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned),
            Ok(None) => given("path"),
            Err(e) => return e,
        },
        _ => None,
    };
    if let Some(script) = &script_path
        && let Some(refused) = agent_script_refusal(bot, Path::new(script))
    {
        return refused;
    }
    // `stop=1` stops the user's script first: never for the agent, whatever the route.
    if matches!(given("stop").as_deref(), Some("1" | "true")) {
        return error(
            Code::NotAllowed,
            "the agent token can't stop a script (stop=1)",
        );
    }
    // A move the route would refuse costs no join: refused here, before the budget, as the
    // route reads its query (`given` trims, the route doesn't).
    let raw = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    };
    if let Some(refused) = move_refusal(&path, raw) {
        return refused;
    }
    // Nor does a yes/no parameter that's neither, which the route refuses.
    if let Some(refused) = flag_refusal(&url) {
        return refused;
    }
    // Nor does going to or following yourself, which the route refuses.
    let to = match path.as_str() {
        "/player/goto" => raw("name"),
        "/follow" => raw("player"),
        _ => None,
    };
    if let Some(to) = to
        && let Ok(me) = player::username(bot)
        && !me.trim().is_empty()
        && me.trim().eq_ignore_ascii_case(to.trim())
    {
        return error(Code::InvalidParameter, "that's you: name another player");
    }
    // The agent's relogin goes to a server it names, else to the Relogin Server: never to "the
    // best one", which may be crowded. Checked below with the login's rules.
    let user = |forwarded: &str| route(bot, Scope::Agent, method, forwarded, body);
    match access {
        Access::Read => user(path_and_query),
        Access::Stop => {
            bot.log(format!("[agent] {method} {path}"));
            user(path_and_query)
        }
        Access::Act | Access::Start => {
            let _one_at_a_time = bot.runs.agent_gate();
            // The agent's relogin, read under the gate as the rules below read the options.
            let (forwarded, relogin_on) = if path == "/relogin" {
                let (query, server) = relogin_query(&url, &bot.opts().relogin_server);
                (format!("{path}?{query}"), Some(server))
            } else {
                (path_and_query.to_owned(), None)
            };
            if let Some(busy) = busy(bot) {
                return busy;
            }
            // Without a path, `/script/start` runs the loaded script: from the folder too, read
            // after the gate, as the start will read it.
            if path == "/script/start"
                && script_path.is_none()
                && let Some(loaded) = bot.scripts.loaded()
                && let Some(refused) = agent_script_refusal(bot, &loaded)
            {
                return refused;
            }
            let config = agent_config(bot);
            // agent.json may have changed while this waited for the gate.
            if let Some(switch) = switch
                && let Some(why) = agent::gate_refusal(switch, &config)
            {
                return error(Code::NotAllowed, format!("{method} {path}{called}: {why}"));
            }
            let now = bot.control.now();
            if access == Access::Start
                && let Some(left) = bot.runs.backoff_left(now)
            {
                return error_with(
                    Code::BackingOff,
                    "the agent's last run failed quickly: wait before starting another",
                    json!({ "retryAfter": retry_after(left) }),
                );
            }
            let logs_in = matches!(path.as_str(), "/login" | "/relogin");
            if (access == Access::Start || logs_in)
                && let Some(why) = agent::relogin_refusal(&bot.opts(), &config)
            {
                return error(Code::ReloginServer, why);
            }
            if logs_in
                && !config.allow_crowded_servers
                && let Some(server) = relogin_on.clone().or_else(|| given("server"))
                && (server.is_empty() || agent::is_crowded(&server))
            {
                return error(
                    Code::ReloginServer,
                    format!("the agent can't log in on {server}: pick a quiet server"),
                );
            }
            if path == "/game/options"
                && let Ok(Value::Object(values)) = serde_json::from_slice::<Value>(body)
                && let Some(why) = agent::options_refusal(&bot.opts(), &values, &config)
            {
                return error(Code::ReloginServer, why);
            }
            // Every move into another room is spaced as a join: a goto and a house join too, a
            // hunt that names a map, and a follow (it starts with a goto, as a rule).
            let joins = matches!(
                path.as_str(),
                "/map/join" | "/player/goto" | "/map/house" | "/follow"
            ) || (path == "/hunt" && given("map").is_some());
            if let Err(refused) = bot.agent_budget.take(&config, joins, now) {
                return error_with(
                    Code::RateLimited,
                    refused.message,
                    json!({ "retryAfter": retry_after(refused.retry_after) }),
                );
            }
            bot.log(format!("[agent] {method} {path}{called}"));
            user(&forwarded)
        }
    }
}

/// The agent's `/relogin` query: every `server` taken out, then exactly one put in: the first
/// named (trimmed) when it isn't blank, else the Relogin Server. Answers the query and that
/// server, so a blank or repeated `server` never reaches "the best one".
fn relogin_query(url: &reqwest::Url, relogin_server: &str) -> (String, String) {
    let named = url
        .query_pairs()
        .find(|(k, _)| k == "server")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let server = named.unwrap_or_else(|| relogin_server.trim().to_owned());
    let rest: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "server")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let mut url = url.clone();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(rest)
        .append_pair("server", &server);
    (url.query().unwrap_or_default().to_owned(), server)
}

/// `<data>/agent.json`, read now.
fn agent_config(bot: &Bot) -> agent::AgentConfig {
    agent::AgentConfig::load(&bot.paths.agent_config_file())
}

/// The agent runs scripts from the scripts folder only (the repository's and the ones Search
/// Scripts downloaded), not any file a path can reach: 403 for one outside it. Nor its own
/// scripts' folder (`scripts/.agent/`): those run only through the gated
/// `/script/run-source`, and a file left there (a crash) mustn't run around the gate.
fn agent_script_refusal(bot: &Bot, given: &Path) -> Option<Reply> {
    let found = crate::script::resolve(&bot.paths.scripts_dir(), given)?;
    place_refusal(bot, &found, "the agent token")
}

/// 403 when `found` isn't in the scripts folder once links are followed, or is one of the
/// agent's own scripts. `who` asks.
fn place_refusal(bot: &Bot, found: &Path, who: &str) -> Option<Reply> {
    let (inside, goals) = match (found.canonicalize(), bot.paths.scripts_dir().canonicalize()) {
        (Ok(found), Ok(scripts)) => (
            found.starts_with(&scripts),
            found.starts_with(scripts.join(crate::script::AGENT_GOALS)),
        ),
        _ => (false, false),
    };
    if goals {
        return Some(error(
            Code::NotAllowed,
            "the agent's own scripts run through /script/run-source only",
        ));
    }
    (!inside).then(|| {
        error(
            Code::NotAllowed,
            format!("{who} runs scripts from the scripts folder only"),
        )
    })
}

/// Whose run a request starts.
fn holder_of(scope: Scope) -> crate::runs::Holder {
    match scope {
        Scope::User => crate::runs::Holder::User,
        Scope::Agent => crate::runs::Holder::Agent,
    }
}

/// Whole seconds to wait, rounded up, so a retry after it isn't refused again.
fn retry_after(left: Duration) -> u64 {
    u64::try_from(left.as_millis().div_ceil(1000))
        .unwrap_or(u64::MAX)
        .max(1)
}

/// The agent's lease: 409 `busy` while anything runs, a playlist runs or an auto-relogin is
/// under way; `None` when the agent may act.
fn busy(bot: &Bot) -> Option<Reply> {
    crate::runs::heal(bot);
    if bot.servers.is_relogging() {
        return Some(error(Code::Busy, "an auto-relogin is under way"));
    }
    let runs = bot.runs.all();
    if let Some(run) = runs.first() {
        let whose = if run.holder == crate::runs::Holder::Agent {
            "the agent's"
        } else {
            "the user's"
        };
        let what = run.what.as_deref().unwrap_or("a Console snippet");
        return Some(error_with(
            Code::Busy,
            format!("{what} runs ({whose} {})", run.kind.name()),
            json!({ "runs": runs }),
        ));
    }
    if bot.scheduler.is_running() {
        return Some(error(Code::Busy, "the user's playlist runs"));
    }
    None
}

/// Asks each of `targets` to stop.
fn end_runs(bot: &Arc<Bot>, targets: &[crate::runs::Run]) {
    // A relogin stopping the script now: it would suspend it and start it again. Cancel it.
    let relogin_stopping = bot.servers.is_auto_relogging()
        || bot
            .servers
            .stopping_for_relogin
            .load(std::sync::atomic::Ordering::Acquire);
    if relogin_stopping && targets.iter().any(|r| r.kind == RunKind::Script) {
        servers::cancel_relogin(bot);
    }
    for run in targets {
        if bot.runs.suspended().is_some_and(|s| s.id == run.id) {
            // An auto-relogin holds it: cancel the relogin; its thread ends the run.
            servers::cancel_relogin(bot);
            crate::runs::stop_suspended(bot, run.id);
            continue;
        }
        match run.kind {
            RunKind::Script => crate::script::stop(bot),
            RunKind::Snippet => crate::script::stop_snippet(bot),
            RunKind::Auto => auto::stop(bot),
            RunKind::Manual => {
                crate::runs::ended(bot, RunKind::Manual, &crate::journal::RunEnd::Stopped);
            }
        }
    }
}

/// Waits up to `wait` until `targets` are gone from the runs and their runners idle (its flag
/// clears just after the run ends); whether they are.
fn ended_within(bot: &Bot, targets: &[crate::runs::Run], wait: Duration) -> bool {
    let still = || {
        bot.runs
            .all()
            .iter()
            .any(|r| targets.iter().any(|t| t.id == r.id))
            || targets.iter().any(|t| match t.kind {
                RunKind::Script => bot.scripts.is_running(),
                RunKind::Snippet => bot.scripts.is_snippet_running(),
                RunKind::Auto => bot.auto.is_running(),
                RunKind::Manual => bot.runs.of(RunKind::Manual).is_some(),
            })
    };
    let deadline = std::time::Instant::now() + wait;
    while still() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// `stop=1` on `/script/load` and `/script/start`: stops the runs of `kinds`, and a running
/// playlist, which would put its next script in the new one's place; waits until they ended.
fn make_way(bot: &Arc<Bot>, kinds: &[RunKind]) -> Result<(), Reply> {
    // A script the relogin holds is stopped with it. One under way for Auto or for nothing goes
    // on, and no script starts during it: nothing is stopped for a start that would be refused.
    if kinds == EVERY_RUN && bot.servers.is_relogging() && bot.runs.suspended().is_none() {
        return Err(error(
            Code::ScriptRefused,
            "an auto-relogin is under way: ask again once it's done",
        ));
    }
    if bot.scheduler.is_running() {
        bot.scheduler.stop(bot);
    }
    let targets: Vec<_> = bot
        .runs
        .all()
        .into_iter()
        .filter(|run| kinds.contains(&run.kind))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    end_runs(bot, &targets);
    crate::runs::stop_agents_extra(bot);
    if ended_within(bot, &targets, gear::STOP_TIMEOUT) {
        Ok(())
    } else {
        Err(error(
            Code::ScriptWontStop,
            format!(
                "what runs didn't stop within {} s",
                gear::STOP_TIMEOUT.as_secs()
            ),
        ))
    }
}

/// `POST /stop[?wait=<s>]`: stops what runs (for the agent, only its own runs) and, with `wait`
/// (at most 30 s), answers once they've ended and their runner is idle, past its stopping steps.
fn stop_runs(r: &Req) -> Reply {
    let bot = r.bot;
    let wait = match r.number::<u64>("wait") {
        Ok(wait) => Duration::from_secs(wait.unwrap_or(0).min(30)),
        Err(e) => return e,
    };
    if r.scope == Scope::User && bot.scheduler.is_running() {
        // First, so the playlist starts nothing after the runs are read.
        bot.scheduler.stop(bot);
    }
    let all = bot.runs.all();
    let (mine, users): (Vec<_>, Vec<_>) = all
        .iter()
        .cloned()
        .partition(|run| run.holder == crate::runs::Holder::Agent);
    let targets: Vec<_> = match r.scope {
        Scope::User => all,
        Scope::Agent => {
            // Stop is one flag for every runner on the bot: stopping the agent's run while the
            // user's runs (or the user's playlist is about to start one) would stop it too.
            if !users.is_empty() || bot.scheduler.is_running() {
                return error_with(
                    Code::NotYours,
                    "the user's run is going: the agent's /stop ends only its own runs, and \
                     stopping the agent's now would stop the user's too",
                    json!({ "runs": bot.runs.all() }),
                );
            }
            mine
        }
    };
    end_runs(bot, &targets);
    // The helpers the agent started aren't runs: they stop here (a run's own stop with it).
    let helpers = bot.agent_workers.stop(bot);
    ended_within(bot, &targets, wait);
    ok(json!({
        "stopping": targets,
        "running": bot.runs.all(),
        "helpers": helpers,
    }))
}

fn route(bot: &Arc<Bot>, scope: Scope, method: &str, path_and_query: &str, body: &[u8]) -> Reply {
    let Ok(url) = reqwest::Url::parse(&format!("http://turu{path_and_query}")) else {
        return error(Code::InvalidParameter, "bad URL");
    };
    if let Some(rest) = url.path().strip_prefix("/models/") {
        return model_route(bot, method, rest, body);
    }
    let Some(route) = ROUTES.iter().find(|r| r.path == url.path()) else {
        return error(Code::NoRoute, "no such route");
    };
    if let Some(refused) = flag_refusal(&url) {
        return refused;
    }
    let handler = match method {
        "GET" => route.get,
        "POST" => route.post,
        _ => None,
    };
    match handler {
        Some(handler) => handler(&Req {
            bot,
            scope,
            url,
            post: method == "POST",
            body,
        }),
        None => wrong_method(route.allow()),
    }
}

/// `POST /call`'s body.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CallBody {
    method: String,
    #[serde(default)]
    args: Vec<Value>,
}

fn call_body(body: &[u8]) -> Result<CallBody, Reply> {
    serde_json::from_slice(body).map_err(|e| {
        error(
            Code::InvalidBody,
            format!("the body is {{\"method\": \"module.method\", \"args\": [...]}}: {e}"),
        )
    })
}

/// `POST /call`: one method of `agent::CALLS`, for either token (the agent's rules were applied
/// in [`agent_route`]); for the agent, a shop item that costs AC is refused at the purchase.
fn call(r: &Req) -> Reply {
    let bot = r.bot;
    let CallBody { method, args } = match call_body(r.body) {
        Ok(call) => call,
        Err(e) => return e,
    };
    // A gated method runs as a change (for the agent, only once `agent_route` let it through).
    let Some(access) =
        agent::call_access(&method).or_else(|| agent::gated_call(&method).map(|_| CallAccess::Act))
    else {
        return error(Code::NotAllowed, format!("/call doesn't run {method}"));
    };
    match player::logged_in(bot) {
        Ok(true) => {}
        Ok(false) => return error(Code::NotLoggedIn, "not logged in"),
        Err(e) => return bot_error(e),
    }
    let value = match r.scope {
        Scope::User => crate::api::dispatch(bot, &method, &args).map_err(bot_error),
        Scope::Agent => bot
            .agent_workers
            .around(bot, &method, || agent_call(bot, &method, args)),
    };
    let value = match value {
        Ok(value) => value,
        Err(refused) => return refused,
    };
    let failed = access == CallAccess::Act && value == Value::Bool(false);
    ok(serde_json::to_value(turu_api_types::CallReply {
        method,
        value,
        failed,
    })
    .unwrap_or(Value::Null))
}

/// A `/call` for the agent: as the user's, but for the methods it holds to more.
fn agent_call(bot: &Arc<Bot>, method: &str, mut args: Vec<Value>) -> Result<Value, Reply> {
    match method {
        "shops.buyItem" => return agent_buy(bot, crate::api::Args(&args)),
        // A count the game would be sent as is: 1 or more, or -1 for all.
        "shops.sellItem" => {
            let quantity = crate::api::Args(&args).i64_or(1, 1);
            if quantity == 0 || quantity < -1 {
                return Err(error(
                    Code::InvalidParameter,
                    "shops.sellItem's quantity is 1 or more, or -1 for all",
                ));
            }
        }
        // A boost of the inventory, nothing else: `serverUseItem` uses any item it's given.
        "boosts.useBoost" => {
            let id = crate::api::Args(&args).i64(0).map_err(bot_error)?;
            let items =
                crate::api::inventory::items(bot, crate::api::inventory::Container::Inventory)
                    .map_err(bot_error)?;
            let boost = items.iter().find(|i| i.id == id).filter(|i| {
                crate::api::boosts::BoostType::ALL
                    .iter()
                    .any(|b| b.matches(&i.name))
            });
            if boost.is_none() {
                return Err(error(
                    Code::NotAllowed,
                    format!("item {id} isn't a boost in the inventory: the agent uses boosts only"),
                ));
            }
        }
        // The inventory only: the bank's would be moved with retries a Stop doesn't reach.
        "boosts.getBoostId" => {
            args.resize(2, Value::Null);
            args[1] = Value::Bool(false);
        }
        "bank.depositACMisc" => {
            let asked = crate::api::Args(&args).i64_or(0, 0);
            let limit = if asked <= 0 {
                agent::MAX_AC_MISC
            } else {
                asked.min(agent::MAX_AC_MISC)
            };
            args = vec![json!(limit)];
        }
        _ => {}
    }
    crate::api::dispatch(bot, method, &args).map_err(bot_error)
}

/// The agent's `shops.buyItem(item, quantity = -1, shopItemId = 0)`: the shop's entry is found
/// now, at the purchase, and refused when it costs AC (unless `agent.json` allows it); then that
/// entry, and no other, is bought by its IDs.
fn agent_buy(bot: &Arc<Bot>, args: crate::api::Args) -> Result<Value, Reply> {
    use crate::api::shops;
    let which = args.name_or_id(0).map_err(bot_error)?;
    let (quantity, shop_item_id) = (args.i64_or(1, -1), args.i64_or(2, 0));
    let Some(item) = shops::find_item(bot, which, shop_item_id).map_err(bot_error)? else {
        return Ok(Value::Bool(false));
    };
    let config = agent_config(bot);
    if shops::is_paid_ac(&item) && !config.allow_ac_buy {
        return Err(error(
            Code::NotAllowed,
            format!(
                "{} costs {} AC: the agent doesn't buy with Adventure Coins (agent.json: allowAcBuy)",
                item.item.name.trim(),
                item.cost
            ),
        ));
    }
    shops::buy_resolved(bot, &item, quantity)
        .map(Value::Bool)
        .map_err(bot_error)
}

/// A read's answer (`crate::reads`), or what went wrong.
fn read<T: serde::Serialize>(result: Result<T, reads::ReadError>) -> Reply {
    match result {
        Ok(reply) => match serde_json::to_value(reply) {
            Ok(body) => ok(body),
            Err(e) => error(Code::Internal, e.to_string()),
        },
        Err(reads::ReadError::NotLoggedIn) => error(Code::NotLoggedIn, "not logged in"),
        Err(reads::ReadError::Invalid(e)) => error(Code::InvalidParameter, e),
        Err(reads::ReadError::NoScript(e)) => error(Code::NoScript, e),
        Err(reads::ReadError::InvalidBody(e)) => error(Code::InvalidBody, e),
        Err(reads::ReadError::Failed(e)) => error(Code::FetchFailed, e),
        Err(reads::ReadError::Io(e)) => error(Code::Internal, e),
        Err(reads::ReadError::NotSupported(e)) => error(Code::NotSupported, e),
        Err(reads::ReadError::Game(e)) => bot_error(e),
    }
}

/// What changes what's worn or banked: refused while a script runs, or a playlist that's about to
/// start one, unless `stop=1`. That stops the playlist too: the script it ended stays stopped.
fn changes_gear<T: serde::Serialize>(
    r: &Req,
    change: impl FnOnce(bool) -> Result<T, gear::GearError>,
) -> Reply {
    let stop = r.flag("stop");
    let mut stopped = None;
    if r.bot.scheduler.is_running() {
        if stop {
            match player::logged_in(r.bot) {
                Ok(true) => {}
                Ok(false) => return gear_error(gear::GearError::NotLoggedIn),
                Err(e) => return bot_error(e),
            }
            stopped = Some(if r.bot.scripts.is_running() {
                gear::script_name(r.bot)
            } else {
                "The playlist".into()
            });
            r.bot.scheduler.stop(r.bot);
        } else if !r.bot.scripts.is_running() {
            return gear_error(gear::GearError::ScriptRunning("the playlist".into()));
        }
    }
    match change(stop) {
        Ok(report) => {
            let mut report = serde_json::to_value(report).unwrap_or(Value::Null);
            // The playlist's script may have ended before `change` looked for one.
            if let (Some(name), Some(report)) = (stopped, report.as_object_mut())
                && report.get("stoppedScript").is_none_or(Value::is_null)
            {
                report.insert("stoppedScript".into(), json!(name));
            }
            ok(report)
        }
        Err(e) => gear_error(e),
    }
}

/// `ids=1,2`: the drops' item IDs; `None` when missing.
fn drop_ids(r: &Req) -> Result<Option<Vec<i64>>, Reply> {
    let Some(text) = r.query("ids") else {
        return Ok(None);
    };
    text.split(',')
        .map(|id| id.trim().parse().ok())
        .collect::<Option<Vec<i64>>>()
        .map(Some)
        .ok_or_else(|| {
            error(
                Code::InvalidParameter,
                "ids is item IDs separated by commas",
            )
        })
}

fn move_item(r: &Req, to: MoveTo) -> Reply {
    let Some(item) = r.query("item") else {
        return error(Code::MissingParameter, "item is missing");
    };
    changes_gear(r, |stop| {
        vault::move_item(r.bot, gear::name_or_id(&item), to, stop)
    })
}

/// `POST /loadout/equip?name=`: the set is looked up before anything is stopped for it.
fn equip_loadout(r: &Req) -> Reply {
    let Some(name) = r.query("name") else {
        return error(Code::MissingParameter, "name is missing");
    };
    let username = match player::logged_in(r.bot) {
        Ok(true) => player::username(r.bot),
        Ok(false) => return error(Code::NotLoggedIn, "not logged in"),
        Err(e) => Err(e),
    };
    let set = match username {
        Ok(username) => loadouts::find(&r.bot.paths, &username, &name),
        Err(e) => return bot_error(e),
    };
    match set {
        Ok(Some(set)) => changes_gear(r, |stop| {
            let report = loadouts::equip_set(r.bot, &set, stop)?;
            let mut body = serde_json::to_value(report).unwrap_or(Value::Null);
            body["name"] = json!(set.name);
            body["source"] = json!(set.source.name());
            Ok(body)
        }),
        Ok(None) => error(Code::NoLoadout, format!("there's no loadout {name}")),
        Err(e) => error(Code::Internal, format!("couldn't read the loadouts: {e}")),
    }
}

fn quest_act(
    r: &Req,
    act: impl FnOnce(i64) -> Result<turu_api_types::QuestAct, reads::ReadError>,
) -> Reply {
    match r.number::<i64>("id") {
        Ok(Some(id)) => read(act(id)),
        Ok(None) => error(Code::MissingParameter, "id is missing"),
        Err(e) => e,
    }
}

/// `id=1,2,3`: the quest IDs asked for (at most [`reads::MAX_QUEST_IDS`]); none when missing.
fn ids(r: &Req) -> Result<Vec<i64>, Reply> {
    let Some(text) = r.query("id") else {
        return Ok(Vec::new());
    };
    let ids: Option<Vec<i64>> = text
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.parse().ok())
        .collect();
    match ids {
        Some(ids) if ids.len() <= reads::MAX_QUEST_IDS => Ok(ids),
        Some(_) => Err(error(
            Code::InvalidParameter,
            format!("at most {} quest IDs at once", reads::MAX_QUEST_IDS),
        )),
        None => Err(error(
            Code::InvalidParameter,
            format!("id is quest IDs separated by commas, not {text}"),
        )),
    }
}

fn update(r: &Req) -> Reply {
    if crate::updates::this_is_nightly() {
        return error(Code::NotSupported, crate::updates::NIGHTLY_NO_UPDATES);
    }
    if crate::updates::available().is_none() {
        return error(Code::NoUpdate, "no update available");
    }
    if r.bot.scripts.is_running() && !r.flag("stop") {
        return error(
            Code::ScriptRunning,
            "a script is running (stop=1 to update anyway)",
        );
    }
    match crate::updates::installer() {
        None => error(Code::NotSupported, "this client can't update itself"),
        Some(install) => match install() {
            Ok(message) => Reply {
                status: 202,
                ..ok(json!({ "updating": message }))
            },
            Err(e) => error(Code::UpdateFailed, e),
        },
    }
}

/// `POST /script/start`'s JSON form: everything checked before anything is loaded, saved or
/// started.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StartBody {
    /// The script to load and start; the loaded one when missing.
    path: Option<String>,
    /// Download `path` and what it imports from the repository first (as `/scripts/info`'s
    /// `download=1`).
    #[serde(default)]
    download: bool,
    /// Option values, as `POST /script/options`' body.
    options: Option<Value>,
    /// Put every option back to its default first (as `POST /script/options?reset=1`).
    #[serde(default)]
    reset_options: bool,
}

/// The JSON form of `/script/start`, when the body isn't empty.
fn start_body(body: &[u8]) -> Result<Option<StartBody>, Reply> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(body).map(Some).map_err(|e| {
        error(
            Code::InvalidBody,
            format!("the body isn't /script/start's JSON form ({{path, download, options, resetOptions}}): {e}"),
        )
    })
}

/// What a start needs out of its way.
const EVERY_RUN: [RunKind; 3] = [RunKind::Script, RunKind::Snippet, RunKind::Auto];

/// The path a `/script/start` body names, for the monitor's check of it: `Err` when the body
/// isn't what the route takes.
pub(crate) fn start_path(body: &[u8]) -> Result<Option<String>, ()> {
    start_body(body)
        .map(|start| start.and_then(|s| s.path))
        .map_err(drop)
}

fn start_script(r: &Req) -> Reply {
    let bot = r.bot;
    match start_body(r.body) {
        Err(e) => return e,
        Ok(Some(body)) => {
            if let Err(e) = prepare_start(r, body) {
                return e;
            }
        }
        Ok(None) => {
            let way = match r.query("path") {
                Some(path) => load(r, &path, &EVERY_RUN),
                None if r.flag("download") => {
                    Err(error(Code::MissingParameter, "download needs a path"))
                }
                None if r.flag("stop") && bot.scripts.loaded().is_some() => {
                    make_way(bot, &EVERY_RUN)
                }
                None => Ok(()),
            };
            if let Err(e) = way {
                return e;
            }
        }
    }
    let cursor = cursor(bot);
    // The agent's runs never open the Script Options window or message boxes on a desktop.
    let silent = r.scope == Scope::Agent || !r.flag("configure");
    match crate::script::start_as(bot, silent, holder_of(r.scope)) {
        Ok(run) => {
            let mut state = script_state(bot);
            state["options"] = json!(bot.scripts.options_source().label());
            state["optionsWindow"] =
                json!(bot.scripts.has_options() && bot.scripts.may_show_options());
            state["cursor"] = cursor;
            state["run"] = json!(run);
            ok(state)
        }
        Err(e) => error(Code::ScriptRefused, e),
    }
}

fn set_script_options(r: &Req) -> Reply {
    let bot = r.bot;
    let ScriptOptionsState::Loaded(options) = bot.scripts.options() else {
        return script_options(bot.scripts.loaded().as_deref(), bot.scripts.options());
    };
    let edited = match edit_options(options, r.flag("reset"), r.body) {
        Ok(edited) => edited,
        Err(e) => return error(Code::InvalidBody, e),
    };
    match bot.scripts.save_options(edited) {
        Ok(()) => script_options(bot.scripts.loaded().as_deref(), bot.scripts.options()),
        Err(e) => error(Code::OptionsRefused, e),
    }
}

fn pause(r: &Req, paused: bool) -> Reply {
    if !r.bot.scripts.is_running() {
        return error(Code::NoScriptRunning, "no script is running");
    }
    crate::script::set_paused(r.bot, paused);
    ok(script_state(r.bot))
}

fn log(r: &Req) -> Reply {
    let kind = match r.query("type") {
        None => LogKind::Script,
        Some(name) => match log_kind(&name) {
            Some(kind) => kind,
            None => return error(Code::InvalidParameter, format!("no log named {name}")),
        },
    };
    let since = match r.number("since") {
        Ok(since) => since.unwrap_or(0),
        Err(e) => return e,
    };
    let (lines, next) = r.bot.logs.get(kind).since(since);
    let lines = lines
        .iter()
        .map(|l| turu_api_types::LogLine {
            time: l.time.to_rfc3339(),
            text: l.text.clone(),
        })
        .collect();
    ok(json!(turu_api_types::LogPage { lines, next }))
}

/// `/login` (`fresh`) and `/relogin`; one login at a time, an auto-relogin's included.
fn login(r: &Req, fresh: bool) -> Reply {
    let bot = r.bot;
    // An auto-relogin waiting minutes before trying again (Retry Relogin) gives way.
    if bot.servers.is_waiting_to_retry() {
        servers::cancel_relogin(bot);
    }
    if bot.servers.is_relogging() {
        return error(Code::LoginUnderWay, "a login is under way");
    }
    let ctx = servers::Ctx::new(bot);
    let server = r.query("server");
    let result = if fresh {
        servers::ensure_relogin(&ctx, server.as_deref())
    } else {
        match server {
            Some(name) => servers::relogin_named(&ctx, &name),
            None => servers::relogin(&ctx, None),
        }
    };
    match result {
        Ok(playing) => {
            let mut state = status(bot);
            state["playing"] = json!(playing);
            ok(state)
        }
        Err(e) => bot_error(e),
    }
}

fn load_playlist(r: &Req) -> Reply {
    let bot = r.bot;
    let scripts = bot.paths.scripts_dir();
    let confined = r.flag("confined");
    let text = match r.query("path") {
        Some(path) => match playlist_file(bot, &path, confined) {
            Ok(file) => {
                if confined && let Err(e) = confined_playlist(bot, &file) {
                    return e;
                }
                match std::fs::read_to_string(&file) {
                    Ok(text) => text,
                    Err(e) => return error(Code::InvalidBody, e.to_string()),
                }
            }
            Err(e) => return e,
        },
        None => match std::str::from_utf8(r.body) {
            Ok(text) => text.to_owned(),
            Err(e) => return error(Code::InvalidBody, e.to_string()),
        },
    };
    if confined {
        #[derive(Default, serde::Deserialize)]
        #[serde(rename_all = "PascalCase", default)]
        struct Item {
            path: String,
            id: String,
        }
        let items: Vec<Item> = match serde_json::from_str(&text) {
            Ok(items) => items,
            Err(e) => return error(Code::InvalidBody, e.to_string()),
        };
        for item in &items {
            if !item.id.is_empty() && !crate::scheduler::is_safe_id(&item.id) {
                return error(
                    Code::InvalidBody,
                    "playlist entry id contains invalid characters",
                );
            }
            if item.path.is_empty() {
                continue;
            }
            if let Some(refused) = preflight_confined_script(bot, &item.path, "the monitor") {
                return refused;
            }
            if let Some(found) = crate::script::resolve(&scripts, Path::new(&item.path))
                && let Some(refused) = place_refusal(bot, &found, "the monitor")
            {
                return refused;
            }
        }
    }
    match bot.scheduler.load_json(&text, &scripts) {
        Ok(_) => ok(scheduler(bot)),
        Err(e) if bot.scheduler.is_running() => error(Code::SchedulerRefused, e),
        Err(e) => error(Code::InvalidBody, e),
    }
}

/// A playlist file the API may read or write: relative to the `playlists` folder, or (when not
/// confined to the monitor) absolute inside the data folder; no `..` or Windows prefixes. 403 otherwise.
fn playlist_file(bot: &Bot, path: &str, confined: bool) -> Result<PathBuf, Reply> {
    let raw = path;
    let path = Path::new(path);
    let outside = || {
        error(
            Code::PathOutsideData,
            "playlists are read and saved inside the data folder only",
        )
    };
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(outside());
    }
    if path.is_relative() {
        if raw.contains(':') {
            return Err(outside());
        }
        return Ok(bot.paths.playlists_dir().join(path));
    }
    if !confined && path.starts_with(&bot.paths.root) {
        Ok(path.to_owned())
    } else {
        Err(outside())
    }
}

/// Checks that a playlist path (and its parent folder) resolves inside `playlists/` without
/// escaping via symlinks (including dangling symlinks).
fn confined_playlist(bot: &Bot, file: &Path) -> Result<(), Reply> {
    let outside = || {
        error(
            Code::PathOutsideData,
            "playlists are read and saved inside the playlists folder only",
        )
    };
    let playlists = bot
        .paths
        .playlists_dir()
        .canonicalize()
        .map_err(|_| outside())?;
    let parent = file
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .ok_or_else(outside)?;
    if !parent.starts_with(&playlists) {
        return Err(outside());
    }
    // Check symlink_metadata (does not follow links) so dangling symlinks are rejected too.
    if let Ok(meta) = std::fs::symlink_metadata(file) {
        if meta.file_type().is_symlink() {
            return Err(outside());
        }
        let real = file.canonicalize().map_err(|_| outside())?;
        if !real.starts_with(&playlists) {
            return Err(outside());
        }
    }
    Ok(())
}

/// Pre-flight confinement check for the monitor (`confined=1`): requires a safe relative
/// `.ts`/`.js` script path under `scripts_dir` with no escaping or `.agent/` symlinks.
fn preflight_confined_script(bot: &Bot, path: &str, who: &str) -> Option<Reply> {
    if let Err(reason) = crate::monitor::hub::confined_script_path(&bot.paths.scripts_dir(), path) {
        return Some(error(
            Code::NotAllowed,
            format!("{who} runs scripts from the scripts folder only ({reason})"),
        ));
    }
    None
}

/// Pre-flight symlink/confinement check for `Scope::Agent`: allows extensionless relative paths
/// (e.g. `farm/GoldFarm`) and absolute paths inside `scripts_dir`, while rejecting traversal,
/// dangling/escaping symlinks, and `scripts/.agent/` before any top-level JS executes.
fn preflight_agent_script(bot: &Bot, path: &str) -> Option<Reply> {
    let scripts_dir = bot.paths.scripts_dir();
    let Ok(canonical_root) = scripts_dir.canonicalize() else {
        return None;
    };
    let agent_dir = canonical_root.join(crate::script::AGENT_GOALS);
    let candidate_base = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        scripts_dir.join(path)
    };
    let mut candidates = vec![candidate_base.clone()];
    let with_ts = candidate_base.with_extension("ts");
    if with_ts != candidate_base {
        candidates.push(with_ts);
    }
    for candidate in candidates {
        if let Some(existing) = candidate
            .ancestors()
            .find(|p| std::fs::symlink_metadata(p).is_ok())
        {
            let inside = existing.canonicalize().is_ok_and(|real| {
                real.starts_with(&canonical_root) && !real.starts_with(&agent_dir)
            });
            if !inside {
                return Some(error(
                    Code::NotAllowed,
                    "the agent token runs scripts from the scripts folder only",
                ));
            }
        }
    }
    None
}

/// `/scheduler/options`: a playlist entry's options, read (`GET`) or set (`POST`).
fn entry_options(r: &Req) -> Reply {
    let bot = r.bot;
    let Some(id) = r.query("id") else {
        return error(Code::MissingParameter, "id is missing");
    };
    let Some(entry) = bot.scheduler.entries().into_iter().find(|e| e.id == id) else {
        return error(Code::NoEntry, format!("no playlist entry {id}"));
    };
    let state = bot
        .scripts
        .read_options(&entry.path, Some(&entry.storage()));
    if !r.post {
        return script_options(Some(&entry.path), state);
    }
    let ScriptOptionsState::Loaded(options) = state else {
        return script_options(Some(&entry.path), state);
    };
    let edited = match edit_options(options, r.flag("reset"), r.body) {
        Ok(edited) => edited,
        Err(e) => return error(Code::InvalidBody, e),
    };
    match edited.save() {
        Ok(()) => script_options(Some(&entry.path), ScriptOptionsState::Loaded(edited)),
        Err(e) => error(Code::Internal, format!("couldn't save the options: {e}")),
    }
}

/// Moves once logged in (409 before), and answers where the player is now: `map`, `cell`, `pad`.
fn in_game(bot: &Arc<Bot>, action: impl FnOnce(&Bot) -> crate::BotResult<()>) -> Reply {
    match player::logged_in(bot) {
        Ok(true) => {}
        Ok(false) => return error(Code::NotLoggedIn, "not logged in"),
        Err(e) => return bot_error(e),
    }
    let place = action(bot).and_then(|()| {
        Ok(json!({
            "map": map::name(bot)?,
            "cell": player::cell(bot)?,
            "pad": player::pad(bot)?,
        }))
    });
    place.map_or_else(bot_error, ok)
}

/// `/auto/attack` (VibeSkua's "Start Auto-Attack for All", `WM_SKUA_AUTO_ATTACK`) and
/// `/auto/hunt`: what the client's Auto popup's buttons do, refused where they're greyed out.
fn start_auto(r: &Req, auto_mode: AutoMode) -> Reply {
    let bot = r.bot;
    let (class, mode) = (r.query("class"), r.query("mode"));
    let map_ids = r
        .query("maps")
        .map_or_else(Vec::new, |ids| auto::parse_map_ids(&ids));
    if let Some(why) = auto::blocked(bot) {
        return error(Code::AutoRefused, why);
    }
    if !player::logged_in(bot).unwrap_or(false) {
        return error(Code::NotLoggedIn, "not logged in");
    }
    let mode = mode.unwrap_or_else(|| "Base".into());
    let cursor = cursor(bot);
    let Some(run) = auto::start_as(bot, holder_of(r.scope), auto_mode, class, mode, map_ids) else {
        return error(
            Code::AutoRefused,
            auto::blocked(bot).unwrap_or_else(|| "couldn't start".into()),
        );
    };
    ok(json!({
        "auto": auto_mode.label(),
        "cursor": cursor,
        "run": run,
    }))
}

/// The most chat lines one `GET /chat` answers, and how many when `limit` isn't given.
const CHAT_LIMIT_MAX: usize = crate::chat::KEPT;
const CHAT_LIMIT: usize = 50;

/// `GET /chat`: the chat lines from `since` on.
fn chat(r: &Req) -> Reply {
    let (since, limit) = match (r.number::<u64>("since"), r.number::<usize>("limit")) {
        (Ok(since), Ok(limit)) => (since.unwrap_or(0), limit.unwrap_or(CHAT_LIMIT)),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    if !(1..=CHAT_LIMIT_MAX).contains(&limit) {
        return error(
            Code::InvalidParameter,
            format!("limit is from 1 to {CHAT_LIMIT_MAX}"),
        );
    }
    let reply = r.bot.chat.read(since, limit, r.bot.flash.player_packets());
    ok(serde_json::to_value(reply).unwrap_or(Value::Null))
}

/// `POST /chat/send`'s body: what to say, for [`crate::chat::saying`].
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SayBody {
    channel: Option<String>,
    to: Option<String>,
    text: String,
}

/// Whether `body` has the form `/chat/send` takes, for the monitor's check of it. What's in it is
/// the route's to judge: it says why a line can't be sent.
pub(crate) fn says_something(body: &[u8]) -> bool {
    serde_json::from_slice::<SayBody>(body).is_ok()
}

/// `POST /chat/send`: what a person says in the game's chat. Never the agent's: it has `/call`'s
/// `send.chat` under `allowSendChat`.
fn say(r: &Req) -> Reply {
    let body: SayBody = match serde_json::from_slice(r.body) {
        Ok(body) => body,
        Err(e) => {
            return error(
                Code::InvalidBody,
                format!("the body isn't {{channel, to, text}}: {e}"),
            );
        }
    };
    let saying = match crate::chat::saying(body.channel.as_deref(), body.to.as_deref(), &body.text)
    {
        Ok(saying) => saying,
        Err(why) => return error(Code::InvalidParameter, why),
    };
    match send::by_hand(r.bot, &saying) {
        Ok(()) => ok(json!({ "channel": saying.region.name(), "to": saying.to })),
        Err(send::Unsaid::NotLoggedIn) => error(Code::NotLoggedIn, "not logged in"),
        Err(send::Unsaid::Busy) => error_with(
            Code::RateLimited,
            "the last line is still being sent: try again in a moment",
            json!({ "retryAfter": retry_after(crate::chat_pace::GAP) }),
        ),
        Err(send::Unsaid::Failed(e)) => bot_error(e),
    }
}

/// Maximum byte length of a raw packet sent via `POST /packet/send`.
const MAX_RAW_PACKET_BYTES: usize = 16_384;

fn default_packet_target() -> String {
    "server".into()
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PacketSendBody {
    packet: String,
    #[serde(default = "default_packet_target")]
    target: String,
    kind: Option<String>,
}

/// Whether `body` has the JSON shape `/packet/send` takes, for the monitor's route allow-list.
pub(crate) fn valid_packet_send(body: &[u8]) -> bool {
    serde_json::from_slice::<PacketSendBody>(body).is_ok()
}

/// `POST /packet/send`: sends a raw server or client packet (`send.packet` / `send.clientPacket`).
/// Never available to the agent token; on the web monitor, gated behind `Allow Raw Packets`.
fn send_packet(r: &Req) -> Reply {
    let body: PacketSendBody = match serde_json::from_slice(r.body) {
        Ok(body) => body,
        Err(e) => {
            return error(
                Code::InvalidBody,
                format!("the body isn't {{packet, target?, kind?}}: {e}"),
            );
        }
    };
    if body.packet.trim().is_empty() {
        return error(Code::InvalidParameter, "packet is empty");
    }
    if body.packet.len() > MAX_RAW_PACKET_BYTES {
        return error(
            Code::InvalidParameter,
            format!("packet is longer than {MAX_RAW_PACKET_BYTES} bytes"),
        );
    }
    if body.packet.bytes().any(|b| matches!(b, 0 | b'\r' | b'\n')) {
        return error(
            Code::InvalidParameter,
            "packet may not contain NUL or newline characters",
        );
    }
    let target = body.target.trim().to_ascii_lowercase();
    let kind_lower = body.kind.as_deref().map(|s| s.trim().to_ascii_lowercase());
    let kind: &str = match target.as_str() {
        "server" => match kind_lower.as_deref() {
            None | Some("" | "string" | "str") => "String",
            Some("xt") => "Xt",
            Some(other) => {
                return error(
                    Code::InvalidParameter,
                    format!("server packet kind must be String or Xt, not {other:?}"),
                );
            }
        },
        "client" => match kind_lower.as_deref() {
            None | Some("" | "str" | "string") => "str",
            Some("json") => "json",
            Some("xml") => "xml",
            Some(other) => {
                return error(
                    Code::InvalidParameter,
                    format!("client packet kind must be str, json, or xml, not {other:?}"),
                );
            }
        },
        other => {
            return error(
                Code::InvalidParameter,
                format!("target must be server or client, not {other:?}"),
            );
        }
    };
    match player::logged_in(r.bot) {
        Ok(true) => {}
        Ok(false) => return error(Code::NotLoggedIn, "not logged in"),
        Err(e) => return bot_error(e),
    }
    let result = match target.as_str() {
        "server" => send::packet(r.bot, &body.packet, kind),
        "client" => send::client_packet(r.bot, &body.packet, kind),
        _ => unreachable!(),
    };
    match result {
        Ok(()) => ok(json!({ "sent": true, "target": target, "kind": kind })),
        Err(e) => bot_error(e),
    }
}

/// `POST /follow`.
fn start_follow(r: &Req) -> Reply {
    if let Some(refused) = move_refusal("/follow", |name| r.query(name)) {
        return refused;
    }
    let timeout = match r.number::<u64>("timeout") {
        Ok(timeout) => timeout,
        Err(e) => return e,
    };
    let follow = crate::routines::Follow {
        player: r.query("player").unwrap_or_default(),
        fight: r.flag("fight"),
        timeout: timeout.map(Duration::from_secs),
        goto_every_ms: 0,
    };
    let cursor = cursor_of(r.bot);
    run_started(
        crate::routines::follow(r.bot, &follow, holder_of(r.scope)),
        cursor,
    )
}

/// `POST /hunt`: the agent's (or anyone's) hunt as a snippet run, answered at once.
fn start_hunt(r: &Req) -> Reply {
    let Some(monster) = r.query("monster") else {
        return error(Code::MissingParameter, "monster is missing");
    };
    let (quantity, count, timeout) = match (
        r.number::<i64>("quantity"),
        r.number::<u64>("count"),
        r.number::<u64>("timeout"),
    ) {
        (Ok(q), Ok(c), Ok(t)) => (q, c, t),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return e,
    };
    let hunt = crate::routines::Hunt {
        monster,
        map: r.query("map"),
        cell: r.query("cell"),
        pad: r.query("pad"),
        item: r.query("item"),
        quantity,
        temp: r.flag("temp"),
        count,
        timeout: timeout.map(Duration::from_secs),
    };
    let cursor = cursor_of(r.bot);
    run_started(
        crate::routines::hunt(r.bot, &hunt, holder_of(r.scope)),
        cursor,
    )
}

/// `POST /snippet`'s and `POST /script/run-source`'s body.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceBody {
    #[serde(default)]
    name: Option<String>,
    source: String,
    #[serde(default)]
    timeout: Option<u64>,
}

fn source_body(body: &[u8], named: bool) -> Result<SourceBody, Reply> {
    let shape = if named {
        "{\"name\": \"...\", \"source\": \"...\"}"
    } else {
        "{\"source\": \"...\", \"timeout\": seconds}"
    };
    let parsed: SourceBody = serde_json::from_slice(body)
        .map_err(|e| error(Code::InvalidBody, format!("the body is {shape}: {e}")))?;
    if named != parsed.name.is_some() || (named && parsed.timeout.is_some()) {
        return Err(error(Code::InvalidBody, format!("the body is {shape}")));
    }
    Ok(parsed)
}

/// `POST /snippet`: a snippet as a run with a deadline, answered at once (gated for the agent).
fn start_snippet(r: &Req) -> Reply {
    let body = match source_body(r.body, false) {
        Ok(body) => body,
        Err(e) => return e,
    };
    let cursor = cursor_of(r.bot);
    run_started(
        crate::routines::snippet(
            r.bot,
            &crate::routines::Snippet {
                source: body.source,
                timeout: body.timeout.map(Duration::from_secs),
            },
            holder_of(r.scope),
        ),
        cursor,
    )
}

/// `POST /script/run-source`: a script written from the body, run once and deleted (gated for
/// the agent).
fn start_goal(r: &Req) -> Reply {
    let body = match source_body(r.body, true) {
        Ok(body) => body,
        Err(e) => return e,
    };
    let cursor = cursor_of(r.bot);
    run_started(
        crate::routines::run_goal(
            r.bot,
            &crate::routines::Goal {
                name: body.name.unwrap_or_default(),
                source: body.source,
            },
            holder_of(r.scope),
        ),
        cursor,
    )
}

/// `POST /inventory/discard?item=[&quantity=]`: throw an inventory item away (gated for the
/// agent).
fn discard(r: &Req) -> Reply {
    let Some(item) = r.query("item") else {
        return error(Code::MissingParameter, "item is missing");
    };
    let quantity = match r.number::<i64>("quantity") {
        Ok(quantity) => quantity,
        Err(e) => return e,
    };
    match player::logged_in(r.bot) {
        Ok(true) => {}
        Ok(false) => return error(Code::NotLoggedIn, "not logged in"),
        Err(e) => return bot_error(e),
    }
    let which = gear::name_or_id(&item);
    match crate::api::inventory::discard(r.bot, which, quantity) {
        Ok(report) => ok(json!(report)),
        Err(crate::api::inventory::DiscardRefused::Refused(why)) => {
            error(Code::InvalidParameter, why)
        }
        Err(crate::api::inventory::DiscardRefused::Game(e)) => bot_error(e),
    }
}

/// `POST /enhance`: one item enhanced by CoreAdvanced's enhancer as a script run.
fn start_enhance(r: &Req) -> Reply {
    let (Some(item), Some(kind)) = (r.query("item"), r.query("type")) else {
        return error(Code::MissingParameter, "item or type is missing");
    };
    let cursor = cursor_of(r.bot);
    run_started(
        crate::routines::enhance(
            r.bot,
            &crate::routines::Enhance { item, kind },
            holder_of(r.scope),
        ),
        cursor,
    )
}

fn run_started(
    started: Result<crate::routines::RunResultStart, crate::routines::Refused>,
    cursor: turu_api_types::Cursor,
) -> Reply {
    use crate::routines::Refused;
    match started {
        Ok(started) => {
            let run = serde_json::to_value(&started.run)
                .and_then(serde_json::from_value)
                .unwrap_or_default();
            ok(json!(turu_api_types::RunStarted {
                run,
                cursor,
                deadline: started.deadline,
            }))
        }
        Err(Refused::Invalid(why)) => error(Code::InvalidParameter, why),
        Err(Refused::Busy(why)) => error(Code::ScriptRefused, why),
        Err(Refused::NotLoggedIn) => error(Code::NotLoggedIn, "not logged in"),
        Err(Refused::NoScripts(why)) => error(Code::NoScript, why),
        Err(Refused::Failed(why)) => error(Code::GameError, why),
    }
}

/// `GET /runs/result?id=[&wait=]`.
fn run_result(r: &Req) -> Reply {
    let (id, wait) = match (r.number::<u64>("id"), r.number::<u64>("wait")) {
        (Ok(Some(id)), Ok(wait)) => (id, Duration::from_secs(wait.unwrap_or(0).min(30))),
        (Ok(None), _) => return error(Code::MissingParameter, "id is missing"),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    let only = (r.scope == Scope::Agent).then_some(crate::runs::Holder::Agent);
    match r.bot.runs.result(id, wait, only) {
        Some(result) => ok(json!(result)),
        None => error(
            Code::NoResult,
            format!(
                "no result is kept for run {id}: it hasn't ended (a script; a relogin's \
                 suspension isn't an end), it's old, or (for the agent token) it isn't one of the \
                 agent's runs"
            ),
        ),
    }
}

/// A wiki reader's refusal as an answer.
fn wiki_error(e: crate::wiki::WikiError) -> Reply {
    use crate::wiki::WikiError;
    match &e {
        WikiError::BadName(_) => error(Code::InvalidParameter, e.to_string()),
        WikiError::NoPage(_) => error(Code::NoPage, e.to_string()),
        WikiError::BackingOff(left) => error_with(
            Code::RateLimited,
            e.to_string(),
            json!({ "retryAfter": retry_after(*left) }),
        ),
        WikiError::Failed(_) => error(Code::FetchFailed, e.to_string()),
    }
}

/// `GET /wiki/page?name=[&kind=]`.
fn wiki_page(r: &Req) -> Reply {
    let Some(name) = r.query("name") else {
        return error(Code::MissingParameter, "name is missing");
    };
    let kind = r.query("kind");
    match r.bot.wiki.lookup(&r.bot.paths.root, &name, kind.as_deref()) {
        Ok(page) => ok(json!(page)),
        Err(e) => wiki_error(e),
    }
}

/// `GET /wiki/search?q=`.
fn wiki_search(r: &Req) -> Reply {
    let Some(query) = r.query("q") else {
        return error(Code::MissingParameter, "q is missing");
    };
    match r.bot.wiki.search(&r.bot.paths.root, &query) {
        Ok(hits) => ok(json!(turu_api_types::WikiSearch {
            source: "wiki".into(),
            query: query.trim().to_owned(),
            hits,
            indexed: false,
        })),
        Err(e) => wiki_error(e),
    }
}

/// Why `text` (the parameter `what`) can't be the name of a cell, a pad or a monster.
fn short_text(what: &str, text: &str) -> Option<Reply> {
    (!crate::api::is_packet_safe(text)
        || text.trim().is_empty()
        || text.trim().chars().count() > 64)
        .then(|| {
            error(
                Code::InvalidParameter,
                format!(
                    "{what} can't hold % or a control character, or be blank or over 64 characters"
                ),
            )
        })
}

/// How `/player/goto`, `/map/join`, `/map/jump` and `/hunt` refuse their query before anything is
/// sent (`query` as [`Req::query`] reads it: an empty value is missing); `None` for any other
/// route, or a query they take. Their text goes into the game's packets, where `%` separates fields and a null byte
/// ends the packet (`api::is_packet_safe`). The agent's requests are checked with it before the
/// budget, so a refused move costs no join.
fn move_refusal(path: &str, query: impl Fn(&str) -> Option<String>) -> Option<Reply> {
    match path {
        "/player/goto" => match query("name") {
            None => Some(error(Code::MissingParameter, "name is missing")),
            Some(name)
                if !crate::api::is_packet_safe(&name)
                    || name.trim().is_empty()
                    || name.trim().chars().count() > 64 =>
            {
                Some(error(
                    Code::InvalidParameter,
                    "name can't hold % or a control character, or be blank or over 64 characters",
                ))
            }
            Some(_) => None,
        },
        "/follow" => match query("player") {
            None => Some(error(Code::MissingParameter, "player is missing")),
            Some(player) => crate::routines::player_refusal(&player)
                .or_else(|| {
                    query("timeout").and_then(|t| crate::routines::follow_timeout_refusal(&t))
                })
                .map(|why| error(Code::InvalidParameter, why)),
        },
        "/map/jump" => {
            let Some(cell) = query("cell") else {
                return Some(error(Code::MissingParameter, "cell is missing"));
            };
            short_text("cell", &cell)
                .or_else(|| query("pad").and_then(|pad| short_text("pad", &pad)))
        }
        "/map/join" | "/hunt" => {
            if path == "/map/join" && query("map").is_none() {
                return Some(error(Code::MissingParameter, "map is missing"));
            }
            ["map", "cell", "pad"]
                .into_iter()
                .find(|key| query(key).is_some_and(|v| !crate::api::is_packet_safe(&v)))
                .map(|key| {
                    error(
                        Code::InvalidParameter,
                        format!("{key} can't hold % or a control character"),
                    )
                })
        }
        _ => None,
    }
}

/// VibeSkua's "Jump All to Map": a jump when you're in that map already, else a join.
fn join_or_jump(bot: &Bot, map: &str, cell: &str, pad: &str) -> crate::BotResult<()> {
    let here = map::name(bot)?;
    if here.eq_ignore_ascii_case(map.split('-').next().unwrap_or_default()) {
        map::jump(bot, cell, pad, false, false)
    } else {
        map::join(bot, map, cell, pad, true, false)
    }
}

/// The packet CoreBots joins your own house with.
fn join_house(bot: &Bot) -> crate::BotResult<()> {
    let name = player::username(bot)?;
    send::packet(bot, &format!("%xt%zm%house%1%{name}%"), "String")
}

/// Where `/events` should start to miss nothing from now on: `since_log` (the script log) and
/// `since_news` (the journal). Run starts answer it, read before the run starts.
fn cursor_of(bot: &Bot) -> turu_api_types::Cursor {
    turu_api_types::Cursor {
        log: bot.logs.get(LogKind::Script).since(u64::MAX).1,
        news: bot.journal.next(),
    }
}

fn cursor(bot: &Bot) -> Value {
    json!(cursor_of(bot))
}

/// The script: what `/status` has as `script`, `/events` sends as `script`, and the `/script/*`
/// commands answer. No game call.
fn script_state_of(bot: &Bot) -> turu_api_types::ScriptState {
    turu_api_types::ScriptState {
        path: bot
            .scripts
            .loaded()
            .map(|p| p.to_string_lossy().into_owned()),
        status: bot.scripts.status().label().to_owned(),
        running: bot.scripts.is_running(),
        // Scripts > Scheduler: a stop here moves its playlist on to the next script.
        scheduler: turu_api_types::SchedulerState {
            running: bot.scheduler.is_running(),
            summary: bot.scheduler.summary(),
        },
    }
}

fn script_state(bot: &Bot) -> Value {
    json!(script_state_of(bot))
}

fn status(bot: &Bot) -> Value {
    json!(status_of(bot))
}

fn status_of(bot: &Bot) -> turu_api_types::Status {
    crate::runs::heal(bot);
    // First: news after it can only be newer than what the rest reads, so a watcher resuming
    // from it may see something twice but never misses it.
    let cursor = cursor_of(bot);
    let script = script_state_of(bot);
    let (stats, loaded, connected) = {
        let state = bot.state.lock();
        let s = &state.stats;
        let stats = turu_api_types::Stats {
            kills: s.kills,
            deaths: s.deaths,
            drops: s.drops,
            quests_accepted: s.quests_accepted,
            quests_completed: s.quests_completed,
            relogins: s.relogins,
            run_seconds: s.started.map(|t| t.elapsed().as_secs()),
        };
        (stats, state.game_loaded, bot.flash.has_host())
    };
    let mut status = turu_api_types::Status {
        connected,
        game_loaded: loaded,
        relogging: bot.servers.is_relogging(),
        script,
        auto: bot.auto.mode().map(|m| m.label().to_owned()),
        butler_following: bot.butler.following().is_some(),
        stats,
        cursor,
        // What runs and whose (`crate::runs`), a script an auto-relogin holds included.
        runs: reads::run_infos(bot),
        // A newer Turu (`crate::updates`), or null.
        update: crate::updates::status_json(),
        logged_in: None,
        place: None,
    };
    if !(connected && loaded) {
        return status;
    }
    let logged_in = player::logged_in(bot).unwrap_or(false);
    status.logged_in = Some(logged_in);
    if logged_in && player::world_loaded(bot).unwrap_or(false) {
        status.place = Some(turu_api_types::Place {
            playing: player::playing(bot).unwrap_or(false),
            username: player::username(bot).unwrap_or_default(),
            server: bot.servers.last_name(),
            map: map::name(bot).unwrap_or_default(),
            cell: player::cell(bot).unwrap_or_default(),
            pad: player::pad(bot).unwrap_or_default(),
            health: player::health(bot).unwrap_or_default(),
            max_health: player::max_health(bot).unwrap_or_default(),
            level: bot
                .flash
                .get_or::<i64>("world.myAvatar.dataLeaf.intLevel", 0)
                .unwrap_or_default(),
        });
    }
    status
}

/// `GET /scheduler`: the playlist.
fn scheduler(bot: &Bot) -> Value {
    let scheduler = &bot.scheduler;
    let entries: Vec<Value> = scheduler
        .entries()
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "name": e.name,
                "path": e.path,
                "status": e.status.label(),
                "seconds": e.duration.map(|d| d.as_secs()),
            })
        })
        .collect();
    json!({
        "running": scheduler.is_running(),
        "summary": scheduler.summary(),
        "current": scheduler.current(),
        "entries": entries,
    })
}

/// `GET /butler`: this account's Butler and the other online accounts. Reads files and state
/// only, no game call.
fn butler_state(bot: &Bot) -> Value {
    let b = &bot.butler;
    let following = b.following().map(|(master, source)| {
        json!({
            "master": master,
            "summoned": source == butler::FollowSource::Ordered,
            "parked": b.is_parked(),
        })
    });
    let accounts: Vec<Value> = b
        .roster()
        .iter()
        .map(|d| {
            json!({
                "username": d.username,
                "server": d.server,
                "map": d.map_with_room(),
                "cell": d.cell,
                "class": d.class_name,
                "attacking": d.attacking,
                "following": d.following,
                "followers": d.followers,
                "script": d.script_on.then_some(&d.script_name),
                "parking": d.parking,
                "summoned": b.followers().iter().any(|f| f.eq_ignore_ascii_case(&d.username)),
                "unavailable": butler::unavailable(bot, d),
            })
        })
        .collect();
    json!({
        "enabled": b.enabled(),
        "username": b.username(),
        "server": b.server(),
        "following": following,
        "followers": b.followers(),
        "suspended": b.suspend_notice().map(|n| n.master),
        "accounts": accounts,
    })
}

/// Butler's message and state after a command, or 409 with its refusal.
fn butler_reply(bot: &Bot, result: Result<String, String>) -> Reply {
    match result {
        Ok(message) => {
            let mut state = butler_state(bot);
            state["message"] = json!(message);
            ok(state)
        }
        Err(e) => error(Code::ButlerRefused, e),
    }
}

/// The playlist after an edit, or 409 (it runs).
/// `/script/options`' answer: the script, where its values come from (`options`: `none`,
/// `saved`, `defaults`) and, when it declares options, `ScriptOptions::to_json`'s fields.
/// 409 when they couldn't be read.
fn script_options(script: Option<&Path>, state: ScriptOptionsState) -> Reply {
    let script = script.map(|p| p.to_string_lossy().into_owned());
    match state {
        ScriptOptionsState::NoOptions => ok(json!({
            "script": script,
            "options": OptionsSource::None.label(),
            "categories": [],
        })),
        ScriptOptionsState::Failed(e) => error(
            Code::OptionsUnreadable,
            format!("the script's options couldn't be read: {e}"),
        ),
        ScriptOptionsState::Loaded(options) => {
            let source = if options.saved() {
                OptionsSource::Saved
            } else {
                OptionsSource::Defaults
            };
            let mut body = options.to_json();
            body["script"] = json!(script);
            body["options"] = json!(source.label());
            ok(body)
        }
    }
}

/// The options with `body`'s values (`ScriptOptions::apply_json`), after the defaults with
/// `reset`. An empty body sets nothing.
fn edit_options(
    mut options: ScriptOptions,
    reset: bool,
    body: &[u8],
) -> Result<ScriptOptions, String> {
    if reset {
        options.reset();
    }
    if body.iter().any(|b| !b.is_ascii_whitespace()) {
        let values: Value =
            serde_json::from_slice(body).map_err(|e| format!("the body isn't JSON: {e}"))?;
        options.apply_json(&values)?;
    }
    Ok(options)
}

fn edited(bot: &Bot, result: Result<(), String>) -> Reply {
    match result {
        Ok(()) => ok(scheduler(bot)),
        Err(e) => error(Code::SchedulerRefused, e),
    }
}

/// The JSON form's steps before the start: download, check the options against the script's
/// declaration, then save them and load the script. Nothing is saved or loaded unless every check
/// passed; only the start itself can still be refused after (the user started something in
/// between), leaving the script loaded with its options saved.
fn prepare_start(r: &Req, body: StartBody) -> Result<(), Reply> {
    let bot = r.bot;
    if r.query("path").is_some() {
        return Err(error(
            Code::InvalidBody,
            "give the path in the query or in the body, not both",
        ));
    }
    let stop = r.flag("stop");
    if !stop
        && (bot.scripts.is_running() || bot.scripts.is_snippet_running() || bot.auto.is_running())
    {
        return Err(error(
            Code::ScriptRunning,
            "a script, a snippet or Auto is running; stop it first",
        ));
    }
    let path = match body
        .path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(path) => Some(script_at(r, path, body.download)?),
        None if body.download => {
            return Err(error(Code::InvalidBody, "download needs a path"));
        }
        None if bot.scripts.loaded().is_none() => {
            return Err(error(Code::NoScript, "no script is loaded"));
        }
        None => None,
    };
    let edited = if body.options.is_some() || body.reset_options {
        let state = match &path {
            Some(path) => bot.scripts.read_options(path, None),
            None => bot.scripts.options(),
        };
        let options = match state {
            ScriptOptionsState::Loaded(options) => options,
            ScriptOptionsState::NoOptions => {
                return Err(error(Code::InvalidBody, "the script declares no options"));
            }
            ScriptOptionsState::Failed(e) => {
                return Err(error(
                    Code::InvalidBody,
                    format!("the script's options couldn't be read: {e}"),
                ));
            }
        };
        let values = body.options.map(|v| v.to_string()).unwrap_or_default();
        match edit_options(options, body.reset_options, values.as_bytes()) {
            Ok(edited) => Some(edited),
            Err(e) => return Err(error(Code::InvalidBody, e)),
        }
    } else {
        None
    };
    if stop {
        make_way(bot, &EVERY_RUN)?;
    }
    match (path, edited) {
        (Some(path), edited) => {
            if let Some(edited) = edited {
                edited.save().map_err(|e| {
                    error(
                        Code::OptionsRefused,
                        format!("couldn't save {}: {e}", edited.path().display()),
                    )
                })?;
            }
            if bot.scripts.is_running() {
                return Err(error(
                    Code::ScriptRunning,
                    "a script is running; stop it first",
                ));
            }
            // Reads the options just saved.
            bot.scripts.load(&path);
            Ok(())
        }
        (None, Some(edited)) => bot
            .scripts
            .save_options(edited)
            .map_err(|e| error(Code::OptionsRefused, e)),
        (None, None) => Ok(()),
    }
}

/// The script at `path`: absolute, or relative to the scripts folder (else to the working
/// folder), `.ts` optional. With `download` it and what it imports are downloaded first. With
/// `confined=1` (the web monitor's) and for the agent, only one in the scripts folder.
fn script_at(r: &Req, path: &str, download: bool) -> Result<PathBuf, Reply> {
    let bot = r.bot;
    let confined_who = if r.scope == Scope::Agent {
        if let Some(refused) = preflight_agent_script(bot, path) {
            return Err(refused);
        }
        Some("the agent token")
    } else if r.flag("confined") {
        if let Some(refused) = preflight_confined_script(bot, path, "the monitor") {
            return Err(refused);
        }
        Some("the monitor")
    } else {
        None
    };
    if download && let Err(e) = reads::script_info(bot, path, true) {
        return Err(read::<()>(Err(e)));
    }
    let Some(found) = crate::script::resolve(&bot.paths.scripts_dir(), Path::new(path)) else {
        return Err(error(Code::NoScript, format!("no script at {path}")));
    };
    let refused = confined_who.and_then(|who| place_refusal(bot, &found, who));
    refused.map_or(Ok(found), Err)
}

/// Loads the script at `path` ([`script_at`]), downloaded first with `download=1`. With `stop=1`
/// the runs of `kinds` are stopped once it's known to be there.
fn load(r: &Req, path: &str, kinds: &[RunKind]) -> Result<(), Reply> {
    let bot = r.bot;
    let (download, stop) = (r.flag("download"), r.flag("stop"));
    // Nothing is downloaded for a load that would be refused.
    if download && !stop && bot.runs.all().iter().any(|run| kinds.contains(&run.kind)) {
        return Err(error(
            Code::ScriptRunning,
            if kinds == EVERY_RUN {
                "a script, a snippet or Auto is running; stop it first"
            } else {
                "a script is running; stop it first"
            },
        ));
    }
    let path = script_at(r, path, download)?;
    if stop {
        make_way(bot, kinds)?;
    }
    if bot.scripts.is_running() {
        return Err(error(
            Code::ScriptRunning,
            "a script is running; stop it first",
        ));
    }
    bot.scripts.load(&path);
    Ok(())
}

fn set_options(bot: &Bot, body: &[u8]) -> Reply {
    let Ok(Value::Object(values)) = serde_json::from_slice::<Value>(body) else {
        return error(
            Code::InvalidBody,
            "the body must be a JSON object of option names and values",
        );
    };
    // Held from the read to the write: another change made meanwhile isn't lost.
    let mut current = bot.options.write();
    let mut options = current.clone();
    for (name, value) in values {
        if let Err(e) = options.set(&name, value) {
            return error(Code::InvalidBody, e);
        }
    }
    *current = options;
    ok(serde_json::to_value(&*current).unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agents_relogin_names_one_server() {
        let query = |q: &str| {
            relogin_query(
                &reqwest::Url::parse(&format!("http://turu/relogin{q}")).unwrap(),
                " Yorumi ",
            )
        };
        assert_eq!(query(""), ("server=Yorumi".into(), "Yorumi".into()));
        assert_eq!(query("?server="), ("server=Yorumi".into(), "Yorumi".into()));
        assert_eq!(
            query("?server=%20%20"),
            ("server=Yorumi".into(), "Yorumi".into())
        );
        // The first named one, and only it: a later one can't slip past the check.
        assert_eq!(
            query("?server=Gravelyn&server=Twilly"),
            ("server=Gravelyn".into(), "Gravelyn".into())
        );
        assert_eq!(
            query("?server=&server=Twilly"),
            ("server=Yorumi".into(), "Yorumi".into())
        );
        assert_eq!(
            query("?x=1&server=%20Gravelyn%20"),
            ("x=1&server=Gravelyn".into(), "Gravelyn".into())
        );
    }

    /// Every route the agent scope doesn't list answers 403 for the agent, whatever its method.
    #[test]
    fn the_agent_is_refused_every_route_off_its_list() {
        let root = std::env::temp_dir().join(format!("turu-unit-agent-{}", std::process::id()));
        let bot = Bot::with_paths(crate::paths::Paths { root });
        for route in ROUTES {
            for method in ["GET", "POST"] {
                if agent::access(method, route.path).is_some() {
                    continue;
                }
                let reply = route_as(&bot, Scope::Agent, method, route.path, b"");
                assert_eq!(
                    (reply.status, reply.body["code"].as_str()),
                    (403, Some("not_allowed")),
                    "{method} {}",
                    route.path
                );
            }
        }
        let reply = route_as(&bot, Scope::Agent, "GET", "/models/scripts", b"");
        assert_eq!(reply.status, 403);
    }

    /// The module's table lists every code with its status, and nothing else.
    #[test]
    fn documents_every_error_code() {
        let source = include_str!("control_api.rs");
        let rows: Vec<&str> = source
            .lines()
            // `//! | `code` | status | when |`
            .filter(|l| l.starts_with("//! | `") && l.matches(" | ").count() == 3)
            .filter(|l| {
                l.split(" | ")
                    .nth(2)
                    .is_some_and(|s| s.parse::<u16>().is_ok())
            })
            .collect();
        assert_eq!(rows.len(), Code::ALL.len(), "{rows:#?}");
        for code in Code::ALL {
            let row = format!("//! | `{}` | {} |", code.name(), code.status());
            assert!(rows.iter().any(|r| r.starts_with(&row)), "{row}");
        }
    }

    #[test]
    fn compares_tokens() {
        assert!(same(b"abcdef", b"abcdef"));
        assert!(!same(b"abcdef", b"abcdeg"));
        assert!(!same(b"abc", b"abcdef"));
        assert_eq!(new_token().unwrap().len(), 64);
    }

    #[test]
    fn manual_hold_and_release_track_run_and_snapshot() {
        let bot = Bot::new();
        assert!(!crate::monitor::Snapshot::read(&bot).manual_hold);
        assert!(!status_of(&bot).butler_following);

        // Agent token cannot toggle manual hold.
        let denied = route_as(&bot, Scope::Agent, "POST", "/manual/hold", b"");
        assert_eq!(denied.status, 403);

        // User hold starts a manual run and is idempotent.
        let held1 = route_as(&bot, Scope::User, "POST", "/manual/hold", b"");
        assert_eq!(held1.status, 200);
        assert_eq!(held1.body["manualHold"], json!(true));
        let run_id = held1.body["run"]["id"].as_u64().unwrap();
        assert_eq!(held1.body["run"]["kind"], json!("manual"));
        assert!(crate::monitor::Snapshot::read(&bot).manual_hold);
        assert!(
            status_of(&bot)
                .runs
                .iter()
                .any(|r| r.id == run_id && r.kind == "manual")
        );

        let held2 = route_as(&bot, Scope::User, "POST", "/manual/hold", b"");
        assert_eq!(held2.status, 200);
        assert_eq!(held2.body["run"]["id"].as_u64(), Some(run_id));

        // Release ends it cleanly and is idempotent.
        let rel1 = route_as(&bot, Scope::User, "POST", "/manual/release", b"");
        assert_eq!(rel1.status, 200);
        assert_eq!(rel1.body["manualHold"], json!(false));
        assert!(!crate::monitor::Snapshot::read(&bot).manual_hold);
        assert!(status_of(&bot).runs.is_empty());

        let rel2 = route_as(&bot, Scope::User, "POST", "/manual/release", b"");
        assert_eq!(rel2.status, 200);
    }
}
