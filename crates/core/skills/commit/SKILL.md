---
name: commit
description: Commit the current changes with a clear message, after checking what is being committed. Use when the user asks to commit, save their work in Git, or prepare a commit.
---

# Commit

1. Look at what would be committed: `git status --short` and `git diff` (plus `git diff --staged`).
2. Do not commit secrets (keys, passwords, `.env` files) or build output. If you see some, stop and tell the user.
3. If the changes are several unrelated things, say so and propose separate commits.
4. Stage the files that belong together by name; avoid `git add -A` unless everything belongs.
5. Write the message in the style of the project's history (`git log -5 --oneline`): a short first line that says what changes for the reader of the history, a blank line, then why, when it is not obvious.
6. Commit. Do not push, amend or rewrite history unless the user asks.

Finish with the commit hash and its first line.
