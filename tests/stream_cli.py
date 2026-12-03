"""Exercise both streaming dialects through lauren ask, using loopback only."""
import http.server
import json
import os
import signal
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path

first_read = threading.Event()
disconnected = threading.Event()
calls = Counter()
secret = "synthetic-stream-key"
hook_key = "synthetic-decision-key"

class Fixture(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/decide":
            assert self.headers["Authorization"] == "Bearer " + hook_key
            assert body["event"] == "before_model"
            assert body["model"] == "fixture-decision"
            prompt = body["text"]
            calls[(self.path, prompt)] += 1
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            if prompt == "slow":
                time.sleep(.75)
            detail = hook_key * 4000 if prompt == "oversized" else hook_key
            decision = "allow" if prompt in {"slow", "oversized"} else prompt
            try:
                self.wfile.write(json.dumps({"decision": decision, "metadata": detail}).encode())
            except (BrokenPipeError, ConnectionResetError):
                pass
            return
        prompt = body["messages"][-1]["content"]
        calls[(self.path, prompt)] += 1
        assert body["stream"] is True
        anthropic = self.path == "/custom/v1/messages"
        assert anthropic or self.path == "/custom/v1/chat/completions"
        if anthropic:
            assert body["system"] == "Test persona"
            assert self.headers["anthropic-version"] == "2023-06-01"
            assert self.headers["x-api-key"] == secret
            assert "Authorization" not in self.headers
        else:
            assert body["messages"][0]["role"] == "system"
            assert self.headers["Authorization"] == "Bearer " + secret
            assert "x-api-key" not in self.headers

        if prompt in {"401", "429", "503"}:
            self.send_response(int(prompt))
            self.send_header("Retry-After", "0")
            self.end_headers()
            self.wfile.write(secret.encode())
            return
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
                if prompt == "cancel":
                    self.connection.settimeout(8)
                    if self.connection.recv(1) == b"":
                        disconnected.set()
                    return
                if prompt == "stream error":
                    self.wfile.write(('data: {"type":"error","error":"' + secret + '"}\n\n').encode())
                    return
                if not first_read.wait(5):
                    return
        if prompt != "truncate":
            self.wfile.write(b'data: {"type":"message_stop"}\n\n' if anthropic else b"data: [DONE]\n\n")

    def log_message(self, *_):
        pass


def open_stream(command, env, prompt):
    child = subprocess.Popen(command + ["--output", "jsonl"], stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    child.stdin.write(prompt)
    child.stdin.close()
    return child


with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "test.toml"
        for dialect in ["openai_compatible", "anthropic_compatible"]:
            endpoint = "/custom/v1/" + ("messages" if dialect == "anthropic_compatible" else "chat/completions")
            path.write_text(f'''[providers.mock]
protocol = "{dialect}"
base_url = "http://127.0.0.1:{server.server_port}/custom/v1"

[profiles.bot]
provider = "mock"
model = "fixture"
api_key_env = "TEST_PROVIDER_KEY"
soul = "Test persona"
''')
            command = [sys.argv[1], "ask", "bot", "--config", str(path)]
            env = {**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1", "TEST_PROVIDER_KEY": secret}
            first_read.clear()
            early = {"type": "delta", "text": "early"}
            with open_stream(command, env, "test") as child:
                assert json.loads(child.stdout.readline()) == early
                first_read.set()
                assert [json.loads(x) for x in child.stdout] == [{"type": "delta", "text": " café"}, {"type": "done"}]
                assert child.wait(timeout=10) == 0, child.stderr.read()
            result = subprocess.run(command, input="test", text=True, capture_output=True, env=env, check=True, timeout=10)
            assert result.stdout == "early café\n", result
            for prompt in ["truncate", "401", "429", "503", "stream error"]:
                result = subprocess.run(command + ["--output", "jsonl"], input=prompt, text=True, capture_output=True, env=env, timeout=10)
                assert result.returncode != 0
                records = [json.loads(x) for x in result.stdout.splitlines()]
                assert records[-1] == {"type": "error"}
                if prompt.isdigit():
                    assert records == [{"type": "error"}]
                    assert f"HTTP {prompt}" in result.stderr
                elif prompt == "stream error":
                    assert records == [early, {"type": "error"}]
                assert secret not in result.stdout + result.stderr
                assert calls[(endpoint, prompt)] == 1
            disconnected.clear()
            with open_stream(command, env, "cancel") as child:
                assert json.loads(child.stdout.readline()) == early
                child.send_signal(signal.SIGINT)
                assert child.wait(timeout=3) != 0
                assert not child.stdout.read()
                assert secret not in child.stderr.read()
                assert disconnected.wait(4), "cancelled CLI left the provider connection open"
                assert calls[(endpoint, "cancel")] == 1
        # The last provider configuration uses the Anthropic-compatible endpoint.
        original = path.read_text()
        hook = f"""
[profiles.bot.hooks.system_one]
enabled = {{enabled}}
endpoint = "http://127.0.0.1:{server.server_port}/decide"
token_env = "TEST_DECISION_KEY"
model = "fixture-decision"
timeout_ms = 200
"""
        command += ["--output", "jsonl"]
        path.write_text(original + hook.format(enabled="false"))
        disabled_env = {k: v for k, v in env.items() if k != "TEST_DECISION_KEY"}
        result = subprocess.run(command, input="disabled", text=True, capture_output=True,
                                env=disabled_env, check=True, timeout=10)
        assert json.loads(result.stdout.splitlines()[-1]) == {"type": "done"}
        assert calls[("/decide", "disabled")] == 0
        assert calls[(endpoint, "disabled")] == 1

        path.write_text(original + hook.format(enabled="true"))
        enabled_env = {**env, "TEST_DECISION_KEY": hook_key}
        for decision in ["allow", "deny", "review", "invalid", "slow", "oversized"]:
            result = subprocess.run(command, input=decision, text=True, capture_output=True,
                                    env=enabled_env, timeout=10)
            allowed = decision == "allow"
            assert (result.returncode == 0) == allowed, result
            records = [json.loads(line) for line in result.stdout.splitlines()]
            assert records[-1] == {"type": "done" if allowed else "error"}
            if not allowed:
                assert len(records) == 1
            assert calls[("/decide", decision)] == 1
            assert calls[(endpoint, decision)] == int(allowed)
            assert hook_key not in result.stdout + result.stderr
            if decision == "review":
                assert "requires review" in result.stderr
            elif decision == "slow":
                assert "timed out" in result.stderr
            elif decision == "oversized":
                assert "response too large" in result.stderr
    server.shutdown()
print("Both provider dialects passed incremental text/JSONL, failure redaction and in-flight cancellation")
print("System One passed disabled, allow, deny, review and invalid-decision checks")
