# Design brief: Turu Monitor & Control

Status: **approved by the owner (2026-12-20); M0 to M6 built** (`monitor_ui/` → `bot/assets/monitor/dist/`, `DESIGN.md`). The UI for
`docs/MONITOR_CONTROL_PROPOSAL.md`. Where the two differ, "Changes to the proposal" below lists it.

Sketches (static, made-up data), in `.impeccable/mocks/monitor-control/`:

| Screen | File |
|---|---|
| Desktop, a bot just opened (Overview), light | `desktop-overview-light.html` / `.png` |
| Desktop, a bot's Control open, light | `desktop-control-light.html` / `.png` |
| Desktop, the Vault open, dark, with the "Stop and equip?" question | `desktop-vault-dark.html` / `.png` |
| Phone, the fleet | `phone-fleet.html` / `.png` |
| Phone, a bot just opened (Overview) | `phone-overview.html` / `.png` |
| Phone, a bot's Control open | `phone-bot.html` / `.png` |

`desktop-control-light` is the card the owner picked on the decision page (2026-12-20, "The Official
Guide", Impeccable's pick, `seed:8085916ba8220ecc`), with three changes: Restart is cobalt, the skill
buttons show names instead of cooldowns, and Overview and Log have their own colours. Character and
skill names are made up.

## Job

Players leave several bots running, often overnight, and check in from a phone or a second screen.
They arrive with one question: is everything still farming? Then they fix what isn't, or change
what one bot or many are doing, without walking to the PC.

It works when trouble is the first thing read, any bot is one click away, and everything
VibeSkua's phone controller did can be done from there. It is a working tool: scanning speed and
familiar controls come before expression.

Decided with the owner: the page opens on the fleet; desktop and phone are two layouts, each
composed for its screen; one Allow Control switch, with Allow Raw Packets as the only separate one.

## Direction: The Official Guide

Boxed-game strategy guides gave each chapter a colour and cut its tab into the page edge, so a
thumb found the right page. Here each work area has a colour, and opening one floods the bot's
header with it. You know where you are before reading a word. It replaces Nila (the indigo batik
look) completely.

**The signature is the index:** six coloured tabs down the workspace's right edge on desktop, the
same six in the same order along the bottom on a phone.

| Area | Band (white text) | On dark, as text | White on the band |
|---|---|---|---|
| The fleet | cobalt `#2350d8` | `#8ea8ff` | 6.5:1 |
| Overview | ink `#141b34` (dark theme: `#2a3252`) | `#eceffa` | 17:1 |
| Control | magenta `#b3238a` | `#f08fd0` | 6.0:1 |
| Vault | teal `#0b7f8c` | `#5cc7d2` | 4.7:1 |
| Scripts | violet `#5b3cc4` | `#b7a3ff` | 7.3:1 |
| Chat | slate `#3d4a73` | `#b3bfe6` | 8.7:1 |
| Log | grey `#666e86` | `#c3c8da` | 5.1:1 |

Rules that keep this readable:

1. **Section colour says where you are.** It fills the header band and the tab, and colours the
   section's headings, its filled button, its switches and the open bot's row. Nothing else.
2. **State colour says how a bot is.** Green, amber and red are never section colours, and always
   come with a word. Light: `#1a7648`, `#8a5000`, `#c6281c`. Dark: `#5ccb91`, `#f2b54a`, `#ff8177`.
3. **Fleet-level buttons stay cobalt**, whatever section is open beside them: Restart in "Needs
   you" doesn't turn magenta.
4. **One filled button per row or question.** Stop is red and outlined, or red on white on a band.
5. **Flat.** Surfaces separate by tone and 1px lines. Only menus, dialogs, toasts and the
   selection bar cast a shadow.

Type is Archivo, one variable font: wider and heavier for the bot's name and section headings,
normal width for everything else, tabular figures. 12px at the smallest, 13px for rows, 18px for
section headings, 32px for the open bot's name (24px on a phone). Turu embeds and serves it (Latin
subset, SIL Open Font License, its licence shipped along); names in other scripts fall back to
system fonts. The index labels use its narrower width, so six fit at 12px on a 360px phone. If the subset costs too much size, system fonts replace it and the rest stands.

Both themes follow the system. Dark is composed, not inverted: the bands keep their colours, the
page is `#0f1322` with panels `#181d31`.

## Structure

Two levels, never mixed in one menu:

* **The fleet:** Bots, Launch, Army Queue, Butler, Machines. Across the top on desktop, along the
  bottom on a phone.
* **One bot:** Overview, Control, Vault, Scripts, Chat, Log. The coloured index.

So no tab ever has to say "pick a bot first".

### Desktop (1180px and wider)

