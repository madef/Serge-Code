# Talking to a Serge Code service

This document is for developers who want to write their own client for Serge
Code: a mobile application, an editor plug-in, a web back end, another
terminal. It describes everything that crosses the wire. The reference
implementation is in `crates/core/src/remote/` (channel) and
`crates/core/src/protocol.rs` (messages).

A Serge Code **service** owns the sessions and does the work. A **client** is
only a view: it sends requests and receives events. There are two ways to
reach a service, carrying exactly the same messages:

| Way | Transport | Protection |
| --- | --- | --- |
| Local | Unix socket, one JSON document per line | The socket is readable by its owner only |
| Remote | WebSocket, binary frames | End-to-end encryption by Serge Code itself (Noise) |

Part 1 describes the remote channel. Part 2 describes the messages, which are
the same on both.

## Part 1. The remote channel

### What it guarantees

The channel is encrypted and authenticated between the two Serge Code ends.
Whatever sits in between (a tunnel, a reverse proxy, a TLS terminator) carries
ciphertext and cannot read or change it. TLS around the WebSocket is welcome
but is not what protects the content.

An intermediary still sees: the addresses of both ends, when they talk, the
size of each frame, and the one-byte frame type. It does not see: the
conversation, file contents, paths, project or session names, the name of the
device, nor the pairing token.

### Vocabulary

- **Host**: the machine whose service is reached. It listens on a TCP port
  (`[remote] port`, default 4780, bound to `127.0.0.1` by default so that a
  tunnel or a proxy on the same machine can forward to it).
- **Device**: a client installation. It has a long-term key pair.
- **Pairing**: the first contact, authenticated by a token the host's user
  reads out. After it, each end knows the other's public key. It is done once.
- **Token**: 20 random bytes shown as base32 in eight groups of four, for
  example `BPJT-FNEZ-FTOI-4IE5-5IXZ-FKD5-BODP-LMVZ`. It pairs one device,
  once, and expires (`[remote] token_minutes`, default 10). Asking for a new
  token cancels the previous one. Five failed attempts cancel it too.

### Cryptography

