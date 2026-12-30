---
name: fix-failing-tests
description: Find out why tests, a build or a linter fail, and fix the cause. Use when the user says the tests fail, the build is broken, CI is red, or pastes an error from a check.
---

# Fix failing checks

1. Run the failing command yourself and read the whole output: the first error is usually the cause, the rest are consequences.
2. Reproduce one failure alone if the tool allows it (a single test, a single file).
3. Find the cause in the code, not in the test, unless the test itself is plainly wrong. Read the code the error points to and what changed recently (`git log -5 --stat`, `git diff`).
4. Fix the cause with the smallest change. Never silence a failure: no skipped test, no loosened assertion, no ignored lint rule, unless the user asks for it.
5. Run the failing command again, then the whole suite, to see that nothing else broke.

Finish with the cause in one sentence, what you changed, and the commands you ran with their results. If something still fails, say exactly what.
