#!/usr/bin/env python3
"""Verify attachments never reach a fallback route or another turn."""
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import re
import ssl
import subprocess
import sys
import tempfile
from threading import Thread
from urllib.error import HTTPError
from urllib.request import Request, urlopen


class Fixture(BaseHTTPRequestHandler):
    calls = []

    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.calls.append(request)
        if request["model"] == "primary":
            self.send_error(503)
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"choices":[{"message":{"content":"Fallback text"}}]}')


def main(binary):
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as provider, tempfile.TemporaryDirectory() as directory:
        thread = Thread(target=provider.serve_forever, daemon=True)
        thread.start()
        root = Path(directory)
        config = root / "lauren.toml"
        config.write_text(f"""
[providers.local]
protocol="openai_compatible"
base_url="http://127.0.0.1:{provider.server_port}/v1"
[profiles.personal]
provider="local"
model="primary"
soul="Fixture"
[profiles.personal.fallback]
mode="stop"
[[profiles.personal.fallback.models]]
provider="local"
model="backup"
""")
        config.chmod(0o600)
        try:
            with subprocess.Popen([binary, "setup", "--private-bearer", "--port", "0", "--config", str(config)],
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
                try:
                    url = proc.stdout.readline().strip()
                    match = re.fullmatch(r"(https://127\.0\.0\.1:\d+)/#([0-9a-f]{64})", url)
                    assert match, "Expected a private fixture portal URL."
                    origin, token = match.groups()
                    context = ssl.create_default_context(cafile=str(root / "portal-tls" / "cert.pem"))
                    headers = {"Origin": origin, "Authorization": "Bearer " + token,
                               "Content-Type": "application/json"}

                    def call(route, body, status=200):
                        request = Request(origin + "/api/" + route, data=json.dumps(body).encode(), headers=headers)
                        try:
                            response = urlopen(request, context=context, timeout=8)
                        except HTTPError as failure:
                            response = failure
                        with response:
                            payload = response.read().decode()
                            assert response.code == status, (response.code, payload)
                        return payload

                    revision = json.loads(call("profile", {"name":"personal"}))["revision"]
                    turn = dict(name="personal", revision=revision, prompt="Explain the fixture.")
                    attachment = {"kind":"text","name":"fixture.txt","text":"Attachment isolation marker."}
                    for route, status in [("chat",400),("chat/stream",200)]:
                        result = call(route, dict(turn, attachments=[attachment]), status=status)
                        assert "Model request failed." in result
                        assert [req["model"] for req in Fixture.calls] == ["primary"]
                        assert attachment["text"] in Fixture.calls[0]["messages"][-1]["content"]
                        assert turn["prompt"] in Fixture.calls[0]["messages"][-1]["content"]
                        Fixture.calls.clear()
                    result = json.loads(call("chat", turn))
                    assert result["reply"] == "Fallback text"
                    assert [req["model"] for req in Fixture.calls] == ["primary", "backup"]
                    assert all(attachment["text"] not in str(req) for req in Fixture.calls)
                finally:
                    proc.terminate()
                    proc.wait(timeout=8)
        finally:
            provider.shutdown()
            thread.join(timeout=5)


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
    print("Attachment HTTPS: primary-only for files; ordinary chat retains fallback.")