Everything is the [Noise Protocol Framework](https://noiseprotocol.org/noise.html),
revision 34, with these choices:

| Item | Value |
| --- | --- |
| Key agreement | X25519 |
| Cipher | ChaCha20-Poly1305 |
| Hash | SHA-256 |
| Pairing handshake | `Noise_XXpsk3_25519_ChaChaPoly_SHA256` |
| Later handshakes | `Noise_IK_25519_ChaChaPoly_SHA256` |
| Prologue, both handshakes | the 19 ASCII bytes `serge-code/remote/1` |
| Pairing pre-shared key | `SHA-256("serge-code/pair/1" ‖ token)`, token being its 20 raw bytes |

The device is always the Noise **initiator**, the host the **responder**. Each
end uses its long-term X25519 key pair as its Noise static key. Every
connection runs a fresh handshake with fresh ephemeral keys, so every
connection has new session keys.

Any Noise library that supports these patterns works (the reference uses the
Rust crate `snow`).

Token text to bytes: remove dashes and spaces, ignore case, decode RFC 4648
base32 without padding (alphabet `A`–`Z`, `2`–`7`); the result must be exactly
20 bytes.

A **fingerprint** names a public key for humans: the first 8 bytes of the
SHA-256 of the 32-byte public key, in lowercase hexadecimal, in four groups:
`d250-f800-92aa-fbf9`.

### Frames

The device opens a WebSocket to the host (`ws://host:port`, or `wss://…`
through a tunnel; the path is ignored). Every message is a **binary**
WebSocket message whose first byte is the frame type:

| Type | Name | Body |
| --- | --- | --- |
| `0x01` | pair | A message of the pairing handshake |
| `0x02` | connect | A message of the connect handshake |
| `0x10` | data | A Noise transport message |
| `0x7f` | error | A UTF-8 reason, in clear; the sender then closes |

Both ends send a WebSocket ping every 30 seconds so that tunnels keep the
connection open. Text messages are ignored.

The host refuses a WebSocket request that carries an `Origin` header (HTTP
403): browsers always send one, and a web page must not be able to reach the
port. A client that is not a browser sends none. A WebSocket message larger
than 128 KiB closes the connection: every frame of the protocol is far below.

### Pairing (first contact)

```
device                                              host
  | -- 0x01 ‖ XXpsk3 message 1 (e) ------------------> |
  | <- 0x01 ‖ XXpsk3 message 2 (e, ee, s, es) -------- |
  | -- 0x01 ‖ XXpsk3 message 3 (s, se, psk) ---------> |   payload: {"name":"my laptop"}
  | <- 0x10 ‖ first data frame: the welcome ---------- |
```

- The payload of message 3 is a JSON object with the name the device wants to
  show on the host (optional, at most 40 characters). It is encrypted.
- Only a device that holds the token can produce message 3; the host refuses
  anything else with the error `pairing_refused`.
- When the handshake ends, each end reads the other's static public key from
  the handshake state and **stores it**: the host adds the device to its list,
  the device remembers the host's key for this address.
- The connection then continues as a normal connection: there is no need to
  reconnect after pairing.

### Connecting (every later contact)

```
device                                              host
  | -- 0x02 ‖ IK message 1 (e, es, s, ss) -----------> |
  | <- 0x02 ‖ IK message 2 (e, ee, se) --------------- |
  | <- 0x10 ‖ first data frame: the welcome ---------- |
```

- The device builds the handshake with the host public key it stored at
  pairing. If someone else answers at that address, message 2 cannot be read:
  the device must stop and tell its user, never fall back to pairing by itself.
- The host learns the device's key from message 1 and looks it up. An unknown
  or revoked key gets the error `unknown_device`.
- **Send a first request within 20 seconds of the welcome** (`status` is
  enough). Message 1 alone could be a copy that someone recorded and sent
  again: until the device has sent one message that decrypts, the host treats
  the connection as unproven, does not record the visit, and closes it after
  20 seconds.

### Data frames

After the handshake both ends are in Noise transport mode. One protocol
message (one JSON document, UTF-8) is sent as one or more data frames:

```
frame      = 0x10 ‖ Noise transport ciphertext
plaintext  = last ‖ bytes        last: 1 for the final frame of a message, else 0
```

A sender cuts a message into chunks of at most 60 000 bytes; a Noise message
cannot exceed 65 535 bytes, tag included. A receiver appends the `bytes` of
each frame until `last` is 1. A message never interleaves with another in the
same direction. A frame that does not decrypt means the channel is broken:
close it. A message is 64 MiB at most once its frames are put together; a
longer one closes the connection.

### The welcome

The first message from the host tells the device that it is accepted:

```json
{"type":"welcome","version":"0.2.0","device":"c628-8e8f-0a6e-11f3","name":"my laptop","host":"d250-f800-92aa-fbf9"}
```

`device` is the fingerprint of the device's key as the host sees it, `host`
the fingerprint of the host's key. After the welcome, the device sends
requests and the host sends replies and events, as described in part 2.

### Errors before the welcome

| Reason | Meaning |
| --- | --- |
| `no_pairing_in_progress` | No token is waiting on the host (never asked, expired, or already used) |
| `pairing_refused` | The pairing handshake failed: wrong token, or a token that expired, was replaced or served another device while this handshake was under way |
| `unknown_device` | The device's key is not in the host's list (never paired, or revoked) |
| `too_many_devices` | The host already has `[remote] max_devices` different devices connected. During a pairing, nothing was recorded and the token was not spent: it serves again once there is room |
| `closed` | Remote access was closed on the host while the device was connecting |
| `host_error` | The host could not read or write its list of devices; its log says why |
| `bad_handshake` | The connect handshake could not be read (wrong host key, wrong prologue) |
| `bad_frame` | The first frame was neither pair nor connect |

The reason is a short identifier sent in clear text, before any encryption:
anyone in between can forge one. Show it, never act on it: in particular, an
error must never make a client start a pairing by itself.

The whole handshake, WebSocket upgrade included, must end within 20 seconds:
after that the host closes the connection, whatever was sent in the meantime.
The host also handles a limited number of handshakes at the same time (32);
beyond, new connections are closed at once and the client retries.

### Limits and lifetime

- `max_devices` counts **different devices** connected at the same time. One
  device may open several connections (several tabs), and one connection may
  follow several sessions.
- A paired device stays paired until the host's user revokes it. Revoking
  closes its connections at once, drops the requests it had sent that were
  not started yet, and makes its key useless.
- The name of a device is the one given on the host with the token
  (`remote_pair` `name`), or else the one the device asks for; a name already
  borne by another device gets a suffix (`phone-2`).
- When a connection drops, reconnect and `attach` again with the last `seq`
  you saw: the host sends only what you missed. A client should do this by
  itself, retrying with growing pauses: the host may be restarting, and its
  sessions, its port and its list of devices come back as they were.
- Nothing received for 75 seconds, not even a ping or a pong, means the other
  end is gone: close and reconnect.
- A remote client can do everything a local one can, providers and their
  keys included, except `shutdown`, the `remote_*` requests that change
  remote access and `site_set`: those answer `not_allowed_remotely`.

### What to store, on each side

| Side | What | Secret? |
| --- | --- | --- |
| Device | Its own key pair | The private key is secret |
| Device | For each host: address and host public key | No, but must not be changed by others |
| Host | Its own key pair | The private key is secret |
| Host | For each device: name, public key, dates | No, but must not be changed by others |

A device must never send its private key, and never needs the token again
after pairing.

### Security notes

- The token is 160 bits of randomness, so the pairing key cannot be guessed,
  even by an intermediary that records the handshake and tries offline.
- Session keys are new at every connection (forward secrecy: recording today's
  traffic and stealing a long-term key later does not open it).
- A token pairs one device: it is checked when the handshake ends and spent in
  the same step, so a handshake started earlier and kept waiting cannot use a
  token that has served, expired or been replaced.
- A device is recognised by its whole public key. The fingerprint (64 bits)
  is for people to compare and to name a device, never to let one in.
- **A paired device has the power of the host's user.** It asks models to run
  commands on the host, with that user's rights: it can therefore read what
  that user can read, the configuration of Serge Code included. The requests
  that are refused to remote clients (`remote_*`, `site_set`, `shutdown`)
  keep an honest client in its lane; they are not a wall against a device
  that is hostile. Pair only devices you would let type in your terminal,
  and revoke one that is lost.
- The design has not been reviewed by an outside cryptographer yet.
- Not covered: hiding traffic sizes and timing, denial of service, and
  post-quantum attackers.

## Part 2. Messages

Every message is one JSON object. On the local socket each object is one line.
On the remote channel each object is one encrypted message.

### Requests and replies

A request has a number `id`, chosen by the client, and an operation `op`. The
service answers each request with one reply carrying the same `id`.

```json
{"id":4,"op":"send","session":"46dae286","text":"Add a test for carre()","go":true}
{"type":"reply","id":4,"ok":true,"data":{"id":1,"started":true}}
{"type":"reply","id":5,"ok":false,"error":"unknown_session: 0000"}
```

An error is a short code, sometimes followed by `: detail`.

| `op` | Fields | Reply `data` |
| --- | --- | --- |
| `hello` | `client`, `version` | `version` |
| `status` | | `version`, `send` (`direct` or `queue`), `language`, `folders`, `team`, `model`, `model_ready`, `sessions`, `site` (`local` and `public` addresses of the follow-up site) |
| `list_sessions` | | `sessions`: list of session descriptions |
| `list_projects` | | `projects`: Git repositories under the authorized folders |
| `list_skills` | `cwd` | `skills`: `name`, `description`, `origin` |
| `new_session` | `cwd`, `mode`? | `session`: a session description. Error `folder_not_authorized: <path>` |
| `attach` | `session`, `after_seq`? | `session`. Then the journal after `after_seq`, then live events |
| `detach` | `session` | |
| `send` | `session`, `text`, `go`?, `attachments`? | `id` of the queued message, `started` |
| `answer` | `session`, `question`, `allow`? or `text`? | `answered`: false when the question no longer waits (already answered, or withdrawn), or when an authorization was answered with `text` instead of `allow` |
| `go` | `session` | `started` |
| `unqueue` | `session`, `message` | `removed` |
| `stop` | `session` | `stopped` |
| `set_folder` | `session`, `cwd` | `cwd`. Moves a session to another authorized folder, between two turns; it keeps its conversation. A `folder_changed` event follows |
| `set_mode` | `session`, `mode` (`auto` or `plan`) | |
| `remove_session` | `session` | |
| `authorize_folder` | `path` | `added`, `path` |
| `diff` | `session` | `status` (short Git status), `diff` (against the last commit) |
| `worktree` | `session` | `cwd`: the session now works in a Git worktree of its own |
| `test` | `session` | Runs the tests of the project, the `commands` of the `[tests]` section of its `.serge-code/project.toml`, one after the other and without any model: `started`, `commands`. It is a turn like another (`turn_started`, a `check` event for each command, `progress` while one runs, a closing `assistant_text`, `turn_ended` at no cost) and can be stopped. What it showed is told to the model with the user's next message. When the project lists no command: `asked`, and a model is asked to find them, write them there and run them. A message whose text is exactly `/test` does the same, for a client without a command of its own |
| `capture` | `session` | `path`, `pages`, `version`, `new`: the pages photographed now as the next version of the session; `new` is false when they look exactly as in the last version, and `version` is then that one |
| `report` | `session`, `exchanges`?, `question`? | `started`, `exchanges` (how many the report covers), `model`. Starts a reporter on the last `exchanges` exchanges (1 when absent, 0 for all): see Reports. Errors: `busy` while the session works, `nothing_to_report` before its first finished exchange |
| `provider_list` | | `providers` (`name`, `kind`, `base_url`, `has_key`, `models`), `kinds` |
| `provider_models` | `name` | `models` offered by the provider, `kept` |
| `models_set` | `provider`, `models` | |
| `role_list` | `session`? | `roles`, `team`; with a session, the roles that session uses and `origin`: for each role, `session`, `project` or `global` |
| `role_set` | `role`, `model`?, `effort`?, `effort_mode`?, `session`?, `scope`? | `roles`, `scope`. `scope` is `session` (the default with a session), `project` or `global` (the default without). For `developer`, `model` and `effort` replace the lists the lead picks from: they become the only choice |
| `provider_list` | | `providers` (for each: `name`, `kind`, `base_url`, `has_key`, `models` kept), `kinds` (what can be added: `anthropic`, `openai`, `mistral`, `openrouter`, `zai`, `ollama` (an Ollama on the host itself, no key), `ollama-cloud` (Ollama's own servers, paid by the token, key from ollama.com), `openai-compatible`) |
| `provider_add` | `name`, `kind`, `key`?, `base_url`? | `models` the provider offers (each with `id`, `known`, `input`, `output` prices), maybe `warning`. The key travels inside the encrypted channel, is stored on the host and never comes back |
| `attachment` | `session`, `message`, `index`?, `max_side`? | `name`, `media_type`, `data` (base64): the `index`-th file (from 0) joined to the message `message` (the `id` of its `queued` event), read back from the host. With `max_side`, an image larger than that comes smaller, as a JPEG: for a thumbnail. Error `unknown_attachment` |
| `provider_key` | `name`, `key` | Replaces the key of a provider; its models and the roles stay. The key is tried first: error `key_refused` if the provider refuses it, and the earlier one is kept. Maybe `warning` when it could not be tried (provider not reached). Errors `unknown_provider`, `empty_key` |
| `provider_remove` | `name` | |
| `mcp_list` | | `connectors` (see Connectors), `confirms` (`writes`, `always`, `never`), `redirect` (the return address the host uses when a sign-in names none) |
| `mcp_add` | `name`, `url`, `token`?, `confirm`? | The connector as in `mcp_list`, its tools listed. Replaces the connector of that name. Errors `bad_name`, `bad_url` (the address starts with `https://`), `bad_confirm`. The token travels inside the encrypted channel, is stored on the host and never comes back |
| `mcp_set` | `name`, `confirm`?, `enabled`?, `token`?, `trust`?, `untrust`? | The connector. `trust` names a tool the user is no longer asked about, `untrust` one to ask about again. Error `unknown_connector` |
| `mcp_sign_in` | `name`, `redirect`? | `url` (the page to open in a browser), `redirect` (where the server will send the browser back). Errors `no_sign_in` (the server only takes a token), `registration_refused` (the server does not accept this return address), `port_taken` |
| `mcp_finish` | `callback` | `name`, `connector`. `callback` is the address the browser was sent back to, whole or only its parameters. Errors `unknown_sign_in`, `sign_in_refused` |
| `mcp_sign_out` | `name` | Forgets the tokens and the registration |
| `mcp_refresh` | `name` | The connector, its tools listed again |
| `mcp_remove` | `name` | |
| `site_set` | `bind`?, `port`?, `public_url`? | `enabled`, `listening`, `bind`, `port`, `public_url`, `local_only`; local clients only. Without a field, the state of the follow-up site; with one, moves it or records its public address (`""` forgets it) |
| `notifications` | `after`?, `follow`? | `notifications`: what happened in the sessions, oldest first, after number `after` (all those kept, the last 500, when absent). `follow: true` also sends the next ones to this client as they come, `follow: false` stops that. See Notifications |
| `watch_list` | | `watches`: the watches of every session, soonest first (each a watch, with the `session` and its `title`), and `now`, the host's time in milliseconds. See Watches |
| `watch_cancel` | `session`, `watch` | `cancelled`: false when the session has no watch of that number |
| `remote_status` | | `open`, `port`, `bind`, `addresses` (what a device can be given: the recorded public address first, then the ones the port listens on), `local_only` (true when only the host itself can reach the port), `max_devices`, `fingerprint`, `pairing`, `devices` |
| `remote_open` | `bind`?, `port`?, `address`? | `open`, `port`, `bind`, `addresses`, `local_only`; local clients only. The three fields move the port or record the public address (`""` forgets it) and are kept |
| `remote_close` | | local clients only |
| `remote_pair` | `name`? | `token`, `minutes`, `port`, `fingerprint`, `addresses`, `local_only`; local clients only |
| `remote_revoke` | `device` (name or fingerprint) | `revoked`; local clients only |
| `shutdown` | | local clients only |

A session description: `id`, `title`, `cwd`, `mode`, `working`, `asking` (a
question waits for the user), `queued`, `watching` (how many watches it has
armed), `last_seq`, `updated`.

`send` with `go: true` starts the work at once; with `go: false` it only
queues the message; without `go` the host's `[console] send` setting decides.
`go` starts the work on everything queued.

### Attachments

A message may carry files: images, PDF, text, anything.

```json
{"id":7,"op":"send","session":"46dae286","text":"Why is this page broken?","go":true,
 "attachments":[{"name":"screen.png","media_type":"image/png","data":"iVBORw0KGgo..."}]}
```

`data` is the content in base64. `media_type` is optional: it is guessed from
the name. There is no size limit in the protocol: on the remote channel a long
message is cut into frames (part 1). The service keeps the file with the
session. An image goes to the model as an image when the model reads images;
a PDF as a document when the provider takes them; a text file is put into the
message; any other file is left on disk, where the model can reach it with
its tools. The `queued` event lists what was joined, without the content.

### Questions

The service can put a question to the user while it works. A question goes to
every screen of the session as a `question` event; the work waits; the first
`answer` wins and the others get `answered: false`. Every screen then receives
an `answered` event. A client should show a waiting question prominently: the
session does nothing until it is answered or stopped. `asking` in a session
description tells that a question is waiting, for lists and notifications.

There are two kinds, told apart by `path`:

| Kind | `question` event | How to answer |
| --- | --- | --- |
| The model needs something from the user | `text`, maybe `options` (suggested answers); no `path` | `answer` with `text`: free text, or one of the options |
| A tool wants to write outside the authorized folders | `text` and `path`, the folder to authorize | `answer` with `allow`: true authorizes the folder for good |

```json
{"type":"event","session":"46dae286","seq":12,"time":1798640000000,"kind":"question","id":3,"text":"Keep the old API as an alias?","options":["yes","no"]}
{"id":9,"op":"answer","session":"46dae286","question":3,"text":"yes"}
{"type":"event","session":"46dae286","seq":13,"time":1798640004000,"kind":"answered","id":3,"text":"yes"}
```

A model can also simply end its turn with a question in its text: the turn
ends (`turn_ended`), and the user's next `send` is the answer.

A question that nobody will answer is **withdrawn**: when its turn is stopped
or ends, every screen receives an `answered` event for it with neither `allow`
nor `text`. A client must then stop treating what the user types as an answer.
In the same way, a `turn_ended` event means that no question of that turn
waits any more. Several questions may wait at the same time (two developers
asking for two folders): keep them all, and answer each by its `id`.

### Changing project

A session works in one folder. To work on another project, a client does
what the console does: `list_projects` gives the Git repositories found
under the authorized folders, and `new_session` with the chosen `cwd` starts
a session there (`authorize_folder` first if the folder is not authorized
yet; the console asks its user). A client that prefers to keep one
conversation and move it can use `set_folder` instead.

### Adding a provider from a remote client

`provider_list` says which kinds exist and which providers already have a
key. `provider_add` records one with its key and answers the models it
offers; `models_set` keeps the ones chosen; `role_set` then gives a model to
a role, for the session, the project or everything. That is the whole path
from "no key" to "this session runs on that model", and all of it is open
to a paired device.

### Writing during the work

A `send` that starts the work (`go` true, or absent with the console in
direct mode), made while a turn is running and without attachments, does
not wait for the end of the turn. The session emits `interjected` instead
of `queued`, and the message goes to the model that talks to the user:

- When that model has the hand (a single model, or the lead between two
  delegations), it reads the message at its next step, and answers, adapts
  or asks.
- When the lead waits for its developers, a stand-in of the lead (same
  model, the conversation as it was, the record of the work in progress)
  reads it, while the team goes on. It does one of four things: it answers
  (`assistant_text`); it passes a precision on to the developers, who read
  it at their next step (a `notice` says so); it interrupts the delegation,
  and the lead takes the hand back with the message; or it keeps the
  message for after the work, which is then `queued` and starts the next
  turn. Before a large change it asks the user, by an ordinary question,
  whether to take it now or after.

A message with attachments, a `send` with `go` false, and a message sent
while a report or `/test` runs are queued as before. What the stand-in
costs is counted in the `turn_ended` of the turn, under `lead`.

### Connectors

A connector is an MCP server (Streamable HTTP) whose tools are offered to
the model that talks to the user, the lead or a model working alone, beside
Serge Code's own tools, under the name `mcp__<connector>__<tool>`. The
developers, the reviewer and the integrator are not offered them. In plan
mode only the tools their server marks as read-only are offered.

A connector in `mcp_list`:

```json
{"name": "bud", "url": "https://admin.example.org/mcp", "state": "ready",
 "auth": "oauth", "confirm": "writes", "enabled": true, "error": "",
 "tools": [{"name": "publish", "title": "Publish", "description": "Publishes a service.",
            "read_only": false, "trusted": false}]}
```

`state` is `ready`, `sign_in` (the server refused the call: it wants a
sign-in or a token), `error` (with `error`) or `off`. `auth` is `none`,
`token` or `oauth`. `description` is the first line of the tool's own.

Before a call the user may be asked, by an ordinary question (see
Questions) with three options: yes, yes and never ask again for this tool,
no. `confirm` says when: `writes` (the default) before a tool that is not
marked read-only, `always` before every tool, `never`. A tool answered
"never ask again" becomes `trusted`.

Signing in, for a server that speaks OAuth 2.1 and lets an application
register by itself:

1. `mcp_sign_in` with the `name`, and a `redirect` when the client has its
   own return address. The host reads the cards of the server, registers,
   and answers with the `url` to open in a browser.
2. The user signs in. The server sends the browser to the return address
   with `code` and `state`.
3. When the return address is a page of the host itself
   (`http://127.0.0.1:PORT/…`, the default), the host serves it and ends
   the sign-in alone, which only works for a browser on the host. In every
   other case the client sends what the browser arrived at with
   `mcp_finish`: a phone client gives as `redirect` an address it can catch
   (an app link, or a page that sends the browser to a port the app
   listens on), and hands the address it caught.

The code is useless without the verifier, which never leaves the host; the
tokens never leave it either. A server that does not let sign in takes a
`token`, given with `mcp_add` or `mcp_set`.

### Modes

A session works in one of two modes, changed at any time with `set_mode`; the
change is recorded as a `mode_changed` event. Choosing `plan` while a turn is
working stops its writes and its commands at once: the model is told, and
says what remains to be done. Otherwise the change takes effect at the next turn.

| `mode` | What the models may do |
| --- | --- |
| `auto` | Read, edit and run commands in the authorized folders, without asking |
| `plan` | Read and propose a plan; nothing is written, nothing is run |

`new_session` takes an optional `mode`; without it the session starts in `auto`.

### Models, at three levels

Each role of the team (`lead`, `developer`, `reviewer`, `integrator`,
`summary`, `solo`) has a model and an effort. Three levels decide them, the
most precise wins: the session, then its project (the `[roles]` of
`.serge-code/project.toml`), then the host's general configuration.
`role_set` with a `session` changes that session only; `scope: "project"`
records the choice for the project, `scope: "global"` for the host. A model is
written `provider/model`; `provider_list` and `provider_models` tell which
ones exist.

### Efforts the lead picks

The lead picks the effort of each task it hands to a developer, and, for each
delegation, the efforts of the reviewer and of the integrator. `role_set` for
`developer`, `reviewer` or `integrator` says what it may pick, with `effort`
and `effort_mode`:

| `effort_mode` | With `effort` | The lead may pick |
| --- | --- | --- |
| `only` (the default) | required | that effort, always |
| `at_most` | required | that effort or a cheaper one |
| `at_least` | required | that effort or a more careful one |
| `auto` | left out | any effort of the model |

`effort_mode` alone changes how the effort in place is meant. A role with no
effort and no `effort_mode` is `auto`. The replies of `role_list` and
`role_set` give `efforts`: for `developer`, `reviewer` and `integrator`, the
efforts the lead can pick from as things stand, cheapest first
(`developer_efforts` repeats the first), and under `scale`, for `lead`, `solo`, `developer`, `reviewer` and `integrator`, every effort the model of the role can be asked for. Each role carries its `effort` and
`effort_mode`. Each model of `provider_models` and `provider_add` has
`efforts`, the ones it can be asked for. Nobody picks the effort of the lead,
of a model working alone or of the summarizer: theirs is always `only`, and
`effort_mode_not_for_this_role` refuses the rest.

### Events

After `attach`, the service sends the events of the session. Each event has a
sequence number `seq`, starting at 1 and without gaps, and a time in
milliseconds. Events are the session's journal: replaying them from `seq` 1
rebuilds the whole display, which is how several screens show the same thing.

```json
{"type":"event","session":"46dae286","seq":3,"time":1798640000000,"kind":"queued","id":1,"text":"Add a test"}
```

| `kind` | Fields | Meaning |
| --- | --- | --- |
| `session_created` | `cwd`, `title` | First event of a session |
| `title_changed` | `title` | |
| `queued` | `id`, `text`, `attachments`? | A user message waits for the work to start; `attachments`: `name`, `media_type`, `size` |
| `question` | `id`, `text`, `path`?, `options`? | The work waits for an answer: see Questions |
| `answered` | `id`, `allow`? or `text`? | A question was answered; with neither `allow` nor `text`, it was withdrawn |
| `compacted` | `tokens` | The conversation was too long and was replaced by its summary |
| `folder_changed` | `cwd` | The session now works in another folder (a worktree) |
| `captures` | `path`, `pages`, `version` | A version of the session's screenshots is ready on the follow-up site, at this path (`/s/<session>#v<version>`). Version 0 is the project before the session's first change; each later one follows a change that altered a page. Serge Code takes them by itself |
| `unqueued` | `id` | A waiting message was removed |
| `turn_started` | `messages`, `model`, `mode` | Work starts on these queued message ids |
| `assistant_text` | `text` | Text for the user, complete |
| `tool_call` | `call_id`, `name`, `summary`, `role`? | A model uses a tool; `role` names the member of the team (`developer`, `reviewer`, `integrator`, `reporter`), absent for the lead or the single model |
| `tool_result` | `call_id`, `ok`, `summary`, `tests`? | `tests`: the count of tests the command printed, when it printed one. See Progress of a command |
| `delegated` | `tasks`, `checks`?, `criteria`?, `steps`?, `step`? | The lead hands the work out. Each task: `title`, `brief` (what the developer is asked, word for word), `files`?, `model`, `effort`?, `skills`?. `steps`: the delegations the lead foresees for the whole request, this one included, a few words each; `step`: which of them this one is, from 1. Both are absent when the lead gave no plan |
| `changes` | `stat` | The files a delegation changed, as `git diff --stat` lists them |
| `interjected` | `id`, `text` | A message the user sent while the work was running: it did not wait in the queue, it went to the model at once. See Writing during the work |
| `stage` | `role`, `title`, `model`, `effort`?, `step`?, `steps`?, `task`?, `tasks`?, `round`?, `rounds`? | A member of the team starts: `developer`, `reviewer`, `integrator`, `reporter`. Where it stands, each field only when it means something: `step` of `steps` in the lead's plan; `task` of `tasks` in the delegation (a developer); `round`, for a reviewer which reading of this work, for a developer sent back to it which correction (its `title` is then `fix N`), and `rounds`, how many readings there can be at most. A screen can show "step 2/4 · reading 2/3" and count the readings refused |
| `report` | `text`, `model`, `exchanges` | The report a reporter wrote, complete, in Markdown: see Reports |
| `agent_text` | `role`, `text` | Text of a team member other than the lead: detail |
| `review` | `approved`, `remarks`, `suggestions`? | The verdict of the reviewer, or of the integrator on the screenshots. `remarks` must be fixed before the work is handed over, and a developer is sent to fix them; `suggestions` (since 0.16.0, absent when there is none) would only make it better: nobody acts on them, the lead reads them. A verdict that holds only suggestions is an approval |
| `check` | `command`, `ok`, `summary`, `tests`? | A project command run to check the work; `tests` as for `tool_result` |
| `watching` | `watch` | The session armed a watch: it will take its work up again by itself. See Watches |
| `woke` | `number`, `reason`, `output`? | A watch woke the session: a turn starts without a message of the user (`turn_started` follows, with no `messages`). `output`: the first line of what the command printed |
| `unwatched` | `number` | A watch was given up with `watch_cancel` |
| `spent` | `role`, `model`, `usage`, `cost_usd`? | one request to a model came back; add them up since `turn_started` for the cost so far, by role if wanted. `turn_ended` then gives the account that counts |
| `turn_ended` | `reason`, `usage`, `cost_usd`?, `by_role`? | `reason`: `done`, `stopped`, `error`, `step_limit` |
| `mode_changed` | `mode` | |
| `notice` | `text` | |
| `error` | `message` | |

`usage` is `input_tokens`, `cached_tokens`, `output_tokens`, `requests`.
`cost_usd` is absent when a price is unknown. `by_role` lists `role`, `model`,
`usage`, `cost_usd` for each member of the team.

Clients must ignore event kinds and fields they do not know: new ones will be
added.

### Reports

`report` asks a model that took no part in the work to tell what happened
during the last exchanges of a session: who did what, what the lead asked of
each developer, what was reviewed, what changed, what each role cost. An
exchange is one turn of work on the user's messages. `question`, when given,
is answered first.

```json
{"id":9,"op":"report","session":"46dae286","exchanges":2,"question":"Why did the second one cost more?"}
{"type":"reply","id":9,"ok":true,"data":{"started":true,"exchanges":2,"model":"mistral/mistral-large-4"}}
```

The reporter is the session's main model. It runs like a turn and is shown
with the same events, so a client that follows turns already follows it:

1. `turn_started` with an empty `messages` list, then `stage` with `role`
   `reporter`.
2. While it writes, `delta` messages, as for any text.
3. Maybe `tool_call` and `tool_result` with `role` `reporter` (it may read a
   file or look at a screenshot to check a point; it cannot write or run
   anything). What it wrote before using a tool comes as `agent_text` with
   `role` `reporter`: a client that showed the deltas does not show it again.
4. `report`, with the whole text: a client that showed the deltas must not
   show it a second time. It is the text to offer for copying.
5. `turn_ended`, whose `by_role` holds one entry, `reporter`, with its cost.
   `stop` interrupts it; no `report` event comes then.

A report is not part of the conversation: no model of the session ever reads
it, and reports are left out of later reports. A turn with an empty
`messages` list is a report, not an exchange.

### Progress of a command

While a command runs, Serge Code reads its output and looks for the counts
the common test runners print (cargo, PHPUnit, pytest, Playwright, Jest,
Vitest, Go, TAP, and the `[5/300]` of build tools). When it finds one, it
tells the clients attached to the session, a few times a second at most:

```json
{"type":"progress","session":"46dae286","command":"vendor/bin/phpunit","tests":{"done":63,"total":300,"failed":1},"seconds":42}
```

`tests` is `done`, `total` (absent when the runner does not announce it),
`failed`, and `failures`, the names of the failed tests as far as the output
gives them (50 at most; `failed` itself is never cut). `seconds` is the time
since the command started. Like deltas, progress messages are not part of the
journal and are never replayed: a client shows the last one until the next
`tool_result`, `check` or `turn_ended` of the session, which carries the final
count in its own `tests` field. A command that counts nothing sends nothing.

### Watches

A model that depends on something not ready yet (a version to be published,
an image being built) arms a watch with its `watch` tool and ends its turn.
The service then wakes the session by itself, with no client connected and
across its own restarts:

- a watch with a `command` runs that command every `every` seconds, without
  calling any model, and wakes the session the first time it exits with
  code 0;
- a watch without a command wakes the session after `every` seconds; the
  model looks for itself and arms another watch if it is still too early.

A watch is `number` (per session, from 1), `reason` (what is awaited and what
is to be done then, in the model's words), `command`?, `every` (seconds, as
asked), `since` (when the wait began: a watch armed by the turn another watch
started keeps the beginning of the first), `due` (the next look), `looks`,
`last`? (what the last look showed, one line); times are Unix milliseconds.

A long wait is looked at less often: whatever was asked, at most every two
minutes after half an hour, every five minutes after an hour, every quarter
of an hour after six hours, every hour after a day, twice a day after a week.
`[watch] slow_down = false` in the host's configuration turns that off. There
is no limit to how long a watch may last; `watch_cancel` ends one.

A watch that is due while the session works waits for the end of the turn.
The turn it starts is an ordinary one: it can be stopped, it costs what its
requests cost, and its end is told like any other.

### Notifications

The service keeps what happened in every session, for whoever was not
looking: a client that follows another session, or none. A notification is
`number` (from 1, in order, for the whole service), `time`, `session`,
`title` (of the session), `what` and `text` (the answer, the error or the
question, 300 characters at most):

| `what` | When |
| --- | --- |
| `done` | A turn ended and its answer is there. Not told for a turn that ends on a watch: the session only waits |
| `failed` | A turn ended on an error, or on its limit of steps |
| `asking` | A question waits for the user |

A turn the user stopped tells nothing. After `notifications` with
`follow: true`, each new one comes as:

```json
{"type":"notification","number":12,"time":1798640000000,"session":"46dae286","title":"Update PHP","what":"done","text":"PHP 8.5.2 is in the image and the 312 tests pass."}
```

A client keeps the highest `number` it has shown and, after a reconnection,
asks again with `after` set to it: nothing is lost and nothing comes twice.
Whether a notification deserves the user's attention is the client's choice
(one about the session on the screen usually does not). New values of `what`
may be added: show an unknown one as plain news.

### Text being written

While a model writes, the service also sends the text as it comes:

```json
{"type":"delta","session":"46dae286","text":"The function "}
```

Deltas are not part of the journal and are never replayed. The complete text
always follows as an `assistant_text` event (a `report` event for the text of
a reporter): a client that showed the deltas must not show that text a second
time.

### A minimal client, step by step

1. Pair or connect (part 1), read the welcome.
2. `status`, to know the folders and whether the model is ready.
3. `list_sessions`, then `attach` to one with `after_seq: 0`; or `new_session`
   with a `cwd` inside an authorized folder, then `attach`.
4. `send` the user's text, with its `attachments` if any. Show `delta` text as
   it arrives, and events as they come. On a `question` event, ask the user
   and send `answer`. The turn is over at `turn_ended`.
5. Remember the last `seq`. After a disconnection, reconnect and `attach` with
   `after_seq` set to it.
