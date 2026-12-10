#!/usr/bin/env python3
"""Exercise a clean launch, verified saves, profile separation and CLI help."""
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Event, Thread
import os
from pathlib import Path
import re
import subprocess
import ssl
import socket
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4
import sys

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as tmp:
    requests = []
    crash_task = "Fixture wait for interrupted durable task"
    waiting_on_provider = Event()
    release_provider = Event()
    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass
        def do_CONNECT(self):
            self.send_error(502)
        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            requests.append((self.path, self.headers.get("Authorization"), payload))
            if any(m.get("content") == "Fixture stop running worker" for m in payload.get("messages", [])):
                time.sleep(2)
                try:
                    self.send_response(200)
                    self.send_header("Content-Type","application/json")
                    self.end_headers()
                    self.wfile.write(b'{"choices":[{"message":{"content":"Late worker response"}}]}')
                except OSError:
                    pass
                return
            if self.path == "/decide":
                self.send_response(200)
                self.send_header("Content-Type","application/json")
                self.end_headers()
                self.wfile.write(json.dumps({"decision":"allow" if payload.get("text") == "Approved decision fixture" else "deny", "metadata":"fixture-private-decision-metadata"}).encode())
                return
            if payload.get("model") == "dashboard-rate-limit":
                self.send_error(429)
                return
            if any(m.get("content") == crash_task for m in payload.get("messages", [])):
                waiting_on_provider.set()
                if not release_provider.wait(20):
                    return
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            try:
                self.wfile.write(b'{"choices":[{"message":{"content":"Fixture dashboard reply"}}]}')
            except (BrokenPipeError, ConnectionResetError):
                if not any(m.get("content") == crash_task for m in payload.get("messages", [])):
                    raise
    provider = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    Thread(target=provider.serve_forever, daemon=True).start()
    fixture_url = f"http://127.0.0.1:{provider.server_port}"
    home = Path(tmp).resolve() / "home"
    env = dict(os.environ, LAUREN_HOME=str(home), HTTPS_PROXY=fixture_url, NO_PROXY="127.0.0.1")
    password_file = Path(tmp) / "isolated-fixture-unlock"
    password_file.touch(mode=0o600)
    env["LAUREN_VAULT_PASSWORD_FILE"] = str(password_file)
    env.pop("LAUREN_VAULT_PASSWORD", None)
    def cli(*args):
        return subprocess.check_output([binary, *args], env=env, text=True)

    help_text = cli("--help")
    assert all(s in help_text for s in ("Usage:", "35148", "Configuration", "Examples", "https://127.0.0.1"))
    assert "tui" not in help_text.lower()
    assert "--config" in cli("portal", "--help")

    with subprocess.Popen([binary, "setup", "--private-bearer", "--port", "0"], env=env,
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
            call("pair", {"name":"personal","account":"../not-a-number"}, want=400)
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
            current = call("profile", {"name":"personal"})
            def profile_payload(**kw):
                return dict(name="personal", revision=call("profile", {"name":"personal"})["revision"], **kw)
            assert call("gateway", {"action":"status"})["state"] == "stopped"
            call("gateway", {"action":"start","revision":current["revision"]}, want=400)
            draft = "Orchid program documents belong to the owner."
            call("references/save", profile_payload(kind="curated", text=draft))
            call("references/save", profile_payload(kind="knowledge", key="orchid", text="Orchid guide v1."))
            call("references/save", profile_payload(kind="knowledge", key="orchid", text="Orchid guide v2."))
            refs = call("references", {"name":"personal"})["records"]
            assert [(e["kind"], e["text"]) for e in refs if e["kind"] == "knowledge"] == [("knowledge","Orchid guide v2.")]
            assert draft in [e["text"] for e in refs]
            assert call("references", {"name":"work"})["records"] == []
            for i in range(12):
                call("references/save", profile_payload(kind="daily",text=f"Pagination fixture note {i:02d}."))
            first = call("references", {"name":"personal","page":1,"kind":"daily","query":"pagination fixture"})
            assert (first["page"], first["page_size"], first["total"], len(first["records"])) == (1,10,12,10)
            assert first["records"][0]["text"] == "Pagination fixture note 11."
            second = call("references", {"name":"personal","page":2,"kind":"daily","query":"pagination fixture"})
            assert [r["text"] for r in second["records"]] == ["Pagination fixture note 01.","Pagination fixture note 00."]
            assert call("references", {"name":"work","page":1,"kind":"daily"})["total"] == 0
            call("references", {"name":"personal","page":0}, want=400)
            call("references", {"name":"personal","kind":"unknown"}, want=400)
            assert not requests
            call("provider", {"name":"dashboard","revision":current["revision"],"provider":{
                "protocol":"openai_compatible","base_url":fixture_url + "/v1"}})
            vals = call("profile", {"name":"personal"})["settings"]
            vals.update(provider="dashboard", model="dashboard-fixture", key_ref="LAUREN_DASHBOARD_KEY")
            call("save", profile_payload(settings=vals))
            passphrase = "synthetic-dashboard-pass"
            call("secret", profile_payload(kind="provider",secret="local-model-key",passphrase=passphrase,confirm=passphrase))
            call("chat", profile_payload(prompt="What is Orchid?", passphrase="wrong", use_context=True), want=400)
            assert not requests
            password_file.write_text(passphrase)
            assert call("chat", profile_payload(prompt="What is Orchid?", use_context=False))["reply"] == "Fixture dashboard reply"
            assert draft not in json.dumps(requests[-1])
            assert call("chat", profile_payload(prompt="What is Orchid?", use_context=True))["reply"] == "Fixture dashboard reply"
            assert draft in json.dumps(requests[-1])
            assert requests[-1][0:2] == ("/v1/chat/completions", "Bearer local-model-key")
            vals["model"] = "dashboard-rate-limit"
            call("save", profile_payload(settings=vals))
            call("fallback", profile_payload(fallback={"mode":"stop","retries":0,"models":[
                {"provider":"dashboard", "model":"dashboard-backup", "enabled":True,
                 "api_key_env":"LAUREN_DASHBOARD_BACKUP_KEY"}
            ]}))
            call("secret", profile_payload(kind="fallback-5",secret="unused-key",passphrase=passphrase), want=400)
            call("secret", profile_payload(kind="fallback-1",secret="local-backup-key",passphrase=passphrase))
            assert "local-backup-key" not in cfg.read_text()
            assert b"local-backup-key" not in (home / "secrets.vault").read_bytes()
            request_count = len(requests)
            assert call("chat", profile_payload(prompt="Verify fallback"))["reply"] == "Fixture dashboard reply"
            assert [(call[1],call[2]["model"]) for call in requests[request_count:]] == [
                ("Bearer local-model-key","dashboard-rate-limit"),
                ("Bearer local-backup-key","dashboard-backup"),
            ]
            assert call("chat/jobs", {"name":"personal"})["jobs"] == []
            worker = call("chat/jobs/start", profile_payload(mode="worker", prompt="Isolated worker notes",passphrase=passphrase))
            for _ in range(50):
                state = next(j for j in call("chat/jobs", {"name":"personal"})["jobs"] if j["id"] == worker["id"])
                if state["state"] != "running":
                    break
                time.sleep(.1)
            assert state["state"] == "complete" and state["reply"] == "Fixture dashboard reply"
            assert state["target"] == "personal" and "passphrase" not in state
            assert call("chat/jobs", {"name":"work"})["jobs"] == [], "a private worker must not appear in another profile"
            count = len(requests)
            call("chat/jobs/start", profile_payload(mode="consult", source="work", prompt="Ask another bot",passphrase=passphrase), want=400)
            assert len(requests) == count
            work = call("profile", {"name":"work"})
            ws = work["settings"]
            ws.update(handoff_peers="personal")
            call("save", {"name":"work","revision":work["revision"],"settings":ws})
            vals.update(handoff_peers="work")
            call("save", profile_payload(settings=vals))
            consult = call("chat/jobs/start", profile_payload(mode="consult",source="work",prompt="Ask another bot",passphrase=passphrase))
            for _ in range(50):
                state = next(j for j in call("chat/jobs", {"name":"personal"})["jobs"] if j["id"] == consult["id"])
                if state["state"] != "running":
                    break
                time.sleep(.1)
            assert state["state"] == "complete" and state["source"] == "work" and state["target"] == "personal"
            assert [job["id"] for job in call("chat/jobs", {"name":"work"})["jobs"]] == [consult["id"]]
            drafts = {item["id"]: item for item in call("chat/prepared", {"name":"personal"})["drafts"]}
            assert drafts[worker["id"]]["draft"] == "Fixture dashboard reply"
            assert drafts[worker["id"]]["review"] == "pending"
            assert [item["id"] for item in call("chat/prepared", {"name":"work"})["drafts"]] == [consult["id"]]
            call("chat/prepared/review", {"name":"work","id":worker["id"],"run_ref":worker["run_ref"],"review":"reviewed"}, want=400)
            call("chat/prepared/review", {"name":"personal","id":consult["id"],"run_ref":consult["run_ref"],"review":"reviewed"}, want=400)
            prior_calls = len(requests)
            call("chat/prepared/review", {"name":"personal","id":worker["id"],"run_ref":worker["run_ref"],"review":"reviewed"})
            assert call("chat/prepared", {"name":"personal"})["drafts"][0]["review"] == "reviewed"
            call("chat/prepared/review", {"name":"personal","id":worker["id"],"run_ref":worker["run_ref"],"review":"dismissed"})
            call("chat/prepared/review", {"name":"personal","id":worker["id"],"run_ref":worker["run_ref"],"review":"pending"})
            assert len(requests) == prior_calls, "Review states must not dispatch a model or channel."

            slow = call("chat/jobs/start", profile_payload(mode="worker",prompt="Fixture stop running worker",passphrase=passphrase))
            for _ in range(50):
                if any(m.get("content") == "Fixture stop running worker" for _,_,item in requests for m in item.get("messages", [])):
                    break
                time.sleep(.05)
            else:
                raise AssertionError("slow fixture never began")
            call("chat/jobs/cancel", {"name":"work","id":slow["id"],"run_ref":slow["run_ref"]}, want=400)
            assert call("chat/jobs/cancel", {"name":"personal","id":slow["id"],"run_ref":slow["run_ref"]})["state"] == "cancelled"
            time.sleep(2.2)
            stopped = next(j for j in call("chat/jobs", {"name":"personal"})["jobs"] if j["id"] == slow["id"])
            assert stopped["state"] == "cancelled" and stopped["reply"] is None
            password_file.write_text(passphrase)
            def job_state(job_id):
                return next(j for j in call("chat/jobs", {"name":"personal"})["jobs"] if j["id"] == job_id)
            future = int(time.time()) + 10
            call("chat/jobs/schedule", profile_payload(prompt="no browser secret", run_at=future, passphrase=passphrase), want=400)
            schedule = call("chat/jobs/schedule", profile_payload(prompt="scheduled local fixture", run_at=future))
            assert job_state(schedule["id"])["state"] == "scheduled"
            assert job_state(schedule["id"])["run_at"] == future
            assert all(j["id"] != schedule["id"] for j in call("chat/jobs", {"name":"work"})["jobs"])
            call("chat/jobs/cancel", {"name":"work","id":schedule["id"],"run_ref":schedule["run_ref"]}, want=400)
            assert call("chat/jobs/cancel", {"name":"personal","id":schedule["id"],"run_ref":schedule["run_ref"]})["state"] == "cancelled"
            due = int(time.time())+5
            will_run = call("chat/jobs/schedule", profile_payload(prompt="scheduled approved route", run_at=due))
            assert not any("scheduled approved route" in str(req[2]) for req in requests)
            for _ in range(100):
                if job_state(will_run["id"])["state"] == "complete":
                    break
                time.sleep(.10)
            assert job_state(will_run["id"])["reply"] == "Fixture dashboard reply"
            scheduled_requests = [(request[1], request[2]["model"]) for request in requests
                                  if any(message.get("content") == "scheduled approved route"
                                         for message in request[2].get("messages", []))]
            assert scheduled_requests == [
                ("Bearer local-model-key", "dashboard-rate-limit"),
                ("Bearer local-backup-key", "dashboard-backup"),
            ], scheduled_requests
            assert not any("scheduled local fixture" in str(req[2]) for req in requests)
            changed = call("chat/jobs/schedule", profile_payload(prompt="would leak to changed route", run_at=int(time.time())+5))
            with cfg.open("a") as f:
                f.write("\n# revision changed after schedule confirmation\n")
            for _ in range(100):
                if job_state(changed["id"])["state"] == "failed":
                    break
                time.sleep(.10)
            assert job_state(changed["id"])["state"] == "failed"
            assert not any("would leak to changed route" in str(req[2]) for req in requests)
            call("chat/jobs", {"name":"unknown"}, want=400)
            assert call("chat/handoffs", {"name":"personal"})["handoffs"] == []
            call("chat/handoffs", want=400)
            locked = call("credentials",profile_payload())
            assert locked["locked"] and all(row["status"] == "locked" for row in locked["entries"])
            checked = call("credentials",profile_payload(passphrase=passphrase))
            assert not checked["locked"]
            assert next(row for row in checked["entries"] if row["reference"] == "LAUREN_DASHBOARD_BACKUP_KEY")["status"] == "saved"
            assert "local-backup-key" not in json.dumps(checked)
            call("credentials",profile_payload(passphrase="wrong"),want=400)
            call("system-one", profile_payload(settings={"enabled":True,"endpoint":fixture_url+"/decide",
                "token_env":"LAUREN_DASHBOARD_POLICY","model":"test-policy","timeout_ms":2000}))
            call("secret",profile_payload(kind="system-one",secret="fixture-policy-key",passphrase=passphrase))
            start_count = len(requests)
            call("chat",profile_payload(prompt="This must be blocked"),want=400)
            assert [r[0] for r in requests[start_count:]] == ["/decide"]
            assert requests[-1][1] == "Bearer fixture-policy-key"
            data = json.dumps(profile_payload(prompt="Streamed policy decision fixture")).encode()
            stream_headers = {"Origin": origin, "Authorization": "Bearer " + key,
                              "Content-Type": "application/json"}
            start_count = len(requests)
            stream_request = Request(origin + "/api/chat/stream", data=data, headers=stream_headers)
            with urlopen(stream_request, timeout=10, context=context) as response:
                events = [json.loads(line) for line in response]
            assert [r[0] for r in requests[start_count:]] == ["/decide"]
            assert [event["activity"] for event in events if "activity" in event] == [
                {"id":"decision-check","state":"running"}, {"id":"decision-check","state":"failed"},
            ], "The real configured decision check should emit its lifecycle, not a fabricated user/model claim"
            assert "error" in events[-1] and not any("delta" in event for event in events)
            serialized = json.dumps(events)
            assert all(sensitive not in serialized for sensitive in ("/decide", "fixture-policy-key", "Streamed policy decision fixture"))
            data = json.dumps(profile_payload(prompt="Approved decision fixture")).encode()
            stream_request = Request(origin + "/api/chat/stream", data=data, headers=stream_headers)
            with urlopen(stream_request, timeout=10, context=context) as response:
                events = [json.loads(line) for line in response]
            assert [event["activity"] for event in events[:2]] == [
                {"id":"decision-check","state":"running"}, {"id":"decision-check","state":"complete"},
            ]
            assert "Fixture dashboard reply" in "".join(event.get("delta","") for event in events)
            assert events[-1]["done"] is True and "fixture-private-decision-metadata" not in json.dumps(events)
            call("system-one",profile_payload(settings=None))
            vals.update(telegram=True, telegram_key="LAUREN_DASHBOARD_BOT", telegram_users="123")
            call("save", profile_payload(settings=vals))
            call("secret", profile_payload(kind="telegram",secret="123:syntheticBotToken",passphrase=passphrase))
            def gateway(action, want=200):
                return call("gateway", {"action":action,"revision":call("profile",{"name":"personal"})["revision"],"passphrase":passphrase},want=want)
            # Host-managed unlock needs no form passphrase.
            assert call("gateway", {"action":"start","revision":profile_payload()["revision"]})["state"] == "running"
            assert gateway("status")["state"] == "running"
            # A stale host file must offer manual auth without stopping the running child.
            password_file.write_text("fixture stale host unlock")
            blocked = call("gateway", {"action":"restart","revision":profile_payload()["revision"]}, want=400)
            assert blocked["code"] == "gateway_vault_required", blocked
            assert gateway("status")["state"] == "running"
            call("gateway", {"action":"restart","revision":profile_payload()["revision"],"passphrase":"invalid"}, want=400)
            assert gateway("status")["state"] == "running"
            assert gateway("restart")["state"] == "running"
            assert gateway("stop")["state"] == "stopped"
            password_file.write_text(passphrase)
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

    env["LAUREN_DURABLE_SCHEDULES"] = "1"
    def open_qa_portal():
        child = subprocess.Popen([binary, "portal", "--port", "0"], env=env,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        match = re.search(r"(https://127\.0\.0\.1:\d+)/#([0-9a-f]{64})", child.stdout.readline())
        if not match:
            child.terminate()
            child.wait(timeout=12)
            raise AssertionError(child.stderr.read())
        return child, *match.groups()

    scheduled_for = int(time.time()) + 16
    persisted_prompt = "Fixture private durable restart task"
    child, origin, key = open_qa_portal()
    try:
        scheduled = call("chat/jobs/schedule", profile_payload(prompt=persisted_prompt,
                         run_at=scheduled_for, durable=True))
        disk = home / "lauren.scheduled-jobs.vault"
        assert disk.exists() and disk.stat().st_mode & 0o077 == 0
        assert persisted_prompt.encode() not in disk.read_bytes()
        row = call("chat/jobs", {"name":"personal"})["jobs"][0]
        assert row["id"] == scheduled["id"] and row["run_ref"] == scheduled["run_ref"]
        assert row["checkpoint"] == "pending"
        duplicate = subprocess.run([binary,"portal","--port","0"],env=env,capture_output=True,text=True,timeout=5)
        assert duplicate.returncode and "another portal is handling durable schedules" in duplicate.stderr
        cancelled = call("chat/jobs/schedule", profile_payload(prompt="Fixture cancelled durable task",
                         run_at=scheduled_for, durable=True))
        call("chat/jobs/cancel", {"name":"personal","id":cancelled["id"]}, want=400)
        call("chat/jobs/cancel", {"name":"personal","id":cancelled["id"],"run_ref":"0" * 64}, want=400)
        call("chat/jobs/cancel", {"name":"work","id":cancelled["id"],"run_ref":cancelled["run_ref"]}, want=400)
        assert call("chat/jobs/cancel", {"name":"personal","id":cancelled["id"],"run_ref":cancelled["run_ref"]})["state"] == "cancelled"
        key_before_restart = len(requests)
    finally:
        child.terminate()
        child.wait(timeout=12)

    child, origin, key = open_qa_portal()
    try:
        assert call("chat/jobs", {"name":"work"})["jobs"] == []
        active = call("chat/jobs", {"name":"personal"})["jobs"]
        assert any(job["task"] == persisted_prompt and job["durable"] for job in active)
        assert all("Fixture cancelled durable task" != job["task"] for job in active)
        for _ in range(320):
            active = call("chat/jobs", {"name":"personal"})["jobs"]
            if any(job["task"] == persisted_prompt and job["state"] == "complete" for job in active):
                break
            time.sleep(.1)
        assert any(job["task"] == persisted_prompt and job["state"] == "complete" for job in active), active
        assert [req[2]["model"] for req in requests[key_before_restart:]
                if persisted_prompt in str(req[2])] == ["dashboard-rate-limit", "dashboard-backup"]
        assert not any("Fixture cancelled durable task" in str(req[2]) for req in requests)
        checked_count = len(requests)
        assert b"Fixture dashboard reply" not in disk.read_bytes()
        overdue_task = "Fixture missed durable task needs review"
        overdue_at = int(time.time()) + 4
        call("chat/jobs/schedule", profile_payload(prompt=overdue_task, run_at=overdue_at, durable=True))
    finally:
        child.terminate()
        child.wait(timeout=12)

    time.sleep(max(0, overdue_at + 0.1 - time.time()))
    child, origin, key = open_qa_portal()
    try:
        active = call("chat/jobs", {"name":"personal"})["jobs"]
        restored, = [job for job in active if job["task"] == persisted_prompt]
        assert restored["state"] == "complete" and restored["reply"] == "Fixture dashboard reply"
        assert restored["run_ref"] == scheduled["run_ref"] and restored["checkpoint"] == "completed"
        overdue, = [job for job in active if job["task"] == overdue_task]
        assert overdue["state"] == "needs_review" and overdue["reply"] is None
        assert overdue["checkpoint"] == "missed"
        assert checked_count == len(requests), "Restart must not replay completed or missed work."
        call("chat/jobs/schedule", profile_payload(prompt=crash_task, run_at=int(time.time()) + 4, durable=True))
        assert waiting_on_provider.wait(12), "Provider was not contacted for the crash fixture."
        crashed_count = len(requests)
    finally:
        child.kill()
        child.wait(timeout=12)
        release_provider.set()

    child, origin, key = open_qa_portal()
    try:
        active = call("chat/jobs", {"name":"personal"})["jobs"]
        interrupted, = [job for job in active if job["task"] == crash_task]
        assert interrupted["state"] == "needs_review", active
        assert interrupted["reply"] is None and interrupted["checkpoint"] == "interrupted"
        assert "Not rerun automatically" in interrupted["error"]
        assert all(job["task"] != crash_task for job in call("chat/jobs", {"name":"work"})["jobs"])
        time.sleep(.5)
        assert len(requests) == crashed_count, "A claimed task must never replay after restart."
        task_requests = [body for _, _, body in requests if body.get("messages") and body["messages"][-1]["content"] == crash_task]
        assert [body["model"] for body in task_requests] == ["dashboard-rate-limit", "dashboard-backup"]
        for body in task_requests:
            user_messages = [m["content"] for m in body["messages"] if m["role"] == "user"]
            assert user_messages == [crash_task], "Only the isolated task prompt can reach the model."
            assert len(json.dumps(body["messages"]).encode()) < 4096
    finally:
        child.terminate()
        child.wait(timeout=12)

    recurring_prompt = "Fixture private recurring plan"
    child, origin, key = open_qa_portal()
    try:
        first = int(time.time()) + 120
        params = profile_payload(prompt=recurring_prompt, run_at=first, interval="daily", count=3)
        call("chat/jobs/plan", dict(params,count=12), want=400)
        call("chat/jobs/plan", dict(params,interval="minute"), want=400)
        plan = call("chat/jobs/plan", params)
        assert len(plan["ids"]) == 3
        rows = [j for j in call("chat/jobs", {"name":"personal"})["jobs"] if j["state"] == "scheduled"]
        assert sorted(j["run_at"] for j in rows) == [first, first+86400, first+172800]
        assert all(j["series"] for j in rows)
        assert call("chat/jobs", {"name":"work"})["jobs"] == []
    finally:
        child.terminate()
        child.wait(timeout=12)

    child, origin, key = open_qa_portal()
    try:
        recovered = [j for j in call("chat/jobs", {"name":"personal"})["jobs"] if j["state"] == "scheduled"]
        assert len(recovered) == 3
        event_id = recovered[0]["id"]
        event_ref = recovered[0]["run_ref"]
        call("chat/jobs/cancel", {"name":"work","id":event_id,"run_ref":event_ref,"series":True}, want=400)
        assert call("chat/jobs/cancel", {"name":"personal","id":event_id,"run_ref":event_ref,"series":True})["cancelled"] == 3
        assert all(j["state"] == "cancelled" for j in call("chat/jobs", {"name":"personal"})["jobs"] if j.get("series"))
        assert not any(recurring_prompt in str(req[2]) for req in requests)
    finally:
        child.terminate()
        child.wait(timeout=12)

    stale_durable_prompt = "Fixture durable configuration checked on restart"
    child, origin, key = open_qa_portal()
    try:
        assert not any(j.get("series") for j in call("chat/jobs", {"name":"personal"})["jobs"])
        stale_durable = call("chat/jobs/schedule", profile_payload(
            prompt=stale_durable_prompt, run_at=int(time.time())+120, durable=True))
        before = len(requests)
    finally:
        child.terminate()
        child.wait(timeout=12)

    with cfg.open("a") as f:
        f.write("\n# never silently reuse a schedule with a changed revision\n")
    child, origin, key = open_qa_portal()
    try:
        changed, = [job for job in call("chat/jobs", {"name":"personal"})["jobs"]
                    if job["task"] == stale_durable_prompt]
        assert changed["run_ref"] == stale_durable["run_ref"] and changed["state"] == "needs_review"
        assert changed["checkpoint"] == "configuration_changed"
        assert len(requests) == before, "A stale confirmed revision must not dispatch."
    finally:
        child.terminate()
        child.wait(timeout=12)
