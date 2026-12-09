# Independent Review Loop

How to run a multi-round, read-only code or design review on a milestone, feature branch, or
proposal using an independent reviewer model until it reaches `VERDICT: CLEAN`.

The reviewer can be any capable model and CLI — for example Gemini 4 Neon, Claude Opus 5.5,
Fable 5.2, or another model available through `agy`, `claude`, `codex`, etc. Pick a different
model (or at least a fresh, isolated session) from the one that wrote the code.

For agents, the same procedure is packaged as the `review-loop` skill
(`.agents/skills/review-loop/SKILL.md`).

## When to run it

Run a review loop after a milestone or non-trivial change builds, formats cleanly, and passes
clippy and tests — or on a design proposal before implementation starts.

## The loop

1. **Build and check first.** Don't spend a review round on compiler errors, formatting drift,
   or failing tests.
2. **Prepare a scratch folder** (outside the repo, e.g. `/tmp/review-<topic>/`) containing:
   - `diff.patch` (round 1: full diff; later rounds: updated diff or delta).
   - In round 2+, the reviewer's previous output (`review<N-1>.md`) and your response
     (`answers<N-1>.md`) explaining what you fixed and what you rejected (with code evidence).
   - Any external or hidden-directory source files the reviewer needs to read (see "Hidden
     folders" below).
3. **Run the reviewer in read-only mode** with a tightly scoped prompt (below).
4. **Verify every finding in the code before acting on it.**
   - Fix real bugs and in-scope risks; add or strengthen tests where a fix could regress.
   - Reject wrong or out-of-scope findings with concrete file/line evidence, and record the
     reason in `answers<N>.md` so the next round does not repeat them.
5. **Iterate until `VERDICT: CLEAN` or the cap.**
   - **Cap at ~3 rounds plus a short final check.** Only continue past 3 rounds while a round is
     still finding real `BUG`s. Leave out-of-threat-model `RISK` and `NIT` items for the owner
     and note them in the handover/commit summary.
   - **After a `VERDICT: CLEAN`**, if you make any further edits (even small cleanups), run one
     short final round covering just those edits.

## Preparing the diff

Hand the diff to the reviewer as a file in the scratch folder rather than letting it run `git`
commands.

- **List paths explicitly.** The owner may have unrelated uncommitted work in the same tree.
  Pass explicit file paths to `git diff` instead of diffing the whole working tree.
- **Include new files.** `git diff` omits untracked files. Mark your new paths intent-to-add
  first, generate the diff, and reset them right after:

  ```bash
  git add -N -- <new-paths>
  git diff -- <all-touched-paths> > /tmp/review-<topic>/diff.patch
  git reset -q -- <new-paths>
  ```

- **Hidden folders.** Some runners' read permissions do not match inside dot-folders such as
  `~/.cargo`. Copy any dependency source files the reviewer must inspect into the scratch folder
  and point the prompt at those copies.

## Writing the prompt

A good prompt converges in 2–3 rounds instead of 6–7:

- **Scope what it may read.** Name the exact files/directories in the repo and the scratch
  folder. Explicitly exclude repository-root logs or `.txt` files.
- **Enforce read-only behavior in the prompt.** Say explicitly: *"Edit nothing and run no shell
  commands; you only have read access to files."* (Some headless runners reject shell commands
  and abort or print nothing if the model attempts one.)
- **State the threat model.** Reviewers assume the worst threat model unless told otherwise.
  Be explicit — e.g.:
  - *"Wiki HTML is untrusted/hostile; parsing must stay O(n) and every string bounded while any
    lock is held."*
  - *"The agent may be talked into a bad tool call, but it cannot bypass the engine."*
- **Ask for whole classes in one pass.** Explicitly ask for *every* instance of a class in one
  sweep — every unbounded string, every quadratic scan, every lock held across I/O, every path
  user input reaches — rather than stopping at the first one found.
- **Define severity by real impact:**
  - `BUG`: something a user, script, or caller will actually hit.
  - `RISK`: hardening against hostile input or unlikely edge cases.
  - `NIT`: minor cleanup, naming, or non-impactful suggestions.
- **Require structured output:** ranked findings with `file:line` and a concrete failure
  scenario for each, ending with a final line of literally `VERDICT: CLEAN` or
  `VERDICT: CHANGES`.

## What to expect from independent reviewers

Strengths:

- Findings are usually real and come with `file:line` and a concrete failure scenario, making
  them quick to verify.
- Reviewers re-check earlier fixes and audit tests too (catching tests that still pass without
  the fix, or `.all()` over an empty slice).

Common failure modes to watch for:

- **Piecemeal discovery:** finding one instance of a class of bug per round across several
  rounds (mitigated by asking for whole classes in one pass).
- **Severity inflation:** labeling defensive hardening as `BUG` (mitigated by stating the
  threat model and defining `BUG` / `RISK` / `NIT`).
- **Rough patches:** treat suggested code as a starting point, not a drop-in replacement.

## Invoking a reviewer CLI

Pick whichever CLI hosts the reviewer model you want. Always enforce read-only access at both
the CLI flag level and the prompt level.

### `agy` (Gemini 4 Neon, Claude Opus 5.5, Fable 5.2, …)

Run `agy models` to see the exact model IDs available.

```bash
agy -p "<prompt>" \
  --model <model-id> \
  --mode plan \
  --add-dir <scratch-dir> \
  --settings <read-only-settings.json> \
  --print-timeout 1500s
```

- **Read-only settings file.** Headless `agy` denies `read_file` by default; pass `--settings`
  pointing to a JSON file that allows only read-only tools (never
  `--dangerously-skip-permissions`):

  ```json
  {
    "permissions": {
      "allow": [
        "read_file(<repo>/**)",
        "read_file(<scratch-dir>/**)",
        "list_dir(<repo>/**)",
        "grep_search(<repo>/**)"
      ]
    }
  }
  ```

- **Traps.**
  - `agy -p` can return before the conversation finishes writing: wait until
    `agy conversations list` shows it idle (its title is `(untitled)` while active).
  - Headless `agy` denies shell commands, file reads outside its workspace (add them with
    `--add-dir`), and MCP tools. Always tell it in the prompt not to run shell commands.
  - Read grants do not match dot-folders like `~/.cargo`; copy needed files into `<scratch-dir>`.

### `claude` (Claude Code CLI)

Run with a clean environment so desktop session variables do not leak in, and check
`claude auth status` first:

```bash
env -i HOME="$HOME" PATH="$PATH" USER="$USER" \
  claude -p "<prompt>" \
  --model <model-id> \
  --permission-mode plan \
  --add-dir <scratch-dir>
```

### `codex` (Codex CLI)

```bash
codex exec \
  -m <model-id> \
  -s read-only \
  -C <repo> \
  "<prompt>"
```

If `<scratch-dir>` is outside `<repo>`, pipe the diff/prompt via stdin or place the scratch
files inside an untracked temporary folder that you clean up afterwards.
