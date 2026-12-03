"""Drive normal setup, vault reload, streaming and daemon startup on loopback."""
import contextlib
import errno
import fcntl
import http.server
import json
import os
import pathlib
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

binary = pathlib.Path(sys.argv[1]).resolve()
passphrase = "typed-test-passphrase"
first_key = "fake-test-provider-key"
next_key = "rotated-test-provider-key"
primary_rules = "Use the primary profile convention.\nPreserve incoming dates."
secondary_rules = "Use the second profile convention."
catalog_requests = []
anthropic_requests = []
adapter_hosts = set()
both_adapters = threading.Event()
blocked = threading.Event()
hold_request = threading.Event()
mode = "catalog"

class Fixture(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith("/service/models"):
            assert "Authorization" not in self.headers
            assert self.headers["x-api-key"] == "fake-test-second-profile"
            assert self.headers["anthropic-version"] == "2023-06-01"
            anthropic_requests.append(self.path)
            if mode == "throttle":
                self.send_response(429)
                self.send_header("Retry-After", "600")
                self.end_headers()
                return
            if self.path == "/service/models?limit=100" or mode == "cycle":
                body = {"data": [{"id": "alpha"}], "has_more": True, "last_id": "next page"}
            else:
                assert self.path == "/service/models?limit=100&after_id=next+page"
                body = {"data": [{"id": "beta"}], "has_more": False}
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps(body).encode())
            return
        catalog_requests.append((self.path, self.headers.get("Authorization")))
        if mode == "stall":
            blocked.set()
            hold_request.wait(15)
            return
        if mode == "denied":
            self.send_response(401)
            self.end_headers()
            self.wfile.write(next_key.encode())
            return
        if len(catalog_requests) == 1:
            self.send_response(503)
            self.send_header("Retry-After", "0")
            self.end_headers()
            return
        if self.path == "/v1/models":
            body = {"data": [{"id": "alpha-model"}], "has_more": True, "last_id": "cursor/1"}
        else:
            assert self.path == "/v1/models?after=cursor%2F1"
            body = {"data": [{"id": "test-model-id"}, {"id": "alpha-model"}]}
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(body).encode())

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert body["stream"]
        if self.path == "/service/messages":
            assert self.headers["x-api-key"] == "fake-test-second-profile"
            assert "Authorization" not in self.headers
            assert body["model"] == "beta"
            assert secondary_rules in body["system"] and primary_rules not in body["system"]
            reply = (b'data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"second profile"}}\n\n'
                     b'data: {"type":"message_stop"}\n\n')
        else:
            assert self.path == "/v1/chat/completions"
            assert self.headers["Authorization"] == "Bearer " + next_key
            assert "x-api-key" not in self.headers
            assert body["model"] == "manual-model"
            instructions = body["messages"][0]["content"]
            assert primary_rules in instructions and secondary_rules not in instructions
            reply = b'data: {"choices":[{"delta":{"content":"accepted"}}]}\n\ndata: [DONE]\n\n'
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(reply)

    def do_CONNECT(self):
        # Reject every tunnel locally. Credentials never leave the test machine.
        adapter_hosts.add(self.path)
        if adapter_hosts == {"api.telegram.org:443", "slack.com:443"}:
            both_adapters.set()
        self.send_response(502)
        self.end_headers()

    def log_message(self, *_):
        pass


class Terminal:
    def __init__(self, master, process):
        self.fd = master
        self.proc = process
        self.output = bytearray()

    def screen(self):
        # Ratatui redraws changed cells, so later status lines can arrive as
        # several disjoint cursor movements with unchanged letters in between.
        rows = [[" "] * 112 for _ in range(34)]
        x = y = 0
        for token in re.findall(r"\x1b\[[0-?]*[ -/]*[@-~]|.", self.output.decode(errors="replace"), re.S):
            if token.startswith("\x1b["):
                if token[-1] in "Hf":
                    coords = token[2:-1].split(";")
                    y = int(coords[0] or 1) - 1
                    x = int(coords[1] or 1) - 1 if len(coords) > 1 else 0
                elif token == "\x1b[2J":
                    rows = [[" "] * 112 for _ in range(34)]
            elif token == "\r":
                x = 0
            elif token == "\n":
                y += 1
            elif token >= " ":
                if 0 <= y < 34 and 0 <= x < 112:
                    rows[y][x] = token
                x += 1
        return "\n".join("".join(row) for row in rows)

    def expect(self, value, timeout=12):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if select.select([self.fd], [], [], 0.15)[0]:
                try:
                    chunk = os.read(self.fd, 65536)
                except OSError as error:
                    if error.errno == errno.EIO:
                        break
                    raise
                if not chunk:
                    break
                self.output.extend(chunk)
            if value.decode() in self.screen():
                return
        raise AssertionError(f"missing terminal text {value!r}: {self.screen()}")

    def key(self, value):
        os.write(self.fd, value)

    def paste(self, value):
        self.key(b"\x1b[200~" + value.encode() + b"\x1b[201~")

    def save_exit(self):
        self.key(b"\x1b[17~")
        self.expect(b"Exit with Esc")
        self.key(b"\x03")
        assert self.proc.wait(timeout=5) == 0


