#!/usr/bin/env python3
"""Owner portal lifecycle, no credential disclosure, and actual loopback listener."""
import json
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp, "lauren")
    env = {k:v for k,v in os.environ.items() if not k.startswith("LAUREN_")}
    env.update(LAUREN_HOME=str(home), NO_PROXY="127.0.0.1")
    cmd = [binary, "setup", "--private-bearer", "--port", "0"]
    ctx = ssl._create_unverified_context()
    worker = None

    def start():
        global worker, origin, key
        worker = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        match = re.fullmatch(r"(https://127\.0\.0\.1:\d+)/#([0-9a-f]{64})", worker.stdout.readline().strip())
        assert match, worker.stderr.read()
        origin,key = match.groups()

    def stop_portal(abrupt=False):
        global worker
        if abrupt:
            worker.kill()
        else:
            worker.terminate()
        worker.wait(timeout=10)
        worker = None

    def call(route, payload, want=200, auth=True):
        headers = {"Origin":origin,"Content-Type":"application/json"}
        if auth:
            headers["Authorization"] = "Bearer " + key
        request = Request(origin + "/api/" + route, data=json.dumps(payload).encode(), headers=headers)
        try:
            response = urlopen(request, context=ctx, timeout=18)
        except HTTPError as error:
            response = error
        with response:
            document = json.loads(response.read())
            assert response.status == want, (route,document,response.status)
            return document

    def action(name, operation, want=200, **fields):
        return call("webhook/settings", {"name":name,"action":operation,**fields},want=want)

    def still_closed(address):
        local_port = urlsplit(address).port
        for _ in range(30):
            try:
                with socket.create_connection(("127.0.0.1",local_port),timeout=.25):
                    time.sleep(.05)
            except OSError:
                return
        raise AssertionError("The portal left a webhook listening.")

    try:
        start()
        call("webhook/settings", {"name":"personal","action":"create_key"}, want=403, auth=False)
        state = action("personal","status")
        assert state["key_status"] == "missing" and not state["running"]
        assert not (home / state["key_file"]).exists()
        action("personal","start",want=400)
        state = action("personal","create_key")
        path = home / state["key_file"]
        secret = path.read_text().strip()
        assert len(secret) == 64 and path.stat().st_mode & 0o777 == 0o600
        assert secret not in json.dumps(state)
        action("personal","create_key",want=400)
        assert path.read_text().strip() == secret
        action("personal","save",port=443,want=400)
        assert action("personal","save",port=0)["port"] == 0
        active = action("personal","start")
        address = active["address"]
        assert urlsplit(address).hostname == "127.0.0.1" and active["running"]
        assert not secret in json.dumps(active)
        request=Request(address,data=b'{"prompt":"unsigned"}',headers={"Content-Type":"application/json"})
        try:
            urlopen(request,timeout=5)
            raise AssertionError("Unsigned request unexpectedly accepted.")
        except HTTPError as e:
            assert e.code == 401
        action("personal","save",port=35150,want=400)
        call("create",{"name":"work","revision":call("profiles",{})["revision"]})
        assert not action("work","stop")["running"]
        assert action("personal","status")["running"]
        config_file = home / "lauren.toml"
        original = config_file.read_bytes()
        config_file.write_text("temporarily invalid TOML =")
        try:
            stopped = action("personal","stop")
            assert not stopped["running"] and stopped["key_status"] == "unavailable"
            still_closed(address)
        finally:
            config_file.write_bytes(original)
        address=action("personal","start")["address"]
        stop_portal(abrupt=True)
        still_closed(address)
        start()
        state=action("personal","status")
        assert not state["running"] and state["key_status"] == "ready" and state["port"] == 0
        assert path.read_text().strip() == secret
    finally:
        if worker is not None and worker.poll() is None:
            stop_portal()
print("Webhook Settings: owner gate, private key, port and profile isolation, stop, restart, and durable settings passed.")