* **No bot open:** the roster has the full width, with Map and HP/MP columns added.
* **A bot open:** the roster narrows to Status, Character, Script, Last hour and Gold/h on the
  left; the workspace takes the right, slightly wider. Each side scrolls on its own. A click on
  another row swaps the bot and **keeps the open section**, so comparing five bags is five clicks.
* A bot opens on **Overview** the first time, then on the section last used.
* Esc or ✕ closes the workspace and returns focus to the row.

### Between (760 to 1179px)

One at a time: the workspace covers the roster, with Back. The index stays on the right edge.

### Phone (below 760px, down to 360px)

* The fleet is a list: state, name and script on the left, the last hour and gold/h on the right.
* A bot opens as its own full-screen page. The fleet's bar gives way to the bot's index. The name
  in the header opens a switcher to the other bots, trouble first.
* **The run strip** sits above the index on every section: the script, its time, Pause and Stop.
  On desktop it is the header's second line.
* Every target is at least 44px. Nothing depends on hover.

The address names the bot and the section (`#/bot/<id>/vault`), so the phone's Back, reload and
bookmarks work. It shares the fragment with the pairing link's `#key=`, which is read and removed
first, as now.

## Screens

### Bots

1. **Needs you**: worst first, one line and one fixing button each. With nothing wrong it is one
   quiet line: "All 9 bots are fine."
2. **Filter**, the Status / Accounts / Totals views (today's other tables), and on a phone, Select.
3. **The roster**, grouped by machine, each group's heading carrying CPU and free memory. Columns
   never move; figures change in place. Headings sort, within each machine. Today's Scripts table
   is this roster now; Accounts and Totals stay as sortable tables.

**Last hour** is a line of kills per two minutes against the bot's own best, since the question it
answers is "did this one change?"; Gold/h compares bots. Events mark it: drops, deaths, relogins,
errors. The hub keeps kills, gold, XP and drops per minute for six hours, and the state stream
carries 30 small numbers per bot (`hour`), so a phone just opened shows the whole hour. For that,
local tabs are read every 30 s while the page is served and nobody watches (before M0 they weren't
read at all then).

**New: "No gains 24 min".** A running script that gains no kills, gold, XP or drops for 20 minutes
goes amber and joins "Needs you", with Open log. It is the failure people find in the morning, and
today's page shows it as a healthy "Running". The hub works it out from the same points and sends
`stalledSince`, so every device agrees, and notifications can use it. Some scripts do wait on purpose, so each bot can mute
it, and 20 minutes is a starting value to tune.

**Selecting several** shows a bar over the list's foot: Start, Stop, Load script, and More (Relogin,
Join map, Go to player, Auto Attack, Equip loadout, Headless, Lag Killer). Each button counts the
bots it applies to. Quick picks: all, this machine, this group. The bar then becomes the command's
progress: bots listed, each ticked off as it answers, failures kept with their reason and a Retry.
There is no "broadcast everything" switch.

### A bot

| Section | Holds | Reads when opened |
|---|---|---|
| **Overview** | HP, MP and target; the last hour, large, with a switch to six hours; this run's gains; counters; map, server, level, gold; its process | the live state; history |
| **Control** | *Move*: join map with cell and pad, go to player, house, rest. *Fight*: target HP, monster list, attack, hunt, cancel target, leave combat, the five skill buttons. *Game options*: five daily switches, then ten more. Relogin and Log out last | `/map`, `/game/options`, the skill bar |
| **Vault** | *Bag, Bank, Drops, Quests*, each tab with its count. Loadouts above the bag. Search, sort, category chips; buttons on the row | `/inventory`, `/gear`, `/drops`, `/quests`, `/loadouts` |
| **Scripts** | The loaded script with Change script; its Script Options; the Scheduler's playlist | `/script/options`, `/scheduler` |
| **Chat** | The feed and a composer with Zone, Party, Guild, Whisper | the chat stream |
| **Log** | Events, Script log, Debug log, with Copy | the log stream |

**Search Scripts** is one picker used everywhere a script is chosen (a bot, a selection, the
playlist, an Army Queue step), as the owner's rule asks: search, category, status, sort, and Load
or Load and start. A panel on desktop, a full page on a phone. It says for how many bots it picks.

**The bot's More menu:** Show on PC, Restart client, Close, Mute notifications, Forget.

**Skill buttons** show the slot's number and the skill's name; an empty slot is disabled. The numbers
are the engine's and Skua's: 1 to 4 are the class's skills, 5 the potion. Auto Attack is slot 0 and
isn't among them: Attack covers it. A tap that doesn't fire says why under the row and goes away after
a few seconds: "Radiant Guard isn't ready yet", "No target", "Not enough mana".

* There is no countdown, as in VibeSkua's controller. It would mean asking the game again and again
  while Control is open, it would run late on a remote machine, and a running script casts too.
