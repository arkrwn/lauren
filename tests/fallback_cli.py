"""Synthetic provider fallback through the real streaming CLI."""
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

calls = []


class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        model = request["model"]
        calls.append((model, self.headers.get("Authorization")))
        if model in ("busy", "other-busy") or (model == "recover" and len(calls) < 3):
            self.send_error(429)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(b'data: {"choices":[{"delta":{"content":"hello"}}]}\n\n')
        if model != "partial":
            self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *_):
        pass


with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as directory:
        config = Path(directory) / "test.toml"

        def ask(primary="busy", route='model="good"', policy="stop", retries=0):
            calls.clear()
            config.write_text(f"""
[providers.local]
protocol="openai_compatible"
base_url="http://127.0.0.1:{server.server_port}/v1"
[profiles.test]
provider="local"
model="{primary}"
soul="Test assistant"
api_key_env="LAUREN_PRIMARY_FIXTURE"
[profiles.test.fallback]
mode="{policy}"
retries={retries}
[[profiles.test.fallback.models]]
provider="local"
{route}
""")
            env = dict(os.environ, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1",
                       LAUREN_PRIMARY_FIXTURE="synthetic-primary")
            return subprocess.run([sys.argv[1], "ask", "test", "--config", str(config)],
                                  env=env, input="hello", capture_output=True, text=True, timeout=15)

        r = ask()
        assert r.returncode == 0, r.stderr
        assert calls == [("busy", "Bearer synthetic-primary"), ("good", None)], calls
        r = ask(primary="partial")
        assert r.returncode != 0 and calls == [("partial", "Bearer synthetic-primary")], calls
        r = ask(route='model="other-busy"', policy="retry", retries=1)
        assert r.returncode != 0 and [m for m, _ in calls] == ["busy", "other-busy"] * 2
        r = ask(primary="recover", route='model="other-busy"', policy="loop")
        assert r.returncode == 0 and [m for m, _ in calls] == ["recover", "other-busy", "recover"]
        r = ask(route='model="good"\nenabled=false', policy="loop")
        assert r.returncode != 0 and [m for m, _ in calls] == ["busy"], calls
    server.shutdown()
print("Fallback CLI: ordered candidates, credential isolation, bounded retries, no partial replay, and all-disabled stop passed")
