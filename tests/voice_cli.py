"""Exercise opt-in transcription, synthesis, and a spoken turn on loopback."""
import http.server
import json
import os
import pty
import shlex
import subprocess
import sys
import tempfile
import threading
from collections import Counter
from pathlib import Path

calls = Counter()
wave = b"RIFF\x04\0\0\0WAVE"
token = "synthetic-voice-token"


class Fixture(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        calls[self.path] += 1
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/audio/transcriptions":
            assert self.headers["Authorization"] == "Bearer " + token
            assert self.headers["Content-Type"].startswith("multipart/form-data; boundary=")
            assert wave in body and b"fixture-stt" in body
            self.reply("application/json", b'{"text":"fixture prompt"}')
        elif self.path == "/chat/completions":
            request = json.loads(body)
            assert request["messages"][-1]["content"] == "fixture prompt"
            assert self.headers.get("Authorization") is None
            self.reply("application/json", b'{"choices":[{"message":{"content":"voiced reply"}}]}')
        elif self.path == "/audio/speech":
            assert self.headers["Authorization"] == "Bearer " + token
            request = json.loads(body)
            assert request["input"] in ["hello", "voiced reply"]
            assert request["response_format"] == "wav"
            self.reply("audio/wav", wave)
        else:
            raise AssertionError("unexpected fixture route")

    def reply(self, content_type, payload):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *_):
        pass


with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        config = root / "lauren.toml"
        origin = f"http://127.0.0.1:{server.server_port}"
        plain = f"""
[providers.local]
protocol = "openai_compatible"
base_url = "{origin}"
[profiles.bot]
provider = "local"
model = "fixture"
soul = "fixture"
"""
        speech = f"""
[profiles.bot.speech]
base_url = "{origin}"
api_key_env = "TEST_VOICE_TOKEN"
stt_model = "fixture-stt"
tts_model = "fixture-tts"
voice = "fixture-voice"
"""
        config.write_text(plain)
        audio = root / "input.wav"
        audio.write_bytes(wave)
        output = root / "output.wav"
        env = {**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1", "TEST_VOICE_TOKEN": token}

        def voice(*args, text=""):
            return subprocess.run([sys.argv[1], "voice", "bot", *map(str, args), str(config)],
                                  env=env, text=True, input=text, capture_output=True, timeout=10)

        result = voice("transcribe", audio)
        assert result.returncode != 0 and "speech is disabled" in result.stderr
        assert not calls
        config.write_text(plain + speech)
        result = voice("transcribe", audio)
        assert result.returncode == 0 and result.stdout == "fixture prompt\n", result
        result = voice("speak", output, text="hello")
        assert result.returncode == 0 and output.read_bytes() == wave, result
        result = voice("speak", output, text="hello")
        assert result.returncode != 0 and output.read_bytes() == wave
        result = voice("talk", audio, root / "reply.wav")
        assert result.returncode == 0 and (root / "reply.wav").read_bytes() == wave, result
        bin_dir = root / "bin"
        bin_dir.mkdir()
        fixture = shlex.quote(str(audio))
        for name, operation in [("rec", f'cp {fixture} "$6"'), ("play", f'cmp {fixture} "$2"')]:
            executable = bin_dir / name
            executable.write_text('#!/bin/sh\nset -eu\ntest -z "${TEST_VOICE_TOKEN-}"\n' + operation + "\n")
            executable.chmod(0o700)
        live_env = {**env, "PATH": str(bin_dir) + os.pathsep + env["PATH"]}
        master, slave = pty.openpty()
        try:
            with subprocess.Popen([sys.argv[1], "voice", "bot", "live", str(config)],
                                  env=live_env, stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  text=True) as process:
                os.write(master, b"\nq\n")
                stdout, stderr = process.communicate(timeout=10)
                assert process.returncode == 0, stderr
                assert "Press Enter" in stdout and token not in stdout + stderr
        finally:
            os.close(master)
            os.close(slave)
        assert token not in result.stdout + result.stderr
        assert calls == {"/audio/transcriptions": 3, "/audio/speech": 3, "/chat/completions": 2}
    server.shutdown()
print("Profile speech passed disabled, transcription, synthesis, recorded spoken-turn, and Live Talk checks")