* M2 needs a small read for the bar (`world.actions.active`: slot, name, mana cost), since `GET /skills`
  lists the saved skill sets, not this. It is read when Control opens and again when the class changes.
* The skill command answers whether the skill was used (`useSkill` returns it) and, if not, the
  reason. VibeSkua's answers "Used skill" either way.

**Control as built** (M2) differs from the sketches in these: the fields have labels above them; on a
phone, Jump or Join comes after the cell and the pad it goes with, not beside the map; Leave combat,
Auto Attack and Auto Hunt are buttons of their own; and the cell is a list only for the map the bot
is in, since another map's cells aren't known until it's there.

**Vault as built** (M3) differs from the sketch in these: the loadouts are in a row per source
(the account's, the army's, CoreBots' roles), and the one that's worn is a label with a check; on a
quest, Turn in appears once it's ready, and a quest that gives one of several things asks which in
its row; a bank that wasn't loaded this session shows what Turu wrote down of it (what can be worn,
no amounts) with its age and Load bank.

Details a builder should not have to guess:

* **Drops** lists what waits on the ground, with Pick up, Pick up all and Reject all; temporary items
  follow under their own heading.
* **Quests** has an "Accept a quest by ID" field. It looks the ID up in the game's quest data first and
  shows the quest's name to confirm: AQW disconnects an account that asks for an ID that doesn't exist.
* **Raw packet** is a closed group at the end of Control, there only with Allow Raw Packets on.

**The top bar's menu** (beside the bell; on a phone, under the title) holds what is needed rarely:
the monitor key, streamer mode, Turu's version and uptime, and Recent commands, a log of what this
page sent, what each bot answered and when the connection dropped, with Copy for a bug report. A new
version shows as a chip in the bar itself.

### Launch, Army Queue, Butler, Machines

* **Launch:** saved groups, then accounts, with who is already online. Launch, or Launch group with
  its count. Names only: passwords never leave the host's keychain.
* **Army Queue:** the steps in order with each member's status, the script per step, presets, and
  Start, Pause, Stop.
* **Butler:** the online accounts and whom they follow; Summon, Release, and both for all. An
  account that can't be summoned says why.
* **Machines:** CPU, memory, container limits and each Turu process with its hour, moved here from
  the roster's expanding strips.

### Notifications

The bell opens them: a switch for this device, Send a test, what to be told about (script stopped
or failed, no gains, death, disconnected, item dropped, machine trouble), and muted bots.

The panel must be honest about their limits, which it checks for and states:

* **They come from the open page.** With the page closed, or a phone locked long enough to suspend it,
  nothing arrives. Alerts on a locked phone would need Web Push, which goes through Google's, Apple's or
  Mozilla's servers; that is a decision of its own, not part of this.
* **They need HTTPS or localhost.** On a plain LAN address the panel says so and points to Tailscale
  Serve, instead of showing a switch that does nothing. Installing the page as an app has the same need.
* **On a phone** Chrome shows them only through a service worker, and iPhones only once the page is on
  the Home Screen.

## States

| When | What shows |
|---|---|
| First load | The page's frame with row placeholders; a section opening shows its own, never the whole page's |
| Key missing or wrong | Today's notice and key field, in place of the content; the menu opens the same field later |
| No bots | What to do: open a game tab, start an Army, or make another machine report here |
| Connection lost | "Reconnecting" in the top bar; figures stay, dimmed, with their age |
| Command sent | The button holds a spinner and its width. After 3 s it reads "Waiting for vps-1": a remote machine can take up to two minutes |
| Command failed | The reason beside what was pressed; a toast only for bots not on screen |
| A script runs, and gear or the bank is asked for | The question opens in the row: "Stop the script and equip Void Highlord?" with Cancel, and Stop and equip |
| Bank never loaded | "Load bank", and why it isn't there yet |
| Bank loaded earlier | Its age on the tab ("2 h ago") and Reload |
| Chat not available | "This bot's host can't read chat", with no composer |
| Allow Control off | Everything readable stays. Controls are replaced by one line naming the switch in Turu's Options |
| One machine refuses commands (its Accept Commands is off) | Only its bots become read-only, with the reason. Its reports don't carry this yet; they need to |
| The host can't do it (headless, older Turu) | The action isn't shown; a whole section says in one line why it's empty |
| Bot offline | Overview and events from its last run; Control and Vault say when it was last seen |
| Streamer mode | Names, gold, rooms, chat senders and whisper targets blur, in notifications too |

Ask first only for what is hard to undo: stopping a script, logging out, closing a client,
rejecting all drops, abandoning a quest, clearing a playlist, and any command for several bots.
Joining, attacking, equipping and switches act at once.

## Sizes to design for

