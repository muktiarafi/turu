---
name: Turu Monitor & Control
description: The web page Turu serves itself, for checking on bots left running and steering them.
colors:
  desk: "#eef0f6"
  paper: "#ffffff"
  ink: "#141b34"
  ink-2: "#555d7a"
  line: "#e1e4ee"
  line-2: "#c3c8da"
  line-3: "#7f87a3"
  fleet: "#2350d8"
  control: "#b3238a"
  scripts: "#5b3cc4"
  log: "#666e86"
  ok: "#1a7648"
  warn: "#8a5000"
  bad: "#c6281c"
typography:
  name:
    fontFamily: "Archivo, system-ui, sans-serif"
    fontSize: "32px"
    fontWeight: 800
    lineHeight: 1.1
  heading:
    fontFamily: "Archivo, system-ui, sans-serif"
    fontSize: "18px"
    fontWeight: 750
    lineHeight: 1.2
  body:
    fontFamily: "Archivo, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.4
    fontFeature: "\"tnum\""
  caption:
    fontFamily: "Archivo, system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.4
rounded:
  sm: "4px"
  lg: "6px"
spacing:
  sm: "8px"
  md: "12px"
  lg: "20px"
  xl: "24px"
components:
  button:
    backgroundColor: "{colors.paper}"
    textColor: "{colors.ink}"
    rounded: "{rounded.sm}"
    padding: "0 12px"
    height: "32px"
  button-primary:
    backgroundColor: "{colors.fleet}"
    textColor: "{colors.paper}"
    rounded: "{rounded.sm}"
    padding: "0 12px"
    height: "32px"
---

# Design System: Turu Monitor & Control

North star: **The Official Guide.** A well-used game guide with a coloured index down its edge: flat
colour, plain words, and you always know which chapter you're in. The brief, with later milestones'
screens: `docs/MONITOR_CONTROL_DESIGN.md`. This file records the page as built
(`monitor_ui/`, built into `bot/assets/monitor/dist/`); `monitor_ui/src/styles/tokens.css` and `base.css` hold the tokens and layout. It covers that page only, not the egui UI
(`egui_ui/src/gui/turu/theme.rs`) or Android's shell (docs/UI.md).

## Colors

Two jobs that never mix: a **section's colour** says where you are, a **state's colour** says how a
bot is.

| Section | Band, both themes | Text, light / dark |
|---|---|---|
| The fleet (top bar, its buttons, links) | `#2350d8` | `#2350d8` / `#8ea8ff` |
| Overview | `#141b34` (dark `#2a3252`) | `#141b34` / `#eceffa` |
| Control | `#b3238a` | `#b3238a` / `#f08fd0` |
| Scripts | `#5b3cc4` | `#5b3cc4` / `#b7a3ff` |
| Vault | `#0b7f8c` | `#08717d` / `#5cc7d2` |
| Log | `#666e86` | `#555d7a` / `#c3c8da` |
| Chat | `#3d4a73` | `#3d4a73` / `#b3bfe6` |

| State | Light | Dark | Means |
|---|---|---|---|
| ok | `#1a7648` | `#5ccb91` | running, idle in game |
| warn | `#8a5000` | `#f2b54a` | paused, relogging, no gains |
| bad | `#c6281c` | `#ff8177` | script error, dead, not responding |

Dark is composed, not inverted: the page is `#0f1322`, panels `#181d31`, and the bands keep their
colours. Both themes follow the system.

* **The band floods, the body doesn't.** The open section's colour fills the bot's header and joins
  its tab; below it only headings, switches and the section's one filled button carry it.
* **Every state colour comes with a word**, and a dot.
* **Fleet buttons stay cobalt**, whatever section is open beside them.

## Typography

Archivo, one variable font Turu embeds (Latin subset, SIL Open Font License); other scripts fall
back to the system's. Headings are wide (112%) and 750; the open bot's name is 118% and 800, 32px
(24px on a phone). Rows are 13px (14px on a phone), captions 12px, and nothing is smaller. Figures
are tabular. The phone's index labels use the 88% width, so six fit across 360px.

## Elevation

Flat: surfaces separate by tone and 1px lines. Only menus, dialogs, toasts and the selection bar
cast a shadow, because only they float.

## Components

* **Button:** 32px (44px on a phone or a coarse pointer), 4px corners, 1px line. One filled button
  per row or question. Stop, Log out and Forget are red and outlined; on a band, red on white. A
  command on its way spins in its own button; after 3 s it says whom it waits for.
* **Needs you:** one line per problem, worst first, with the one button that fixes it. Nothing
  wrong is one quiet line.
* **Roster row:** fixed columns (pick, state, character, script, map, HP and MP, last hour,
  gold/h); figures change in place and rows never reorder by themselves. Map and the meters leave
  when a bot is open beside it, or under 904px of list.
* **Last hour:** kills per two minutes against the bot's own best, broken where nothing is known,
  with a dot for trouble. Large in Overview, with drops too and a switch to six hours.
