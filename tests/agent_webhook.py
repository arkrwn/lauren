#!/usr/bin/env python3
"""Test signed text webhook, durable replay protection and provider isolation."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import hashlib
import hmac

binary = str(Path(sys.argv[1]).resolve())
hits = []


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        assert self.headers["Authorization"] == "Bearer webhook-fixture-key"
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert body["model"] == "fixture-webhook"
        hits.append(body["messages"][-1]["content"])
        out = b'{"choices":[{"message":{"content":"synthetic reply"}}]}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)


server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
threading.Thread(target=server.serve_forever, daemon=True).start()
with tempfile.TemporaryDirectory() as tmp:
    config = Path(tmp, "config.toml")
    config.write_text(f"""[providers.fixture]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:{server.server_port}/v1"
[profiles.personal]
provider = "fixture"
model = "fixture-webhook"
soul = "synthetic private webhook profile"
api_key_env = "LAUREN_WEBHOOK_FIXTURE_KEY"
""")
    key = bytes(range(32))
    keyfile = Path(tmp, "key")
    keyfile.write_text(key.hex() + "\n")
    env = {**os.environ, "LAUREN_WEBHOOK_FIXTURE_KEY": "webhook-fixture-key", "NO_PROXY": "127.0.0.1"}
    cmd = [binary, "webhook", "personal", "--key-file", str(keyfile), "--config", str(config), "--port", "0"]
    keyfile.chmod(0o644)
    invalid = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=5)
    assert invalid.returncode and "owner-only" in invalid.stderr
    keyfile.chmod(0o600)

    def start():
        p = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        address = p.stdout.readline().strip()
        assert address.startswith("http://127.0.0.1:") and address.endswith("/v1/agent/message"), p.stderr.read()
        return p, address

    def send(address, id, msg, timestamp_offset=0, tamper=False):
        raw = json.dumps(msg).encode()
        ts = str(int(time.time()) + timestamp_offset)
        sig = "v1=" + hmac.new(key, f"v1:{ts}:{id}:".encode() + raw, hashlib.sha256).hexdigest()
        req = Request(address, data=raw + (b" " if tamper else b""), headers={
            "Content-Type":"application/json","X-Lauren-Timestamp":ts,"X-Lauren-Delivery":id,"X-Lauren-Signature":sig,
        })
        try:
            result = urlopen(req, timeout=5)
        except HTTPError as error:
            result = error
        with result:
            return result.status, json.loads(result.read())

    worker, address = start()
    try:
        delivery = "fixture_delivery_001"
        assert send(address,delivery,{"prompt":"try tamper"},tamper=True)[0] == 401
        assert send(address,delivery,{"prompt":"too old"},timestamp_offset=-310)[0] == 401
        assert send(address,delivery,{"prompt":"try another profile","profile":"work"})[0] == 400
        assert not hits
        keyfile.unlink()
        assert send(address,delivery,{"prompt":"while signing key unavailable"})[0] == 503
        assert not hits
        keyfile.write_text(key.hex()+"\n")
        keyfile.chmod(0o600)
        assert send(address,delivery,{"prompt":"one"}) == (200,{"text":"synthetic reply"})
        assert send(address,delivery,{"prompt":"repeat"})[0] == 409
        assert hits == ["one"]
        worker.terminate()
        worker.wait(timeout=5)
        worker,address = start()
        assert send(address,delivery,{"prompt":"replayed across restart"})[0] == 409
        assert send(address,"fixture_delivery_002",{"prompt":"two"})[0] == 200
        assert hits == ["one","two"]
    finally:
        if worker.poll() is None:
            worker.terminate()
            worker.wait(timeout=5)
        server.shutdown()
print("Webhook: loopback, key permissions, tamper/expiry rejection, restart replay protection, and text reply passed.")
