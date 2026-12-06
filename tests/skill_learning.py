#!/usr/bin/env python3
"""Exercise the real portal's evidence store without a provider or live account."""
import json
import os
from pathlib import Path
import re
import selectors
import ssl
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen

binary = str(Path(sys.argv[1]).resolve())

with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp, "lauren")
    env = {key: val for key, val in os.environ.items() if not key.startswith("LAUREN_")}
    env.update(LAUREN_HOME=str(home), NO_PROXY="127.0.0.1,localhost")
    process = None

    def start():
        global process, origin, bearer, tls
        process = subprocess.Popen([binary, "setup", "--private-bearer", "--port", "0"], env=env,
                                   text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        with selectors.DefaultSelector() as selector:
            selector.register(process.stdout, selectors.EVENT_READ)
            assert selector.select(8), "Portal did not announce local listener"
        matched = re.fullmatch(r"(https://127\.0\.0\.1:\d+)/#([0-9a-f]{64})", process.stdout.readline().strip())
        assert matched, "Missing portal address"
        origin, bearer = matched.groups()
        tls = ssl.create_default_context(cafile=str(home / "portal-tls" / "cert.pem"))

    def stop():
        global process
        if process is not None:
            process.terminate()
            process.wait(timeout=6)
            process = None

    def post(route, payload, status=200, authorized=True):
        headers = {"Origin": origin, "Content-Type": "application/json"}
        if authorized:
            headers["Authorization"] = "Bearer " + bearer
        request = Request(origin + "/api/" + route, data=json.dumps(payload).encode(), headers=headers)
        try:
            result = urlopen(request, context=tls, timeout=8)
        except HTTPError as error:
            result = error
        with result:
            answer = json.load(result)
            assert result.status == status, (route, result.status, answer)
            return answer

    def learn(action, *, name="personal", status=200, **fields):
        return post("skills/learning", dict(action=action, name=name, **fields), status)

    try:
        start()
        post("skills/learning", {"name":"personal","action":"list"}, 403, authorized=False)
        assert learn("list") == {"workflows":[]}
        post("create", {"name":"work","revision":post("profiles",{})["revision"]})
        config = home / "lauren.toml"
        unchanged = config.read_bytes()
        old_steps = ["Read the report", "Count pending items", "Check cover text"]

        first = learn("observe", workflow="daily", run="one", outcome="success", steps=old_steps)
        assert first["state"] == "insufficient"
        assert learn("observe", workflow="daily", run="ONE", outcome="success", steps=old_steps) == first
        learn("observe", workflow="daily", run="two", outcome="success",
              steps=["Open the approved folder","Read the report","Count pending items"])
        draft = learn("observe", workflow="daily", run="three", outcome="success",
                      steps=["Read the report","Count pending items"])
        assert draft["state"] == "ready" and not draft["reviewed"]
        assert draft["proposal"] == ["Read the report","Count pending items"]
        assert set(row["run"] for row in draft["observations"]) == {"one","two","three"}
        assert learn("list", name="work") == {"workflows":[]}
        learn("review", workflow="daily", revision=draft["revision"], status=400)
        checked = learn("evaluate", workflow="daily", revision=draft["revision"],
                        positive=old_steps + ["Verify pagination"], negative=list(reversed(old_steps)))
        assert checked["evaluation"]["passed"] is True
        review = learn("review", workflow="daily", revision=checked["revision"])
        assert review["reviewed"] is True

        stop()
        start()
        assert learn("inspect", workflow="daily") == review
        restored = learn("rollback", workflow="daily", revision=review["revision"], version=review["revision"])
        assert restored["reference"] == review["revision"] and not restored["reviewed"]
        assert restored["observations"] == review["observations"]
        negative = learn("observe", workflow="daily", run="four", outcome="counterexample", steps=[])
        assert negative["state"] == "counterexample" and not negative["reviewed"]
        learn("review", workflow="daily", revision=review["revision"], status=409)
        learn("review", workflow="daily", revision=negative["revision"], status=400)
        updated = learn("forget", workflow="daily", run="four", revision=negative["revision"])
        assert updated["state"] == "ready" and not updated["reviewed"]
        assert updated["revision"] != draft["revision"]
        assert config.read_bytes() == unchanged, "Draft operations must not change profile or skill config"
    finally:
        stop()

print("Skill learning: real portal auth, dedup, profile isolation, invariant draft, restart, counterexample and stale review passed.")
