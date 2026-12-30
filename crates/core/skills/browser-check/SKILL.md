---
name: browser-check
description: Open the application in a real browser to check a change: that the page shows what it should, that a click or a form works, that the console has no error, and that the layout has no overlapping or overflowing text. Use after changing a web page, a template, a stylesheet or front-end code, or when the user asks to check, test or screenshot a page.
---

# Check a change in the browser

This uses `playwright-cli` through run_command. If `playwright-cli` is not installed, say so and stop: it is installed with `npm install -g @playwright/cli@latest`.

## Steps

Work from a scratch folder, so that the browser leaves no file in the project: `mkdir -p ~/.cache/serge-code/browser && cd ~/.cache/serge-code/browser` at the start of each command that calls `playwright-cli`. Screenshots go there too, never in the repository.

1. **Have the application running.** Use the address the project or the user gives. If you must start it yourself, start it in the background so that the command returns (`some-server > /tmp/server.log 2>&1 &`), wait a second, and remember to stop it at the end.
2. **Open the page**: `playwright-cli open <url>`. The browser has no window and stays open between commands.
3. **Read the page as text**: `playwright-cli snapshot`. Elements have references such as `e12`.
4. **Act as a user would**: `playwright-cli click e12`, `playwright-cli fill e7 "text"`, `playwright-cli press Enter`. Take a snapshot again and check that the page changed as expected.
5. **Read the console**: `playwright-cli console`. An error there is a finding, even when the page looks right.
6. **Measure the layout.** A text snapshot does not show margins or overlaps. For each width that matters (phone 390, tablet 768, desktop 1440):
   ```sh
   playwright-cli resize 390 800
   playwright-cli --raw eval "$(cat <folder of this skill>/scripts/layout.js)"
   ```
   The script lists texts that overlap, content wider than the window and cut text. Fix what it reports, then run it again.
7. **Take screenshots when asked**, or when the change is visual: `playwright-cli screenshot --full-page --filename=<name>-390.png`. Say where the files are. Look at them with view_image when you have that tool.
8. **Close**: `playwright-cli close`, and stop any server you started.

## Report

What you opened, what you did, what you saw: the text that proves the change works, the console result, the layout measures at each width, and the screenshot files. Say plainly what you could not check.