1 to 60 bots on 1 to 6 machines (usually 3 to 10 on 1 or 2); bags to 300 items and banks beyond
1,000; about 1,900 scripts in search; script names to 60 characters, cut with an ellipsis and full
in the header. Long lists draw only what is on screen.

## Constraints for the builder

* Served by Turu, works with no internet: no CDN, no outside font. The font needs `font-src 'self'`
  in the page's security policy.
* With the proposal's strict `style-src 'self'`, `style="..."` in generated markup is blocked. Bar
  widths go through SVG attributes or `element.style` in script.
* Live updates patch cells in place, so focus, scroll, selection and half-typed text survive. The
  page never polls a section that isn't open.
* Keyboard: `/` focuses the filter, arrows move through the roster, Enter opens, Esc closes.
  Sections are real tabs. Colour is never the only signal.
* Motion: the band changes colour in 150 ms and the workspace slides in once; with reduced motion
  both just appear.
* Relogin offers the bot's own Relogin Server or a quiet one, never a crowded one.

## Checking a change

After any change to `monitor_ui/` (rebuild into `bot/assets/monitor/dist/` first with `cd monitor_ui && npm run build`), run Impeccable's detector on the page as it's drawn:

```bash
node tools/monitor/detect.mjs
```

It builds and starts the demo (made-up bots, no game, no account), opens it in a headless Chrome of
its own with an empty profile, and scans every view at 1440 and 390 px, light and dark; it stops
both at the end. `node tools/monitor/detect.mjs picker question` does only the views with those
names; `--sizes=360x800,1000x800`, `--bot=Kestrelle` and `--demo=--locked` (or `--older`,
`--read-only`) look at other widths, bots and machines. Needs Node 22, Chrome (`CHROME=<binary>` for another) and the Impeccable skill.

* **Read the list, not only the exit code.** Contrast is an *advisory* in Impeccable, whose own
  exit code stays 0 with it. The tool exits 2 for any finding its `ACCEPTED` list doesn't name.
  Fix what it finds; add to `ACCEPTED`, with the reason, only what is the design.
* **Look at the pictures** in `tools/monitor/out/`, one per view beside its JSON (each run clears
  the folder first). The detector doesn't judge whether a view looks right, and a finding can go
  without being fixed: `text-wrap: pretty` ended one about a word alone on its line, and the word
  was still alone (`balance` moved it).
* **A new section, panel or question is a new view**: add it to `VIEWS` with the clicks that open
  it. What isn't opened isn't scanned: the green on a selected row was too pale (4.3:1) until a
  selected row was looked at.
* **Not `impeccable detect <url>`**: it gives up after 30 s ("Navigation timeout"), probably since
  the page's live updates keep a request open. The tool uses `--cdp`, which scans a page that is
  already open, so the picker and its question can be opened first.
* **Not `impeccable detect <files>` alone**: the page's `/assets/style.css` isn't found from the
  file, so contrast and sizes go unchecked and the headings are reported wrongly.

What the page notifies of (along with chat, router, model, control, vault, and fleet helpers) has its own unit tests, without a page: `cd monitor_ui && npm test`
(in CI). The demo's `--eventful` makes something to be told of happen every 8 seconds.

It looks at the demo's data only: long names, a locked-down machine and the keyboard are still
checked by hand.

## Changes to the proposal

1. **Nila goes.** "Keep the Nila Design System" no longer holds; `DESIGN.md` is rewritten from the
   finished page, not before.
2. **The phone layout moves from M6 to M0.** Both layouts share one structure, so adding the phone
   last would mean building the page twice.
3. **The phone's bar is split by level**, instead of mixing Bots and Fleet with Control and Vault.
4. **Six sections, not seven.** Activity's events join Log, its history joins Overview.
5. **"No gains" and the true last hour are new**, and belong in M0: a small addition to the state
   stream, and a reading every 30 s while nobody watches.
6. **Notifications (M4) reach only an open page**, so they don't equal VibeSkua's Android alerts on a
   locked phone.
7. **Decision 2 is settled:** one Allow Control switch, account launching included. Its text in
   Options should name that, because today's switch is on by default and covers much less.
8. **Decision 3 is settled:** raw packets behind their own switch, off by default.

## Assumptions approved with the design

Stated as assumptions when the owner approved, with no objection; say so before building if one is wrong.

* **The name:** Turu Monitor & Control.
* **The order:** M0 (with the new page and phone layout), M1, M2, then M3 to M6.
* **Allow Control after an update.** Someone who left it on agreed to start and stop. So
  Turu asks once, on the host, before the new powers (launching, gear, chat) apply. Changed by the
  owner on 2026-12-20: no question for gear, the bank, drops and quests, and M4 took the same for chat. A loaded script could do
  all of that already, and without a window nobody would see it. The release notes say it instead.
