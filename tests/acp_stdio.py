#!/usr/bin/env python3
"""Exercise Lauren's ACP v1 endpoint against an isolated fake provider."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading

binary = str(Path(sys.argv[1]).resolve())
turns = []
blocking = threading.Event()
release_model = threading.Event()


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        assert self.headers["Authorization"] == "Bearer synthetic-acp-key"
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert body["model"] == "fixture-acp"
        turns.append(body["messages"])
        prompt = str(body["messages"][-1]["content"])
        if prompt == "cancel fixture":
            blocking.set()
            release_model.wait(10)
        payload = json.dumps({"choices": [{"message": {"content": f"Reply: {prompt}"}}]}).encode()
        try:
            self.send_response(200)
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
with tempfile.TemporaryDirectory() as tmp:
    config = Path(tmp, "config.toml")
    config.write_text(f"""[providers.fixture]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:{server.server_port}/v1"
[profiles.personal]
provider = "fixture"
model = "fixture-acp"
soul = "synthetic ACP profile"
api_key_env = "LAUREN_ACP_FIXTURE_KEY"
""")
    env = {**os.environ, "LAUREN_ACP_FIXTURE_KEY": "synthetic-acp-key", "NO_PROXY": "127.0.0.1"}
    worker = subprocess.Popen(
        [binary, "acp", "personal", "--config", str(config)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )
    incoming = queue.Queue()

    def read():
        for line in worker.stdout:
            incoming.put(line)
        incoming.put(None)

    threading.Thread(target=read, daemon=True).start()

    def send(method, params, request_id=None):
        body = {"jsonrpc": "2.0", "method": method, "params": params}
        if request_id is not None:
            body["id"] = request_id
        worker.stdin.write(json.dumps(body) + "\n")
        worker.stdin.flush()

    def recv():
        raw = incoming.get(timeout=8)
        assert raw is not None, worker.stderr.read()
        value = json.loads(raw)
        assert value["jsonrpc"] == "2.0"
        return value

    def prompt(sid, text, request_id):
        send("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}]}, request_id)

    def receive_answer(sid, body, request_id):
        update, result = recv(), recv()
        assert update["method"] == "session/update"
        assert update["params"] == {"sessionId":sid,"update": {
            "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":body}
        }}
        assert result["id"] == request_id and result["result"] == {"stopReason":"end_turn"}

    try:
        send("session/new", {"cwd":tmp,"mcpServers":[]}, 1)
        assert recv()["error"]["code"] == -32600
        send("initialize", {"protocolVersion":1,"clientCapabilities":{}}, 2)
        init = recv()["result"]
        assert init["protocolVersion"] == 1 and init["agentCapabilities"]["loadSession"] is False
        send("session/new", {"cwd":tmp,"mcpServers":[{"name":"disallowed"}]}, 3)
        assert recv()["error"]["code"] == -32602
        send("session/new", {"cwd":tmp,"mcpServers":[]}, "one")
        first = recv()["result"]["sessionId"]
        send("session/new", {"cwd":tmp,"mcpServers":[]}, "two")
        second = recv()["result"]["sessionId"]
        assert first != second
        send("session/prompt", {"sessionId":first,"prompt":[{"type":"image","data":"ignored"}]}, 4)
        assert recv()["error"]["code"] == -32602 and not turns
        prompt(first,"first fixture",5)
        receive_answer(first,"Reply: first fixture",5)
        prompt(first,"second fixture",6)
        receive_answer(first,"Reply: second fixture",6)
        assert "first fixture" in str(turns[-1])
        prompt(second,"isolated fixture",7)
        receive_answer(second,"Reply: isolated fixture",7)
        assert "first fixture" not in str(turns[-1])
        prompt(first,"cancel fixture",8)
        assert blocking.wait(6)
        send("session/cancel", {"sessionId":second})
        send("session/cancel", {"sessionId":first})
        record = recv()
        assert record["id"] == 8 and record["result"] == {"stopReason":"cancelled"}
        release_model.set()
        prompt(first,"after cancellation",9)
        receive_answer(first,"Reply: after cancellation",9)
        assert "cancel fixture" not in str(turns[-1])
        worker.stdin.close()
        assert worker.wait(timeout=5) == 0
    finally:
        release_model.set()
        if worker.poll() is None:
            worker.kill()
            worker.wait(timeout=5)
        server.shutdown()
print("ACP v1 stdio: handshake, text, session isolation, rejected capabilities, and cancellation passed.")
