# Turu

Cross-platform (macOS, Windows, Linux, Android) AdventureQuest Worlds bot client: a port of
VibeSkua (C#/Avalonia, Windows only) onto **Ruffle + Mugetsu's AQW patches**, with the bot engine in
**Rust** and scripts in **TypeScript**. The egui UI keeps VibeSkua's layout and flow; a native shell
(Android's, in Compose) follows its platform and its approved design pass (`docs/UI.md`, "Native
shells"), with every feature reachable and behaving the same.

`CLAUDE.md` only imports this file: edit here. **Read `android/AGENTS.md` before** touching any Kotlin
or Compose (`android/`, Turu Mas's `air/ane/android/`) or starting the Android emulator.

## Read first

`docs/ARCHITECTURE.md` and `docs/STATUS.md` (what works, known gaps, tooling quirks). Then, for:

| Task | Read |
|---|---|
| UI, any platform | `docs/UI.md`; native pages over typed view models: `docs/NATIVE_UI_PROPOSAL.md` ("L4 and L5b so far", "Handover") |
| Android | `docs/ANDROID.md`, `docs/ANDROID_NATIVE_UI.md` |
| Turu Mas (the Android app on Adobe AIR) | `docs/TURU_MAS.md`; how it came about: `docs/AIR_PROPOSAL.md` |
| VibeSkua's behaviour, Flash bridge, API, UI | `docs/VIBESKUA_SPEC.md` |
| Writing scripts | `docs/SCRIPTING.md` |
| The host SWF (`host/`) | `docs/HOST_SWF_PROPOSAL.md` |
| Porting Skua's C# scripts, or catching up with upstream | the `port-skua-scripts` skill (`.agents/skills/`), `scripts/docs/PORTING.md` |
| Running without a window | `docs/HEADLESS.md`; keep it in step with the startup flags and the control API |
| The Flashless host (`protocol/`, `turu-headless`) | `docs/PROTOCOL_HOST_HANDOVER.md` (state, traps, checklist), `docs/PROTOCOL_HOST_PROPOSAL.md` (design) |
| The MCP server that lets an agent play | `docs/MCP.md`, `docs/AQW_MCP_PROPOSAL.md` (design, review log) |
| Tests from recorded sessions (tapes, world fake, virtual clock) | `docs/REPLAY_TESTS_HANDOVER.md` |
| Measuring: perf and memory logs, farmrun, tapes, PGO | `docs/DIAGNOSTICS.md` |
| An independent review loop | the `review-loop` skill, `docs/REVIEW_LOOP.md` |
| Pull requests, CI, other builds, updating Ruffle or Mugetsu | `CONTRIBUTING.md` |

Completed or superseded proposals live in `docs/archive/`.

## Layout

The full map is `docs/ARCHITECTURE.md`, "Repository layout". Each crate is `turu_<dir>` unless named.

| Path | What |
|---|---|
| `bot/` | the engine; no dependency on Ruffle or the app |
| `frontend/` | what frontends share: tabs, the Flash host, view models; no UI |
| `egui_ui/` (`turu_egui`) | the egui UI; the bot windows are in `src/gui/turu/` |
| `shell/` | the shells' logic, without a window |
| `app/` (`turu`) | the desktop app, started from Ruffle's `desktop/` |
| `android/` | the Android app (Compose shell, a service per tab) |
| `air/` (`turu_air`), `air_patch/` | Turu Mas |
| `protocol/` | the Flashless wire-protocol host and `turu-headless` |
| `api_types/`, `mcp/` | the control API's replies; the MCP server |
| `monitor_ui/` | Svelte 5 + TypeScript source for Turu Monitor & Control, built into `bot/assets/monitor/dist/` |
| `host/` | Turu's host SWF, `turu.swf`, from AS3 |
| `ruffle/` | submodule ruffle-aqw, branch `next-base-3.0.0`: Ruffle with Mugetsu's patches |
| `scripts/` | submodule turu-scripts: the TypeScript scripts |

Sibling checkouts, read-only references: `../VibeSkua` (C# source of truth for behaviour:
`Skua.Core/Scripts/*.cs`, `Skua.AS3/skua/src`), `../Scripts` (the C# scripts we port), `../mugetsu`
(patch source).

## Build, run, test

```bash
cargo build -p turu --no-default-features --features software_video,external_video,lzma,jpegxr,fontconfig-dlopen
./target/debug/turu                      # starts turu.swf -> AQW; log in with the game's own screen
cargo test -p turu_bot                   # engine + script runtime (fake Flash host), ~30 s; `<file>::` filters one bot/tests/ file
cargo test -p turu_shell                 # the shells' logic with fake clients: seconds
cargo test -p turu_api_types -p turu_mcp # the MCP server against a fake control API
cargo test -p turu_protocol              # the wire-protocol host, tape parity
cargo run -p turu_host                   # rebuild bot/assets/turu.swf from host/as3 (Java); `-- --check` as CI
cargo test -p turu -p turu_frontend -p turu_egui --no-default-features --features turu/software_video,turu/external_video,turu/lzma,turu/jpegxr,turu/fontconfig-dlopen   # app + bot windows; add other crates to this one command, or they recompile
cargo clippy -p turu_bot -p turu_frontend -p turu_egui -p turu_shell -p turu -p turu_api_types -p turu_mcp -p turu_protocol --all-targets --no-default-features --features turu/software_video,turu/external_video,turu/lzma,turu/jpegxr,turu/fontconfig-dlopen -- -D warnings -A clippy::redundant_clone
cargo fmt -p turu_bot -p turu_api_types -p turu_mcp -p turu_shell -p turu_frontend -p turu_egui -p turu_android -p turu_protocol -p turu_host   # never -p turu
cd monitor_ui && npm run check && npm test && npm run check:bundle   # check, test, and verify bot/assets/monitor/dist/
cd scripts && npx -y -p typescript@5.9.3 tsc --noEmit -p .    # type-check scripts
cd scripts && npx -y prettier@3.6.2 --write "**/*.{ts,mjs}"   # format scripts (their CI checks it)
```

On macOS use `cargo test`; on Linux `cargo nextest run` is faster (why, and the Android, Turu Mas,
Docker and release builds: `CONTRIBUTING.md`). Data lives in `dirs::data_dir()/Turu` (override with
`TURU_DATA_DIR`).

## Rules that keep it working

* **No egui, winit, rfd or window in `frontend/`, and no winit, rfd or window in `shell/` or
  `egui_ui/`** (CI checks): a window's layout and drawing go in `egui_ui/`, what it knows and does
  in `frontend/` (a model). Reach the app through `turu::set_tab_requests`, `TuruFlashHost::new` and
  `host::host()`; desktop-only pieces stay in `app/`. `turu_mcp` never depends on `turu_bot`.
* **Never call into Flash from the winit/UI thread.** `Flash::call` marshals to the event loop and
  blocks; from the UI thread it would wait for itself (the host refuses). UI actions that touch the
  game go through `turu::spawn_action`.
* **Never block or call Flash inside `Bot::on_flash_call`** (it runs while the player is locked).
  Post `events::Work` or update state instead.
* Bot calls on the script thread honour Stop/Pause through `ScriptControl::check`; long loops must
  call `bot.sleep`/`Flash::call` (or check `bot.should_exit()`) so Stop works.
* **`bot/js/turu.ts` is the script API contract.** Rust implements each `"module.method"` it calls
  in `bot/src/api/<module>.rs`: change both sides together, and copy it to `scripts/types/turu.ts`.
  Keep it readable for humans who write scripts: JSDoc on every member, VibeSkua names in
  camelCase, `string | number` for "name or ID".
* Scripts are synchronous TypeScript: no `async`/`await` in the API. oxc strips the types at load,
  so `tsc --noEmit` is the only type check.
* **What a native page sends and reads is typed** (`frontend/src/models/`): a model's actions are
  one `<Name>Act` enum and its answers are records, never `json!` or a raw `body: &Json`; what the
  shell and its Rust say over JNI is typed too (`turu_frontend::native_shell`). The
  `models_stay_typed` test refuses the rest. Adding a model: docs/NATIVE_UI_PROPOSAL.md, "Handover".
* **Kotlin and Rust meet only in each Android app's `java.rs`** (`android/src/`,
  `air/ane/rust/src/`): change both sides together and start the build once (`android/AGENTS.md`).
* **Behaviour follows VibeSkua's C#** by default (timeouts in 100 ms "tries", `ActionDelay` 800 ms,
  `world.lock` cooldowns, packet formats). When unsure, read the C#. Differ only for a reason you
  can state (the server refused it, it hung, the platform differs): mark the code `Turu:` with the
  reason, and add what a user or script would notice to STATUS.md's "Differences from VibeSkua".
  Never remove a marked difference to match the C#.
* **`turu.swf`**: after changing `host/as3/`, rebuild and commit `bot/assets/turu.swf` (CI checks
  they match). Write the AS3 from `docs/VIBESKUA_SPEC.md`, not from VibeSkua's source.
* **`ruffle/`** is for fixes that belong in the player: a missing or wrong Flash API, its
  performance, or AQW behaviour Turu can't reach from outside. Turu's own logic stays here. Mark
  changes there `AQW build:` / `Turu:`. Its published history is never rewritten: branches
  only fast-forward, with no force push on any branch or tag. `aqw` stays on Mugetsu 2.0.0 for the
  other projects that depend on it: Turu's changes go to `next-base-3.0.0`.
* **Submodules** (`ruffle/`, `scripts/`): commit there first, then bump the pointer here.
* Match the surrounding code's style. Upstream Ruffle files keep their conventions; mark Turu
  changes in them with `// Turu:` comments.

## The owner's standing requests

* **Never commit, push or open a pull request unasked.** Pull requests are rebased on main and
  merged by rebase only.
* **Commit messages** follow `type: Summary` or `type(scope): Summary` (`CONTRIBUTING.md`,
  "Commits"). Claude keeps its usual format for the body. Other agents match it (`c0db40958`,
  `f7e450fad`, `b6aa208ce`, `eefd9708f`): any non-trivial change has a detailed body, never a bare
  one-liner: why (what was broken or needed, the root cause, the user-visible impact with numbers or
  issue IDs); what changed and how (mechanism, key symbols, edge cases, trade-offs, follow-ups); how
  it was verified, with measurements, and what was not tested, plus submodule bumps and doc updates.
* **Always format, and clear the warnings**: every change ends formatted (STATUS.md, "Formatting",
  covers `app/` and `ruffle/`), with no warning from the clippy command above or the build, Ruffle's
  crates included. Fix a warning rather than allow it; where the fix is wrong (clippy's suggestion
  doesn't compile, a stub must keep a signature), allow it on that item with a `reason`. In Ruffle's
  patched crates prefer `allow` to `expect`: a newer rustc can make an `expect` unfulfilled.
* **UI work follows Impeccable**: before editing any UI (egui, Compose, or the web monitor in
  `monitor_ui/`), read docs/UI.md, "Changing UI".
* **Search Scripts wherever a script is chosen**: every screen that picks a script offers "Search
  scripts…" picking for it, never only the Script Loader's (docs/UI.md, "Search Scripts everywhere
  a script is chosen").
* **Made-up player names** in tests, fixtures, examples and docs ("Questwalker"), never the owner's
  account or character names from logs and screenshots; replace them when copying a packet or log
  line.
* **Nothing relogs on a crowded server**: a check script or test plan that relogs names a quiet
  server, never Twilly (Turu's default relogin server), Artix or Alteon.
* **On the emulator the tabs are the owner's real accounts**: start no script on them unasked, test
  with made-up accounts and remove them after, and set back what a check changed.
