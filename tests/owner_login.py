"""Fixture-only HTTPS validation of the optional owner account gate."""
import http.client
import json
import os
from pathlib import Path
import sqlite3
import ssl
import subprocess
import sys
import tempfile

binary = str(Path(sys.argv[1]).resolve())

with tempfile.TemporaryDirectory(prefix="lauren-owner-") as scratch:
    tmp = Path(scratch).resolve()
    state = tmp / "state"
    accounts = tmp / "accounts"
    accounts.mkdir(mode=0o700)
    setup_file = accounts / "initial-code"
    setup_code = os.urandom(32).hex()
    setup_file.touch(mode=0o600)
    setup_file.write_text(setup_code)
    cert, key = tmp / "cert", tmp / "key"
    subprocess.run(
        ["openssl", "req", "-x509", "-nodes", "-newkey", "ec", "-pkeyopt",
         "ec_paramgen_curve:prime256v1", "-days", "1", "-subj", "/CN=127.0.0.1",
         "-addext", "subjectAltName=IP:127.0.0.1", "-out", cert, "-keyout", key],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    key.chmod(0o600)
    trust = ssl.create_default_context(cafile=str(cert))
    password = "personal-fixture-correct-horse"
    user = {"username": "fixture.owner", "password": password}

    def start(bootstrap=False):
        args = [binary, "setup", "--port", "0", "--cert", cert, "--key", key,
                "--owner-accounts", accounts]
        if bootstrap:
            args += ["--owner-bootstrap-key", setup_file]
        child = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                 env={**os.environ, "LAUREN_HOME": str(state)})
        assert child.stdout
        url = child.stdout.readline().strip().rstrip("/")
        assert url.startswith("https://127.0.0.1:"), child.stderr.read()
        return child, url

    def stop(child):
        child.terminate()
        out, err = child.communicate(timeout=10)
        assert child.returncode == 0, err

    def request(origin, path, fields=None, cookie=None, request_origin=None):
        conn = http.client.HTTPSConnection("127.0.0.1", int(origin.rsplit(":", 1)[-1]),
                                           context=trust, timeout=6)
        headers = {}
        if cookie:
            headers["Cookie"] = cookie
        if fields is not None:
            headers.update({"Origin": request_origin or origin, "Content-Type": "application/json"})
        try:
            conn.request("POST" if fields is not None else "GET", path,
                         None if fields is None else json.dumps(fields), headers)
            response = conn.getresponse()
            data = response.read()
            return response.status, {key.lower(): value for key, value in response.getheaders()}, (
                json.loads(data) if headers.get("Content-Type") else data
            )
        finally:
            conn.close()

    proc, origin = start(bootstrap=True)
    try:
        assert request(origin, "/login")[2].find(b'data-owner-accounts="true"') >= 0
        assert request(origin, "/api/profiles", {})[0] == 401
        assert request(origin, "/api/account/status", {})[2] == {
            "authenticated": False, "registration_open": True, "team": False,
        }
        credentials = {**user, "setup_code": setup_code}
        assert request(origin, "/api/account/register", credentials,
                       request_origin="https://untrusted.example")[0] == 403
        status, headers, registered = request(origin, "/api/account/register", credentials)
        assert status == 200, (status, registered)
        assert registered == {"authenticated": False, "registered": True}
        assert "set-cookie" not in headers
        assert request(origin, "/api/profiles", {})[0] == 401
        status, headers, authenticated = request(origin, "/api/account/login", user)
        assert status == 200 and authenticated == {"authenticated": True}, (status, authenticated)
        issued = headers["set-cookie"]
        assert all(name in issued for name in ["__Host-LaurenSession=", "Secure", "HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=28800"])
        assert "Domain=" not in issued
        cookie = issued.split(";", 1)[0]
        assert request(origin, "/api/profiles", {}, cookie)[0] == 200
        assert request(origin, "/api/account/register", credentials)[0] == 401
    finally:
        stop(proc)
    setup_file.unlink()
    proc, origin = start()
    try:
        assert request(origin, "/api/profiles", {}, cookie)[0] == 200
        for attempt in range(3):
            assert request(origin, "/api/account/login", {**user, "password": "wrong password"})[0] == 401
            assert request(origin, "/api/profiles", {}, cookie)[0] == (401 if attempt == 2 else 200)
        assert request(origin, "/api/account/login", user)[0] == 401
        with sqlite3.connect(accounts / "owners.sqlite3") as db:
            assert db.execute("SELECT enabled,failed_attempts FROM owner WHERE id=1").fetchone() == (0, 3)
            db.execute("UPDATE owner SET enabled=1,failed_attempts=0 WHERE id=1")
        assert request(origin, "/api/profiles", {}, cookie)[0] == 401
        status, headers, _ = request(origin, "/api/account/login", user)
        assert status == 200
        new_cookie = headers["set-cookie"].split(";", 1)[0]
        assert request(origin, "/api/profiles", {}, new_cookie)[0] == 200
        assert request(origin, "/api/account/logout", {}, new_cookie)[0] == 200
        assert request(origin, "/api/profiles", {}, new_cookie)[0] == 401
    finally:
        stop(proc)

print("Owner HTTPS: setup code, exact Origin, private cookie, restart, 3-failure lockout, DB recovery, logout.")
