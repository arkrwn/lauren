"""Verify hidden session keys without contacting a provider."""
import errno
import os
import pty
import select
import subprocess
import sys
import tempfile
import time
from pathlib import Path

binary = str(Path(sys.argv[1]).resolve())
secret = b"sk-fixture-quick-do-not-echo"


def capture_session(root, args, env):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(root)
        os.execve(binary, [binary, *args], env)
    transcript = b""
    closed = False

    def read_ready(timeout):
        nonlocal transcript, closed
        if closed:
            time.sleep(timeout)
            return
        if not select.select([fd], [], [], timeout)[0]:
            return
        try:
            data = os.read(fd, 4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            data = b""
        if data:
            transcript += data
        else:
            closed = True

    def redacted_tail():
        return transcript.replace(secret, b"[redacted fixture key]")[-1000:]

    def wait_for(marker):
        limit = time.monotonic() + 8
        while marker not in transcript and not closed and time.monotonic() < limit:
            read_ready(0.1)
        assert marker in transcript, redacted_tail()

    reaped = False
    try:
        wait_for(b"OpenRouter API key (session only): ")
        os.write(fd, secret + b"\n")
        wait_for(b"personal> ")
        os.write(fd, b"/quit\n")
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            # Keep consuming the PTY, including the terminal's echoed final
            # line; polling waitpid alone can stall exit on Darwin.
            read_ready(0.05)
            exited, status = os.waitpid(pid, os.WNOHANG)
            if exited:
                reaped = True
                assert os.waitstatus_to_exitcode(status) == 0
                break
        assert reaped, f"terminal chat did not exit: {redacted_tail()!r}"
        assert secret not in transcript, "terminal echoed the synthetic API key"
    finally:
        os.close(fd)
        if not reaped:
            try:
                os.kill(pid, 9)
            except ProcessLookupError:
                pass
            os.waitpid(pid, 0)


def snapshot(root):
    return {path.relative_to(root): path.read_bytes() for path in root.rglob("*") if path.is_file()}


with tempfile.TemporaryDirectory() as workspace:
    root = Path(workspace).resolve()
    env = dict(os.environ)
    env["LAUREN_HOME"] = str(root / ".lauren")
    env.pop("LAUREN_PERSONAL_API_KEY", None)
    config = root / "lauren.toml"
    config.write_bytes(b"intentionally not valid TOML\n")
    corrupt_snapshot = snapshot(root)
    capture_session(root, ["chat", "--quick"], env)
    assert snapshot(root) == corrupt_snapshot

    config.unlink()
    subprocess.run([binary, "init"], cwd=root, env=env, check=True, stdout=subprocess.DEVNULL)
    starter_snapshot = snapshot(root)
    assert Path(".lauren/lauren.toml") in starter_snapshot
    capture_session(root, ["chat"], env)
    assert snapshot(root) == starter_snapshot

print("Quick and freshly bootstrapped terminal chat kept the hidden key session-only.")
