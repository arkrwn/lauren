#!/usr/bin/env python3
"""Exercise a clean launch, verified saves, profile separation and CLI help."""
import json
import os
from pathlib import Path
import re
import subprocess
import ssl
import socket
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4
import sys

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp).resolve() / "home"
    env = dict(os.environ, LAUREN_HOME=str(home))
    def cli(*args):
        return subprocess.check_output([binary, *args], env=env, text=True)

    help_text = cli("--help")
    assert all(s in help_text for s in ("Usage:", "35148", "Configuration", "Examples", "https://127.0.0.1"))
    assert "tui" not in help_text.lower()
    assert "--config" in cli("portal", "--help")

    with subprocess.Popen([binary, "setup", "--port", "0"], env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
        try:
            match = re.search(r"(https://127\.0\.0\.1:\d+)/#([0-9a-f]{64})", proc.stdout.readline())
            assert match, proc.stderr.readline()
            origin, key = match.groups()
            pem = home / "portal-tls" / "cert.pem"
            tls_key = home / "portal-tls" / "key.pem"
            assert tls_key.stat().st_mode & 0o077 == 0
            cert_before = pem.read_bytes()
            context = ssl.create_default_context(cafile=str(pem))
            try:
                urlopen(origin, timeout=4)
            except OSError:
                pass
            else:
                raise AssertionError("The self-signed certificate should not be trusted globally.")
            with socket.create_connection(("127.0.0.1", int(origin.rsplit(":", 1)[1])), timeout=4) as cleartext:
                cleartext.sendall(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
                try:
                    assert b"HTTP/" not in cleartext.recv(128)
                except ConnectionResetError:
                    pass
            cfg = home / "lauren.toml"
            with cfg.open("a") as f:
                f.write("\n# operator notes\n")
            page = urlopen(origin, timeout=4, context=context)
            assert b"Lauren" in page.read() and page.headers["Cache-Control"] == "no-store"
            def call(path, data=None, want=200, **overrides):
                headers = {"Origin": origin, "Authorization": "Bearer " + key,
                           "Content-Type": "application/json"}
                headers.update(overrides)
                request = Request(origin + "/api/" + path,
                                  data=json.dumps(data or {}).encode(), headers=headers)
                try:
                    result = urlopen(request, timeout=10, context=context)
                except HTTPError as e:
                    result = e
                assert result.code == want, (path, result.code, result.read())
                return json.load(result)

            call("profiles", want=403, Authorization="Bearer " + uuid4().hex)
            call("profiles", want=403, Origin="https://example.test")
            call("profiles", want=403, Host="other.test")
            result = call("profile", {"name": "personal"})
            values = result["settings"]
            assert values["model"] == "openrouter/free"
            assert "soul" not in values
            values["model"] = "example/model"
            call("save", {"name": "personal", "revision": result["revision"], "settings": values})
            assert "example/model" in cli("profiles")
            assert "# operator notes" in cfg.read_text()
            call("save", {"name": "personal", "revision": result["revision"], "settings": values}, want=409)
            current = call("profile", {"name":"personal"})
            call("provider", {"name":"custom","revision":current["revision"],"provider":{
                "protocol":"openai_compatible","base_url":"http://127.0.0.1:11434/v1"}})
            current = call("profile", {"name":"personal"})
            values["provider"] = "custom"
            call("save", {"name":"personal","revision":current["revision"],"settings":values}, want=400)
            values["provider"] = "does_not_exist"
            call("save", {"name":"personal","revision":current["revision"],"settings":values}, want=400)
            assert "example/model" in cli("profiles")
            saved = call("profile", {"name":"personal"})
            fallback = {"mode":"retry", "retries":2, "models":[
                {"provider":"custom","model":"fixture-backup","enabled":True}
            ]}
            call("fallback", {"name":"personal", "revision":saved["revision"], "fallback":fallback})
            updated = call("profile", {"name":"personal"})
            assert updated["fallback"]["models"][0]["model"] == "fixture-backup"
            oversized = dict(fallback, models=[dict(fallback["models"][0],model=f"backup-{i}") for i in range(6)])
            call("fallback", {"name":"personal","revision":updated["revision"],"fallback":oversized}, want=400)
            assert call("profile", {"name":"personal"})["fallback"]["models"][0]["model"] == "fixture-backup"
            current = updated
            call("pair", {"name":"personal"}, want=400)
            call("create", {"name": "work", "revision": current["revision"]})
            assert "work" in cli("profiles")
            assert (home/"profiles"/"work"/"SOUL.md").is_file()
            assert (home/"profiles"/"work"/"memory").is_dir()
            assert (home/"profiles"/"work"/"knowledge").is_dir()
            other = call("profile", {"name": "work"})
            assert other["settings"]["key_ref"] == "LAUREN_WORK_API_KEY"
            cli("config", "set", "work", "--model", "other/model")
            assert call("profile", {"name":"work"})["settings"]["model"] == "other/model"
            assert call("profile", {"name":"personal"})["settings"]["model"] == "example/model"
        finally:
            proc.terminate()
            proc.wait(timeout=12)
    cli("portal","--init-cert")
    assert pem.read_bytes() == cert_before
    bad = subprocess.run([binary, "portal", "--cert", str(pem), "--port", "0"], env=env, capture_output=True, text=True, timeout=5)
    assert bad.returncode and "--cert and --key" in bad.stderr
    tls_key.chmod(0o644)
    rejected = subprocess.run([binary,"portal","--cert",str(pem),"--key",str(tls_key),"--port","0"],
                              env=env,capture_output=True,text=True,timeout=5)
    assert rejected.returncode and "must not be accessible" in rejected.stderr
    tls_key.chmod(0o600)
    with subprocess.Popen([binary, "portal", "--cert", str(pem), "--key", str(tls_key), "--port", "0"],
                          env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
        try:
            external = proc.stdout.readline().strip().split("#")[0]
            assert urlopen(external, timeout=4, context=context).status == 200
        finally:
            proc.terminate()
            proc.wait(timeout=10)
