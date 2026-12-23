# Turu on Android

Added to the root `AGENTS.md`; the Kotlin rules hold for Turu Mas's too (`air/ane/android/`).
Build, emulator and pitfalls: `docs/ANDROID.md`. What is native and why:
`docs/ANDROID_NATIVE_UI.md`. Adding a page or a model, and checking it on the emulator:
`docs/NATIVE_UI_PROPOSAL.md`, "Handover".

## Compose screens

* The look is `ShellTheme.kt` and docs/UI.md's approved pass ("Native shells"), not DESIGN.md (the
  web monitor's).
* Follow docs/UI.md, "Changing UI". Look at the result in emulator screenshots at font scale 1.0
  and 1.3, and with the keyboard up.
* `.claude/hooks/compose-design-check.py` checks each edited Kotlin screen (colours outside
  `ShellTheme.kt`, text under 12 sp or in dp, touch targets under 48 dp, gradients, glyph icons, em
  dashes, suppressed deprecations...) plus `impeccable detect`, and makes a deep pass on Stop. It is
  Turu's own because Impeccable's hook skips every file here and its detector has no Compose rules.
  Wire it in `.claude/settings.local.json` beside Impeccable's entries, or run it by hand with
  `--check <files>`. Act on its findings; waive a deliberate one on its line:
  `// impeccable-disable-line <rule>: <why>`.
* Every page that picks a script offers "Search scripts…" through `ScriptPick`. Search Scripts is
  not a rail item: one was tried and taken off to keep Jump.

## Kotlin

* **No deprecated API**, and none hidden with `@Suppress("DEPRECATION")`: use the AndroidX compat
  replacement. Gradle prints no `w:` for the files touched.
* **No JSON by hand** (`org.json`) in a page: it sends `client.act(Api.<model>, <Name>Act...)` with
  the types `turu-typegen` generates.
* **Kotlin and Rust meet only in `src/java.rs`** (Turu Mas: `air/ane/rust/src/java.rs`): every
  Kotlin method Rust calls and every `external` it implements is bound there (`bind_java_type!`)
  and checked when the app starts. Change both sides together and start the build once
  (docs/ANDROID_NATIVE_UI.md, "Platform calls").
* `shared/` is Turu Mas's too: a change there needs both apps rebuilt and tried.

## Emulator

* **Render on the host GPU**: `emulator -avd turu_api36 -gpu host`. The AVD alone gives llvmpipe,
  which skews memory and timing; check the "Graphics:" log line.
* **Its tabs are the owner's real accounts**: start no script on them unasked, test with made-up
  accounts and remove them after, and set back any setting or data a check changed.

## Test

```bash
./gradlew :app:testDebugUnitTest :shared:testDebugUnitTest   # the generated Kotlin types decode every model's view as Rust writes it; exit reports
```