* **Move form:** one form that jumps or joins. With the map left empty the cell is a list of the
  map's cells and the button says Jump; another map typed makes the cell a text field and the
  button Join.
* **What came of a press** (`.said`) is one quiet line under its row, gone after a few seconds: a
  refusal ("Radiant Guard isn't ready yet."), where the bot ended up, a limit. Only a failure is
  red. No toast for a bot on screen.
* **Skill bar:** five equal buttons, the slot's number over the skill's name; an empty slot is
  disabled. No countdown.
* **Option switches:** two columns of name and switch (one on a phone), five shown and ten under a
  disclosure in the sixth place, those with a line on what they do. A switch shows the bot's
  answer, with a spinner beside it until then. Numbers are short fields, held to their limits.
* **More menu and its dialogs:** opens over the selection bar, each item counting the bots it applies to. Join
  map and Go to player ask in a dialog that is also the question, so there's no second one. Equip
  loadout's says per bot what's missing and whether its script keeps it from changing.
* **Vault tabs** (`.tabs`): underlined text tabs, each with its count in smaller type (beside the
  name; under it on a phone). The open one has the section's colour under it.
* **Item rows** (`.items`): name, kind, amount and what can be done, in columns that line up down the
  list; two lines on a phone. 45 px (76 on a phone), a hairline between them, `content-visibility:
  auto` for banks of over a thousand. The kinds are `.chips`, as in Search Scripts.
* **Question in a row** (`.stops`): tinted, under the row it's about: the question, what it stops,
  Cancel and the filled answer. Used where only one row is meant; a dialog asks for several.
* **Loadouts:** a button each, in a row per source; one that's worn is tinted with a check and is no
  button, one with items missing says how many.
* **Chat:** the feed scrolls by itself, newest at the bottom, with where and what to say under it.
  Time, channel word, who and what, in columns; a whisper is tinted. A name is a button that
  whispers back. Scrolled up, a button counts the new lines.
* **Launch, Army Queue, Butler:** flat `.panel` sheets on `--desk`, cobalt fleet buttons, 1 px
  dividers, `priv` on every account name. Launch lists groups then accounts with online state and
  never reads passwords; Army Queue shows squads in order, presets, live progress bar, and opens
  Search Scripts for step/member scripts; Butler chooses an acting master bot and lists online
  accounts with Summon, Release, Follow, or the exact unavailable reason.
* **Bot Scripts Playlist & More menu:** Scripts uses `.tabs` for Script & Options vs Playlist (with
  Search Scripts to add, reorder/remove, Start/Stop/Clear). The bot header's More menu holds Show
  on PC, Restart client, Close, Mute notifications, and Forget.
* **Quick-select menu:** popover beside the roster filter for Select all, per-machine, and saved
  account groups.
* **Raw packet (opt-in):** closed disclosure at the end of Control when `Allow Raw Packets` is on
  (on both hub and reporting machine), with `To server` / `To client`, format selector, monospace
  input (`priv`), and a clickable 10-item recent history.
* **Recent commands (diagnostics drawer):** opened from the top bar's menu; live-updates with SSE
  state, connected time, reconnect count, host version/uptime, `All` / `Errors` / `Connection`
  filters, `Clear`, query-parameter blurring in Streamer Mode, and one-tap `Copy report`.
* **Self-update action:** when an installable update is available and `Allow Control` is on
  (non-nightly, non-`turu-headless`), an `Install update` button sits beside the `Update to X.Y.Z`
  chip in the top bar (and inside the top-bar menu at `<= 1300 px`), with confirmation for running
  local scripts/playlists.
* **Notifications panel:** a narrow dialog of switches. Where they can't work, the reason takes the
  switch's place. One bot's own choices open under its row, with a line down their left.
* **Index:** the bot's sections as coloured tabs, down the right edge, or along the bottom on a
  phone; the open one is larger.
* **Search Scripts** (choosing a script): a panel on the right half, the whole page on a phone, in
  the colour of where it was opened (violet for a bot, cobalt for a selection), saying whom it's
  for. Search, order, status and folders stay above the list; the chosen row is tinted and opens
  in place; its buttons, its question ("Stop it and load ...?") and its failure share the foot.
* **Run line:** the script, its time and gains, Pause and Stop; in the header, or above the index
  on a phone.

## Layout

1180px and wider: the fleet and an open bot side by side (672 to 768), each scrolling on its own.
760 to 1179px: one at a time, with Back. Under 760px: the fleet's places along the bottom, a bot as
its own page with its index there instead.

## Do

* Escape every name, script, map, label and message: Svelte escapes `{expr}` automatically; never use `{@html}` on untrusted strings from other machines.
* Draw widths and charts with SVG attributes: the page's policy refuses inline styles.
* Keep targets 44px on a phone, and everything reachable by keyboard.
* Mark names, gold and room numbers `priv`, so streamer mode blurs them.

## Don't

* Don't use a section's colour for a state, or a state's for decoration.
* Don't build tiles of big numbers or a grid of bot cards.
* Don't add a font, a script or an image from another server.
* Don't show a section with nothing in it; leave it out until it works.
