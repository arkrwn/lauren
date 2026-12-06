#!/usr/bin/env python3
"""Exercise opt-in local vector search and reranking, with no external calls."""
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
            answer = {}
            if self.path == "/v1/embeddings":
                if payload["model"] == "broken":
                    answer = {"data": []}
                else:
                    answer = {"data": [{"index": i, "embedding": [1, 0] if "gui" in text.lower() or "display" in text.lower() else [0, 1]}
                              for i, text in enumerate(payload["input"])]}
            elif self.path == "/v1/rerank":
                docs = payload["documents"]
                answer = {"results": [{"index":i if payload["model"] != "invalid" else 0, "relevance_score": 3 if "highlight" in text else 1}
                           for i,text in enumerate(docs)]}
            else:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type","application/json")
            self.end_headers()
            self.wfile.write(json.dumps(answer).encode())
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
            corpus = home / "profiles" / "personal" / "knowledge"
            corpus.mkdir(mode=0o700, parents=True, exist_ok=True)
            for name, body in {"a.md":"Deployment of the gui process", "b.md":"Deployment docs highlight office wiring"}.items():
                (corpus/name).write_text(body)
            call("knowledge", payload(document={"action":"save","title":"bad.exe","text":"Rejected first upload"}), want=400)
            empty = call("knowledge", payload(query="display"))
            assert empty["hits"] == [] and empty["last_indexed_at"] is None
            first = call("knowledge", payload(rebuild=True, query="display"))
            assert first["hits"] == [] and not requests
            model = {"port":provider.server_port,"name":"fixture"}
            call("knowledge", payload(models={"embedding": dict(model, host="example.test")}), want=400)
            call("knowledge", payload(models={"embedding":model}))
            assert not requests
            call("knowledge", payload(rebuild=True))
            hit = call("knowledge", payload(query="display"))["hits"][0]
            assert hit["source"] == "a.md" and hit["start_line"] == 1
            assert all(path == "/v1/embeddings" and auth is None for path,auth,_ in requests)
            call("knowledge", payload(models={"reranker":model}))
            ranking = call("knowledge", payload(query="Deployment"))
            assert ranking["hits"][0]["source"] == "b.md"
            assert requests[-1][0:2] == ("/v1/rerank", None)
            call("knowledge", payload(models={"reranker":dict(model,name="invalid")}))
            corrected = call("knowledge", payload(query="Deployment"))
            assert len({hit["source"] for hit in corrected["hits"]}) == 2
            assert not corrected["reranked"]
            call("knowledge", payload(models={"embedding":dict(model,name="broken")}))
            (corpus/"a.md").unlink()
            call("knowledge", payload(rebuild=True), want=400)
            assert call("knowledge", payload(query="gui"))["hits"][0]["source"] == "a.md"
            latest_count = len(requests)
            call("knowledge", payload(models={}))
            assert call("knowledge", payload(query="gui"))["hits"][0]["source"] == "a.md"
            assert latest_count == len(requests)
            def doc(action, want=200, **fields):
                return call("knowledge", payload(document=dict(action=action, **fields)), want=want)
            title = "guide.md"
            doc("save", title=title, text="A durable fictional capybara reference")
            saved = doc("read", title=title)
            assert doc("list")["files"] == [title]
            assert call("knowledge", payload(query="capybara"))["hits"][0]["source"] == "/portal/guide.md"
            doc("save", want=400, title=title, text="Duplicate should never replace the first")
            doc("save", want=400, title="../operator.md", text="Not a permitted portal title")
            doc("save", want=400, title=title, expected="expired", text="Stale edit")
            assert doc("read", title=title) == saved
            call("knowledge", payload(models={"embedding":dict(model,name="broken")}))
            doc("save", want=400, title=title, expected=saved["revision"], text="Updated fictional koala reference")
            doc("delete", want=400, title=title, expected=saved["revision"])
            assert doc("read", title=title) == saved
            call("knowledge", payload(models={}))
            assert call("knowledge", payload(query="capybara"))["hits"]
            doc("save", title=title, expected=saved["revision"], text="Updated fictional koala reference")
            doc("delete", want=400, title=title, expected=saved["revision"])
            assert not call("knowledge", payload(query="capybara"))["hits"]
            call("knowledge", payload(rebuild=True))
            assert call("knowledge", payload(query="koala"))["hits"]
            assert (corpus/"b.md").exists()
            call("knowledge", payload(models={"reranker":model}))
            count = len(requests)
            incoming = call("knowledge", payload(query="koala", document={"action":"graph","page":0}))
            assert [hit["source"] for hit in incoming["sources"]] == ["/portal/guide.md"]
            assert incoming["sources"][0]["start_line"] == 1 and not incoming["more"]
            catalog = call("knowledge", payload(document={"action":"graph","page":0}))
            assert [hit["source"] for hit in catalog["sources"]] == ["/portal/guide.md", "b.md"]
            missing = call("knowledge", payload(query="unrelated", document={"action":"graph","page":0}))
            assert missing == {"sources": [], "more": False}
            assert len(requests) == count, "Graph is independent of configured model services."
            call("knowledge", payload(document={"action":"graph","page":999}), want=400)
            print("Optional local Knowledge models and managed document indexing, lookups, stale edits and atomic rollback")

        finally:
            proc.terminate()
            proc.wait(timeout=10)
