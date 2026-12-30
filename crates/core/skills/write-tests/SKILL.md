---
name: write-tests
description: Write automated tests for existing code, in the project's own test framework and style. Use when the user asks to add, write or complete tests, or to cover a function or a module.
---

# Write tests

1. Find how the project tests: look for a test folder, existing test files, and the command that runs them (package.json, Makefile, pyproject.toml, composer.json, Cargo.toml). Use the same framework, file naming and style. Do not add a new framework.
2. Read the code to test, and one or two existing test files to copy their shape.
3. Cover what matters: the normal case, the limits (empty, zero, one, many), the error cases, and every branch of the code you can reach. One behaviour per test, with a name that says it.
4. A test must be able to fail: never assert something that is true whatever the code does.
5. Run the tests. If a new test fails, find out whether the test or the code is wrong. If the code is wrong, say so and do not change the code unless asked; never weaken a test to make it pass.

Finish with the list of tests added, the command you ran and its result.
