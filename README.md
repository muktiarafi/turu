<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo/turu-logo-dark.svg">
    <img src="docs/logo/turu-logo-light.svg" alt="Turu" width="320">
  </picture>
</p>

# Turu

*Turu* is Javanese for "sleep": let the bot play while you do.

**Turu** is a cross-platform bot client for AdventureQuest Worlds running on **Windows, macOS, Linux, Android, and headless servers**. Built for players familiar with [VibeSkua](https://github.com/NinjaXz/VibeSkua) and [Skua](https://github.com/auqw/skua), it keeps the same windows and workflow while pairing a **Rust bot engine** and **TypeScript scripts** with [Ruffle](https://ruffle.rs) + [Mugetsu](https://github.com/mugetsu-aqw/mugetsu)'s AQW patches—or a **Flashless wire-protocol mode** with no Flash runtime at all.

## Highlights

### Cross-Platform & Multi-Tab
- **Desktop & Mobile:** Native builds for Windows, macOS (universal Apple Silicon + Intel), Linux, and Android (arm64, Android 8+).
- **Process-Isolated Tabs:** Each tab runs in its own isolated process (desktop) or service slot (Android, up to 20 tabs), so one crash or GPU reset never takes down your other accounts. Desktop includes **Grid View** to monitor all open tabs at once.
- **Tuned Flash Engine:** Powered by Ruffle with Mugetsu 3.0.0's AQW patches (DirectX 12, Metal, Vulkan), frame interpolation, Performance Mode, memory limits, and Turu's own clean-room host SWF (`turu.swf`).
- **Two Android Options:** **Turu** (Ruffle, native Jetpack Compose shell, background foreground service with wake lock and notification controls) and **Turu Mas** (`turumas-*.apk`, powered by the Adobe® AIR® runtime for maximum Flash stability when Ruffle misbehaves).

### Hidden Game, No Flash & Headless (`turu-headless`)
- **Windowless Automation:** Run unattended on a Linux VPS, home server, or Docker container with `--headless`—no display, GPU, or Xvfb required.
- **Hidden Game tabs:** The game still runs in Ruffle but stays hidden to save GPU; show it again anytime.
- **No Flash (formerly Headless Lite):** Open **No Flash tabs** on desktop and Android, or run with `--headless --backend=protocol`, the standalone `turu-headless` binary, or the slim Docker target (bypassing Android's Ruffle Tab Limit to use all 20 slots). It speaks AQW's game protocol natively in Rust with zero Flash, GPU, audio, or font dependencies, using a fraction of the RAM and CPU of a full client.

### TypeScript Scripting
- **Zero Compile Step:** Write synchronous TypeScript (no `async`/`await`); types are stripped by `oxc` and executed directly in QuickJS (`rquickjs`).
- **Community Script Library:** Built-in **Search Scripts** browses, downloads, and updates ported scripts from [turu-scripts](https://github.com/muktiarafi/turu-scripts) (including CoreBots, CoreFarms, CoreAdvanced, farms, and ultras).
- **Scheduler & Script Options:** Chain scripts into playlists with per-entry options, or configure script options visually or via the HTTP API.

### Built-in Tools & Plugins
- **Daily Tracker:** Track 35+ built-in daily and weekly quests, all 10 Lord of Order chain steps, Daily/Weekly Ultra Bosses, and custom quest IDs—run any quest or queue all remaining dailies into the Scheduler in one click.
- **Army & Butler:** Manage accounts (with OS keychain / Android Keystore password storage), coordinate parties via **Army Control** and **Army Queue** (desktop), and sync masters and followers with built-in **Butler**.
- **Combat & Farming Helpers:** **Auto Attack / Auto Hunt**, advanced class skill rotations, background drop/quest/boost loops, **Loadouts Manager** with auto-enhancer, **Fast Travel**, **Cosmetics** (client-side outfits & catalog), and draggable **Player HUD**, **Monster HUD**, & **Target Auras** overlays.
- **Diagnostics:** Built-in **Console**, **Grabber**, **Packet Logger**, **Interceptor**, **Spammer**, and **Notification Center**.

### Turu Monitor & Control, HTTP API & AI Agents
- **Turu Monitor & Control (`--monitor`):** A built-in desktop web UI and installable mobile PWA served by Turu itself (light/dark themes, Streamer Mode, 1-hour gain history, stalled-script detection, CPU/RAM, and per-bot browser notifications) across local tabs, containers, or remote machines (`--report-to`):
  - **Scripts & Playlists:** Search, download, load, and start scripts (with the **Script Options** popup) and edit per-bot Scheduler playlists.
  - **Direct Control & Vault:** Move (join map, jump cell, Go to Player, House, Rest), fight (target, skills 1–5, Auto Attack/Hunt), toggle 15 game options, and manage **Bag**, **Bank**, **Loadouts** (including army loadouts), **Drops**, and **Quests**.
  - **Fleet, Chat & Diagnostics:** Launch saved accounts/groups, run **Army Queue** squads, summon/follow with **Butler**, read and send in-game **Chat** (`/p`, `/g`, `/w`), inspect live SSE/command diagnostics, install host updates in place, and send opt-in raw packets.
- **HTTP Control API (`--api`):** Token-authenticated REST and Server-Sent Events API to inspect and steer bots programmatically.
- **MCP Server (`turu-mcp`):** Ships with an MCP server over stdio so AI agents (Claude Code, Gemini CLI, Claude Desktop, and other MCP clients) can inspect your character, inventory, quests, scripts, and the AQW Wiki, and play or run farming jobs safely under a scoped agent token with rate limits and user-confirmed gated actions ([docs/MCP.md](docs/MCP.md)).

### Built for Unattended Runs
- **Auto-Relogin & Watchdog:** Automatically recovers from disconnects, kicks, and stuck loading screens, then resumes your script.
- **Webhooks & Auto-Updates:** Send notifications to webhooks, and stay up to date automatically with SHA-256 verified desktop and Android updates.

## Download

Beta builds are available on [Releases](https://github.com/muktiarafi/turu/releases). Turu updates itself.

| Platform | Package | Notes |
|---|---|---|
| **Windows** | `turu-*-windows-x86_64.zip` | Includes `turu.exe` and `turu-mcp.exe` |
| **macOS** | `turu-*-macos-universal.zip` | Universal (Apple Silicon + Intel). Not notarized: allow in **System Settings > Privacy & Security**, or run `xattr -dr com.apple.quarantine Turu.app` |
| **Linux** | `turu-*-linux-x86_64.tar.gz` | Desktop + headless server (`turu` and `turu-mcp`) |
| **Android (Ruffle)** | `turu-*-android-arm64.apk` | Android 8+, arm64. Up to 20 isolated tabs (at most 9 with Ruffle, the rest No Flash), Army, Butler ([docs/ANDROID.md](docs/ANDROID.md)) |
| **Android (Turu Mas)** | `turumas-*-android-arm64.apk` | Alternative app running AQW on Adobe® AIR® for Flash stability; opens with the ~1.6 s AIR splash screen ([docs/TURU_MAS.md](docs/TURU_MAS.md)) |

- **Nightly builds:** The [`nightly`](https://github.com/muktiarafi/turu/releases/tag/nightly) release is a rolling development build of `main` for testing. Download it manually—nightlies don't auto-update, and Turu never offers them as updates.
- **Privacy:** Crash reports (Sentry) are strictly opt-in at first start and can be toggled in **Options > Application**. See [PRIVACY.md](PRIVACY.md) for what is sent.

## Quick Start

### Desktop & Android
1. Log in with the game's login screen (or launch saved accounts from **Army > Accounts**).
2. Open **Scripts > Search Scripts**, pick a script (e.g. `0MaxBags`), and press **Start**—or load a local `.ts` file from **Scripts > Script Loader**.
3. Follow progress in the **SCRIPT LOG**; **Pause** or **Stop** at any time.

### Headless & Docker
Run without a window on a server (using either Ruffle or **No Flash**):

```bash
export TURU_PASSWORD='your-password'

# Default Ruffle headless backend
turu --headless --user Questwalker --server Yorumi --run-script farm/GoldFarm --monitor=127.0.0.1:9021

# Flashless wire-protocol backend (No Flash)
turu --headless --backend=protocol --user Questwalker --server Yorumi --run-script farm/GoldFarm
# or with the standalone slim binary:
turu-headless --user Questwalker --server Yorumi --run-script farm/GoldFarm
```

Docker images are included for both targets (`docker build -t turu .` and `docker build --target protocol -t turu-headless .`). See [docs/HEADLESS.md](docs/HEADLESS.md) for systemd units, Docker Compose, multi-account setups, and the control API.

### Monitor & Control (Desktop, Phone, or Remote)
Enable **Monitor & Control** in **Options > Application** (use **Open**, **Copy Link**, or **Phone QR** to connect from your phone), or pass `--monitor=127.0.0.1:9021` in headless mode. Turn on **Allow Control** to steer bots, edit Script Options/playlists, use Vault/Chat, and launch accounts from the browser (see [docs/HEADLESS.md](docs/HEADLESS.md)).

### AI Agent (MCP)
Start Turu with `--api=127.0.0.1:9091` and connect `turu-mcp` with the scoped `agent-token` from Turu's data folder. See [docs/MCP.md](docs/MCP.md) for setup with Claude Code, Gemini CLI, multi-account configs, and safety rules.

## Scripts

```ts
import { bot } from "turu";

export default function main(): void {
    bot.options.privateRooms = true;
    bot.map.join("greenguardwest", "West4", "Left");
    bot.skills.startAdvanced();
    bot.kill.monster("Frogzard");
}
```

Calls are synchronous (no `await`). See the full API with JSDoc in [bot/js/turu.ts](bot/js/turu.ts), the scripting guide in [docs/SCRIPTING.md](docs/SCRIPTING.md), and the script repository at [turu-scripts](https://github.com/muktiarafi/turu-scripts).

## Build from Source

Requires [Rust](https://rustup.rs) 1.99+, Java 17+ (for rebuilding `turu.swf`), and on Linux:
`build-essential pkg-config libasound2-dev libudev-dev libfontconfig-dev libfreetype6-dev libssl-dev`.

```bash
git clone --recursive https://github.com/muktiarafi/turu.git
cd turu

# Desktop app
cargo run -p turu                 # Windows, Linux
cargo run -p turu --no-default-features --features software_video,external_video,lzma,jpegxr,fontconfig-dlopen   # macOS

# Standalone Flashless headless binary (no Ruffle/GPU/audio/font deps)
cargo build -p turu_protocol --bin turu-headless

# MCP server
cargo build --release -p turu_mcp

# Engine & script runtime tests
cargo test -p turu_bot
```

Add `--profile dist` for a release build. For Android builds, see [docs/ANDROID.md](docs/ANDROID.md) and [docs/TURU_MAS.md](docs/TURU_MAS.md).

## Documentation

| Guide | What it covers |
|---|---|
| [Architecture](docs/ARCHITECTURE.md) | Crate layout, process tabs, threading, and Flash bridge |
| [Status](docs/STATUS.md) | Implemented features, VibeSkua differences, and known gaps |
| [UI](docs/UI.md) | Desktop and Android UI layout, theme, and windows |
| [Scripting](docs/SCRIPTING.md) | Writing TypeScript scripts, handlers, tasks, and events |
| [Headless](docs/HEADLESS.md) | Windowless mode, No Flash, systemd, Docker, Monitor & Control, and HTTP API |
| [MCP](docs/MCP.md) | Connecting AI agents via `turu-mcp`, tools, and safety boundaries |
| [Android](docs/ANDROID.md) | Android build, slots, background execution, and testing |
| [Turu Mas](docs/TURU_MAS.md) | Adobe® AIR® Android app build, architecture, and differences |
| [Diagnostics](docs/DIAGNOSTICS.md) | Performance logs, memory profiling, tapes, and PGO |
| [VibeSkua Reference](docs/VIBESKUA_SPEC.md) | Surveyed VibeSkua behaviour, Flash bridge, API, and UI |
| [Contributing](CONTRIBUTING.md) | Development workflow, formatting, and PR guidelines |

## Credits

- [Skua](https://github.com/auqw/skua) and [Scripts](https://github.com/auqw/Scripts) by the auqw
  team (SharpTheNightmare, wtffidy, omega13-engr, BrenoHenrike, PUNK3DAF, LordExelot, l0newolf12
  and contributors): the original framework, script API and the C# scripts Turu's scripts port.
- [VibeSkua](https://github.com/NinjaXz/VibeSkua) by NinjaXz, building on
  [ArrowDev's Avalonia port](https://github.com/ArrowDev123/Skua): the client Turu reproduces.
  Turu's own host SWF, `turu.swf`, is written from a survey of its behaviour
  ([docs/VIBESKUA_SPEC.md](docs/VIBESKUA_SPEC.md)), not from its source.
- [Ruffle](https://ruffle.rs) and [Mugetsu](https://github.com/mugetsu-aqw/mugetsu): the Flash
  player and its AQW patches.

## License

Turu is GPL-3.0-or-later ([LICENSE](LICENSE)), with an additional permission to combine it with
the Adobe® AIR® runtime, as Turu Mas does ([LICENSE-EXCEPTION](LICENSE-EXCEPTION)). Ruffle is
MIT / Apache-2.0 ([LICENSE-RUFFLE.md](LICENSE-RUFFLE.md)); Mugetsu is GPL-3.0. Skua, VibeSkua
and Scripts publish no license, so the GPL doesn't cover the ported scripts; their authors keep
their rights (open an issue if you're one of them and want something changed). Turu isn't
affiliated with Artix Entertainment or any of the projects above.
