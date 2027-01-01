# Serge Code

A terminal coding agent for Linux, written in Rust, that works with a **team of
models** paid per token: a lead that understands the request, cheaper
developers that do the work, a reviewer from another family, then the project's
own checks.

*Un agent de code en ligne de commande pour Linux, écrit en Rust, qui fait
travailler une équipe de modèles payés au jeton. L'interface est en français
et en anglais.*

**Status: early, and moving fast.** Everything listed below works and is
tested; Mistral is the provider it has been tried with for real. Anthropic,
OpenAI and the other providers are written from their documentation and have
not been tried with a real key yet.

## What works

- **A team for each request.** The lead (the most capable model) reads the
  code and may run commands to inspect, but has no tool to write files. It
  hands precise tasks to developers, choosing a model and an effort for each.
  A reviewer then compares the whole diff with the request, the checks named
  by the lead (the project's tests, linter, build) are run, and remarks or
  failures go back to the developer, three rounds by default. The lead verifies
  the result and reports, with the cost of each role.
- **Questions.** A model that needs something from you asks, in the middle of
  its work, and goes on when you answer; the question reaches every screen
  of the session. A tool that wants to write outside the authorized folders
  asks too, instead of being refused.
- **Attachments.** `@path` in a message joins a file: images go to models
  that see, PDFs to providers that take them, text is put in the message,
  anything else is kept where the tools can reach it.
- **Follow-up site.** A small read-only site (plain HTTP, local by default)
  shows what a console cannot: the screenshots of your pages as versions
  (V0 before the first change of a session, then V1, V2… after each change
  that alters a page), the project's documents and its mock-ups. Pick the
  versions and the screens to compare, side by side or under a divider. An
  integrator, a model that sees, looks at the screenshots and reports what
  is off. Nothing has to be added to the project: Serge Code takes the
  screenshots by itself.
- **Long sessions.** When a conversation passes a share of the model's
  context window it is replaced by its summary; the work goes on.
- **Memory.** Models keep what you ask them to remember, for a project
  (`.serge-code/memory.md`) or for you, and read it back in later sessions.
- **Several providers.** Mistral, Anthropic, OpenAI, OpenRouter, Z.ai,
  Ollama, or any OpenAI-compatible service; `serge-code provider add` asks
  where the key comes from, the key, then which models to keep.
- **Git.** `/diff`, `/commit`, `/mr` (GitHub or GitLab), and `/worktree` to
  give a session its own worktree. The tasks of a delegation are done in
  order; the lead may have independent ones done at the same time.
- **Confined commands**, when asked for: with `isolation = "landlock"`, a
  command run by a model reads everything but writes only in the authorized
  folders.
- **Skills in Claude's format** (the open Agent Skills format): a folder with
  a `SKILL.md`. Serge Code reads `.claude/skills/` and `~/.claude/skills/` as
  they are, plus `.serge-code/skills/` and `~/.config/serge-code/skills/`, and
  ships a few of its own (`review-diff`, `write-tests`, `fix-failing-tests`,
  `commit`, `merge-request`, `explain-code`, `browser-check`). Models see names and descriptions and load a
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

Every command, with what it takes, is listed in
[docs/commands.md](docs/commands.md) (in French:
[docs/commandes.md](docs/commandes.md)).

The console takes the whole terminal: the conversation above, the input line
below, the state of the session under it. Typing `/` opens the list of
commands with what each one does, a command followed by a space proposes what
it takes, `@` proposes files to attach, and what cannot be undone asks for
confirmation. Command names are in English: `/new`, `/sessions`, `/load N`,
`/remove`, `/go`, `/unqueue N`, `/mode [plan|auto]`, `/stop`, `/cost`,
`/report`, `/copy`, `/skills`, `/projects`, `/cd`, `/folders`, `/authorize`, `/diff`,
`/worktree`, `/commit`, `/mr`, `/providers`, `/mcp`, `/models`, `/model`, `/site`,
`/captures`, `/remote`, `/connect`, `/help`, `/quit`.

`/report` asks a model that took no part in the work to read the record of
the last exchange and tell who did what: what the lead asked of each
developer word for word, what was reviewed, what changed, what each role
cost. `/report 2` compares the last two exchanges; a question may follow.

Other commands: `serge-code sessions`, `status`, `stop`, `folder add [PATH]`,
`folder list`, `provider [add|list|remove]`, `remote [open|close|pair|revoke]`,
`connect ADDRESS`, `service [install|uninstall|restart]`, `daemon`.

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
mouse = true                    # the wheel scrolls the conversation; false gives the mouse back to the terminal

[remote]
port = 4780
bind = "127.0.0.1"              # this machine only; "0.0.0.0" opens it to its networks
address = "wss://code.example.org"   # optional: what devices are told to use when a tunnel stands in front
max_devices = 3                 # different devices connected at the same time
# bind, port and address are also set by: serge-code remote open --bind … --port … --address …

[site]
port = 4781                     # the follow-up site, plain HTTP
public_url = "https://code.example.org"   # optional: the address remote screens are given

[context]
compact_at = 0.7                # share of the context window at which a conversation is summarized

[commands]
isolation = "landlock"          # default "none": a command can do what your account can
```

Serge Code finds out by itself how to show a project. Plain HTML pages (an
`index.html` in the project, or in `public/`, `site/` or `www/`, and no
`package.json`) are served by Serge Code for the time of the screenshots. A
project that must be started is described once by the model, with its
`set_preview` tool; that is kept with Serge Code's data, not in the project.
A page whose scroll drives an animation is very tall and shows nothing when
photographed whole: with `frame = "screen"` each screenshot is what a window
shows, and `pages` lists one address per moment worth seeing.
A project may also say it itself in `.serge-code/project.toml`, which then
wins, and set what its page on the site offers:

```toml
[preview]                       # optional
start = "npm run dev"           # how to start the application
url = "http://127.0.0.1:3000"   # or: serve = "public", plain pages served by Serge Code
pages = ["/", "/contact"]       # the screens to follow
widths = [390, 768, 1440]
frame = "screen"                # default "page": the whole page. "screen": what a window shows

[site]
docs = ["README.md", "docs"]    # shown as documents (the default)
mockups = "maquettes"           # folder of mock-ups (default: maquettes/ or mockups/)

[[site.links]]
title = "Guide"
url = "https://example.org/guide"

[roles.lead]                    # this project's own models, over the general ones
model = "mistral/mistral-large-4"
```

The model of a role is decided at three levels, the most precise wins: the
session (`/model ROLE provider/model`), then the project (`--project`, the
`[roles]` above), then the general configuration (`--global`).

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

File tools are confined to the authorized folders, and a write outside them
is put to you. Commands are another matter: by default a command run by a
model can touch anything your account can. Set `isolation = "landlock"` in
`[commands]` to confine their writes to the authorized folders (reading stays
open, the network too).

The API keys stay with the service: they are taken out of the environment of
every command it starts, and out of whatever a tool returns before it reaches
a model, the journal or a screen.

A paired device has the power of the user of the machine: it asks models to
run commands there. Pair only devices you would let type in your terminal,
and revoke one that is lost (`serge-code remote revoke NAME`).

The follow-up site has no password: it listens on the machine only until you
say otherwise (`serge-code site --bind … --public-url …`), only serves files
that are really inside the project, and never shows a word of a conversation.
Protecting it once published is up to you.

The service and the remote channel were read by an independent reviewer; what
was found is fixed and covered by tests that replay each case. The
cryptographic design itself has not been reviewed by an outside cryptographer.

## Layout

- `crates/core`: the service, sessions and journal, tools, providers, and the
  client side of the local protocol (JSON lines on a Unix socket).
- `crates/cli`: the `serge-code` program: console, headless `run`, service.

## License

Apache-2.0.
