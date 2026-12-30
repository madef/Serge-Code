---
name: review-diff
description: Review the uncommitted changes (or a given commit range) for bugs, missed cases and things nobody asked for. Use when the user asks to review, check or proofread a diff or their current changes.
---

# Review a diff

1. Get the changes: `git status --short`, then `git diff` (and `git diff --staged`). If the user named a range or a branch, use `git diff <range>`. New files are not in `git diff`: read them.
2. For each changed file, read enough of the surrounding code to judge the change: its callers, its tests.
3. Look for, in this order:
   - behaviour that is wrong, or that breaks a caller or a test;
   - cases the change forgets: empty input, errors, limits, concurrent use;
   - tests that are missing for new behaviour, or that test nothing;
   - leftovers: debug output, commented-out code, unrelated edits.
4. Do not report style unless the project's own rules are broken.

Answer with the findings, most serious first. For each: the file and line, what goes wrong and in which situation, and what to do instead. Say plainly when you found nothing. Do not change any file unless the user asks.
