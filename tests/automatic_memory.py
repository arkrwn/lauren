#!/usr/bin/env python3
"""Exercise opt-in local chat memory against a synthetic provider."""
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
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
                self.wfile.write(b'{"decision":"deny"}')
                return
            if payload.get("model") == "dashboard-rate-limit":
                self.send_error(429)
                return
            if payload.get("stream"):
                prompt = payload["messages"][-1]["content"]
                reply = '{"fixture":true}' if prompt.endswith("Pass fixture.") else "Fixture unstructured reply"
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                for chunk in [reply[:5], reply[5:]]:
                    self.wfile.write(b"data: " + json.dumps({"choices":[{"delta":{"content":chunk}}]}).encode() + b"\n\n")
                self.wfile.write(b"data: [DONE]\n\n")
                return
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"choices":[{"message":{"content":"Fixture dashboard reply"}}]}')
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

            current = call("profile", {"name":"personal"})
            def payload(**kw):
                return dict(name="personal", revision=call("profile", {"name":"personal"})["revision"], **kw)
            call("memory/automatic", payload(remember="Rejected first statement"), want=400)
            assert call("memory/automatic", payload()) == {"enabled": False, "records": []}
            call("create", {"name":"work", "revision":current["revision"]})
            call("provider", {"name":"dashboard","revision":payload()["revision"],"provider":{
                "protocol":"openai_compatible","base_url":fixture_url + "/v1"}})
            vals = call("profile", {"name":"personal"})["settings"]
            vals.update(provider="dashboard", model="dashboard-fixture", key_ref="LAUREN_DASHBOARD_KEY")
            call("save", payload(settings=vals))
            passphrase = "synthetic-dashboard-pass"
            call("secret", payload(kind="provider",secret="local-model-key",passphrase=passphrase,confirm=passphrase))
            password_file.write_text(passphrase)
            def chat(prompt, **kw):
                return call("chat", payload(prompt=prompt, **kw))
            call("chat", payload(prompt="Search my notes", use_notes=True), want=404)
            def records():
                return call("memory/automatic", payload())["records"]
            def stream(prompt, **kw):
                headers = {"Origin": origin, "Authorization": "Bearer " + key,
                           "Content-Type": "application/json"}
                data = json.dumps(payload(prompt=prompt, **kw)).encode()
                request = Request(origin + "/api/chat/stream", data=data, headers=headers)
                with urlopen(request, timeout=10, context=context) as result:
                    return [json.loads(line) for line in result]

            start = len(requests)
            checks = [
                ("JSON only\nPass fixture.", {}, '{"fixture":true}', None),
                ("JSON only\nPass fixture.", {"review_format": True}, '{"fixture":true}', "passed"),
                ("Hanya JSON.\nFail fixture.", {"review_format": True}, "Fixture unstructured reply", "attention"),
                ("Reply naturally.", {"review_format": True}, "Fixture unstructured reply", "not_checked"),
            ]
            for prompt, opts, expected, review in checks:
                events = stream(prompt, **opts)
                assert "".join(event["delta"] for event in events[:-1]) == expected, events
                assert events[-1]["done"] is True
                assert (events[-1].get("review") or {}).get("state") == review, events
                if review is None:
                    assert "review" not in events[-1]
                assert expected not in json.dumps(events[-1]["review"]) if review else True
            assert len(requests) == start + len(checks), "Review must not call the model again"
            assert not records()
            chat("I prefer Rust for personal services.")
            assert not records()
            call("memory/automatic", payload(enabled=True))
            chat("I prefer Rust for personal services.")
            chat("Gue rasa Cedar bakal rilis besok.")
            chat("I prefer Rust for personal services.")
            chat("I prefer using this API key: synthetic-private-value.")
            for _ in range(100):
                rows = records()
                if len(rows) == 2 and max(row["observations"] for row in rows) == 2:
                    break
                time.sleep(.03)
            assert {(row["kind"], row["observations"]) for row in rows} == {("fact",2), ("assumption",1)}, rows
            assert all("private-value" not in row["text"] for row in rows)
            assert not call("memory/automatic", {"name":"work"})["records"]
            count = len(requests)
            chat("What tools should I use for Rust?")
            assert len(requests) == count + 1
            provider_body = json.dumps(requests[-1])
            assert "Rust for personal services" in provider_body and "Cedar" not in provider_body
            chat("I no longer prefer Rust for personal services.")
            assert "Automatic memory" not in json.dumps(requests[-1])
            for _ in range(100):
                rows = records()
                if len(rows) == 1:
                    break
                time.sleep(.03)
            assert len(rows) == 1 and rows[0]["kind"] == "assumption", rows
            chat("I prefer dark blue for diagrams.")
            for _ in range(100):
                if any(row["text"] == "I prefer dark blue for diagrams." for row in records()):
                    break
                time.sleep(.03)
            else:
                raise AssertionError("Initial color preference was not retained")
            count = len(requests)
            chat("I no longer prefer dark blue for diagrams; I prefer warm green for diagrams.")
            assert len(requests) == count + 1
            assert "Automatic memory" not in json.dumps(requests[-1])
            for _ in range(100):
                rows = records()
                if any(row["text"] == "I prefer warm green for diagrams." for row in rows):
                    break
                time.sleep(.03)
            assert {(row["kind"], row["text"]) for row in rows} == {
                ("fact", "I prefer warm green for diagrams."),
                ("assumption", "Gue rasa Cedar bakal rilis besok."),
            }, rows
            proof = stream("Which color should I use for diagrams?")[-1]["memory_sources"]
            assert any(row["kind"] == "fact" and row["source"] == "Owner statement in chat"
                       and "warm green" in row["text"] for row in proof), proof
            assert all("dark blue" not in row["text"] for row in proof)
            recollection = json.dumps(requests[-1])
            assert "warm green for diagrams" in recollection and "dark blue" not in recollection
            chosen = next(row for row in records() if row["kind"] == "fact")
            assert chosen["source"] == "Owner statement in chat" and "not independently verified" in chosen["reason"]
            assert chosen["expires_at"] > chosen["observed_at"] > 0
            def correction(text, want=200):
                return call("memory/automatic", payload(correct={
                    "id":chosen["id"], "expected":chosen["text"], "text":text,
                }), want=want)
            count = len(requests)
            correction("I think light orange is nice.", want=400)
            orange = "I prefer light orange for diagrams."
            result = correction(orange)
            correction("I prefer a stale edit.", want=400)
            restore = {"id":chosen["id"],"expected":orange,
                       "text":chosen["text"],"expected_version":result["correction_version"]}
            undone = call("memory/automatic", payload(correct=restore))
            assert any(row["text"] == chosen["text"] for row in undone["records"])
            call("memory/automatic", payload(correct=restore), want=400)
            correction(orange)
            assert len(requests) == count
            chat("Which color should I use for diagrams?")
            assert "light orange for diagrams" in json.dumps(requests[-1])
            assert "warm green for diagrams" not in json.dumps(requests[-1])
            call("memory/automatic", payload(enabled=False))
            chat("What tools should I use for Rust?")
            assert "Rust for personal services" not in json.dumps(requests[-1])
            call("memory/automatic", payload(clear=True))
            assert not records()
            assert call("knowledge", payload())["chunks"] == 0
            parent = home / "profiles" / "personal"
            corpus = parent / "knowledge"
            if not corpus.exists():
                parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                corpus.mkdir(mode=0o700)
            nested = corpus / "manual"
            nested.mkdir(mode=0o700)
            guide = nested / "guide.md"
            guide.write_text("# Operations\nThe Lapis service listens on port 12345.\n")
            outside = Path(tmp) / "private.md"
            outside.write_text("Oxbow denied outside corpus.")
            (corpus / "link.md").symlink_to(outside)
            index = call("knowledge", payload(rebuild=True, query="Lapis"))
            assert index["documents"] == 1 and index["chunks"] == 1
            entry, = index["hits"]
            assert entry["source"] == "manual/guide.md" and entry["end_line"] == 2
            assert "12345" in entry["excerpt"]
            assert call("knowledge", payload(query="Oxbow"))["hits"] == []
            assert call("knowledge", {"name":"work","query":"Lapis"})["hits"] == []
            chat("Where does Lapis listen?")
            assert "12345" not in json.dumps(requests[-1])
            chat("Where does Lapis listen?", use_knowledge=True)
            assert "12345" in json.dumps(requests[-1])
            guide.unlink()
            assert call("knowledge", payload(rebuild=True,query="Lapis"))["hits"] == []
            for i in range(2000):
                (nested/f"fixture-{i:04}.md").write_text(f"Catalog record {i} for synthetic corpus scaling.\n")
            (nested/"last.md").write_text("The Halcyon runbook is still discoverable in a larger corpus.\n")
            catalog = call("knowledge", payload(rebuild=True,query="Halcyon"))
            assert catalog["documents"] == 2001 and catalog["hits"][0]["source"] == "manual/last.md"
            print("Indexed knowledge: provenance, explicit RAG, refusing symlinks, profile separation, rebuild")
            print("Automatic memory: opt-in, private retention, distinct facts/assumptions, dedup, recall, clear")
        finally:
            proc.terminate()
            proc.wait(timeout=10)
