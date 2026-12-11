"""Fixture-only check of the private terminal WebSocket stream (Linux only)."""
import base64
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import re
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import time

if not sys.platform.startswith("linux"):
    print("SKIP: the private terminal needs Linux")
    sys.exit(0)

binary = str(Path(sys.argv[1]).resolve())
STREAM = "/api/workspace/terminal/stream"


def totp(seed, offset=0):
    key = base64.b32decode(seed + "=" * (-len(seed) % 8))
    counter = struct.pack(">Q", int(time.time() // 30) + offset)
    digest = hmac.new(key, counter, hashlib.sha1).digest()
    value = struct.unpack(">I", digest[digest[-1] & 15:][:4])[0] & 0x7FFFFFFF
    return f"{value % 1_000_000:06d}"


class Socket:
    def __init__(self, port, trust, headers, path=STREAM):
        raw = socket.create_connection(("127.0.0.1", port), timeout=6)
        self.sock = trust.wrap_socket(raw, server_hostname="127.0.0.1")
        key = base64.b64encode(os.urandom(16)).decode()
        lines = [f"GET {path} HTTP/1.1", f"Host: 127.0.0.1:{port}", "Upgrade: websocket",
                 "Connection: Upgrade", "Sec-WebSocket-Version: 13", f"Sec-WebSocket-Key: {key}"]
        lines += [f"{name}: {value}" for name, value in headers.items()]
        self.sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = self.sock.recv(1)
            if not chunk:
                break
            head += chunk
        status_line = head.split(b"\r\n", 1)[0].decode()
        self.status = int(status_line.split()[1]) if status_line else 0
        self.headers = {}
        for line in head.decode().split("\r\n")[1:]:
            if ": " in line:
                name, value = line.split(": ", 1)
                self.headers[name.lower()] = value
        if self.status == 101:
            expected = base64.b64encode(hashlib.sha1(
                (key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()).decode()
            assert self.headers.get("sec-websocket-accept") == expected, self.headers

    def send(self, opcode, payload):
        mask = os.urandom(4)
        header = bytes([0x80 | opcode])
        size = len(payload)
        if size < 126:
            header += bytes([0x80 | size])
        elif size < 65536:
            header += bytes([0x80 | 126]) + struct.pack(">H", size)
        else:
            header += bytes([0x80 | 127]) + struct.pack(">Q", size)
        body = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
        self.sock.sendall(header + mask + body)

    def text(self, value):
        self.send(1, json.dumps(value).encode())

    def binary(self, data):
        self.send(2, data)

    def exact(self, count):
        data = b""
        while len(data) < count:
            chunk = self.sock.recv(count - len(data))
            if not chunk:
                raise EOFError
            data += chunk
        return data

    def frame(self):
        first, second = self.exact(2)
        size = second & 127
        if size == 126:
            size = struct.unpack(">H", self.exact(2))[0]
        elif size == 127:
            size = struct.unpack(">Q", self.exact(8))[0]
        assert not second & 128, "server frames must not be masked"
        return first & 15, self.exact(size)

    def read_until(self, pattern, seconds=8):
        deadline, seen = time.time() + seconds, b""
        self.sock.settimeout(seconds)
        while time.time() < deadline:
            opcode, payload = self.frame()
            if opcode == 8:
                return seen, payload
            if opcode == 2:
                seen += payload
                if re.search(pattern, seen):
                    return seen, None
        raise AssertionError(f"timed out waiting for {pattern!r}: {seen[-400:]!r}")

    def closed(self, seconds=8):
        self.sock.settimeout(seconds)
        try:
            while True:
                opcode, payload = self.frame()
                if opcode == 8:
                    return struct.unpack(">H", payload[:2])[0] if len(payload) >= 2 else 1005
        except (EOFError, ssl.SSLError, ConnectionError):
            return 1006

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


with tempfile.TemporaryDirectory(prefix="lauren-terminal-stream-") as scratch:
    tmp = Path(scratch).resolve()
    state, home, accounts, audit = tmp / "state", tmp / "home", tmp / "accounts", tmp / "audit"
    for folder in (home, accounts, audit):
        folder.mkdir(mode=0o700)
    setup_file = accounts / "initial-code"
    setup_code = os.urandom(32).hex()
    setup_file.touch(mode=0o600)
    setup_file.write_text(setup_code)
    mfa_key = tmp / "mfa.key"
    mfa_key.touch(mode=0o600)
    mfa_key.write_text(os.urandom(32).hex())
    cert, key = tmp / "cert", tmp / "key"
    subprocess.run(
        ["openssl", "req", "-x509", "-nodes", "-newkey", "ec", "-pkeyopt",
         "ec_paramgen_curve:prime256v1", "-days", "1", "-subj", "/CN=127.0.0.1",
         "-addext", "subjectAltName=IP:127.0.0.1", "-out", cert, "-keyout", key],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    key.chmod(0o600)
    trust = ssl.create_default_context(cafile=str(cert))
    password = "terminal-fixture-correct-horse"
    user = {"username": "terminal.owner", "password": password}
    environment = {**os.environ, "HOME": str(home), "LAUREN_HOME": str(state),
                   "LAUREN_AUDIT_DIR": str(audit), "LAUREN_PRIVATE_TERMINAL_ENABLED": "1",
                   "LAUREN_PRIVATE_TERMINAL_MAX_MINUTES": "2"}
    for name in ("LAUREN_TERMINAL_SOCKET", "LAUREN_TERMINAL_WORKER_UID", "LAUREN_PRIVATE_TERMINAL_SHELL"):
        environment.pop(name, None)
    child = subprocess.Popen(
        [binary, "setup", "--port", "0", "--cert", cert, "--key", key,
         "--owner-accounts", accounts, "--owner-bootstrap-key", setup_file,
         "--owner-totp-key", mfa_key],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=environment)
    try:
        url = child.stdout.readline().strip().rstrip("/")
        assert url.startswith("https://127.0.0.1:"), child.stderr.read()
        origin = url
        port = int(origin.rsplit(":", 1)[-1])

        def request(path, fields, cookie=None):
            conn = http.client.HTTPSConnection("127.0.0.1", port, context=trust, timeout=6)
            headers = {"Origin": origin, "Content-Type": "application/json"}
            if cookie:
                headers["Cookie"] = cookie
            try:
                conn.request("POST", path, json.dumps(fields), headers)
                response = conn.getresponse()
                data = response.read()
                return response.status, dict((k.lower(), v) for k, v in response.getheaders()), json.loads(data)
            finally:
                conn.close()

        assert request("/api/account/register", {**user, "setup_code": setup_code})[0] == 200
        status, headers, _ = request("/api/account/login", user)
        assert status == 200
        cookie = headers["set-cookie"].split(";", 1)[0]
        status, _, enrolled = request("/api/account/totp/begin", {"current": password}, cookie)
        assert status == 200, enrolled
        status, headers, body = request("/api/account/totp/confirm",
                                        {"current": password, "code": totp(enrolled["secret"], -1)}, cookie)
        assert status == 200, body
        cookie = headers["set-cookie"].split(";", 1)[0]
        status, _, opened = request("/api/workspace/terminal/open",
                                    {"password": password, "code": totp(enrolled["secret"])}, cookie)
        assert status == 200, opened
        session = opened["id"]
        status, _, info = request("/api/workspace/terminal/status", {}, cookie)
        assert status == 200 and info.get("max_minutes") == 2, info

        good = {"Cookie": cookie, "Origin": origin}
        refused = [
            ({"Cookie": cookie}, STREAM),
            ({"Cookie": cookie, "Origin": "https://attacker.example"}, STREAM),
            ({"Origin": origin}, STREAM),
            ({**good, "X-Forwarded-For": "203.0.113.9"}, STREAM),
            (good, STREAM + "?id=" + session),
        ]
        for headers, path in refused:
            attempt = Socket(port, trust, headers, path)
            assert attempt.status != 101, (headers.keys(), path, attempt.status)
            attempt.close()

        wrong = Socket(port, trust, good)
        assert wrong.status == 101
        wrong.text({"id": "0" * len(session)})
        assert wrong.closed() != 1000
        wrong.close()

        ws = Socket(port, trust, good)
        assert ws.status == 101, ws.status
        ws.text({"id": session})
        ws.text({"resize": [132, 41]})
        ws.binary(b"stty size; printf 'TERM_%s\\n' \"$TERM\"; printf 'PID_%s\\n' $$\n")
        seen, _ = ws.read_until(rb"PID_\d+")
        assert b"41 132" in seen, seen[-400:]
        assert b"TERM_xterm-256color" in seen, seen[-400:]
        pid = int(re.search(rb"PID_(\d+)", seen).group(1))

        ws.text({"resize": [9999, 9999]})
        assert ws.closed() != 1000, "an out-of-range resize must end the stream"
        ws.close()

        again = Socket(port, trust, good)
        assert again.status == 101
        again.text({"id": session})
        again.binary(b"printf 'BACK_%s\\n' ok\n")
        again.read_until(rb"BACK_ok")
        second = Socket(port, trust, good)
        assert second.status == 101
        second.text({"id": session})
        assert second.closed() != 1000, "a session takes one stream at a time"
        second.close()
        again.binary(b"exit\n")
        code = again.closed()
        assert code == 1000, code
        again.close()
        deadline = time.time() + 7
        while Path(f"/proc/{pid}").exists() and time.time() < deadline:
            time.sleep(0.1)
        assert not Path(f"/proc/{pid}").exists(), "exit must reap the shell"
        status, _, _ = request("/api/workspace/terminal/close", {"id": session}, cookie)
        assert status in (200, 404), status
        log = (audit / "events.jsonl").read_text()
        assert '"action":"terminal.open"' in log and "PID_" not in log and password not in log
        print("PASS: terminal stream origin, cookie, forwarded and query checks; attach, resize, "
              "TERM, single attachment, reattach after detach, shell exit closes and reaps.")
    finally:
        child.terminate()
        try:
            child.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            child.kill()
