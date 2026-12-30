#!/usr/bin/env python3
"""A minimal Serge Code client, written from docs/remote-protocol.md alone.

It pairs with a host (the first time, with a token), then asks one question
and prints what comes back. It shares no code with Serge Code: it is here to
show that the protocol can be implemented from its description.

    pip install noiseprotocol websockets
    python client.py ws://127.0.0.1:4780 --token ABCD-EFGH-... "What is in this project?"
    python client.py ws://127.0.0.1:4780 "And the tests?"          # later: no token
    python client.py ws://127.0.0.1:4780 --attach shot.png "What is wrong on this page?"

State (this device's key, the hosts it knows) is kept in --state, a JSON file.
"""
import argparse
import base64
import hashlib
import json
import os
import sys

from noise.connection import Keypair, NoiseConnection
from websockets.sync.client import connect

PROLOGUE = b"serge-code/remote/1"
PAIR, CONNECT, DATA, ERROR = 0x01, 0x02, 0x10, 0x7F
CHUNK = 60_000


def fingerprint(public):
    digest = hashlib.sha256(public).hexdigest()[:16]
    return "-".join(digest[i:i + 4] for i in range(0, 16, 4))


def token_bytes(text):
    text = text.replace("-", "").replace(" ", "").upper()
    raw = base64.b32decode(text + "=" * (-len(text) % 8))
    if len(raw) != 20:
        raise SystemExit("the token is incomplete")
    return raw


def recv_frame(ws):
    while True:
        data = ws.recv()
        if isinstance(data, bytes) and data:
            if data[0] == ERROR:
                raise SystemExit(f"refused by the host: {data[1:].decode()}")
            return data[0], data[1:]


class Channel:
    """The encrypted channel after the handshake: JSON objects in and out."""

    def __init__(self, ws, noise):
        self.ws, self.noise = ws, noise

    def send(self, message):
        raw = json.dumps(message).encode()
        chunks = [raw[i:i + CHUNK] for i in range(0, len(raw), CHUNK)] or [b""]
        for index, chunk in enumerate(chunks):
            last = b"\x01" if index == len(chunks) - 1 else b"\x00"
            self.ws.send(bytes([DATA]) + self.noise.encrypt(last + chunk))

    def recv(self):
        whole = b""
        while True:
            kind, body = recv_frame(self.ws)
            if kind != DATA:
                raise SystemExit("unexpected frame")
            plain = self.noise.decrypt(body)
            whole += plain[1:]
            if plain[0] == 1:
                return json.loads(whole)


def open_channel(ws, url, state, token, name):
    private = base64.b64decode(state["private_key"])
    if token:
        noise = NoiseConnection.from_name(b"Noise_XXpsk3_25519_ChaChaPoly_SHA256")
        noise.set_as_initiator()
        noise.set_prologue(PROLOGUE)
        noise.set_psks(hashlib.sha256(b"serge-code/pair/1" + token_bytes(token)).digest())
        noise.set_keypair_from_private_bytes(Keypair.STATIC, private)
        noise.start_handshake()
        ws.send(bytes([PAIR]) + noise.write_message())
        kind, body = recv_frame(ws)
        noise.read_message(body)
        # The host's long-term public key arrived in message 2: keep it for later connections.
        host_key = noise.noise_protocol.handshake_state.rs.public_bytes
        ws.send(bytes([PAIR]) + noise.write_message(json.dumps({"name": name}).encode()))
        state["hosts"][url] = base64.b64encode(host_key).decode()
    else:
        if url not in state["hosts"]:
            raise SystemExit("this host is not paired yet: give --token")
        noise = NoiseConnection.from_name(b"Noise_IK_25519_ChaChaPoly_SHA256")
        noise.set_as_initiator()
        noise.set_prologue(PROLOGUE)
        noise.set_keypair_from_private_bytes(Keypair.STATIC, private)
        noise.set_keypair_from_public_bytes(Keypair.REMOTE_STATIC, base64.b64decode(state["hosts"][url]))
        noise.start_handshake()
        ws.send(bytes([CONNECT]) + noise.write_message())
        kind, body = recv_frame(ws)
        noise.read_message(body)
    channel = Channel(ws, noise)
    welcome = channel.recv()
    if welcome.get("type") != "welcome":
        raise SystemExit("no welcome from the host")
    return channel, welcome


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("url")
    parser.add_argument("question", nargs="?")
    parser.add_argument("--token")
    parser.add_argument("--name", default="python-example")
    parser.add_argument("--attach", action="append", default=[], help="a file to join to the question; may be repeated")
    parser.add_argument("--state", default=os.path.expanduser("~/.config/serge-code-example.json"))
    args = parser.parse_args()

    if os.path.exists(args.state):
        state = json.load(open(args.state))
    else:
        from cryptography.hazmat.primitives import serialization
        from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey
        raw = X25519PrivateKey.generate().private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw, serialization.NoEncryption())
        state = {"private_key": base64.b64encode(raw).decode(), "hosts": {}}

    with connect(args.url, max_size=None) as ws:
        talk(ws, args, state)


def talk(ws, args, state):
    channel, welcome = open_channel(ws, args.url, state, args.token, args.name)
    with open(os.open(args.state, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as handle:
        json.dump(state, handle)
    print(f"connected to host {welcome['host']} as device {welcome['device']} ({welcome['name']})")

    next_id = 0
    # Events may arrive before the reply to the request that caused them:
    # they are kept, in order, for the loop that reads them afterwards.
    early = []

    def request(op, **fields):
        nonlocal next_id
        next_id += 1
        channel.send({"id": next_id, "op": op, **fields})
        while True:
            message = channel.recv()
            if message["type"] == "reply" and message["id"] == next_id:
                if not message["ok"]:
                    raise SystemExit(f"{op}: {message['error']}")
                return message.get("data")
            early.append(message)

    def next_message():
        return early.pop(0) if early else channel.recv()

    status = request("status")
    print(f"service {status['version']}, model {status['model']}, folders {status['folders']}")
    if not args.question:
        for session in request("list_sessions")["sessions"]:
            print(f"  session {session['id']}: {session['title']}")
        return
    session = request("new_session", cwd=status["folders"][0])["session"]["id"]
    request("attach", session=session, after_seq=0)
    attachments = []
    for path in args.attach:
        with open(path, "rb") as handle:
            attachments.append({"name": os.path.basename(path), "data": base64.b64encode(handle.read()).decode()})
    request("send", session=session, text=args.question, go=True, attachments=attachments)
    streamed = False
    while True:
        message = next_message()
        if message["type"] == "delta":
            streamed = True
            print(message["text"], end="", flush=True)
        elif message["type"] == "event":
            kind = message["kind"]
            if kind == "assistant_text":
                print("" if streamed else message["text"])
                streamed = False
            elif kind == "tool_call":
                print(f"  · {message['summary']}")
            elif kind == "question":
                # The work waits for an answer: a yes/no to authorize a folder, or free text.
                print(f"? {message['text']}  {message.get('options') or ''}")
                typed = input("> ").strip()
                if "path" in message:
                    channel.send({"id": 0, "op": "answer", "session": session, "question": message["id"], "allow": typed.lower() in ("y", "yes", "o", "oui")})
                else:
                    channel.send({"id": 0, "op": "answer", "session": session, "question": message["id"], "text": typed})
            elif kind == "error":
                print(f"error: {message['message']}")
            elif kind == "turn_ended":
                print(f"[{message['reason']}, cost {message.get('cost_usd')}]")
                break


if __name__ == "__main__":
    sys.exit(main())
