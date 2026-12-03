#!/usr/bin/env python3
"""Exercise a clean launch, verified saves, profile separation and CLI help."""
import json
import os
from pathlib import Path
import re
import subprocess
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
    assert all(s in help_text for s in ("Usage:", "35148", "Configuration", "Examples"))
    assert "tui" not in help_text.lower()
    assert "--config" in cli("portal", "--help")

    with subprocess.Popen([binary, "setup", "--port", "0"], env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
        try:
            match = re.search(r"(http://127\.0\.0\.1:\d+)/#([0-9a-f]{64})", proc.stdout.readline())
            assert match, proc.stderr.readline()
            origin, key = match.groups()
            cfg = home / "lauren.toml"
            with cfg.open("a") as f:
                f.write("\n# operator notes\n")
            page = urlopen(origin, timeout=4)
            assert b"Lauren" in page.read() and page.headers["Cache-Control"] == "no-store"
            def call(path, data=None, want=200, **overrides):
                headers = {"Origin": origin, "Authorization": "Bearer " + key,
                           "Content-Type": "application/json"}
                headers.update(overrides)
                request = Request(origin + "/api/" + path,
                                  data=json.dumps(data or {}).encode(), headers=headers)
                try:
                    result = urlopen(request, timeout=10)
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
