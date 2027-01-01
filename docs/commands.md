# Serge Code commands

Two kinds of commands: those of the program, typed in a terminal
(`serge-code …`), and those of the console, typed inside Serge Code itself
(`/…`). This page lists them all, with what they take.

*Version française : [commandes.md](commandes.md).*

## Program commands

In brackets: optional. In capitals: a value to give.

| Command | Arguments and options | What it does |
| --- | --- | --- |
| `serge-code` | `[--plan]` | Opens the console in the current folder. Starts the service if it is not running. `--plan`: the session starts in plan mode |
| `serge-code run REQUEST…` | `[--cwd FOLDER]` `[--plan]` `[--json]` | Sends one request, prints the answer and exits. Exit code 0 when the work ended well. `--cwd`: working folder (default: the current folder). `--json`: prints the events as JSON, one per line, for a script. `@path` in the request attaches a file |
| `serge-code sessions` | | Lists the sessions |
| `serge-code status` | | State of the service: version, model, authorized folders, address of the follow-up site |
| `serge-code stop` | | Stops the service |
| `serge-code daemon` | | Runs the service in the foreground. Not needed normally: it starts by itself |
| `serge-code service install` | | Installs the permanent service: it starts with the machine and restarts if it stops |
| `serge-code service restart` | | Restarts the service, for example after an update of the program |
| `serge-code service uninstall` | | Removes the permanent service |
| `serge-code folder add [PATH]` | | Authorizes a folder and its sub-folders (default: the current folder) |
| `serge-code folder list` | | Lists the authorized folders |
| `serge-code site` | `[--bind IP]` `[--port N]` `[--public-url ADDRESS]` | Without an option: where the follow-up site is. `--bind`: `127.0.0.1` by default (this machine only), `0.0.0.0` for all its networks. `--port`: 4781 by default. `--public-url`: the address a tunnel or a proxy publishes it at; `""` forgets it. See "Publishing the follow-up site" |
| `serge-code provider add` | | Adds a model provider. Asks one question at a time: where the key comes from, the name, the key (hidden input), then the models to keep |
| `serge-code provider list` | | Lists the providers and says whether each has its key |
| `serge-code provider remove NAME` | | Removes a provider |
| `serge-code remote` | | State of remote access: port, fingerprint of this host, paired devices |
| `serge-code remote open` | `[--bind IP]` `[--port N]` `[--address ADDRESS]` | Opens the remote access port. `--bind`: the IP address to listen on, `127.0.0.1` by default (this machine only), `0.0.0.0` for all its networks. `--port`: 4780 by default. `--address`: the address to give devices when a tunnel or a proxy stands in front, for example `wss://code.example.org`; `""` forgets it. All three are remembered, and the port can be moved without dropping connected devices |
| `serge-code remote close` | | Closes the port and every remote connection |
| `serge-code remote pair [NAME]` | | Opens the port if needed and shows a pairing token, valid 10 minutes, for one device, with the address to type on the device and the fingerprint of this host. `NAME`: a name given to the device in advance |
| `serge-code remote revoke DEVICE` | | Forgets a device, by name or fingerprint, and closes its connections |
| `serge-code connect ADDRESS` | `[--token TOKEN]` `[--name NAME]` `[--plan]` | Opens the console on a remote Serge Code. `ADDRESS`: `host:port`, or the `https://` address of a tunnel. `--token`: the token, the first time only. `--name`: the name of this device on the host (default: the machine's name) |
| `serge-code --version` | | Version of the program |
| `serge-code COMMAND --help` | | Help of a command |

The environment variable `SERGE_CODE_HOME=FOLDER` keeps the configuration,
the data and the service in that folder: this is how a second, separate
instance runs on the same machine.

## Console commands

They are typed in place of a message. Their names are in English, the same
everywhere; what the console answers follows the language of the machine.
### Sessions

| Command | Argument | What it does |
| --- | --- | --- |
| `/new` | | The next request opens a new session |
| `/sessions` | | Lists the sessions, numbered |
| `/load N` | number from `/sessions`, or identifier | Opens that session in this screen and shows its history again |
| `/remove` | | Deletes the current session, after confirmation |
| `/projects` | | Lists the Git repositories of the authorized folders, numbered |
| `/cd PATH` or `/cd N` | a path, or a number from `/projects` | Changes the folder where the next session will work |
| `/folders` | | Lists the authorized folders |
| `/authorize [PATH]` | a path; the current folder by default | Authorizes a folder and its sub-folders |

### Work

| Command | Argument | What it does |
| --- | --- | --- |
| `/go` | | Starts the work on the queued messages |
| `/unqueue N` | number of the queued message | Removes that message from the queue |
| `/stop` | | Interrupts the work in progress |
| `/mode [plan\|auto]` | no argument: toggles | `plan`: the model reads and proposes, writes nothing and runs nothing. `auto`: it works freely in the authorized folders. Choosing `plan` during the work stops the writes and the commands at once |
| `/test` | | Runs the tests of the project without any model: the commands listed under `[tests]` in `.serge-code/project.toml` (`commands = ["…", "…"]`), one after the other, with the count of tests as it comes. It costs nothing, and the model is told what they showed with your next message. The first time, when the project lists none, a model finds them, tries them and writes them there |
| `/cost`, `/usage` | | Cost of the session, in dollars and in tokens; during a turn, what it spent so far by role |
| `/notifications` | | What happened in every session (done, failed, a question asked), most recent first. Choosing one opens its session. While you are in a session, what another one has to tell shows at the top right until you read it |
| `/watch [cancel N]` | no argument: the list | What the sessions wait for to go on by themselves: a model that depends on something not ready yet (a version to be published, an image being built) arms a watch and is woken when it is time, with no console open. The list gives the next look of each; `/watch cancel N` gives one up. A long wait is looked at less and less often (`[watch] slow_down = false` turns that off) |
| `/report [N\|all] [QUESTION]` | no argument: the last exchange | A reporter, a model that took no part in the work, reads the record of the last exchange and tells in plain language who did what: how the lead understood the request, what it asked of each developer word for word, what the reviewer and the integrator said, what changed, what each role cost and what stands out. `N`: the last N exchanges, compared with each other; `all`: the whole session. A question after it is answered first: `/report 2 why did the second one cost so much more?`. The reporter is the session's main model (the lead, or the single model); it only reads; its cost is shown like that of a turn. The report is no part of the conversation with the models |
| `/copy` | | Copies the model's last answer, or the last report, to the clipboard of the terminal |

### Git

| Command | Argument | What it does |
| --- | --- | --- |
| `/diff` | | Shows the changes of the session's folder |
| `/worktree` | | Moves the session into a worktree of its own, on its own branch. Before the first message: the session that starts will work there from the beginning |
| `/commit [DETAIL]` | free text, optional | Has a commit prepared and made (it is a skill) |
| `/mr [DETAIL]` | free text, optional | Has a merge request opened, GitHub or GitLab (it is a skill) |

### Skills

| Command | Argument | What it does |
| --- | --- | --- |
| `/skills` | | Lists the available skills |
| `/SKILL-NAME [DETAIL]` | free text, optional | Starts that skill, for example `/review-diff` or `/write-tests the cart module` |

### Models and providers

| Command | Argument | What it does |
| --- | --- | --- |
| `/mcp` | | The connectors: MCP servers whose tools the lead (or the single model) is given, beside its own. The list tells how each one is |
| `/mcp add NAME ADDRESS` | a name, the `https://…` address of the server | Adds a connector and reads the list of its tools. A server that wants to know who calls then asks for `/mcp signin` or `/mcp token` |
| `/mcp signin NAME` | | Gives the page to open in a browser to sign in. On Serge Code's own machine signing in ends by itself; from another device, copy the address the browser arrived at and give it with `/mcp finish ADDRESS` |
| `/mcp token NAME` | | Gives a token, typed hidden, to a server that does not offer to sign in |
| `/mcp tools NAME` | | The tools of the connector: reads, changes, or never asked |
| `/mcp confirm NAME writes\|always\|never` | | When agreement is asked before a call: before what changes something (the default), before every tool, never |
| `/mcp trust NAME TOOL`, `/mcp untrust NAME TOOL` | | No longer ask for this tool, or ask again |
| `/mcp on NAME`, `/mcp off NAME`, `/mcp refresh NAME`, `/mcp signout NAME`, `/mcp remove NAME` | | Put back in use, turn off, list the tools again, forget the sign-in, remove |
| `/providers` | | Lists the providers |
| `/providers key NAME` | name of the provider | Replaces its key, typed hidden; its models and the roles do not change. A key the provider refuses is not kept |
| `/providers remove NAME` | name of the provider | Removes a provider. Adding one is done with `serge-code provider add`, so that the key is typed hidden |
| `/models NAME` | name of the provider | Lists the models this provider offers, numbered, with price and context when they are known |
| `/models NAME 1,3,5` or `/models NAME all` | numbers of the list | Chooses the models kept for this provider |
| `/model` | | Shows the model and the effort of each role for the session, and says when a choice comes from the session or from the project |
| `/model ROLE provider/model [EFFORT]` | role: `lead`, `developer`, `reviewer`, `integrator`, `summary`, `solo` | Changes the model of a role **for this session**, and its effort when given. Before the first message, the choice holds for the session about to start. For `developer`, the model and the effort given become the only ones the lead can hand a task to; a list to pick from is written in the configuration file (`models`, `efforts`) |
| `/model ROLE EFFORT` | for example `/model lead high` | Changes only the effort of a role, for this session |
| `/model ROLE EFFORT --at-most` or `--at-least` | | For `developer`, `reviewer` and `integrator`, whose effort the lead picks for each piece of work: with `--at-most` the effort given is the highest it may pick, with `--at-least` the lowest. Without either, it is always that effort |
| `/model ROLE auto` | | For the same three roles: the lead picks freely among every effort of the model; the default when no effort is set |
| `/model … --project` | added to either form above | Records the choice for the project, in `.serge-code/project.toml`: it holds for all its sessions |
| `/model … --global` | added to either form above | Records the choice in the general configuration |

Three levels decide the model of a role, the most precise wins: the session,
then the project, then the general configuration.

### Follow-up site

| Command | Argument | What it does |
| --- | --- | --- |
| `/site [--bind IP] [--port N] [--public-url ADDRESS]` | as `serge-code site` | Without an option: where the follow-up site is; with one: moves or publishes it |
| `/captures` | | Takes a version of the screenshots of the project's pages now, shown on the site |

### Remote access

| Command | Argument | What it does |
| --- | --- | --- |
| `/remote` | | State of remote access |
| `/remote open [--bind IP] [--port N] [--address ADDRESS]` | as `serge-code remote open` | Opens the port, or moves it |
| `/remote close` | | Closes the port |
| `/remote pair [NAME]` | a name given to the device in advance, optional | Shows a pairing token |
| `/remote revoke NAME` | name or fingerprint of the device | Forgets a device |
| `/connect ADDRESS [TOKEN]` | address of the host; the token the first time | Attaches this screen to a remote Serge Code |

### Other

| Command | What it does |
| --- | --- |
| `/help` | The list of commands |
| `/quit` | Leaves the screen; the service keeps running |

## In a message

| Writing | Effect |
| --- | --- |
| `@path/to/file` | Attaches that file to the message: image, PDF, text or other. The file is read on the machine where you type |
| `y` or `n`, alone on the line | Answers a request to authorize writing in a new folder |
| an answer, or the number of a suggestion | Answers a question asked by the model |

## Keys

| Key | Effect |
| --- | --- |
| Enter | Sends the message. Depending on the `[console] send` setting, this starts the work (`direct`) or only queues the message (`queue`, then `/go`) |
| Ctrl-C | Interrupts the work in progress |
| Ctrl-D | Leaves the screen |

## Settings

Settings are in `~/.config/serge-code/config.toml`, and what a project
declares in `.serge-code/project.toml` at its root. Both are described in the
[README](../README.md#configuration).

## The screen of the console

Started in a terminal, the console takes the whole screen: the conversation
above, the input line below, and under it the state of the session (mode,
model, cost). On leaving, the terminal shows again what it showed before.

| Gesture | Effect |
| --- | --- |
| `/` | opens the list of commands, filtered as you type; ↑↓ chooses, Tab completes, Enter confirms |
| a command followed by a space | proposes what it takes (`/remote `: `pair`, `open`, `revoke`, `close`, `status`), with what each choice does |
| `@` | proposes files and folders, folders first; Tab enters a folder |
| Enter | sends; Alt+Enter breaks the line |
| Esc | closes a menu, or interrupts the work in progress |
| PgUp, PgDn, wheel | scroll the conversation |
| ↑ ↓ | recall the messages already sent |
| Ctrl-C | clears the line; on an empty line interrupts the work, then, twice in a row, leaves |

Under the input line, a grey line says what the command being typed takes
and what it does. Pasting several commands at once runs them one after the
other.

When the model asks a question with suggested answers, they appear in a
panel above the input: choose with the arrows and Enter, or with a click, or
type your own answer. A request for authorization is settled the same way,
with "Authorize this folder" or "Refuse".

`/providers` opens the list of providers: add one (Anthropic, OpenAI,
Mistral, OpenRouter, Z.ai, Ollama, or any compatible API), paste its key (it
is not shown), tick the models to keep. `/model` without an argument sets a
role step by step: the role, the model, the effort, then for what (this
session, this project, everywhere). All of this also works from a remote
screen.

What cannot be undone asks for confirmation: `/remove`, `/remote close`,
`/remote revoke`. `/remote pair` without a name asks for the name of the
device.

The console takes the mouse so that the wheel scrolls. To select text, hold
Shift while dragging, as in any full-screen program; `/copy` copies the last
answer. To give the mouse back to the terminal: `[console] mouse = false` in
the configuration (PgUp and PgDn then scroll).

Without a terminal (redirected input), the console reads one line per
message and writes plain text: that is the mode for scripts.

## Opening remote access, step by step

By default the port listens on the machine itself only: nothing is exposed
until you ask. There are two ways to make it reachable.

**On the same network** (or a private one such as a VPN):

```
serge-code remote open --bind 0.0.0.0
serge-code remote pair phone
```

The second command shows the token and the addresses of the machine
(`192.168.1.27:4780`, for example): that is what is typed on the device.

**From the Internet, through a tunnel or a proxy** (Cloudflare Tunnel, nginx,
Caddy…): point a public name at the Serge Code port, over HTTP, with
WebSocket allowed, then record that name:

```
serge-code remote open --bind 0.0.0.0 --address wss://code.example.org
serge-code remote pair phone
```

`--bind 127.0.0.1` is enough when the tunnel runs on the machine itself,
outside a container. Serge Code does not configure the tunnel and depends on
none: it encrypts the conversation end to end by itself, the tunnel carries
unreadable bytes only. Do not put a login page in front of that name: a
client that is not a browser cannot pass it, and the protection is already
there (only paired devices and the holder of a valid token are listened to).

Then: `serge-code remote` lists the devices and shows who is connected,
`serge-code remote revoke NAME` forgets one, `serge-code remote close` closes
everything. A device remembers a host by its address: when the address
changes, it pairs again with a new token.

## Publishing the follow-up site

The site shows the screenshots of the pages, the documents and the mock-ups
of the projects, never a conversation. Every page keeps the list of projects
on its side.

Screenshots are taken by Serge Code itself, as the versions of a session:
V0 is the project before the session's first change, V1 its pages after the
first change, V2 after the next. A change that alters no page adds no
version. Nothing is added to the project for that: plain HTML pages are found
and served by Serge Code, and a project that must be started is described
once by the model (kept in Serge Code's data). `/captures` takes a version on
request. In the viewer, pick the versions (any number), the screens (any
number of pages), the width (phone, tablet, desktop), then see them side by
side, or two versions under a divider moved with the mouse, a finger or the
arrow keys. Opening a version shows it next to the one before, on the
screens it changed.
Documents open in a reader with their table of contents. It has **no password** and by default
listens on the machine itself only.

```
serge-code site
serge-code site --bind 0.0.0.0 --public-url https://follow.example.org
```

The first command says where it is. The second makes it listen on the
networks of the machine and records the address a tunnel or a proxy
publishes it at: that is the one remote screens are given. Protecting it is
up to you: put the login page of your tunnel or proxy in front of that name.
The site only answers when it is asked for by an IP address, by `localhost`
or by the name given to `--public-url`; under another name it answers 403.
