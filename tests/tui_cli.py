"""Drive the Ratatui settings command with a real Linux/macOS pseudoterminal."""
import errno
import fcntl
import os
import pathlib
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import http.server
import threading

binary = pathlib.Path(sys.argv[1]).resolve()
seen = []

class Catalog(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        seen.append((self.path, self.headers.get("Authorization")))
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"data":[{"id":"alpha-model"},{"id":"test-model-id"},{"id":"test-model-id"}]}')

    def log_message(self, *_):
        pass

catalog = http.server.HTTPServer(("127.0.0.1", 0), Catalog)
threading.Thread(target=catalog.serve_forever, daemon=True).start()
with tempfile.TemporaryDirectory() as tmp:
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 34, 112, 0, 0))
    with subprocess.Popen([binary, "tui"], cwd=tmp, stdin=slave, stdout=slave, stderr=slave) as proc:
        os.close(slave)
        output = bytearray()

        def expect(value):
            end = time.monotonic() + 8
            while value not in output and time.monotonic() < end:
                if select.select([master], [], [], 0.15)[0]:
                    try:
                        output.extend(os.read(master, 65536))
                    except OSError as error:
                        if error.errno == errno.EIO:
                            break
                        raise
            if value not in output:
                proc.kill()
            assert value in output, (value, bytes(output[-1500:]))

        def key(value):
            os.write(master, value)

        def paste(value):
            key(b"\x1b[200~" + value + b"\x1b[201~")

        expect(b"Lauren Setup")
        key(b"\t" * 3 + b"\r")
        paste(f"http://127.0.0.1:{catalog.server_port}/v1".encode())
        key(b"\t" * 2)
        paste(b"fake-test-provider-key")
        key(b"\x1bOS")  # F4 Fetch and select a real response from the local fixture.
        expect(b"alpha-model")
        key(b"test-model\r")
        expect(b"Model selected.")
        key(b"\t")
        key(b"\t" * 3 + b" ")
        key(b"\t")
        paste(b"987654321:fake-test-telegram-token-abcdefgh")
        key(b"\t")
        paste(b"112233")
        key(b"\t ")
        key(b"\t")
        paste(b"xapp-fake-test-app")
        key(b"\t")
        paste(b"xoxb-fake-test-bot")
        key(b"\t")
        paste(b"U12345")
        key(b"\t")
        paste(b"C12345")
        key(b"\t")
        paste(b"typed-test-passphrase")
        key(b"\t")
        paste(b"typed-test-passphrase")
        key(b"\x1b[17~")  # F6 Save
        expect(b"Exit with Esc")
        key(b"\x03")
        assert proc.wait(timeout=5) == 0
        os.close(master)
    cfg_path = pathlib.Path(tmp, "lauren.toml")
    raw = cfg_path.read_bytes()
    assert b"fake-test" not in raw and b"typed-test" not in raw
    assert b"fake-test" not in output and b"typed-test" not in output
    subprocess.run([binary, "check"], cwd=tmp, check=True)
    assert b'model = "test-model-id"' in raw
    assert b"allowed_users = [112233]" in raw
    assert b'allowed_users = ["U12345"]' in raw
    assert b'allowed_channels = ["C12345"]' in raw
    assert seen == [("/v1/models", "Bearer fake-test-provider-key")], seen
    assert cfg_path.stat().st_mode & 0o077 == 0
    vault_path = pathlib.Path(tmp, "secrets.vault")
    assert vault_path.stat().st_mode & 0o077 == 0
    assert b"fake-test" not in vault_path.read_bytes()
catalog.shutdown()
catalog.server_close()
print("Ratatui setup: fresh profile, model, Telegram, Slack and encrypted credentials passed")
