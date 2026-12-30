# Serge Code

A terminal coding agent for Linux, written in Rust, that works with a **team of
models** paid per token: a lead that understands the request, cheaper
developers that do the work, a reviewer from another family, then the project's
own checks.

*Un agent de code en ligne de commande pour Linux, écrit en Rust, qui fait
travailler une équipe de modèles payés au jeton. L'interface est en français
et en anglais.*

**Status: early.** The service, the sessions, the tools, the team of models,
skills, the browser and encrypted remote access work, with Mistral as the
first provider. The follow-up site and other providers are being built.

## What works

- **A team for each request.** The lead (the most capable model) reads the
  code and may run commands to inspect, but has no tool to write files. It
  hands precise tasks to developers, choosing a model and an effort for each.
  A reviewer then compares the whole diff with the request, the checks named
  by the lead (the project's tests, linter, build) are run, and remarks or
  failures go back to the developer, three rounds by default. The lead verifies
  the result and reports, with the cost of each role.
- **Skills in Claude's format** (the open Agent Skills format): a folder with
  a `SKILL.md`. Serge Code reads `.claude/skills/` and `~/.claude/skills/` as
  they are, plus `.serge-code/skills/` and `~/.config/serge-code/skills/`, and
  ships a few of its own (`review-diff`, `write-tests`, `fix-failing-tests`,
  `commit`, `explain-code`, `browser-check`). Models see names and descriptions and load a
  skill when a task calls for it; the lead names the skills a developer must
  follow; `/skill-name` starts one by hand.
- **A real browser.** The built-in skill `browser-check` drives
  [`playwright-cli`](https://github.com/microsoft/playwright-cli) from the
  shell: open the application, click, read the console. A text snapshot does
  not show margins or overlaps, so the skill comes with a script that
  measures the page at phone, tablet and desktop widths and reports texts
  that overlap, content wider than the window and cut text. It needs
  `npm install -g @playwright/cli@latest` and a browser
  (`playwright-cli install-browser chromium --with-deps`).
- **Remote access, encrypted from end to end.** `serge-code remote pair`
  opens a port and shows a token; on another machine,
  `serge-code connect HOST:PORT --token TOKEN` pairs that device once, and
  later connections need no token. The channel is encrypted by Serge Code
  itself (Noise): a tunnel or a proxy in between carries ciphertext only.
  Devices are listed and revoked with `serge-code remote`. The protocol is
  documented for other clients in
  [docs/remote-protocol.md](docs/remote-protocol.md), with a small independent
  client in Python as an example ([docs/examples/client.py](docs/examples/client.py)).
- **Always there.** `serge-code service install` makes the service a systemd
  user unit: it starts with the machine and restarts if it stops. A screen
  whose connection drops, local or remote, reconnects by itself and picks its
  session up from the last event it saw. Started in a folder, the console
  lists the sessions that already exist for that folder: resume one, or just
  write to start a new one.
- One **service** owns every session; a terminal is only a view. Work goes on
  when the terminal is closed, and several terminals on one session show the
  same thing, because each replays the session's numbered journal.
- **Tools** for the model: read, list, glob, grep, edit, write, run a command.
  Paths are confined to the folders you authorize (sub-folders included).
- **Mistral** as the first provider, with streaming, tool calls, reasoning
  effort, prompt caching and the cost of each request.
- **Two-step sending**: with `send = "queue"`, Enter only queues a message and
  `/go` starts the work on everything queued, from any screen.
- **Modes**: automatic, or `plan` (reads and proposes, writes and runs nothing).
- Sessions survive a restart of the service.
- Project instructions are read from `AGENTS.md` and `CLAUDE.md`.

## Try it

```sh
cargo build --release
export MISTRAL_API_KEY=...          # or ~/.config/serge-code/keys.toml
cd your/project
./target/release/serge-code         # the console; it asks before authorizing the folder
./target/release/serge-code run "explain what this project does"
```

Console commands: `/new`, `/sessions`, `/load N`, `/remove`, `/go`,
`/unqueue N`, `/mode [plan|auto]`, `/stop`, `/cost`, `/skills`, `/projects`,
`/cd`, `/remote`, `/connect`, `/help`, `/quit` (French names work too:
`/aide`, `/cout`, `/retire`, `/projets`).

Other commands: `serge-code sessions`, `status`, `stop`, `folder add [PATH]`,
`folder list`, `remote [open|close|pair|revoke]`, `connect ADDRESS`,
`service [install|uninstall|restart]`, `daemon`.

## Configuration

`~/.config/serge-code/config.toml` (every key is optional):

```toml
language = "fr"                 # "fr" or "en"; default: from the environment

[[folders]]
path = "/home/me/work"          # authorized with all its sub-folders

[providers.mistral]
kind = "mistral"
key = "env:MISTRAL_API_KEY"     # or put it in keys.toml: [keys] mistral = "..."

[roles.lead]
model = "mistral/mistral-large-4"
effort = "high"

[roles.developer]
models = ["mistral/mistral-5-flash"]    # the lead picks from this list
efforts = ["low", "high", "max"]        # and sets the effort task by task

[roles.reviewer]                # default: the lead's model
model = "mistral/mistral-large-4"

[chain]
team = true                     # false: one model works alone (roles.solo, else the lead)
review_rounds = 3               # a default, not a cap

[console]
send = "queue"                  # "direct": Enter starts the work; "queue": /go does

[remote]
port = 4780
bind = "127.0.0.1"              # for a tunnel on the same machine; "0.0.0.0" opens it to the network
max_devices = 3                 # different devices connected at the same time
```

Data lives in `~/.local/share/serge-code/`. `SERGE_CODE_HOME=/some/dir` moves
configuration, data and socket under one directory, which is how a second,
separate instance runs on the same machine.

## Benchmark

`bench/run.py` runs every task of `bench/tasks` under every configuration of
`bench/configs` and reports, for each, whether the task's check passes, the
cost and the time. A task is a small project, a request, and tests the agent
never sees. `bench/run.py --validate` checks the tasks themselves, without any
model: each must fail as given and pass with its reference solution.

## Safety

Commands run by the model are **not sandboxed yet**: a command can touch
anything your account can. File tools are confined to the authorized folders.
Run it on code you can restore.

## Layout

- `crates/core`: the service, sessions and journal, tools, providers, and the
  client side of the local protocol (JSON lines on a Unix socket).
- `crates/cli`: the `serge-code` program: console, headless `run`, service.

## License

Apache-2.0.
