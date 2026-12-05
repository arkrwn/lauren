#!/usr/bin/env python3
"""Check the local A2A CLI with a disposable synthetic model provider."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import selectors
import subprocess
import sys
import tempfile
import threading
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

binary = str(Path(sys.argv[1]).resolve())
hits = []


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        hits.append((self.path, self.headers.get("Authorization"), body))
        out = b'{"choices":[{"message":{"content":"synthetic reply"}}]}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)


with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server, tempfile.TemporaryDirectory() as tmp:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = Path(tmp, "config.toml")
    config.write_text(f"""[providers.fixture]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:{server.server_port}/v1"
[profiles.personal]
provider = "fixture"
model = "fixture-a2a"
soul = "Synthetic fixed A2A persona"
api_key_env = "LAUREN_A2A_FIXTURE_PROVIDER_KEY"
[profiles.work]
provider = "fixture"
model = "other-profile"
soul = "Excluded workspace persona"
""")
    token = "a1" * 32
    tokenfile = Path(tmp, "token")
    tokenfile.write_text(token + "\n")
    env = dict(os.environ, LAUREN_HOME=tmp, LAUREN_A2A_FIXTURE_PROVIDER_KEY="fixture-model-key",
               NO_PROXY="127.0.0.1,localhost")
    cmd = [binary, "a2a", "personal", "--token-file", str(tokenfile), "--config", str(config), "--port", "0"]
    tokenfile.chmod(0o644)
    bad = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=5)
    assert bad.returncode and "owner-only" in bad.stderr and token not in bad.stderr
    tokenfile.chmod(0o600)

    with subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as p:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(p.stdout, selectors.EVENT_READ)
                assert selector.select(8), "A2A did not announce a local listener"
            address = urlsplit(p.stdout.readline().strip())
            assert address.scheme == "http" and address.hostname == "127.0.0.1" and address.port
            assert address.path == "/a2a/v1"
            origin = f"http://{address.netloc}"
            opener = build_opener(ProxyHandler({}))

            def call(path, payload=None, bearer=True, **overrides):
                headers = {"Content-Type": "application/json", "A2A-Version": "1.0"}
                if bearer:
                    headers["Authorization"] = "Bearer " + token
                headers.update(overrides)
                data = json.dumps(payload).encode() if payload is not None else None
                request = Request(origin + path, data=data, headers=headers)
                try:
                    response = opener.open(request, timeout=5)
                except HTTPError as failure:
                    response = failure
                with response:
                    return response.status, json.load(response)

            card_route = "/.well-known/agent-card.json"
            assert call(card_route, bearer=False)[0] == 401
            status, card = call(card_route)
            assert status == 200 and card["capabilities"]["streaming"] is False
            assert card["supportedInterfaces"] == [{
                "url": address.geturl(), "protocolBinding": "JSONRPC", "protocolVersion": "1.0"
            }]
            assert "fixture-model-key" not in json.dumps(card)
            assert "Excluded workspace persona" not in json.dumps(card)
            message = {"messageId": uuid4().hex, "role": "ROLE_USER", "parts": [{"text": "Synthetic A2A prompt"}]}
            request = {"jsonrpc": "2.0", "id": "probe", "method": "SendMessage", "params": {"message": message}}
            rpc = address.path
            assert call(rpc, request, bearer=False)[0] == 401
            assert call(rpc, request, Origin="http://localhost")[0] == 403
            assert call(rpc, request, Host="invalid.example")[0] == 403
            assert call(rpc, request, **{"A2A-Version": "0.3"})[1]["error"]["code"] == -32009
            assert call(rpc, dict(request, params={"message": dict(message, contextId="other")}))[1]["error"]["code"] == -32602
            assert call(rpc, dict(request, method="SendStreamingMessage"))[1]["error"]["code"] == -32004
            assert not hits
            status, reply = call(rpc, request)
            assert status == 200 and reply["id"] == "probe"
            result = reply["result"]["message"]
            assert result["role"] == "ROLE_AGENT" and result["parts"] == [{"text": "synthetic reply"}]
            assert re.fullmatch(r"[0-9a-f]{32}", result["contextId"])
            assert "taskId" not in result and "task" not in reply["result"]
            assert call(rpc, request)[1]["error"]["code"] == -32000
            (path, key, body), = hits
            assert path == "/v1/chat/completions" and key == "Bearer fixture-model-key"
            assert body["model"] == "fixture-a2a" and not body.get("tools")
            assert [part["content"] for part in body["messages"] if part["role"] != "system"] == ["Synthetic A2A prompt"]
            assert "Excluded workspace persona" not in json.dumps(body)
        finally:
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=5)
            server.shutdown()
print("A2A: token file permissions, local discovery, text round-trip, replay and profile isolation passed.")
