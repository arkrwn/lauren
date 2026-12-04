#!/usr/bin/env python3
"""Exercise server unlock through real local HTTPS; no external provider."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from urllib.error import HTTPError
from urllib.request import Request, urlopen
import json
import os
import re
import ssl
import subprocess
import sys
import tempfile

binary = str(Path(sys.argv[1]).resolve())
passphrase = "local synthetic provider passphrase"
key = "fixture-provider-key"
calls = []


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        calls.append((self.path, self.headers.get("Authorization")))
        assert calls[-1] == ("/v1/chat/completions", "Bearer " + key)
        self.rfile.read(int(self.headers["Content-Length"]))
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"choices":[{"message":{"content":"Fixture reply"}}]}')


with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as fixture:
    worker = Thread(target=fixture.serve_forever, daemon=True)
    worker.start()
    root = Path(tmp).resolve()
    state = root / "state"
    secrets = root / "private"
    secrets.mkdir(mode=0o700)
    unlock = secrets / "chat-vault.unlock"
    vault_env = {k: v for k, v in os.environ.items() if not k.startswith("LAUREN_")}
    vault_env.update(LAUREN_HOME=str(state), LAUREN_PORTAL_UNLOCK_DIR=str(secrets), NO_PROXY="127.0.0.1")

    @contextmanager
    def portal():
        with subprocess.Popen([binary, "setup", "--port", "0"], env=vault_env,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
            try:
                reply = re.fullmatch(r"(https://127\.0\.0\.1:\d+)/#([0-9a-f]{64})\s*", proc.stdout.readline())
                assert reply, "fixture portal did not start"
                origin, bearer = reply.groups()
                tls = ssl.create_default_context(cafile=str(state / "portal-tls" / "cert.pem"))

                def call(route, payload, code=200, authenticated=True):
                    headers = {"Origin": origin, "Content-Type": "application/json"}
                    if authenticated:
                        headers["Authorization"] = "Bearer " + bearer
                    req = Request(origin + "/api/" + route, json.dumps(payload).encode(), headers)
                    try:
                        response = urlopen(req, timeout=12, context=tls)
                    except HTTPError as error:
                        response = error
                    with response:
                        assert response.code == code, (route, response.code, code)
                        raw = response.read()
                        assert passphrase.encode() not in raw and key.encode() not in raw
                        return json.loads(raw)

                yield call
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=5)

    name = {"name": "personal"}

    def bind(call, **extra):
        return dict(name, revision=call("profile", name)["revision"], **extra)

    with portal() as call:
        call("provider", bind(call, name="fixture", provider={"protocol": "openai_compatible",
                 "base_url": f"http://127.0.0.1:{fixture.server_port}/v1"}))
        fields = call("profile", name)["settings"]
        fields.update(provider="fixture", model="fixture-small", key_ref="LAUREN_FIXTURE_KEY")
        call("save", bind(call, settings=fields))
        call("secret", bind(call, kind="provider", secret=key, passphrase=passphrase, confirm=passphrase))
        profile = call("profile", name)
        assert profile["provider_unlock"] == "manual" and profile["chat_unlock_can_remember"]
        assert not profile["chat_unlock_remembered"]
        call("chat", bind(call, prompt="Fixture draft"), code=400)
        assert not calls
        call("credentials", bind(call, passphrase=passphrase, chat_unlock="remember"), code=403, authenticated=False)
        call("credentials", bind(call, passphrase="synthetic incorrect", chat_unlock="remember"), code=400)
        assert not unlock.exists()
        assert call("credentials", bind(call, passphrase=passphrase, chat_unlock="remember"))["chat_unlock_remembered"]
        assert unlock.stat().st_mode & 0o777 == 0o600
        assert not (state / "chat-vault.unlock").exists()
        assert call("chat", bind(call, prompt="Fixture draft"))["reply"] == "Fixture reply"
    with portal() as call:
        assert call("profile", name)["provider_unlock"] == "server"
        assert call("chat", bind(call, prompt="After local restart"))["reply"] == "Fixture reply"
        assert not call("credentials", bind(call, passphrase=passphrase, chat_unlock="forget"))["chat_unlock_remembered"]
        assert not unlock.exists()
        call("chat", bind(call, prompt="Should not be sent"), code=400)
        assert len(calls) == 2
    fixture.shutdown()
    worker.join(timeout=2)
print("Verified opt-in server unlock, no provider call on denied access, restart, and explicit revocation.")
