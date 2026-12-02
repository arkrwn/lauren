"""Smoke test actual CLI streaming against a local SSE fixture, no tokens."""
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

class Fixture(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert body["stream"] is True
        anthropic = self.path == "/v1/messages"
        assert anthropic or self.path == "/v1/chat/completions"
        if anthropic:
            assert body["system"] == "Test persona"
            assert self.headers["anthropic-version"] == "2023-06-01"
        else:
            assert body["messages"][0]["role"] == "system"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for text in ["early", " café"]:
            if anthropic:
                frame = {"type": "content_block_delta", "delta": {"type": "text_delta", "text": text}}
            else:
                frame = {"choices": [{"delta": {"content": text}}]}
            self.wfile.write(("data: " + json.dumps(frame, ensure_ascii=False) + "\r\n\r\n").encode())
            self.wfile.flush()
            if text == "early":
                if not first_read.wait(5):
                    return
        if body["messages"][-1]["content"] != "truncate":
            self.wfile.write(b'data: {"type":"message_stop"}\n\n' if anthropic else b"data: [DONE]\n\n")
    def log_message(self, *args):
        pass

first_read = threading.Event()
with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "test.toml"
        for dialect in ["openai_compatible", "anthropic_compatible"]:
            path.write_text(f'''[providers.mock]
protocol = "{dialect}"
base_url = "http://127.0.0.1:{server.server_port}/v1"

[profiles.bot]
provider = "mock"
model = "fixture"
soul = "Test persona"
''')
            command = [sys.argv[1], "ask", "bot", "--config", str(path)]
            env = {**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}
            first_read.clear()
            with subprocess.Popen(command + ["--output", "jsonl"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env) as child:
                child.stdin.write("test")
                child.stdin.close()
                assert json.loads(child.stdout.readline()) == {"type": "delta", "text": "early"}
                first_read.set()
                assert [json.loads(x) for x in child.stdout] == [{"type": "delta", "text": " café"}, {"type": "done"}]
                assert child.wait(timeout=10) == 0, child.stderr.read()
            result = subprocess.run(command, input="test", text=True, capture_output=True, env=env, check=True, timeout=10)
            assert result.stdout == "early café\n", result
            result = subprocess.run(command + ["--output", "jsonl"], input="truncate", text=True, capture_output=True, env=env, timeout=10)
            assert result.returncode != 0
            assert [json.loads(x) for x in result.stdout.splitlines()][-1] == {"type": "error"}