@contextlib.contextmanager
def setup(tmp, env):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 34, 112, 0, 0))
    try:
        with subprocess.Popen([binary, "setup"], cwd=tmp, env=env, stdin=slave,
                              stdout=slave, stderr=slave) as proc:
            try:
                term = Terminal(master, proc)
                term.expect(b"Lauren Setup")
                yield term
            finally:
                if proc.poll() is None:
                    proc.kill()
    finally:
        os.close(master)
        os.close(slave)


def assert_redacted(data):
    for secret in [passphrase, "wrong-test-passphrase", first_key, next_key, "fake-test-telegram", "fake-test-second-profile", "xapp-fake", "xoxb-fake"]:
        assert secret.encode() not in data, "credential in fixture output"


with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    env = dict(os.environ)
    for var in ["https_proxy", "http_proxy", "all_proxy", "no_proxy"]:
        env[var] = env[var.upper()] = "127.0.0.1" if var == "no_proxy" else base
    env.pop("LAUREN_VAULT_PASSWORD_FILE", None)
    f4 = b"\x1bOS"
    with setup(tmp, env) as term:
        term.key(b"\r")
        term.paste("fixture")
        term.key(b"\x1b[18~" * 4)  # F7 custom OpenAI preset.
        term.key(b"\t" * 2 + b"\r")
        term.paste(base + "/v1")
        term.key(b"\t" * 2)
        term.paste(first_key)
        term.key(f4)
        term.expect(b"alpha-model")
        term.key(b"test-model\r")
        term.expect(b"Model selected.")
        term.key(b"\t" * 4 + b" ")
        term.key(b"\t")
        term.paste("987654321:fake-test-telegram-token-abcdefgh")
        term.key(b"\t")
        term.paste("112233")
        term.key(b"\t ")
        for value in ["xapp-fake-test-app", "xoxb-fake-test-bot", "U12345", "C12345", passphrase, passphrase]:
            term.key(b"\t")
            term.paste(value)
        term.key(b"\t" * 4 + b"\r")
        term.paste(primary_rules)
        term.save_exit()
        assert_redacted(term.output)

    cfg = pathlib.Path(tmp, "lauren.toml")
    vault = pathlib.Path(tmp, "secrets.vault")
    raw = cfg.read_bytes()
    assert b'[profiles.fixture]' in raw and b'[profiles.personal]' not in raw
    assert b'model = "test-model-id"' in raw and b'allowed_users = [112233]' in raw
    assert b'allowed_users = ["U12345"]' in raw and b'allowed_channels = ["C12345"]' in raw
    assert [path for path, key in catalog_requests] == ["/v1/models", "/v1/models", "/v1/models?after=cursor%2F1"]
    assert all(key == "Bearer " + first_key for path, key in catalog_requests)
    for path in (cfg, vault):
        assert path.stat().st_mode & 0o077 == 0
        assert_redacted(path.read_bytes())

    unlock = pathlib.Path(tmp, "unlock")
    env["LAUREN_VAULT_PASSWORD_FILE"] = str(unlock)
    # Simulate a missing service credential file. The operator knows the
    # passphrase and restores service access through setup at a terminal.
    saved_settings = cfg.read_bytes()
    saved_vault = vault.read_bytes()
    f8 = b"\x1b[19~"
    with setup(tmp, env) as term:
        term.expect(b"Use the primary profile convention.")
        term.key(b"\t" * 16)
        term.paste("wrong-test-passphrase")
        term.key(f8)
        term.expect(b"vault unlock failed")
        assert not unlock.exists()
        term.key(b"\r")
        term.paste(passphrase)
        term.key(f8)
        term.expect(b"Service unlock file created")
        assert unlock.stat().st_mode & 0o077 == 0
        assert unlock.read_text().rstrip("\n") == passphrase
        term.paste(passphrase)
        term.key(f8)
        term.expect(b"already exists")
        assert_redacted(term.output)
    assert cfg.read_bytes() == saved_settings and vault.read_bytes() == saved_vault
    with setup(tmp, env) as term:
        # Reload the stored key. Cancel a stalled response with Esc, then allow
        # the actual eight-second HTTP timeout on a second lookup.
        mode = "stall"
        term.key(f4)
        term.expect(b"Fetching model catalog")
        assert blocked.wait(20), "catalog request did not reach the loopback fixture"
        term.key(b"\x1b")
        term.expect(b"cancelled", timeout=3)
        term.key(f4)
        term.expect(b"timed out", timeout=25)
        hold_request.set()
        assert catalog_requests[-1][1] == "Bearer " + first_key
        term.key(b"\t" * 5)
        term.paste(next_key)
        mode = "denied"
        term.key(f4)
        term.expect(b"401")
        assert catalog_requests[-1][1] == "Bearer " + next_key
        term.key(b"\x1b[A\r")
        term.paste("manual-model")
        term.save_exit()
        assert_redacted(term.output)

    with setup(tmp, env) as term:
        term.key(b"\x1bOR")  # F3 starts a second profile.
        term.paste("second")
        term.key(b"\x1b[18~" * 5)
        term.key(b"\t" * 2 + b"\r")
        term.paste(base + "/service")
        term.key(b"\t" * 2)
        term.paste("fake-test-second-profile")
        mode = "throttle"
        term.key(f4)
        term.expect(b"429", timeout=3)
        assert len(anthropic_requests) == 1
        mode = "cycle"
        term.key(f4)
        term.expect(b"repeated model catalog cursor")
        assert len(anthropic_requests) == 3
        mode = "catalog"
        term.key(f4)
        term.expect(b"2 models from provider.")
        term.key(b"beta\r")
        term.expect(b"Model selected.")
        term.key(b"\t" * 17 + b"\r")
        term.paste(secondary_rules)
        term.save_exit()
        assert_redacted(term.output)
        assert anthropic_requests[-2:] == ["/service/models?limit=100", "/service/models?limit=100&after_id=next+page"]

    for path in (cfg, vault):
        assert_redacted(path.read_bytes())
    subprocess.run([binary, "check"], cwd=tmp, env=env, check=True)
    for profile, reply in [("fixture", b"accepted\n"), ("second", b"second profile\n")]:
        result = subprocess.run([binary, "ask", profile], cwd=tmp, env=env, input=b"test",
                                capture_output=True, timeout=10, check=True)
        assert result.stdout == reply
        assert_redacted(result.stdout + result.stderr)
    with subprocess.Popen([binary, "run"], cwd=tmp, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as daemon:
        try:
            assert both_adapters.wait(10), (adapter_hosts, daemon.poll())
            daemon.send_signal(signal.SIGINT)
            out, err = daemon.communicate(timeout=5)
            assert daemon.returncode == 0, err
            assert_redacted(out + err)
        finally:
            if daemon.poll() is None:
                daemon.kill()
    server.shutdown()

print("Ratatui setup, catalog paging/retry/cancel/timeout, unlock-file recovery, credential rotation, profile isolation, manual fallback and daemon startup passed")

# Verify the Ratatui WhatsApp fields round-trip and unpaired startup fails
# locally. Keep the HTTP fixture closed for this block.
with tempfile.TemporaryDirectory() as tmp:
    env = dict(os.environ)
    env.pop("LAUREN_VAULT_PASSWORD_FILE", None)
    with setup(tmp, env) as term:
        term.key(b"\x1b[18~" * 4)  # Custom OpenAI preset with a loopback endpoint.
        term.key(b"\t" * 3 + b"\r")
        term.paste("synthetic-model")
        term.key(b"\t" * 12)
        term.paste(passphrase)
        term.key(b"\t")
        term.paste(passphrase)
        term.key(b"\t \t")
        term.paste("15550102222")
        term.key(b"\t")
        term.paste("15550101111")
        term.save_exit()
    config = pathlib.Path(tmp, "lauren.toml").read_text()
    assert 'account = "15550102222"' in config
    assert 'allowed_users = ["15550101111"]' in config
    unlock = pathlib.Path(tmp, "unlock")
    unlock.touch(mode=0o600)
    unlock.write_text(passphrase)
    env["LAUREN_VAULT_PASSWORD_FILE"] = str(unlock)
    unpaired = subprocess.run([binary, "run"], cwd=tmp, env=env, capture_output=True, timeout=8)
    assert unpaired.returncode != 0
    assert b"pair the configured test handset" in unpaired.stderr
    assert_redacted(unpaired.stdout + unpaired.stderr)

print("Ratatui WhatsApp settings and unpaired startup guard passed")
