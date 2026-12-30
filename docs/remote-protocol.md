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
close it.

### The welcome

The first message from the host tells the device that it is accepted:

```json
{"type":"welcome","version":"0.1.0","device":"c628-8e8f-0a6e-11f3","name":"my laptop","host":"d250-f800-92aa-fbf9"}
```

`device` is the fingerprint of the device's key as the host sees it, `host`
the fingerprint of the host's key. After the welcome, the device sends
requests and the host sends replies and events, as described in part 2.

### Errors before the welcome

| Reason | Meaning |
| --- | --- |
| `no_pairing_in_progress` | No token is waiting on the host (never asked, expired, or already used) |
| `pairing_refused` | The pairing handshake failed: wrong token |
| `unknown_device` | The device's key is not in the host's list (never paired, or revoked) |
| `too_many_devices` | The host already has `[remote] max_devices` different devices connected |
| `bad_handshake` | The connect handshake could not be read (wrong host key, wrong prologue) |
| `bad_frame` | The first frame was neither pair nor connect |

### Limits and lifetime

- `max_devices` counts **different devices** connected at the same time. One
  device may open several connections (several tabs), and one connection may
  follow several sessions.
- A paired device stays paired until the host's user revokes it. Revoking
  closes its connections at once and makes its key useless.
- When a connection drops, reconnect and `attach` again with the last `seq`
  you saw: the host sends only what you missed. A client should do this by
  itself, retrying with growing pauses: the host may be restarting, and its
  sessions, its port and its list of devices come back as they were.
- Nothing received for 75 seconds, not even a ping or a pong, means the other
  end is gone: close and reconnect.
- A remote client can do everything a local one can, except `shutdown` and the
  `remote_*` requests that change remote access: those answer
  `not_allowed_remotely`.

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
| `status` | | `version`, `send` (`direct` or `queue`), `language`, `folders`, `model`, `model_ready`, `sessions` |
| `list_sessions` | | `sessions`: list of session descriptions |
| `list_projects` | | `projects`: Git repositories under the authorized folders |
| `list_skills` | `cwd` | `skills`: `name`, `description`, `origin` |
| `new_session` | `cwd`, `mode`? | `session`: a session description. Error `folder_not_authorized: <path>` |
| `attach` | `session`, `after_seq`? | `session`. Then the journal after `after_seq`, then live events |
| `detach` | `session` | |
| `send` | `session`, `text`, `go`? | `id` of the queued message, `started` |
| `go` | `session` | `started` |
| `unqueue` | `session`, `message` | `removed` |
| `stop` | `session` | `stopped` |
| `set_mode` | `session`, `mode` (`auto` or `plan`) | |
| `remove_session` | `session` | |
| `authorize_folder` | `path` | `added`, `path` |
| `remote_status` | | `open`, `port`, `bind`, `max_devices`, `fingerprint`, `pairing`, `devices` |
| `remote_open`, `remote_close` | | local clients only |
| `remote_pair` | `name`? | `token`, `minutes`, `port`, `fingerprint`; local clients only |
| `remote_revoke` | `device` (name or fingerprint) | `revoked`; local clients only |
| `shutdown` | | local clients only |

A session description: `id`, `title`, `cwd`, `mode`, `working`, `queued`,
`last_seq`, `updated`.

`send` with `go: true` starts the work at once; with `go: false` it only
queues the message; without `go` the host's `[console] send` setting decides.
`go` starts the work on everything queued.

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
| `queued` | `id`, `text` | A user message waits for the work to start |
| `unqueued` | `id` | A waiting message was removed |
| `turn_started` | `messages`, `model`, `mode` | Work starts on these queued message ids |
| `assistant_text` | `text` | Text for the user, complete |
| `tool_call` | `call_id`, `name`, `summary` | A model uses a tool |
| `tool_result` | `call_id`, `ok`, `summary` | |
| `stage` | `role`, `title`, `model`, `effort`? | A member of the team starts: `developer`, `reviewer` |
| `agent_text` | `role`, `text` | Text of a team member other than the lead: detail |
| `review` | `approved`, `remarks` | The reviewer's verdict |
| `check` | `command`, `ok`, `summary` | A project command run to check the work |
| `turn_ended` | `reason`, `usage`, `cost_usd`?, `by_role`? | `reason`: `done`, `stopped`, `error`, `step_limit` |
| `mode_changed` | `mode` | |
| `notice` | `text` | |
| `error` | `message` | |

`usage` is `input_tokens`, `cached_tokens`, `output_tokens`, `requests`.
`cost_usd` is absent when a price is unknown. `by_role` lists `role`, `model`,
`usage`, `cost_usd` for each member of the team.

Clients must ignore event kinds and fields they do not know: new ones will be
added.

### Text being written

While a model writes, the service also sends the text as it comes:

```json
{"type":"delta","session":"46dae286","text":"The function "}
```

Deltas are not part of the journal and are never replayed. The complete text
always follows as an `assistant_text` event: a client that showed the deltas
must not show that text a second time.

### A minimal client, step by step

1. Pair or connect (part 1), read the welcome.
2. `status`, to know the folders and whether the model is ready.
3. `list_sessions`, then `attach` to one with `after_seq: 0`; or `new_session`
   with a `cwd` inside an authorized folder, then `attach`.
4. `send` the user's text. Show `delta` text as it arrives, and events as they
   come. The turn is over at `turn_ended`.
5. Remember the last `seq`. After a disconnection, reconnect and `attach` with
   `after_seq` set to it.
