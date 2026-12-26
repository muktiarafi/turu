# Contributing to Turu

Thanks for helping. Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and
[docs/STATUS.md](docs/STATUS.md) first: what works, what doesn't, and the tooling quirks.
Scripts are contributed to [turu-scripts](https://github.com/muktiarafi/turu-scripts), not here.

## Setup

```bash
git clone --recursive https://github.com/muktiarafi/turu.git
```

Needs Rust 1.99+, Java 17+ (Ruffle compiles its Flash classes), Node 22 (to type-check scripts),
and on Linux the packages in [.github/linux-dependencies.txt](.github/linux-dependencies.txt).
Build and run as in the [README](README.md#build).

## Pull requests

1. Branch from an up-to-date `main`. Fork if you can't push here.
2. Keep each pull request to one change. Update the docs it affects (`docs/STATUS.md`,
   `docs/SCRIPTING.md`, `docs/HEADLESS.md`, ...) in the same pull request.
3. Run the checks below, push, open the pull request against `main`.
4. **Keep it rebased.** A pull request must sit on top of the current `main` with no merge
   commits. When `main` moves:

   ```bash
   git fetch origin
   git rebase origin/main
   git push --force-with-lease
   ```

   Don't use GitHub's "Update branch" merge button or `git merge main`; CI fails a branch with
   merge commits. Pull requests are merged with **Rebase and merge** only, so `main` stays linear
   and every commit on it should build and pass the tests. Squash fixups (`git rebase -i`) before
   asking for review, or as asked during review.

### What CI checks

Every pull request runs [.github/workflows/ci.yml](.github/workflows/ci.yml), and it must pass
before merging:

| Job | What | Run it locally |
|---|---|---|
| Rebased on main | branch contains `main`, no merge commits | `git rebase origin/main` |
| Submodules pushed | `ruffle` and `scripts` point at commits on their branches in `.gitmodules` (`next-base-3.0.0`, `main`) | push the submodule first |
| Format | `bot/`, `api_types/`, `mcp/`, `protocol/`, `shell/`, `frontend/`, `egui_ui/` and `android/` with `cargo fmt` (the shell's, the frontend's and the UI's `rustfmt.toml`: `max_width = 120`), the app's own files with `max_width = 120` | see below |
| Clippy | `turu_bot`, `turu_frontend`, `turu_egui`, `turu_shell`, `turu`, `turu_api_types`, `turu_mcp`, `turu_protocol`, tests included; any warning fails, Ruffle's crates' too | see below |
| Clippy (Android) | `turu_android` for arm64, with the crates it builds; any warning fails | see below (NDK, cargo-ndk, libclang: docs/ANDROID.md) |
| Host SWF | `turu_host`: format, clippy, tests, and `bot/assets/turu.swf` built from `host/as3` | `cargo run -p turu_host -- --check` |
| Monitor UI | `monitor_ui/`: `svelte-check`, `tsc`, Vitest, deterministic CSP-clean build matching committed `bot/assets/monitor/dist/` | `cd monitor_ui && npm run check && npm test && npm run check:bundle` |
| Test | the same eight crates' tests, scripts type-check | see below |

```bash
# Format: Turu's crates with cargo fmt (each crate's rustfmt.toml sets its width; never cargo fmt -p turu)
cargo fmt -p turu_bot -p turu_api_types -p turu_mcp -p turu_shell -p turu_frontend -p turu_egui -p turu_android -p turu_protocol -p turu_host
# The app's own files, by name (Ruffle's desktop files in app/ keep their layout; ci.yml lists them)
rustfmt --edition 2024 --config max_width=120 app/src/{beep,client,crash_uploads,desktop_host,headless,linux,memory,shared_gpu,shared_surface,shell,shell_sockets,thread_perf}.rs

# Clippy
cargo clippy -p turu_bot -p turu_frontend -p turu_egui -p turu_shell -p turu -p turu_api_types -p turu_mcp -p turu_protocol --all-targets --no-default-features --features turu/software_video,turu/external_video,turu/lzma,turu/jpegxr,turu/fontconfig-dlopen -- -D warnings -A clippy::redundant_clone

# Clippy for Android (ANDROID_NDK_HOME, and BINDGEN_EXTRA_CLANG_ARGS=--sysroot=<the NDK's sysroot>
# as android/app/build.gradle.kts sets them)
cargo ndk -t arm64-v8a clippy -p turu_android --all-targets -- -D warnings -A clippy::redundant_clone

# Tests (CI runs all eight crates in one `cargo nextest run --profile ci`, with these flags)
cargo test -p turu_bot -p turu -p turu_frontend -p turu_egui -p turu_shell -p turu_api_types -p turu_mcp -p turu_protocol --no-default-features --features turu/software_video,turu/external_video,turu/lzma,turu/jpegxr,turu/fontconfig-dlopen
cd monitor_ui && npm run check && npm test && npm run check:bundle
cd scripts && npx -y -p typescript@5.9.3 tsc --noEmit -p .
```

Pass the crates you test in one command with the app's features, as above: tested apart, `turu_bot`,
`wgpu` and `tokio` recompile for each feature set.

**`cargo test` or `cargo nextest run`:** on macOS use `cargo test`. macOS verifies each newly built
test binary at process launch, so nextest's one process per test takes ~100 s for `turu_bot`
against ~30 s, or ~16 s with `ulimit -n 4096 && cargo test -p turu_bot -- --test-threads=32`. On
Linux (and in CI) `cargo nextest run` (`.config/nextest.toml`) is faster; `--run-ignored only` runs
the ignored tests. In either, `<file>::` filters one `bot/tests/` file: they are modules of one test
binary, `bot/tests/main.rs`, where a new file needs its `mod` line.

CI runs on Linux. If you change platform code (macOS, Windows, Android), say how you tested it
in the pull request.

### Other builds

| What | Command | More |
|---|---|---|
| Standalone Flashless headless binary | `cargo build -p turu_protocol --bin turu-headless` | [docs/HEADLESS.md](docs/HEADLESS.md) |
| Android APK | `cd android && ./gradlew assembleDebug` | [docs/ANDROID.md](docs/ANDROID.md#build) |
| Turu Mas APK | `air/app/build.sh --no-install` | [docs/TURU_MAS.md](docs/TURU_MAS.md#build) |
| Headless Docker image | `docker build -t turu .` (slim, Flashless: `docker build --target protocol -t turu-headless .`) | [docs/HEADLESS.md](docs/HEADLESS.md#docker) |
| Release | the `dist` profile and PGO, as Mugetsu's `../mugetsu/source/build-*.sh`; on macOS with the feature set above (Metal, fontconfig loaded at run time) | [release.yml](.github/workflows/release.yml) |
| Turu's own PGO profile | `tools/pgo/pgo.sh` | [docs/DIAGNOSTICS.md](docs/DIAGNOSTICS.md) |

## Commits

- Messages follow `type: Summary` with a capitalised summary in the imperative, as in the
  history: `feat:`, `fix:`, `perf:`, `refactor:`, `docs:`, `test:`, `ci:`, `chore:`.
  Say *why* in the body when the summary doesn't.
- Each commit should build and pass the tests on its own (they land on `main` as they are).
- Don't commit build output, logs, crash dumps or keystores.

## Code rules

The full list is in [AGENTS.md](AGENTS.md) ("Rules that keep it working"). The ones reviews
check most:

- **Behaviour follows VibeSkua's C# by default** (timeouts in 100 ms tries, `ActionDelay`, packet
  formats). When unsure, read the C# and link it in the pull request. Where Turu differs on
  purpose, say why: mark the code `// Turu:` with the reason and add what a user or script
  would notice to `docs/STATUS.md`, "Differences from VibeSkua". Don't remove a marked difference to match the C#.
- **No winit, rfd or window code in `frontend/`**: it's shared with Android.
- **Never call into Flash from the UI thread**, and never block or call Flash inside
  `Bot::on_flash_call`.
- **The script API is `bot/js/turu.ts`.** Change it and its Rust side (`bot/src/api/`) together,
  copy it to `scripts/types/turu.ts`, and keep its JSDoc. Scripts stay synchronous.
- **Ruffle's files in `app/` keep upstream's style**; mark Turu changes in them with `// Turu:`.
  Changes to Ruffle itself go to [ruffle-aqw](https://github.com/muktiarafi/ruffle-aqw) first.
- **Submodules** (`ruffle/`, `scripts/`): commit and push in the submodule first, then bump it
  here in the same pull request.

## Updating Ruffle or Mugetsu

The new base is built in ruffle-aqw first
([its CONTRIBUTING.md](https://github.com/muktiarafi/ruffle-aqw/blob/aqw/.github/CONTRIBUTING.md),
"Updating to a newer Ruffle or Mugetsu"): the old base frozen as `aqw-<base>`, Mugetsu re-applied on
the new Ruffle on a work branch (formatted before Turu's commits go on top), the old `aqw` joined in
with `git merge -s ours`, `aqw` fast-forwarded and the release tagged. Its published history is
never rewritten: other projects depend on it, and Turu's old commits pin its commits. For Mugetsu
3.0.0 `aqw` was left on 2.0.0, as those projects follow it: Turu uses the work branch,
`next-base-3.0.0`, and `.gitmodules` names it. Then, here:

1. Bump the `ruffle/` submodule, and its branch in `.gitmodules` if that changed (CI checks it).
2. Port what changed in ruffle-aqw's `desktop/` into `app/`
   (`git -C ruffle diff <old>..<new> -- desktop`).
3. Bring the root `Cargo.toml`'s `[workspace.dependencies]`, `[patch.crates-io]` and profiles in
   step with `ruffle/Cargo.toml`: Cargo reads patches and profiles only from the root workspace.

## License

Turu is GPL-3.0-or-later, with the additional permission in [LICENSE-EXCEPTION](LICENSE-EXCEPTION)
(combining it with the Adobe AIR runtime, for Turu Mas). By contributing you agree your
contribution is licensed under both.
