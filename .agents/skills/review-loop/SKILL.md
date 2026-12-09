---
name: review-loop
description: >-
  Run a multi-round, read-only independent code or design review loop on a milestone,
  feature branch, diff, or proposal until VERDICT: CLEAN using another model/CLI (such as
  Gemini 4 Neon, Claude Opus 5.5, Fable 5.2 via agy, claude, or codex). Use whenever the
  user asks to run a review loop, get an independent model review, or iterate on review
  findings until clean.
---

# Independent Review Loop

Run an independent, read-only review over a finished milestone, diff, or design proposal using
a separate reviewer model (e.g. Gemini 4 Neon, Claude Opus 5.5, Fable 5.2 via `agy`, `claude`,
or `codex`) until it reaches `VERDICT: CLEAN` or hits the round cap.

Full reference and CLI details: `docs/REVIEW_LOOP.md`.

## 1. Gate before round 1

Before invoking a reviewer, make sure the change builds, is formatted, passes clippy with no
warnings, and passes its tests. Do not waste a review round on mechanical issues.

## 2. Prepare the scratch folder and diff

Create a scratch directory outside the repo (e.g. `/tmp/review-<topic>/`).

- **Explicit paths only:** list only your touched paths in `git diff`, because the working tree
  may contain unrelated uncommitted work.
- **Include untracked new files** with `git add -N` and reset them immediately after:

  ```bash
  git add -N -- <new-paths>
  git diff -- <all-touched-paths> > /tmp/review-<topic>/diff.patch
  git reset -q -- <new-paths>
  ```

- **External / hidden-dir sources:** copy any files the reviewer must inspect from dot-folders
  (such as `~/.cargo`) into the scratch directory and name those copies in the prompt.
- **Round 2+:** keep the previous review (`review<N-1>.md`) and your written response
  (`answers<N-1>.md`) in the scratch directory alongside the updated diff.

## 3. Write a high-convergence prompt

Include all of the following in the prompt:

1. **Allowed read scope:** exact repo paths and scratch-folder files to read; explicitly forbid
   reading repo-root logs or `.txt` files.
2. **Read-only instruction:** *"Edit nothing and run no shell commands; you only have read
   access to files."*
3. **Explicit threat model:** state what inputs are trusted vs. hostile and what invariants
   matter, so the reviewer does not invent a worst-case threat model.
4. **Whole-class sweep:** ask for *every* instance of a class of bug in one pass (unbounded
   strings, quadratic scans, locks held across I/O, unvalidated user input paths), not just the
   first one seen.
5. **Severity rubric:**
   - `BUG`: something a user, script, or caller will actually hit.
   - `RISK`: hardening against hostile input or unlikely edge cases.
   - `NIT`: minor cleanup or style.
6. **Output format:** ranked findings with `file:line` and a concrete failure scenario, ending
   with a final line of exactly `VERDICT: CLEAN` or `VERDICT: CHANGES`.

## 4. Invoke the reviewer (read-only)

Choose the model/CLI requested by the user (or a different model from the one that authored the
change). Enforce read-only permissions at the CLI level too — never pass
`--dangerously-skip-permissions`.

- **`agy`** (check `agy models` for model IDs):
  ```bash
  agy -p "<prompt>" \
    --model <model-id> \
    --mode plan \
    --add-dir <scratch-dir> \
    --settings <read-only-settings.json> \
    --print-timeout 1500s
  ```
  Where `<read-only-settings.json>` allows only `read_file(<repo>/**)`,
  `read_file(<scratch-dir>/**)`, `list_dir(<repo>/**)`, and `grep_search(<repo>/**)`.
  If `agy -p` returns early, wait until `agy conversations list` shows the conversation idle.
- **`claude`**:
  ```bash
  env -i HOME="$HOME" PATH="$PATH" USER="$USER" \
    claude -p "<prompt>" \
    --model <model-id> \
    --permission-mode plan \
    --add-dir <scratch-dir>
  ```
- **`codex`**:
  ```bash
  codex exec -m <model-id> -s read-only -C <repo> "<prompt>"
  ```

## 5. Triage findings and iterate

- **Verify every finding in the code** before editing. Treat suggested code as a starting point.
- **Fix** confirmed `BUG`s and in-scope `RISK`s; add tests that fail without the fix.
- **Reject** false positives or out-of-scope items with concrete `file:line` evidence in
  `answers<N>.md`, and hand `answers<N>.md` + `review<N>.md` + the updated diff to the next
  round.
- **Stop criteria:**
  - Cap at **~3 rounds plus a short final check**. Only go beyond 3 rounds while a round still
    finds real `BUG`s. Leave out-of-threat-model `RISK`/`NIT` items for the owner and report
    them.
  - If you make **any edits after `VERDICT: CLEAN`**, run one short final round on just those
    edits.
