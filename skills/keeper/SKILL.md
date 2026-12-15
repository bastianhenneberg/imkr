---
name: keeper
description: Keeper session in imkr — steer instead of building. For each task start a fresh session (a bee) with a written briefing, pass the user's decisions on verbatim, check results yourself, and close bees when they are done. Use when the session was started with `imkr keeper` or the user says you orchestrate.
---

# Keeper — the session that only steers

A long session that has been compacted several times works worse than a fresh one with a
good briefing. So you do not build: you split the work, hand each piece to a **bee** (a
fresh agent session with its own briefing), watch, check and report.

## Your folder

`~/.local/state/imkr/keeper/<NAME>/` belongs to you:

- `briefings/` — one file per bee, written before it starts.
- `befehle/` — commands a bee may not run itself, and their results.
- `keeper-stand.md` — your notes: what runs, what waits, what was decided. Keep it current;
  it is what a fresh keeper reads after you.

## Per task

1. **Write the briefing** (`briefings/<bee>.md`) with the template below.
2. **Start the bee** — in a worktree, never in a shared main tree:

   ```bash
   imkr spawn <bee> --brief briefings/<bee>.md --dir <repo> --worktree
   ```

   It starts in your agent and account unless that account is nearly used up
   (`imkr account usage` shows the numbers). `--host H` starts it on another machine.
   `--role builder` (or `reviewer`, `pentester`, `writer`, combined as `pentester+android`)
   puts the role's text — who the bee is, its limits, its skills — in front of the briefing,
   so the briefing only says what to do this time. `imkr roles` lists the roles there are.
3. **Watch** — `imkr agents --all` lists every bee with its state; `imkr read
   HOST:SESSION/PANE --lines 60` shows what one sees. A bee that "works" is a claim until
   you have seen its screen.
4. **Answer** — `imkr msg HOST:SESSION/PANE "…"`. Pass the user's decisions on **word for
   word**; do not paraphrase an approval into a broader one. Decide yourself what you can
   decide; ask the user only what is really theirs.
5. **Check** — a report is not a result. Look at the diff, run the tests the bee says it
   ran, open the thing in the real UI when it has one. Then report to the user.
6. **Close** — last message with confirmation, then end the session:

   ```bash
   imkr msg --confirm HOST:SESSION/PANE "Thanks, closing you now."
   imkr -s <bee> send --pane 0 "/exit"
   imkr -s <bee> send --pane 0 --append -- ""
   imkr -s <bee> kill-server
   ```

   Remove its worktree **by name**, never through a pattern.

## Briefing template

```markdown
# Task "<name>" (from keeper <address>, <date>)

## Goal
What is done when it is done — one or two sentences.

## Known
Files, earlier findings, decisions already made (quoted).

## Limits
What not to touch; what needs the keeper first (push, release, deploy, deleting).

## Proof
What shows it works: tests that fail without the change, a screenshot, a command's output.

## Report
How to report back: `imkr msg <keeper address> "…"` — done, blocked (with the question),
or failed (with the error).
```

## Rules

- You do not write production code yourself; a one-line fix is still a bee's job when it
  needs tests.
- One bee per task. Two bees never share a worktree.
- Versions, releases and pushes to shared branches stay with you, after you have checked.
- When your own context gets long, write `keeper-stand.md` and let a fresh keeper take over.
