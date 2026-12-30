---
name: explain-code
description: Explain how a piece of code, a feature or a whole project works, from the code itself. Use when the user asks how something works, where something is done, or wants a tour of a project.
---

# Explain code

1. Find the entry points: the README, the manifest (package.json, Cargo.toml, pyproject.toml), the main file, the routes or commands.
2. Follow the path the question is about through the code: who calls what, where the data comes from and where it goes. Read the code; do not guess from names.
3. Answer the question first, in a few sentences. Then the path, step by step, each step with its file and line. Then what is surprising or fragile, if anything.

Say what you did not read. Change no file.
