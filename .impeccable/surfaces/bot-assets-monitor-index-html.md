---
version: 1
slug: "bot-assets-monitor-index-html"
primary_target: "bot/assets/monitor/index.html"
related_targets: []
---

# Turu Monitor & Control (the web page Turu serves)

Scope: `bot/assets/monitor/` (`index.html`, `style.css` and the modules beside them), served at `/` by `bot/src/monitor/server.rs`. Mode: Operate. Approved design: `docs/MONITOR_CONTROL_DESIGN.md`; sketches in `.impeccable/mocks/monitor-control/`. It replaces Nila (the indigo batik page).
Audience: AQW players running several bots unattended, often overnight, checking in from a phone or a second screen.
Job: see at a glance whether everything still farms, fix what doesn't, and change what one bot or many are doing.
Constraints: no internet, no CDN, strict policy (`'self'` only, so no inline styles or scripts), works at 360px, the key stays in localStorage, live updates patch in place. M0 has Bots and Machines for the fleet and Overview, Control, Scripts and Log for a bot; a section that isn't built yet isn't shown.

## Direction contract

FORM: The Official Guide (boxed-game strategy guide with a coloured thumb index), seed:8085916ba8220ecc.
THESIS: A strategy guide gives each chapter a colour and cuts its tab into the page edge, so a thumb finds it. Each work area of a bot has a colour, and opening one floods the bot's header with it.
OWN-WORLD: White pages on a pale blue-grey desk, cobalt for the fleet, flat chapter colours (ink, magenta, teal, violet, slate, grey) with white lettering, Archivo wide and heavy for names and headings, 1px rules, 4px corners, no shadows in flow. Green, amber and red only say how a bot is, always with a word. Dark is composed: the bands keep their colours on near-black navy.
STORY: "Needs you" first, worst on top, each with the one button that fixes it. Then the roster by machine with each bot's last hour as a line. A row opens the bot beside it; its section stays when another bot is picked.
FIRST VIEWPORT: The cobalt bar with the fleet's places, Needs you, the filter, the first machine's rows; on the right the open bot's flooded header and the index down the edge. On a phone the fleet is a list, and a bot is its own page with the index along the bottom.
SIGNATURE: The index: coloured tabs on the workspace's right edge (bottom on a phone), the open one longer and joined to the header band.
FINISH: Verified at 1440, 1000, 390 and 360 wide, light and dark, against the approved sketches.
