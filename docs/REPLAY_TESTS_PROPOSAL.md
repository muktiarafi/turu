# Proposal: tests from recorded game sessions

Continuing this work: `docs/REPLAY_TESTS_HANDOVER.md` (where it stands, how to run and record,
the next steps, the traps).

Status: phases 0 and 1 done (2026-11-26): the spike (see "What a do-nothing game shows") and
the recorder, checked in game (see "As built, phase 1"). Phase 2 done (2026-11-27): the scrubber
and the replay (see "As built, phase 2"), with the first tape recorded in game committed and
replayed by the tests ("The first tape"). Phase 3 done (2026-11-27, "Phase 3"): a merge buy,
enhancement, bank moves, relogin, CoreStory and a kill farm on tape, each replayed by the tests.
Phase 4 built (2026-11-27, "Phase 4 so far"): the world fake, the draft smoke run and its nightly
workflow; the first nightly run on GitHub hasn't happened. Phase 5 isn't built. Would touch `bot/src/flash.rs` (`Flash::call`), `bot/src/events.rs`
(`on_flash_call`), `bot/src/player_packets.rs` (`on_socket`), a new `bot/src/tape/` (format,
recorder, scrubber), `bot/src/testing.rs` (the replay host and the world fake), `bot/tests/`
(`replay.rs`, `draft_smoke.rs`, `tapes/`), `docs/HEADLESS.md` (the switch) and a nightly
workflow. Reference: `bot/tests/ensure_complete.rs` and `core_story.rs` (today's fake games),
`docs/HOST_SWF_PROPOSAL.md` ("Parity"), `docs/EVENT_WAITS_PROPOSAL.md` (phases 0 and 4),
`docs/archive/HEADLESS_MONITORING_HANDOFF.md` (farmrun; see also `docs/DIAGNOSTICS.md`).

## Summary

Record what passes between the bot and the game during a real run: every call into Flash with
its answer, and every event and packet coming back. Save it as a **tape**, scrub it of secrets
and player names, and keep it as a test fixture. A **replay host** then plays the tape back to
the same script offline: it answers the script's reads from the tape and delivers the recorded
packets when the script sends what it sent in game. The test fails where the script's sends stop
matching.

Next to that, a **world fake** seeded from a tape runs each of the 1,604 cs2ts drafts for a few
seconds. It fails on a thrown error or a call the engine refuses, with no recording per script.

Neither of these exists in VibeSkua. Its solution (`../VibeSkua/Skua.sln`) has no test
project, and its scripts are checked only by running them in the game.

## Why

"Unverified in game" is the commonest phrase in STATUS.md's "Known gaps": relogin, auras,
enhancement, CoreDailies, CoreStory, the merge template, Potions, FarmerJoe, the Nation fixes,
and 1,604 of the 1,868 script files (drafts cs2ts made that type-check and load but weren't read
through). Each of these was tested against a fake game written by hand for that test: there are
about 20 `FakeGame`s in `bot/tests/`, each answering the few paths its test needs and `"null"`
to the rest. A fake can only check what its author already believed about the game. A run in
the game, the only real check, happens once and leaves nothing behind except log lines.

What a tape adds:

- **A flow checked once in game stays checked.** Record CoreAdvanced's `enhanceItem` on a
  real enhancement shop once; every later change to the engine, `turu.ts` or the Core scripts
  replays it in CI.
- **A run that went wrong in the field can be played back offline**, with the game's real
  answers, instead of being reconstructed from a log.
- **Engine changes that move timing get a check.** `docs/EVENT_WAITS_PROPOSAL.md`'s phases 4
  (state from packets) and 5 (handlers inside waits) change when things happen, and its phase 4
  asks for in-game proof, which tapes can carry.

## What we have, and why it isn't enough

- **Packet captures** (`packets*.txt` in the working tree, Diagnostics > Logger,
  `TURU_PACKET_LOG`): `[IN]`/`[OUT]` lines, with no time stamps and no Flash answers. Scripts
  learn most of what they know through `getGameObject`, `isNull`, `getMany` and `snapshot`
  reads, not packets, so a packet log can't drive a script. These files also hold real
  character names. None of them can become a tape: recording has to start fresh at the Flash
  boundary.
- **The host SWF parity mode** (`HOST_SWF_PROPOSAL.md`, "Parity") compared two SWFs live on the
  same game. That is a comparison of two hosts, not a recording, and it was removed after R6a.
- **EVENT_WAITS phase 0** already asks for packet logs of a kill, a respawn, equip, buy, sell,
  bank, map and cell changes, "kept as test fixtures". Tapes are those fixtures with the Flash
  answers added. If this proposal is taken up, it would replace that line of phase 0, not
  duplicate it.
- **Farmrun** (`tools/farmrun/`) runs a script headless for minutes and samples `/status`. It is
  the natural place to record from.

## What a do-nothing game shows (spike, 2026-11-26)

A temporary test (since removed) took 20 drafts, every 80th from the sorted list across
`army/`, `evil/`, `good/`, `legion/`, `nation/`, `other/`, `seasonal/` and `story/`. It ran
them one after another in one test against a fake game. The fake answered `isLoggedIn` true,
`intState` 1, the map `battleon`, the `world.lock` cooldowns as free, and `"null"` to
everything else. Each draft got 8 s, with `start_silent` and `ActionDelay` 0. Nextest ended the
test after 14 drafts: its `slow-timeout` (30 s, ended after 4 periods) is per test. A second run
of 3 drafts at 5 s each counted the Flash calls. In all, 15 different drafts were observed. The
last five on the list weren't, all from `seasonal/` and `story/`.

- **All 15 compiled, loaded and reached CoreBots' `SetOptions` ("Bot Started")** in 1.5 to 2 s.
  None threw while loading.
- **All 15 then stalled** and were stopped at the budget. In the counted run each made only a
  few dozen Flash calls in 3 s, led by `world.myAvatar.items.length`. The engine's
  `player::loaded` (`bot/src/api/player.rs`) reads that and answers "not loaded" while it is 0,
  so the waits behind it never end against a game with no inventory.
- **Per script:** about 2 s to start, then whatever the budget is. 1,604 drafts at 10 s each is
  about 4.5 hours on one core.

So a permissive host proves only that a draft loads, which `scripts_transpile.rs` and the
DoAll load test nearly prove already. To get past setup, the fake has to answer as a world
would: an inventory, a bank, a map that changes when joined, monsters that die. Seeding that
world from a tape's real answers is the reason the world fake comes after the recorder.

## Design

### Recording

The recorder sits at the engine's three entry points, so the desktop, headless and Android
clients all get it, and so does Turu Mas:

| Entry point | What is written |
|---|---|
| `Flash::call` (`bot/src/flash.rs`) | `call`: the name, its arguments, its answer, the thread (script, background, UI) |
| `Bot::on_flash_call` (`events::on_flash_call`) | `event`: the name (`pext`, `packet`, `event`, `error`, ...) and its arguments |
| `Bot::on_socket` (`player_packets.rs`) | `in`/`out`: the packet text, for hosts that report the socket (`player_packets()`) |

Each line also carries the time in milliseconds since the tape started. The file is JSON Lines
compressed with `flate2`, which the bot crate already depends on. A header line records Turu's
version, `hostInfo`'s version and features, the script and its options, and `BotOptions`.

`on_flash_call` and `on_socket` run on the player's thread while the player is locked, so they
must not block (CLAUDE.md, "Rules that keep it working"). The recorder pushes each line to a
channel, and a writer thread of its own compresses and writes it. When the channel is full,
lines are dropped and counted, and the tape's footer says how many. A tape with gaps fails to
load as a strict fixture.

It is switched on with `TURU_TAPE=<file>` or `--record-tape <file>` (documented in HEADLESS.md
with the other startup flags), and in Phase 5 from a Diagnostics window. By default it starts
once the player is in the world. A relogin tape has to cover the login, so redaction (below) is
what keeps secrets out, not when recording starts.

### Secrets and names

Secrets are removed by content when each line is written, not afterwards, wherever they appear:

- **Login calls:** the arguments of the login calls (`login`, the login screen's fields, what
  `servers.login` passes).
- **Credential reads:** the answers of reads under `loginInfo` (`loginInfo.strPassword`, which
  `api/servers.rs` reads for relogins, and the rest of it but `strUsername`), and any other read
  whose path names a password or token. The list is kept beside the redaction code, and a test
  fails if a new `get_static("loginInfo.…")` appears in `bot/src` without being on it.
- **The socket's login:** the socket's login packet and anything carrying a session token.
- **Chat** (`chatm`, whispers, `%xt%chatm%`): other people's words.

A redacted value is written as `"<redacted>"`. On replay a redacted argument matches anything
in its place, so a relogin tape still checks that the login was sent, and in order.

Before a tape becomes a fixture, `turu_bot::tape::scrub` renames every player in it to a made-up
one ("Questwalker", "Player 2", ...): usernames in packets (`uotls`, `ct`'s `p`, `uoBranch`), in
the answers of reads, and in the script log. Player IDs and room numbers are renumbered
consistently. The scrubbed tape's header says it was scrubbed, and the replay test refuses a
tape without that mark, so an unscrubbed recording can't be committed by accident. This
follows the owner's rule: made-up player names in fixtures, never names from logs.

### Replaying

The replay host (`turu_bot::testing::ReplayHost`, a `FlashHost`) keeps a **tape position**.
What it does is decided by the kind of line:

- **Reads** answer state, not a count. Reads include `getGameObject`, `isNull`, `getMany`,
  `snapshot`, `isLoggedIn` and the other callbacks that change nothing in the game (a list
  kept in `testing.rs`, from `docs/VIBESKUA_SPEC.md` §2). A read gets the latest answer
  recorded for the same name and arguments at or before the current position. Polling waits
  and background threads repeat reads as often as their timing makes them, so matching reads by
  how many times they happened would diverge at once.
- **Sends** move the position. Sends are calls that act on the game (`callGameFunction` of a
  `world.*` action, `sendString` packets, `out` socket lines). Each one the bot makes must equal
  the next send on the tape, with room numbers normalised. The position then moves to that send.
  The events and `in` packets recorded between it and the next send are delivered in order,
  through `on_flash_call` and `on_socket` as the game would deliver them, each after its
  recorded delay.
- **Sends are matched per thread.** The skill timer, drop pickups, registered quests and the
  background timer send from threads of their own, so how their sends interleave with the
  script's depends on timing. Each send is matched against the next send recorded from the same
  thread, and the script thread's sends decide the position. A background thread's sends are
  checked only for their own order, not for where they fall among the script's. Whether that is
  strict enough for combat is checked with the first combat tape (decision 7). The first tapes
  are quest and shop flows, which send from the script thread.
- **Noise sends** (`restRequest`, the background timer's re-applied modules, a `moveToCell` to
  the cell you're in) are kept in a per-tape table. They may appear in any number in either
  run.
- **A read with no recorded answer** answers `"null"` and is counted. In strict mode, the
  default for committed tapes, the test fails on the first one, naming the key and the tape
  position.

A test asserts the order of the sends, the script's last status, and that the replay reached
the tape's end. It doesn't assert timing or how many reads were made.

On failure the message shows the expected send and the actual one, the last ten tape lines
before the position, and the script log's tail. That message is the point of the tool: it
should say at a glance "CoreAdvanced picked the Awe-shop enhancement 1234, the tape picked
5678".

**Time** is the engine's real clock: `ScriptControl` sleeps on `Instant`, and the engine has no
test clock. Delays are cut where Turu owns them: `ActionDelay` and the skill interval come from
the tape's `BotOptions`, so a tape recorded with `ActionDelay` 800 replays at 800. Recorded
event delays can be shortened by a factor. Whether to give `ScriptControl` a virtual clock is a
decision below.

### The world fake, for the drafts

`turu_bot::testing::WorldFake` starts from the reads answered at the end of a tape's setup: a
character with an inventory, a bank, a class and a map. It then reacts to sends with a short
list of rules:

- `joinMap` sets the map and cell.
- `moveToCell` moves you.
- `acceptQuest` and `tryQuestComplete` move a quest through its states.
- `buyItem` and `sellItem` change the inventory and answer with their packets.
- Attacking a monster kills it after a few hits, with its `ct` packets.
- An item a script waits for drops after a kill.

It is a model, so it will be wrong in places. Its job is only to get a draft past setup into its
own code. It doesn't vouch for that code being right.

The draft smoke test (`bot/tests/draft_smoke.rs`) runs each draft against it for a budget. It
fails on:

- a thrown script error (status `Error`);
- a `BotError::InvalidArgument`, `UnknownMethod` or `NotInHostSwf` from `api::dispatch`;
- a call to something `turu.ts` doesn't have.

It passes when the draft ends cleanly or is still running at the budget. That catches the
cs2ts failures that leave a script dead in the field: an undefined member, wrong argument types,
an async C# pattern rewritten wrongly. It can't catch a draft that is wrong but runs, such as
integer division or the wrong quest ID. For those, only a tape of that flow or a comparison with
the C# helps (see the open decisions).

At about 12 s a draft it is too slow for every pull request. It runs nightly over all drafts,
and on pull requests over only the scripts and Core files they change.

## As built, phase 1

`bot/src/tape/` (`mod.rs`: the format, `read`, the slot; `recorder.rs`; `redact.rs`), hooked in
`Flash::call_host`, `Bot::on_flash_call` and `Bot::on_socket`, with notes from
`script::start_with` and `finish`; `Bot::start_tape` / `stop_tape`; `TURU_TAPE`,
`TURU_TAPE_FROM_START` and `--record-tape` (`frontend/src/turu.rs`; the shell passes it to its
first tab's client, and doesn't record itself); `close_butlers`, which every exit goes through,
finishes the tapes. Tests: `bot/tests/tape.rs` (with a fake game: when recording starts, the
socket, every secret above and chat absent from the file, a tape cut short, file names, the
script notes, and every `loginInfo.` path in `bot/src` redacted). As designed above, except:

- **Order:** each line's `n` is taken when its event begins (a call's when it is made), and
  `read` sorts by it, so a call comes before the packets it caused although its line is
  written after its answer. Dropped lines leave gaps in `n` (`Tape::missing`).
- **The header** holds the format, the engine's version, the start time, `fromWorld`, the bot's
  options and a `scrubbed` flag (false). `hostInfo` isn't in it: its call is on the tape when
  the client asks (a recording from the start), and phase 2 needs it from the header for tapes
  that start at a map, so it moves there then.
- **The script's options** are in its `scriptStarted` note (their values as the control API
  shows them, without the file's path), not the header: a tape can hold several runs. The script
  is named by its path under the scripts folder, else under any folder named `scripts` (the
  repo's checkout), else by its file name: never the whole path.
- **Redaction** also covers a JSON answer's or `pext`'s fields named like a password or token
  (`sToken`, `strPassword`; not `TokID` or `iTokens`), whatever the path, and sets of a secret
  path. Chat is replaced whole, `pext`s included, so a chat `pext` replays as text that isn't
  JSON.
- **Calls in flight at the stop:** a stop waits up to 0.5 s for calls already made to be
  answered; the `end` line lists the rest (`unanswered`), whose numbers aren't gaps.
- **`hostInfo`** is a note when the recording opens (from what the client kept when it loaded,
  without asking the game), and at once for a recording from the start.
- **The version** is the build's (`TURU_VERSION` in releases, `updates::current_version`).
- **Where it records:** a window's shell records nothing (`tape::disable_startup`, in the app
  before the first bot is made); its tabs' clients do, inheriting `TURU_TAPE` (only the first
  gets `--record-tape`). A client's own exits (`client::exit_now`, the end of `main`) finish the
  tape, as `close_butlers` does for the others.
- **Checked for real** (2026-11-26): a debug build headless with no login, `TURU_TAPE` a folder
  and `TURU_TAPE_FROM_START=1`, stopped with SIGTERM after about 40 s at the login screen: 22 KB,
  1,777 lines (1,702 of them the background timer's `isNull`s), no gaps, every caller named
  (`ScriptInterface`, `Butler Broadcast`, `Turu Startup`), no `end` line as expected.
- **Checked in game** (2026-11-26, phase 1's exit): FarmerJoe DoAll headless on a spare account
  on a quiet server (twig), debug build, 20 minutes recording (run A) and 20 without (run B),
  each ended by `POST /script/stop` with `--exit-on-script-stop`.
  - **The tape:** 86,478 lines, 0 dropped, no gaps, the `end` line written. 3.1 MB compressed
    (about 9 MB an hour), 39 MB of JSON before compression. Calls are 95% of the lines and
    almost all the bytes: `getMonsters` (8.4 MB), `snapshot` (5.2 MB), `world.myAvatar.dataLeaf`
    (5.0 MB), quest trees. By thread: Script Thread 45k, Skill Timer 26k, ScriptInterface 6k,
    Butler Broadcast 4k. `hostInfo` was noted (version 11, 68 callbacks).
  - **Secrets:** the account's password appears 0 times in the decompressed tape. No field named
    like a password or token is left. 35 chat lines were replaced. The username is there (3,855
    `loginInfo.strUsername` reads), for the scrubber.
  - **Cost:** the player's thread was unchanged: 77 ms/s and 0.79 ms per call with the tape, 76
    and 0.64 without. The 0.15 ms is within run-to-run differences: run A joined 14 maps and
    run B 8, as DoAll did different things. The process used 156 s of CPU with the tape and 116 s
    without, the same workload caveat. The writer's own work on that tape, timed offline:
    4.5 s for the 20 minutes in a debug build (redaction and JSON 2.3 s, gzip 2.2 s), 0.2 s in a
    release build, so it costs nothing to speak of. Redaction parses only JSON that names a
    password, token or `pword` field (parsing every JSON answer would have taken 1.1 s more).
  - **Not checked:** a window's shell with tabs, and a relogin on tape (`TURU_TAPE_FROM_START`).
  - **Found later** (phase 2): `initUserData` carries the account's email and IP address
    (`strEmail`, `strIP`), which this tape kept. Redaction now takes fields named like an email
    or an address (`strIP`, `ip`; not `ip0`..., quest progress), and the scrubber does the
    redaction again, so tapes recorded before are covered.
- **Not done:** Android and Turu Mas have no way to switch it on yet (no environment there); the
  Diagnostics switch is phase 5.

## As built, phase 2: the scrubber

`bot/src/tape/scrub.rs` (`tape::scrub`, `tape::scrub_file`), `tape::write`, and the
`turu-tape` command (`bot/src/bin/turu-tape.rs`: `info <tape>`, `scrub <tape> <scrubbed>`; run
it with `cargo run --release -p turu_bot --bin turu-tape -- ...`). Tests:
`bot/tests/tape_scrub.rs`. As designed above, except:

- **Who is found:** the account from its reads (`loginInfo.strUsername`, `sfc.myUserName`,
  `objData.strUsername`) or `initUserData`; other players from the places the real captures
  name them: `strUsername`, `uoName` and `unm` fields anywhere (`uotls`, `uoBranch`,
  `initUserDatas`, `houseData`), `ct`'s `p` keys, `world.areaUsers` and `world.uoTree`, string
  `uotls` and `exitArea` packets, SmartFox's `<n><![CDATA[...]]></n>` (`joinOK`, `uER`), and the
  options' `customName` and `customGuild`. A name only some other packet carries (a friends list,
  a guild's members) isn't found: none was in the captures.
- **How it is replaced:** the account becomes "Questwalker", the others "Player2", "Player3", ...
  in order of first appearance, everywhere in the tape (calls' arguments and answers, events,
  packets, notes, the options), in the case each place had (`ct`'s keys are lowercase), at word
  boundaries so a short name doesn't rename an item that starts with it. A player named like a
  word of the game's ("Dragon") renames that word where it stands alone too.
- **Numbers:** `UserID` and `CharID` (fields named so, and reads of them) are renumbered from
  100000001, wherever the number shows. The room's player numbers (`uid`, `entID`, `p:<uid>`) and
  room numbers stay, unlike the design above: they last a session and name no one, and they show
  in too many places (sends, answers, packets) to renumber without risking the tape's
  consistency.
- **Personal fields:** `sCountry` becomes "XX", `iAge` 0, `dCreated` a fixed date; `strEmail` and
  `strIP` are redacted (above).
- **Checked:** `scrub_file` writes a new file (never over one), reads it back, and removes it if
  any name, number, email or address it replaced is still there. Scrubbing twice gives the same
  tape.
- **Checked on the farm tape** (2026-11-27): 86,478 lines in 3.6 s (release). Afterwards the
  account's name (16,635 places before), email, address, `UserID` and `CharID` appear 0 times;
  the lines and the end line are the same; a second scrub is identical. That tape had no other
  player in it: the other players' shapes are checked only by the tests, which follow the real
  captures' packets with made-up names.

## As built, phase 2: the replay

`bot/src/tape/replay.rs` (`turu_bot::testing::ReplayHost`, `ReplayOptions`, `ReplayReport`,
`ReplayFailure`). A test makes a bot, `ReplayHost::open(tape, options)`, `attach(&bot)`, loads and
starts the script, then `wait(&bot, timeout)`: `Ok` with the sends matched, or `Err` with the
message, the script stopped. Tests: `bot/tests/replay.rs`, which records a quest loop (three
`ensureAccept`/`ensureComplete`, the fake answering after 80 and 150 ms from threads of its own,
then a `world.goto` to the account's own name) against a fake game, scrubs it and replays it:
the same script passes and counts the three turn-in replies the tape delivered, as `pext`s or,
when the player reported the socket, as its messages; the account's name is the scrubbed one in
the read and the send alike; the quest ID changed to 4778 fails naming both IDs; a read not on
the tape fails in strict mode and answers `"null"`, counted, otherwise; a script that stops
sending is reported stuck, one that ends early as not reaching the end; an unscrubbed tape is
refused. Each takes 1 to 4 s. As designed above, except:

- **What is a read:** a list of turu.swf's callbacks that change nothing, plus `callGameFunction`
  of a function named `is…`, `has…` or `can…` or on a short list (`artLoaded`, `getRep`,
  `getQuestValue`, ...). **Noise** is a list of the callbacks that switch the client's own
  behaviour (`setLever`, `killLag`, `modEnable`, ...), answered as reads, plus the tape's
  `noise` table, named by `replay::label` (`world.rest`, `packet:restRequest`). Everything else,
  `setGameObject` and any callback not on the lists included, is a send: a getter missing from
  the list fails, naming itself, rather than an action passing unchecked. The lists have run only
  over the tests' tapes, not a tape from the game: the first recording may move callbacks between
  them (a background thread's `setGameObject` as a strict send is a guess).
- **Where reads look:** between two of the script's sends the position walks at the recorded
  pace (`delay_scale`) and stops before the next send. A read answers the latest answer recorded
  for the same name and arguments before the position, else the first after it (a tape's first
  reads come before anything else). When a send matches, the lines before it on the tape are
  delivered first, then the position moves past it.
- **The socket's lines aren't matched:** the bot under replay doesn't write the socket (the player
  did), so `Sent` and `Received` lines are delivered through `on_socket`, like events, and only
  calls into Flash are matched.
- **Room numbers aren't normalised:** the scrubber keeps them and the replay's reads come from the
  same tape, so a send repeats the recorded room.
- **Other threads' sends** must each match the next send recorded from the same thread name;
  one that doesn't, or comes after its thread's last, fails the replay, but for the skill
  timer's, which are unchecked (decision 7, settled in phase 3).
- **The stall check:** starts at the script's first call (not while it compiles). Its next send
  is due when it came on the tape after the last, unscaled (`ActionDelay` and the script's sleeps
  aren't scaled), plus `stall` (10 s by default). Past that the replay fails with the awaited send, the ten tape lines
  before it and the script log's end. A replay that fails returns errors to every later call
  (the script sees "the app is closing") and `wait` stops the script.
- **`hostInfo`** comes from the recording's note (or a recorded `hostInfo` call), not the header:
  the note is written when the recording opens, so a tape that starts at a map has it too. When
  the tape has it, `attach` asks for it, so `Flash::call` refuses what that host lacked. The
  version check of decision 5 isn't done: the engine has no constant for turu.swf's version to
  compare with (it is in `host/as3`'s `Main.as`).
- **The options:** `attach` sets the bot's options from the header (`ActionDelay`, ...).
- **Strict mode** (the default) also refuses a tape with lines missing or cut short.

## The first tape (phase 2's exit)

`bot/tests/tapes/chute_quest.tape.jsonl.gz` and its script `chute_quest.ts` beside it: quest
8543 in /chute ("You Chute, You Score"), accepted, its map item (9837) picked up and turned in
three times, with the plain script API (not CoreBots, so a change to Core doesn't break it). No
combat: the script thread makes every send. Recorded 2026-11-27 on a spare account on twig with
a debug build headless: `ARGS=<the account's args file> TURU_TAPE=<file>
tools/farmrun/run.sh bot/tests/tapes/chute_quest.ts 10`, then `turu-tape scrub` into the folder.

- **The tape:** 547 lines over 13 s, none dropped, 20 KB. The account's name was replaced in 14
  places and its two IDs renumbered; the password, the name and the email appear 0 times.
- **Its replay** (`replay::the_chute_quest_tape_replays`): 12 sends matched, no read missing, no
  other thread's send, in 11 s (`ActionDelay` 800 from the header is real time; the events'
  delays at a quarter). `the_chute_quest_tape_fails_on_another_quest_id` changes the script's
  quest to 8544: it fails at the script's third send, the first `acceptQuest`, naming both IDs.
- **The secrets check** (`replay::committed_tapes_hold_no_secrets`, in CI with the other tests):
  every tape in `bot/tests/tapes/` is scrubbed, whole, and unchanged by redaction run again, so
  no password, token, login message, email, address or chat is left in it.
- **A first attempt failed in game, not in the replay:** the script started a second after the
  login, while the inventory was still loading, and `map.join` does nothing until the player is
  loaded (as VibeSkua's `Join`). It stayed in oaklore and every turn-in was refused ("Missing Turn
  In Item"). The script now waits for `bot.player.loaded` and stops if it isn't in /chute.
  CoreBots' `Join` waits the same way; a script on the bare API has to.
- **To record it again** (a change to what the script sends): the same command with the
  account's args file, then remove the old tape and scrub the new one into its place (`scrub`
  never writes over a file).

## Phase 3

Each tape's script is beside it in `bot/tests/tapes/` and recorded as the first one was
(`tools/farmrun/run.sh` with the spare account's args file and `TURU_TAPE`, on twig, then
`turu-tape scrub`). `replay::replays_to_its_end` replays one to its script and checks its log.

| Tape | What it does | In game | Replays in |
|---|---|---|---|
| `enhance_equipped` | `Core.setOptions`, CoreAdvanced `enhanceEquipped(Lucky)` on the class gear | Healer 1 to 14, hood 12 to 16, staff 9 to 13, wings 11 to 15 | 10 s |
| `bank_moves` | `Core.setOptions`, `Core.toBank` and `Core.unbank` of a resource | there and back | 12 s |
| `relogin` | `bot.servers.relogin("Twig")` from the world | failed, then fixed (below) | 2 s |
| `merge_buy` | the level-100 account: `Core.setOptions`, SynderesMerge's `buyAllMerge("NO BOTS Armor")`: the missing souvenir farmed through registered quest 4247, then the buy | bought (gold 93,481,788 to 93,481,663: the quest's reward nearly covers the 1,000) | 49 s |
| `kill_farm` | a level-100 account: `Core.setOptions`, `Core.huntMonster` for 3 more Bone Dust (battleunderb), CoreBots' drop handling | 1,163 to 1,171 | 46 s |
| `core_story` | `Core.setOptions`, CoreStory `mapItemQuest(3538)` then `killQuest(3539)` (Dark Dungeon), each only when unlocked | both done: 3 map items, 8 drops | 116 s |

**What the tapes found:**

- **Every scripted relogin from the world failed in game** ("Server list screen failed to
  load"). The tape showed `login` called 0 ms after `gotoAndPlay("Login")`, with the headless
  client at 2 frames a second; an experiment (disconnect, wait, log in) failed with no wait and
  worked with 1 s. Relogins now wait for the login screen (`servers::log_out_and_in`, STATUS.md
  "Differences from VibeSkua"), checked in game twice and by a fake whose `login` is lost before
  the Login frame (`servers::relogin_logs_in_once_the_login_screen_shows`).
- **That bug sent a CoreStory run to Twilly.** Quest 1219 couldn't be accepted (it needs an
  earlier quest's item); CoreStory's recovery called `Core.relogin`, which tried Twig, failed on the
  bug above, and fell back to CoreBots' fixed list (`["Twilly", "Twig", "Safiria"]`), then kept
  preferring the last server: 8 relogins on Twilly before farmrun's 8 minutes ran out. With
  relogins working it would have stayed on Twig, but the fallback still names Twilly first. The
  owner chose to keep CoreBots as C# has it and keep tapes off it: a read-only probe found which
  quests the account could take (3538 and, after it, 3539), the tape's script runs each only when
  unlocked and not done, and the recording ran with a watchdog that kills the client on any
  relogin attempt (none came). `questProgression`'s recovery stays unchecked.
- **The replay needed four changes for real tapes:**
  - **The script's own reads in order.** Between two of its sends the script is deterministic, so
    a script-thread read takes the next answer the script itself recorded for that read in the
    segment, then the last again; other threads keep the paced position. Without it a read just
    after `world.toggleBank` saw the bank window shut and `bank.load()` sent a `loadBank` the tape
    hadn't.
  - **JSON text compared by content.** The app is built with `serde_json`'s `preserve_order`
    (Ruffle's dependencies) and the engine's tests without, so an item the engine writes for
    `inventoryHasSpaceFor` has its keys in another order in each.
  - **Whole redacted arguments match anything:** `<redacted chat>` and `<redacted login>` as well
    as `<redacted>` (CoreBots' `setOptions` sends a packet the chat rule takes).
  - **The server list off the tape.** The bot fetches it over HTTP, which a tape doesn't see, so a
    replay fetched it live (a different player count each time: a flaky test). A recording now
    notes the list it holds when it opens and each one it fetches (`servers` notes, in the game's
    names so redaction keeps the address), and the replay answers the fetch from them; with none,
    the fetch fails and the engine reads the game's list from the tape. A replay never fetches.
- **The replay test helper** makes a committed script's imports of `scripts/` absolute (it loads
  the script from a folder of its own) and sets a made-up login for relogins, as `--user` and
  `--password` did in game.

- **Decision 7, settled on the CoreStory tape:** the skill timer's sends are unchecked
  (`ReplayOptions::unchecked_threads`, by default "Skill Timer"), only answered and counted
  (`ReplayReport::unchecked_sends`; the test asserts there were some). Strict order failed at once:
  at 48 s the tape cast skill 1 where the replay chose skill 4, as the timer casts whichever skill
  is off cooldown at its own pace. Other background threads stay strict (on these tapes they sent
  only a frame-rate set and the exit's `gotoAndPlay`).
- **Decision 2, first evidence:** a replay ran at the recorded pace but for the events' delays
  (`ActionDelay`, the hunt's sleeps and waits were real time), so the CoreStory tape took about
  as long as it was recorded (116 s for 2.1 min). That led to the virtual clock ("Decision 2: the
  virtual clock"), which replays it in 1.5 s.

- **The kill farm** used a second account the owner gave for it (level 100, on twig), with the
  same relogin watchdog (it didn't fire). A first try on Dungeon Minions dropped nothing (their
  drops are quest items), so it farms Bone Dust as CoreFarms does. CoreBots' `setOptions` changed
  the account in passing, as it does for any script: it banked an AC item ("Grimskull's Favor",
  `bankACMisc`) and turned the social options off and back on; the script left the Bone Dust in
  the inventory (it unbanks it first).
- **The CoreBots Options file off the tape.** That account has one, and `setOptions` acts on it
  (Incognito Mode turns the social options off); the replay bot had none and took another path.
  The engine's `coreBotsOptions` now notes what it read (a `cbo` note: the account and its lines,
  settings only), and `ReplayHost::attach` writes the first one into the bot's data folder, or
  removes the file when the recording had none. It replaces the file there: replay to a test bot.

- **The merge buy** came after a read-only probe of shop 332: of its ten items only "NO BOTS Armor"
  (one souvenir, 1,000 gold) is cheap and open to a free account. The registered quest's turn-ins
  come from a thread of their own and matched strictly. It replayed on the first try.

Phase 3's "Done when" holds: every tape replays in CI, and STATUS.md's merge, enhancement,
relogin and CoreStory entries point at theirs (the bank and the kill farm had none). What the
tapes leave unchecked is listed in those entries: nested merges and the other buy modes, the
other enhancement calls, the auto-relogin after a disconnect, `questProgression`'s recovery. STATUS.md's relogin, enhancement and CoreStory
entries point at their tapes; the bank has no entry of its own.

## Phase 4 so far

`turu_bot::testing::WorldFake` (`bot/src/world_fake.rs`), `bot/tests/draft_smoke.rs` (an ignored
test, `draft_smoke_sample`), `.github/workflows/drafts-nightly.yml` (each night, and by hand with
a filter). Tests of the fake: `world_fake::tests`.

**The world fake** answers reads from what the game answered on a tape (by default
`kill_farm`: a level-100 character with a full inventory and bank), up to the tape's script's end
(not the client's logout at exit, which the first try took as the world). Single reads by path,
the paths inside `getMany`'s answers, `isNull`, and `snapshot` as the game answered it (its parts
aren't all on the tape as reads of their own); a path inside a value the tape has whole is looked
up inside it. Any other read gets its answer for the same arguments, else the latest one for the
same callback and first argument (a path, a game function), else `"null"`. The rules, each added
because the sample of drafts needed it:

- `setGameObject` sets the path (numbers written as Flash writes them).
- Joining a map (the `tfer` packet) sets the map, cell and pad; a jump sets the cell and pad.
- A cooldown (`world.lock.<action>`) the tape never read is free.
- Loading quests (`world.showQuests`) puts each one into `world.questTree`, shaped like a quest
  the tape has, with its ID, a name, a slot of its own at value 1 (not done, but unlocked: a
  repeatable quest's slot of -1 read as done, so every story "completed" at once), and one
  placeholder item to turn in and one reward (`BuyScrolls` reads `rewards[0]`). A quest slot's
  value the tape never read is 0, never another slot's (it was, and every quest read as done).
- Accepting a quest marks it in progress; turning it in ends that.
- Loading a shop fills `world.shopinfo`: the tape's when it is that shop, else an empty one with
  its ID (since "Shops", below: else what the merge scripts say it sells).

**Reaching further** (the same day, `bot/src/world_fake/sim.rs`). A count of what drafts got done
(the engine's own counters: kills, quests accepted, turned in, in the report's `progress` line)
read 0 on every draft: the fake sent none of the packets they move on, and where drafts stopped
said why: of 203 sampled, 56 were polling the inventory for an item no monster ever dropped. The
rules added, each because of that:

- **Monsters per map**, from a catalog the run builds from the scripts' own `huntMonster`,
  `killMonster` and `killQuest` calls (953 maps). Monster names never cross the Flash boundary (a
  kill is `attackMonsterID`), so they can't come from a tape. They stand in whatever cell you're
  in, so a script's cell always has its monster; a map the catalog lacks has none (the tape's map
  keeps the tape's).
- **Combat:** an attack (`attackMonsterID`, `attackMonsterName`, `*` any) sets the target; each
  hit (`useSkill`) takes a third of its HP; on the third it dies, with the game's packets
  (`addGoldExp` with `typ: "m"`, a `ct` with `intState: 0`), and comes back 2 s later by the bot's
  clock (the game's `mtls` came about 2 s after a kill on tape). The `snapshot`'s target is the
  fake's.
- **Drops:** item names do cross the boundary, since a hunt asks for its item by name on every pass
  (`selectArrayObjectsWhere` on the inventory, temporary inventory, bank or house). A kill drops
  one of each item asked for in the last 10 s, into the container it was asked of, plus one more of
  whatever the quests in progress still need; a map item (`world.getMapItem`) gives the latter.
  Each arrives with the game's `addItems`.
- **Quests:** an accept sends its packet; a turn-in always goes through (scripts wait for their
  items themselves, and a strict check would only strand the quests the fake can't supply): the
  quest's slot gets its value, so it reads as done, its temporary items go, and the server's
  `ccqr` comes.
- The fake gets the bot (`WorldFake::attach`, weakly) for its clock and to deliver those packets,
  after each call, with no lock of its own held. Large values' JSON text is kept until the path
  changes (`world.myAvatar.items` of a level-100 character, read on every pass by some scripts).
- The run never fetches the server list (a draft that reaches a relogin would have called AQW's
  API from the nightly).

The same 203 drafts went from 0 kills, 0 accepts and 0 turn-ins to 1,023 kills (127 drafts), 577
quests accepted (131) and 429 turned in (107). All 1,623 in 134 s: 7,736 kills (956 drafts), 4,283
accepted (1,005), 3,160 turned in (814), no failure but the known gap (TowerOfDoom passes floor 1
now and stops on floor 2, whose monster no script names). Five reached the 10 s real cap; the
three looked at were busy, not stuck (two loops of 30,000 and 45,000 calls, one reading a level-100
inventory, which the engine parses on each read).

**Shops** (the same day). Every merge stopped at the fake's empty shop ("The bot fetched 0 items
to farm"), and `mergeshops/` is the largest folder. A shop's contents reach the game only once it
loads, so no tape has them but the shop's own; the merge scripts do. Each names its shop
(`startBuyAllMerge("map", id, ...)`), lists the shop's items in its options (the `Select` group's
switches, named by item ID: `option.bool("29574", "Synderes' Cape of Doom", ...)`) and names the
materials it farms (`findIngredients`' cases). The run reads the three from the source, as it reads
monsters (453 shops; single, double and backtick quotes; a merge script it reads no items or no
materials from is printed as a "shop catalog gap", none now), and hands them to the fake
(`WorldFake::with_shops`). The handover had suggested taking the list from the running script's
options; the source gives the same list with no plumbing, and the materials besides. The rules:

- **A shop the catalog has** loads with those items, shaped after one recorded in game
  (`merge_buy`'s shop 332): free, with no quest, token, level, reputation or membership
  requirement, and one material each to merge from, the script's materials in turn, given the ID
  `sim::id_for` its name. Both readers take them (the engine's `ShopItem` and CoreBots' raw
  fields: `world_fake::tests::a_merge_shop_sells_its_scripts_items_for_its_materials`).
- **The purchase check** (`getUnmetPurchaseRequirements`) answers the missing materials as turu.swf
  words them, `[]` when none.
- **A purchase** (`buyItemByID`, `buyItemByName`) with its materials held takes them, adds the item
  to the inventory and sends the server's `buyItem` (`bitSuccess: 1`, as recorded); without them,
  `bitSuccess: 0`. Not `addItems`: a purchase isn't a drop.
- **A material asked for by ID** (the merge checks requirements by ID, `findIngredients` by name)
  drops under its name, and an item asked for both ways drops once a kill.
- The report's `progress` line counts purchases.

The 313 drafts under `mergeshops` (and the few elsewhere a filter of that name picks) went from 0
purchases to 226 (58 drafts), 1,165 kills to 2,061, and 182 finished to 38: the rest now farm
their materials at the budget instead of stopping, and some of the 38 bought their whole shop. No
failure. All 1,623 in 173 s: 9,000 kills (1,119 drafts), 4,615 quests accepted (1,138), 3,297
turned in (853), 323 purchases (80), no failure but the known gap.

**The run:** each draft with a `main` (Core files are libraries) on a bot of its own, `ActionDelay`
0, started silently, on a virtual clock for `DRAFT_SECS` (60) of play and at most
`DRAFT_REAL_SECS` (10) of real time ("Decision 2: the virtual clock"; the first full run, below,
was 8 s on the real clock); `DRAFT_JOBS` (6; one per core in CI) at once. It fails when a
draft throws or can't start; it passes when one ends or is still running at its budget. The report
(`target/draft-smoke.txt`) gives each draft's outcome, its last three log lines and its last
twelve calls at the budget (before Stop runs its handlers). `DRAFT_FILTER` takes a comma-separated
list of path parts, for a pull request's changed scripts. The harness is one test with workers,
not one test per draft: the per-test time limit is lifted for it in `.config/nextest.toml`, and a
draft that hangs is stopped at its budget like any other.

**First full run** (local, 2026-11-27, 1,639 marked files, 8 s, 10 at once): 25 minutes, about
9 s a draft on one worker (a draft's setup takes 1.5 to 2 s). 1,314 still running at the budget,
308 finished, 17 failed: 16 Core libraries with no `main` (now skipped) and `farm/BuyScrolls.ts`
reading the fake's quest rewards, which had none (now it has one). So no draft throws in its first
8 s. Of those that finished early:

- 32 Lone Wolf ultras stop on "Private room number 0 is invalid": their `PrivateRoomNumber` script
  option defaults to 0 and they refuse to run until it is set, and the run starts drafts with
  their options' defaults (since set: "Options per draft", below).
- 29 merges stop on "The bot fetched 0 items to farm": the fake's empty shop. Real shop contents
  come only from a tape of that shop.
- The rest stop on the character's own state, as they should: membership, an item not owned, army
  players or account names missing from the options, a daily already done.

The story drafts get into their quests ("Doing Quest: [9897]"), the farms into their hunts, the
merges up to their shop.

**On the virtual clock** (the same day, 60 s of play, at most 10 s real, 10 at once): 7 minutes for
all 1,623. The median draft played 61 s in 0.4 s real (1,133 calls); none needed the real cap
(647 did before a call cost a millisecond and the fake filtered `selectArrayObjectsWhere` on its
stored value instead of writing a level-100 inventory out and parsing it back on every call). 733
finished, 889 still running. Going further found three failures:

- `ultrasv3/challengebosses/Kolrv3.ts` and `ultrasv3/testultrasorbossesscripts/Masakadov3.ts`:
  a port bug. The shared `UltraGeneral.ts` reads `Class1` to `Class7`; C#'s `Config.Get` gives
  null for an option the script doesn't declare (Kolr declares two), Turu's `config.get` refuses
  it. Fixed by reading them through `configOr`.
- `story/TowerOfDoom.ts`: a gap in the fake. It looks up the monster in cell r10 of the map it
  joined, and the fake keeps the seed tape's monsters. Listed in `KNOWN_FAKE_GAPS` with that
  reason: reported as "known", not failing the run; a listed draft that passes fails it, so the
  list can't go stale.

**What it can't catch:** a draft that runs but is wrong (integer division, the wrong quest ID),
anything past its budget, and code behind the fake's gaps (a shop's real requirements, gold, AC
and membership, shops no merge script lists, monsters of maps no script names or numbers, monsters
found by cell only, a monster's real name where a script reads it): decision 4 or a tape of that
flow covers those.

**Monsters by map ID.** Many scripts hunt or fight a monster by its number in the map, not its
name: 169 `Core.huntMonsterMapID("neotower", 12, ...)` calls, and the Lone Wolf ultras' classes
(`mapName = "lavarockshore"` with `firstTargetMapId = 1`, `secondTargetMapId = 2`). The fake numbers
a map's monsters from 1 in the order the catalog found their names, so such a monster existed only
when other scripts happened to name enough of that map's. `monster_catalog` now makes each map as
long as the highest map ID a script uses there, the extra monsters named "Stand-in <n>" (these
scripts never read the name), and reads the scripts in sorted order so the numbering doesn't depend
on the file system. Files with map IDs and no `mapName` are printed as gap lines
(`ultraslw/extras/CLWSkillsTest.ts`, `ultrasv3/individualultras/11UltraGramielv3.ts`). 22 more
maps have monsters (975).

Full run (2026-11-27), compared draft by draft: four outcomes changed, all further. `ArmyKasuko_LW`
kills its two targets, turns in its daily and publishes COMPLETE; `hollowborn/.../VindicatorCrest.ts`
gets its crest from monsters 12, 17 and 28 of `neotower` and ends; `CarolingMerge` and
`LuckdragonMerge` farm the ingredients they gave up on ("Failed to acquire") until their budget;
`ArmyPrismatasGoldFarm_LW` fights its Elemental Binding cycle. Kills 8,504 (8,289 before), no
error. `TowerOfDoom` stays a known gap: it reads the name of the monster in cell r10 to name its
drop ("<name> Defeated"), and a stand-in's name would farm a drop that doesn't exist.

With 600 s of play every Lone Wolf ultra now ends but `ArmyPrismatasGoldFarm_LW`, the first draft
that waits on its partners' fight signals: having reached 100 Elemental Binding it helps until
every player has sent its ready signal (`allPlayersSignaled`). Each player sends that one for its
own goal, so partners copying the draft's own `SIGNAL` lines would answer it; other signals are
one seat's (player 4's Mystify, an owner's clear), where a copy would claim what no partner did.

**The bank.** The fake answered no bank move: `bankToInv` went nowhere, `inventoryHasSpaceFor` (an
item's JSON, never the same twice) read null, so no space, and `loadBank` got no answer, so each
`bank.load(true)` waited its 20 tries. CoreBots' `unbank` gave up ("Failed to unbank", 87 times a
run) and the Void bosses retried theirs until their budget. Now `bankToInv`, `bankFromInv` and
`bankSwapInv` move the item's stack between `world.bankinfo.items` and the inventory (the house for
a house item) and keep `iBankCount`; `loadBank` gets the server's `loadBank`; `inventoryHasSpaceFor`
answers as turu.swf does: a stack it adds to, a swap, or a free slot by `iBagSlots`, and room when
the game sorts its bag in category pools (`InvCat`), which count in a way the tape doesn't show.

Full run (2026-11-28), compared draft by draft: 37 drafts that ran to their budget now end, every
Void boss among them (each moves its Void Essence or Void Energy and stops where the account does:
no King's Echo, no SpellCrafting rank); none is worse (`other/LoreBowl` was cut at the 10 s real
cap under load; alone it ends in 6.6 s). Kills 9,857 (8,487 before), turn-ins 3,259 (2,944), no
error, no "Failed to unbank".

**Shops that sell outright.** The catalog knew only merge shops (`startBuyAllMerge`), so every
other shop a script bought from loaded empty ("Shop 1415 has no items loaded"): BLOD's Blinding
weapons, Yulgar's candle, the gold vouchers. `shop_catalog` now also reads every
`buyItem(<map>, <shop>, "<name>" or <ID>, ...)` across the scripts (the map a literal or
`bot.map.name`; `bot.shops.buyItem` names no shop), into the shop's `sold` items: free, no
material, a stack of 9999 (CoreBots stops when asked for more than the stack), and dropped when a
merge item of the shop has the same name, so it isn't listed twice. Names built at run time (a
template literal, an enum, an array the call loops over) are in `SHOP_EXTRAS`, each with where it
comes from; the run fails when the scan comes to read one of them itself, so the list can't go
stale. 634 shops, 434 items bought outright.

Full run (2026-11-28), compared draft by draft: purchases 473 in 168 drafts (353 in 89), lines
about an empty shop or a missing item 5 (41), no error. Five outcomes changed, all further:
`GravelynDoomFire` buys both items and ends; `WeaponReflection` and `YulgarsDualWieldMerge` buy the
Golden 8th Birthday Candle and go on to hunt and travel; `BuyAllGoldVouchers` buys its vouchers and
moves to its gold farm; `DarkScroll` buys what its steps need and is at step 8 at its budget
(it ended at 57.5 s before). Left: `KathoolDepths_LW` buys its Vigil but the fake equips nothing
("Vigil could not be equipped"); `FirePlaneWarMerge` and `CyseroMerge` buy their materials by
`req.name` from shops whose items the source doesn't name.

**Equipping.** The fake equipped nothing: the `equipItem` packet and `world.equipUseableItem` (a
potion, a scroll, Kathool's Vigil) left the item's `bEquip` as the tape had it, so every
`isEquipped` check after an equip failed ("Vigil could not be equipped. The fight cannot start.").
Now both put the inventory item on and take off what was in its slot (`sES`), as the client does on
the server's answer, keeping the tape's spelling of the flag; `unequipItem` takes it off.

Full run (2026-11-28), compared draft by draft: no "could not be equipped" left (6 before), no
error. `KathoolDepths_LW` equips its Vigil, fights and publishes COMPLETE; `ArmyNightmareCarnax_LW`
gets into its fight cycle; `0AllUltras_LW` spends longer on Ezrajal (30 s, 25 before) now that its
items go on, so its budget ends before the house step it stopped at; `other/LoreBowl` ended this
time (the 10 s real cap). Left: a used potion is "not verified after use", since the fake gives no
aura (`hasActiveAura`); the drafts log it and go on.

**The real-time cap.** A draft stopped by the 10 s cap before its budget played as far as the
machine let it: `other/LoreBowl` ended in one full run and was cut in the next (6.6 s alone, 10 s
beside nine others), so every run-to-run comparison had a draft or two to explain away. Timing the
fake's answers in `ThirdErrand` (cut at 23 s of play) put them at 0.2 s of its 10: the rest was the
engine's own work, in an unoptimized build, mostly reading the 127-item inventory as items (89 KB of
JSON, 1,056 times, each turned into items and handed to the script as JSON again). Optimizing
serde_json alone didn't move it (the item types' deserializers are turu_bot's own code).

The draft run now has a Cargo profile of its own, `draft` (the test profile at `opt-level = 2`,
debug assertions and overflow checks on, line tables only), and the nightly and "Changed drafts"
jobs run with `--cargo-profile draft`; it builds in about a minute and a half. The heavy drafts run
four to seven times faster (LoreBowl 1.5 s, KagesMerge 1.5 s, GoldenTicket 1.4 s), and a full run
takes 108 s (about 240 before). The report says which drafts the cap stopped and at what clock time
("cut at the real-time cap").

Full runs (2026-11-28) with 6 and with 12 drafts at once: the same outcome for every draft, and the
same as the last unoptimized run. Three still take over 5 s, all farm loops still farming at their
budget, so "running" either way: `ThirdErrand`, cut at 37 s every time (`CoreDarkon.thirdErrand`
stores the gear on every pass, as the C# does, and each pass reads the inventory several times), and
`CraggleRockREP` and `CragsGemMerge` (53,000 calls of `getMonsters` and `factions` polling; 4.6 s
alone, cut with 12 at once).

The first nightly run with the profile (GitHub's runner, 8 drafts at once on 4 cores, 8 minutes
with the build) passed with no error, but the cap stopped 8 drafts, `other/LoreBowl` among them at
the very 30.3 s it ends at locally (416 finished, 417 locally). Optimized, a draft is mostly busy
rather than waiting, so more drafts than cores only slows each one: the workflows now run one per
core (`DRAFT_JOBS=$(nproc)`).

**Potion auras.** CoreLoneWolf checks a potion worked by its aura after skill 5
(`hasActiveAura`), and the fake gave none, so every used potion was "not verified after use"
(skill 5 hit the target instead). Now `world.equipUseableItem` puts the item in the potion slot,
and skill 5 drinks it: one goes and its aura is on you for half an hour, in all four of turu.swf's
reads for you (`GetPlayerAura`, `GetAuraSnapshots`, `HasAnyActiveAura`, `GetAurasValue`), beside
what the tape answered. The time stamp is the wall clock's, as the engine reads auras. An aura is
named after its potion except for those in the run's `POTION_AURAS` (CoreLoneWolf's
`getPotionAuraName`: "Sage Tonic" gives "Sage"), which the run checks that file still names.

Full run (2026-11-28): the same outcome for every draft, no error, no "not verified after use"
(2 before); the potions log "applied". Kills 9,866 (9,870): skill 5 no longer hits.

**What you wear, read alone.** `ThirdErrand` still took 14 s of real time for its 60 s. Timing each
stage of its calls: the fake answered all 41,620 in 0.3 s; the rest was 13,345 reads of the whole
inventory (89 KB each, 1.2 GB in all), parsed into items (5 s), written for the script (4.7 s) and
parsed again in JS. Each read costs about 1 ms here, and 4 to 10 ms of the game's thread on a real
client. They came from `CoreAdvanced.gearStore`, which the loop calls on every pass (as the C#
does) and which read the inventory five times to find what you wear: once itself, once in each
of `currentClassEnh` and the cape, helm and weapon specials. The loop passes 2,668 times because
the fake's placeholder quest never takes the Nulgath's mask, so the hunt ends at once; in the game
it would kill each time.

`bot.inventory.equippedItems` reads only the items with `bEquip` set (turu.swf's
`selectArrayObjectsWhere`, as `player.currentClass` does), and `gearStore` and CoreAdvanced's
`currentClassEnh` and specials use it, falling back to the whole inventory filtered on Turu
releases without it (scripts must load in older releases). `ThirdErrand` takes 1.6 s, with the same
calls and the same progress; on a runtime without the member, 13.6 s and the same again. CoreBots' `setOptions` and `enhanceEquipped` still read the whole inventory, once a run
or a restore: the tapes recorded those reads, and a replay refuses one it wasn't given.

Full run (2026-11-28): the same outcome for every draft, no error, none cut by the real-time cap
(`ThirdErrand` before), in 87 to 97 s (108). Kills 9,866, as before. The slowest are
`CraggleRockREP` and `CragsGemMerge` (6 to 7 s).

**Pull requests:** CI's "Changed drafts" job (`ci.yml`) runs the drafts a pull request's scripts
change. `tools/drafts/changed.sh <base>` compares the scripts submodule's commit on the base branch
with the pull request's and prints `skip`, `DRAFT_FILTER=<paths>` or `DRAFT_EVERY=16`: the changed
drafts; the drafts importing a changed library outside `core/` (`ultraslw/CoreLoneWolf.ts` brings in
its ultras), or a sample when that is more than 60; a sample when anything under `core/` changed;
`skip` when no draft moved. Checked on this repo's recent submodule bumps: the Darkon, Gramiel and
Speaker fix gives those three drafts, the Lone Wolf Streamer Mode change (a library) its ultras, the
UltrasLW port (with Core helpers) the sample, and the Femme Cult farm fix (a script read through by
hand, not a draft) `skip`.

**Options per draft** (`DRAFT_OPTIONS` in `draft_smoke.rs`): drafts start with their options'
defaults, except for the values a draft can't start without. Each entry names the drafts (path
parts), the option, its value and why; it is set wherever a matching draft declares the name, in its
options or a group (`0AllUltras_LW` keeps its own under "Setup"), before Start, with
`bot.scripts.set_option_value` (saved to the draft's own data folder, below). An entry that none of the
drafts it matches declares fails the run, as `KNOWN_FAKE_GAPS` does. Today:

- `PrivateRoomNumber` 1001 for the Lone Wolf ultras (`ultraslw/`): `CoreLoneWolf` stops the bot
  unless it is 1001 to 99999, and it defaults to 0. That is 32 drafts; the other 2 in `ultraslw/`
  declare no room.
- A roster, `player1` "Questwalker" (the fake's player) and `player2` to `player7` made-up names,
  for those ultras and the two Army dailies that stop without one
  (`army/dailies/TheEncroachingShadows.ts`, `WrongTurnatVoidbuquerque.ts`, `CoreArmyLite`: fewer
  than 4 players). `CoreLoneWolf` wants every name it declares given, none twice, and the account
  among them.

With them alone, every Lone Wolf ultra got past its checks and then waited for its partners
("Waiting for Army players") until its budget.

**The Army's partners.** A draft runs alone, as the roster's first player, the one who leads; the
rest of its army is played by `Partners` in `draft_smoke.rs`, through a seam in the engine
(`bot.army.set_stand_in`, the trait `testing::ArmyStandIn`):

- It answers inside the draft's own `bot.army.appendLog`, on the script's thread and under the
  log's lock, so on the bot's clock. A thread answering in real time would be too late: the leader
  polls with `bot.sleep`, which on a virtual clock takes no time, and would play its whole budget
  before the first answer.
- `CoreLoneWolf`'s sync log: when the draft appends its own `READY` (after its `RESET`) or
  `ARRIVED` (after its `STEP`), each partner (`Wanderer2` to `Wanderer7`, the roster's names)
  appends the same line with its own name. So the leader writes `START` and `CONTINUE` and goes on.
  The lines are the draft's own, so they keep to its protocol version, session and step, and the
  leader ignores names off its roster. The leader checks only a token's form, so the partners'
  copies of its own token pass.
- `bot.army.barrier` (CoreArmySync's `WaitForArmy`, the Army dailies): the others are there.
- Not played: the signals one player sends another in a fight (`sendArmySignal`, `hasArmySignal`,
  38 waits), each ultra's own choreography; a draft that waits for one waits until its budget.
  (Since: the signals every player sends for its own part, "Signals every player sends", below.)

Each draft also runs on a data folder of its own (`Bot::with_paths`), so drafts that run at once
share no options file or army log: `0AllUltras_LW` syncs under its ultras' own log names, and a
collision would end one of them on "Army sync session was replaced", a clean stop the run would
pass. The full run got faster for it (156 s against 191 s).

Getting further showed that the run took any log line with " failed:" for a throw: 13 ultras
logged "Scroll of Enrage preparation failed: SpellCrafting rank 5 is required." before stopping
themselves. It now looks for the engine's own lines: `Script <file> failed:`, and a handler's or a
listener's throw (`bot/js/turu.ts` logs those and goes on). A full run printing every other line
with " failed:" found only those 13. One real throw:
`TheEncroachingShadows_LW` runs `VoidFlibbitiestgibbet_LW` as its child with six players, and the
child read `player7` from the parent's "Setup", which has none (C#'s `Config.Get` gives null, Turu's
refuses). Fixed in the script by reading it through `configOr`, as `UltraGeneral` was.

Now (2026-11-27) no ultra waits for its partners: they sync through their setup steps, and three
(Ezrajal, Engineer, Champion Drakath) and `0AllUltras_LW`'s first fight publish `COMPLETE`; the
others stop on what the account lacks (SpellCrafting rank 5 for the Scroll of Enrage, classes it
doesn't own: King's Echo, Dragon of Time, Chunin) or are still fighting at the budget. The two
Army dailies farm until their budget. All 1,623 drafts: no error, the one known gap.

**The budget, exactly.** The run looked at a draft's clock every 50 ms of real time, and a
virtual clock runs about 130 times faster: a draft played 60 to 66 s, more on a fast machine than
a slow one. So a throw a few seconds past the budget was caught or not by chance
(`good/blod/.../BlindingBroadswordofDestiny.ts` throws at 62 s: "running" in one run, a failure
in the next), and two drafts ended or were still running at it depending on how many ran at once.
Now the run takes part in the draft's clock (`bot.control.participate()`, before Start) and waits
until the budget with `wait_until`: the clock can't pass a participant's deadline before it looks,
so every draft stops at 60.0 s. It asks Stop while it still holds the clock, then lets go so the
stop handlers' waits can run. A ticker on a real-time thread (`notify` every 20 ms) wakes the wait
to see a draft that ended or the real-time cap. The report's clock time is read at the budget, not
after the stop handlers.

A throw now counts even when the draft was still running at its budget (it threw as the run was
stopping it), where "running" won before. A throw after Stop isn't one: the engine ends that run
as stopped (`run_error`: `bot.should_exit()`), as VibeSkua drops any exception once `StopScript`
set `_stoppedByScript`; a handler's or listener's throw is only counted when logged before Stop.
The same outcomes and clock times with 1 and 10 drafts at once (calls differ by 2 in one draft of
37). A few drafts that make 40,000 to 50,000 calls need about 9.5 s of real time for 60 s of play,
so with 10 at once they reach the real-time cap first ("running", with the clock's report). With
the exact budget the full run has fewer kills (8,290 against 9,223): drafts no longer play on past
60 s.

**Monsters no script names.** `story/TowerOfDoom.ts` (as the C#) joins `towerofdoom<n>` with
the floor built at run time and fights whatever stands in cell r10 (`mapMonsters.find(m => m.cell
=== "r10")`), farming "<its name> Defeated". The catalog reads monster names from the scripts'
calls, and none names floors 2, 3, 7 or 8, so the fake had no monster there and `mob!.name`
threw on floor 2. `MONSTER_EXTRAS` in the draft run now adds what a script finds without naming
it: each of those floors' boss, the one monster of its kind on the floor's page of the AQW wiki
(aqwwiki.wikidot.com, "Tower of Doom (n)"): Dread Arradia, Dread Moganth, Dread Warrior, Dread
Avatar. Other scripts name the other floors' bosses (Dread Klunk, Creel, Dread Terror, Dread Fang,
Slugbutter). On floor 4 the fake finds Dread Stranglerfish, the only monster scripts name there,
where the game has Dread Kathool. The fake drops whatever the draft asks for, so the run would get
through with any name; the real names make a report read like the game. Like `SHOP_EXTRAS`, the
run fails once the source names one of them itself. `KNOWN_FAKE_GAPS` is empty now.

Full run (2026-11-28), compared draft by draft, kills per draft included: the same outcome for
every draft but `TowerOfDoom` (known before, now running: floors 1 to 6 done, fighting Dread
Warrior at its budget, 6 kills where it had 1), no error. (One earlier "before" run counted 1,258
drafts with kills, one more than the runs after it: noise, gone in the per-draft count.)

**Signals every player sends.** `ArmyPrismatasGoldFarm_LW` was the one draft still waiting on
its partners: after 100 Elemental Binding it sends `CYCLE_<n>_BINDING_READY` and helps until every
player has (`allPlayersSignaled`), and its cycle has two more gates like it,
`CYCLE_<n>_CURRENCY_COMPLETE` and `CYCLE_<n>_COMPLETE`. Each player sends those for its own goal,
so partners sending them when the draft does is what an army that got there with it would do.
`SHARED_SIGNALS` in the run lists them by draft, written as the source writes them
(``CYCLE_${farmCycle}_COMPLETE``, each `${...}` matching any name), and `Partners` (now one per
draft) appends each partner's copy of the draft's own `SIGNAL` line under the same lock, as it does
`READY` and `ARRIVED`. The other signals stay unplayed: one player's own (player 4's Mystify, an
owner's clear) or a failure, where a copy would claim what no partner did. A listed signal the
source doesn't write any more fails the run. Greatblade's `GREATBLADE_READY` / `RITE_READY` and
Voidbuquerque's `<phase>_ESSENCE_READY` are gates of the same kind, left out until a draft is seen
waiting on one.

With 600 s of play it now gets through cycle 1's gate and ends by itself at 151 s, on "Elemental
Binding failed to sell": the fake answers no sale. Full run at 60 s (2026-11-28), kills per draft
included: no outcome or kill count changed (the gate comes after 60 s), no error.

**Sales.** The fake answered no `sellItem` packet, so every `Core.sellItem` retried five times
and gave up ("Elemental Binding failed to sell", "Blinding Light Fragments failed to sell"). Now a
sale takes up to the quantity from the inventory item and answers as the server does (`sellItem`,
with `iQty` sold and `iQtyNow` left), so the bot hears it (`bot.wait.forItemSell`); an item not
held gets no answer. The gold stays as it was (`intAmount` 0): no tape has a sale's price, and the
fake doesn't guess one. The report's `progress` line counts sales.

With 600 s of play `ArmyPrismatasGoldFarm_LW` sells its 100 bindings at the end of cycle 1 and is
farming cycle 2 at its budget. Full run at 60 s (2026-11-28), kills per draft included: 5 sales in
5 drafts, no outcome changed, no error; `good/blod/FindingFragments.ts` sells its fragments and
goes on to farm (9 kills, 0 before).

**Buys by `req.name`.** `FirePlaneWarMerge` and `CyseroMerge` stopped on an empty shop ("Shop 2007
has no items loaded"): they buy a material from a second shop as `buyItem("fireplanewar", 2007,
req.name, quant)`, which the shop scan skipped, having no name to read. 112 buys in the merge
scripts are written so, each in a `findIngredients` case, where `req.name` is the case's label:
`case "ShadowFlame Flamberge":`, or one of the labels stacked on it (CyseroMerge's `case "Staked
Steak":` falls through to `case "Basic Wooden Stake":`). The scan now stocks the shop with those
labels (none under a `default:`; a buy under no case would be a gap line, and there are none).
634 shops to 666, 434 items bought outright to 590.

Full run (2026-11-28), compared draft by draft (kills and purchases): purchases 521 in 174 drafts
(473 in 168), no outcome changed, no error. Eight drafts buy where they found an empty shop: Cysero
its stakes, FirePlaneWar its flamberges and harps (11, and farms its embers), the two Naval Top
Hat merges 15 and 16 (where they had hunted for one kill), FireWar, Mogloween, and the Darkwar and
Nation war chests.

**Real quests.** A quest a draft loaded was a placeholder: one temporary "Item for quest <n>" to
turn in and one "Reward of quest <n>". A script hunting a real item for it never had that item
taken: `ThirdErrand`'s loop (hunt Nulgath's Mask, let the registered quest turn it in for a
Darkon's Receipt) found the mask held and passed 2,668 times in 60 s without a kill. Four things
were in the way, each found by tracing that one draft:

- **The quest's items.** VibeSkua's quest cache (`QuestData.json`, 19 MB, the format Tools >
  Loader reads) has every quest's requirements and rewards. `tools/drafts/quests.py` cuts it to
  ID, name, requirements and rewards (`ItemID`, `sName`, `iQty`, `iStk`, `bTemp`), every quest,
  gzipped: `bot/tests/world/quests.json.gz`, 10,345 quests, 402 KB, written the same way for the
  same input (the owner chose a committed file over the local cache or a download). The fake gives
  a quest it loads the real name, requirements and rewards, and keeps the placeholder slot (the
  quest's ID at value 1: unlocked, not done). A quest with nothing to take or give (a chain quest)
  is that too: a placeholder requirement stopped `1DoomwoodForest` at quest 1089. A quest not in
  the file stays a placeholder. A turn-in takes every requirement, temporary or not, of what you
  hold; it still always goes through.
- **The items' identity.** A kill dropped what the script asked for under the script's spelling
  and an ID made from it, temporary when asked of the temporary inventory: "Nulgath's mask"
  (small m), temporary, never the quest's item 52926. Now an item a quest names drops as that
  item (its ID, its spelling, temporary or not), and a merge shop's material or an item bought by
  name takes that ID too, so a merge's check by ID still matches. `bTemp: 0` read as temporary
  (only a JSON bool or `1` counted); fixed in `sim::requirements`.
- **The status.** The engine turns in a registered quest only when `world.questTree.<id>.status`
  is `"c"`, which the client sets once you hold everything; the fake never set one. It now gives
  each read of a quest the client's status: `"p"` in progress, `"c"` in progress with every item
  held, none otherwise.
- **The Quest Thread's clock and packet.** Its 2 s accept and 3 s turn-in cooldowns were real
  `Instant`s: on a virtual clock (60 s in about a second) a quest stayed "just accepted" to the end.
  They are on the bot's clock now (`api/quests.rs`; production's clock is real, so nothing changes
  there). And it turns in by packet (`tryQuestComplete`), which the fake didn't handle.

`ThirdErrand` now kills Nulgath, turns the mask in and goes again: 13 kills and 14 turn-ins in its
60 s, 4,700 calls (41,600) in 0.2 s of real time (1.4 s).

Full run (2026-11-28), compared draft by draft: kills 9,880 to 11,505, quests turned in 3,274 (915
drafts) to 4,379 (1,089), purchases 521 to 630, no error. 315 drafts kill more, 118 fewer (they
buy, skip or finish instead). 58 outcomes changed, 29 each way. The newly finished end properly
(a merge's last item, "all rewards gathered", a story's last quest) or on the account (an owned
reward skips a quest, a full house inventory) or a monster the catalog lacks on a path reached
only now (`ArkariesMerge`'s Hollowborn Wyvern). The newly running ones had finished on
placeholders (a story turning in placeholder quests, a reward farm ending on "Reward of quest
7715") and do the real quests now. The run takes 140 s (90 s): 9.2 million calls (5.2), the same
time per call. One draft is cut by the real-time cap: `SunkenTreasureQuestRewards` reaches its
`toBank` of 26 real rewards every 5 loops, and the fake answers no bank slots (`iBankSlots`,
`iBankCount` null), so each finds the bank full after reading the whole inventory and house (8.4 s
alone, 10 s beside eleven others).

**Slot counts from the login.** The fake answered null for `world.myAvatar.objData.iBankSlots`
and `world.myAvatar.iBankCount`: neither was read on the tape. The slot counts reach a tape only
in the server's `initUserData` packet, which the client copies into `objData`; the bank count is
the bank's items that take a slot. So CoreBots' `toBank` found the bank full and, every 5 loops,
read the whole inventory and house for each of `SunkenTreasureQuestRewards`' 26 real rewards to
say so (8.4 s alone, cut at the real-time cap beside eleven others). The fake now takes the slot
counts (`iBagSlots`, `iBankSlots`, `iHouseSlots`, ...) from the tape's last `initUserData` and
counts `iBankCount` from the bank the tape read, leaving out AC items (which take no slot, here
482 of 517, so 35 of 120 slots used), wherever the tape has no read of its own; a bank move keeps
the count, AC items again left out. Only the slot counts: seeding every `objData` field gave the
fake a `CharID`, and 22 badge drafts fetched their badges from account.aq.com
(`player.webBadges`, refused with 429) until it was taken out.

Full run (2026-11-28), compared draft by draft: no error, none cut by the real-time cap (one
before), one outcome changed: `GoatRep` buys and goes on to its quest where it stopped on a full
house. `SunkenTreasureQuestRewards` banks its rewards and plays its 60 s in 5.9 s beside the
others. The run takes 133 s.

**No network.** That fetch went out because nothing stopped it. The run now sets `HTTP_PROXY`,
`HTTPS_PROXY` and `ALL_PROXY` to a listener of its own on 127.0.0.1 before it starts a bot;
reqwest builds every client with the system's proxies, and no client in the engine opts out
(`.no_proxy()`), so each request reaches the listener, which notes its first line
(`CONNECT account.aq.com:443 HTTP/1.1`) and answers 403. Nothing leaves the machine, and the run
fails on any request (the report lists them under "network requests (refused)"), before it
looks at the drafts' errors, which such a request usually causes. Checked by giving the fake a
`CharID` again: `StoneCold` asked for its badges, the proxy refused it, the run failed. Full run
(2026-11-28): no request, no outcome changed.

**Not done:** the first nightly run and the first "Changed drafts" run on GitHub; the fight
signals between partners.

## Decision 2: the virtual clock

`ScriptControl` (`bot/src/control.rs`) keeps the bot's clock: `ScriptControl::now` gives a
`ClockTime` (a type of its own, so the compiler finds every place that mixed it with a real
`Instant`). It is real time unless a test calls `set_virtual` before the script starts
(`ReplayOptions::virtual_clock`, the draft run). Virtual time doesn't pass by itself: it jumps to
the earliest wake-up when every *participant* waits on the clock. Participants are the threads that
run the script (the script thread, its helper loops through `Worker::start`, Auto) and a replay's
own thread; the background timer, Butler, the monitor and the test run in real time beside them
(their reads aren't checked by a replay, their sends are rare or unchecked).

- **The invariant:** a participant counts as running from the moment anything wakes it (a time
  jump, a topic firing, Stop, Pause, `notify`) until it decides to wait again; whoever wakes it
  counts it, under the one lock (`ScriptControl`'s own), so time never jumps past a thread about to
  act. A thread is counted from its spawn (`participate_for_new_thread`), so time can't jump before
  it runs. `control::tests::a_woken_waiter_runs_before_time_jumps_on` (50 rounds) fails at once
  without it.
- **On the clock:** `sleep`, `sleep_until` and the new `wait_until` (the waits' tries and
  deadlines in `api/wait.rs`), `bot.sleep` and the handlers' due times, `nap` (a worker's cancel
  wakes it), the relogin's waits (`Ctx::sleep`, the server list and world timeouts), the shared
  `snapshot` reads (`SHARED_READ`), the quest, hunt and shop timestamps (`GameState`), a script's
  `Date.now()` (replaced when the clock is virtual), and the replay host's pacing, its thread and
  its stall check.
- **A call costs a millisecond** (`Flash::call_host`, `ScriptControl::spend`): about what it takes
  the player's thread in the game. Without it a loop that polls the game without sleeping (a hunt
  with no monster available, checking the inventory again and again) held the time still until
  the real cap.
- **Found on the way:** real-time deadlines around clock sleeps spin through instant sleeps (the
  relogin's `Ctx::sleep` ran 10 virtual seconds in 100 real milliseconds and tripped the stall
  check), and real-time caches go stale on no time (`SHARED_READ` served one "not loaded"
  `snapshot` to 300 tries). Each was moved to the clock.
- **The real clock is unchanged:** every function above reads the real clock when it isn't
  virtual. The tests that measure real timing (`ensure_complete::turn_ins_keep_action_delay_apart`,
  `event_waits`) keep doing so.

**What it changed:** every committed tape replays on it, and `chute_quest` on the real clock too,
so that path stays checked (it passes on both). CoreStory went from 116 s to 1.5 s, the
merge tape from 49 s to 1.8 s, the kill farm from 46 s to 1.6 s, the bank, enhancement and
relogin tapes to 1 to 2 s; the CoreStory test's nextest override is gone. In the draft run a
draft reaches about a minute of play in a second or two: the Doomwood story drafts made about
2,400 calls and 70 s of play in under a second, where 8 real seconds gave about 200.

## Phases

No time estimates: each phase ends when its "Done when" holds.

| Phase | What | Done when |
|---|---|---|
| **0. Spike** | Done (above): drafts against a do-nothing game. | Findings written here. |
| **1. Recorder** | The tape format, the recorder at the three entry points, the writer thread, redaction, `TURU_TAPE` / `--record-tape`, HEADLESS.md. | A headless farmrun on a quiet server writes a tape. Its size per hour is measured. A test with a fake login finds no secret in it. Recording costs no measurable player time in `/debug/perf`. |
| **2. Scrubber and replay** | `tape::scrub`, `ReplayHost`, strict mode, the failure message, `bot/tests/replay.rs` with the first tape (a quest turn-in loop, like `ensure_complete.rs`'s, recorded for real). | CI replays it. Changing the quest ID the script sends makes it fail with a message that names both IDs. The scrubbed tape holds no name from the recording account. |
| **3. Core flows on tape** | One tape each, in this order: a merge buy (SynderesMerge), `enhanceItem`, bank moves, CoreStory's `mapItemQuest` then `killQuest`, a relogin on a quiet server, then a kill farm with drops (the first with busy background threads, which settles decision 7). | Each replays in CI, and its "unverified in game" line in STATUS.md is rewritten to point at its tape. |
| **4. World fake and draft smoke** | `WorldFake` seeded from a phase 3 tape; `draft_smoke.rs` (one test with workers, its time limit lifted in `.config/nextest.toml`); the nightly workflow; pull requests run only the changed scripts. | Every draft runs nightly. The first night's failures are sorted into script fixes (in `muktiarafi/turu-scripts`) and fake gaps. The time per draft is recorded here. |
| **5. Recording for bug reports** (optional) | Diagnostics > Record Session (both shells), scrubbing on save. | A user can attach a scrubbed tape to an issue, and a developer can replay it. |

Phases 1 and 2 are the core of it. Phase 3 is where the value accrues, and it grows one tape at
a time with no further engine work. Phase 4 can start after the first phase 3 tape.

## Decisions to make

1. **Where tapes live.** An hour of farming may be several MB compressed (phase 1 measures
   it). Options: in the repo under `bot/tests/tapes/`, kept short (a few minutes each); Git LFS;
   or a repo of their own fetched by the test. Short tapes in the repo are the default
   suggestion.
2. **A virtual clock.** Settled (2026-11-27): a fully virtual clock in `ScriptControl`, for
   replays and the draft run ("Decision 2: the virtual clock").
3. **Which account records.** Tapes come from real runs. They need a test character that may
   be renamed in fixtures, run on a quiet server (never Twilly, Artix or Alteon). The emulator's
   tabs are off limits (CLAUDE.md, "standing requests").
4. **Comparing with the C#.** Wrong-but-valid drafts would be caught by comparing a draft's
   sends with VibeSkua's for the same script on the same tape. VibeSkua runs only on Windows and
   has no recorder. Its Logger's packet log for one run of the C# script could serve as the
   expected sends, with the reads left uncompared. Worth a spike once phase 2 exists.
5. **Old tapes after turu.swf changes.** A tape records `hostInfo`'s version. Replay refuses a
   tape whose host major version differs, and the fix is to record it again. The alternative,
   translating old answers, isn't worth it.
6. **Shadow mode offline.** EVENT_WAITS phase 4 compares packet state with Flash reads in game.
   A tape has both, so the comparison can run offline over every tape. Decide there whether it
   replaces the in-game shadow switch or comes before it.

7. **How strict to be about background threads in combat.** Settled on the first combat tape
   (phase 3): the skill timer's sends are unchecked, counted; other threads keep their order.

## Risks

- **Brittleness.** A replay fails on any change to a script's sends, including deliberate
  ones. The fix is to record the tape again, which needs the game. Keep tapes short and focused
  so recording again is cheap, and use the noise table rather than loose matching.
- **The world fake becomes a second game.** It is easy to keep adding rules. Each rule should
  exist because a draft needed it to get past setup, and the fake's answers come from tapes, not
  from guessing.
- **Secrets in fixtures.** Redaction at write time, the scrubbed mark, and a CI check that greps
  committed tapes for the login packet's fields.
