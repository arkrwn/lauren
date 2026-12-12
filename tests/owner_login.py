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
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread

binary = str(Path(sys.argv[1]).resolve())

with tempfile.TemporaryDirectory(prefix="lauren-owner-") as scratch:
    tmp = Path(scratch).resolve()
    state = tmp / "state"
    files = tmp / "files"
    files.mkdir(mode=0o700)
    (files / "personal").mkdir(mode=0o700)
    example = files / "personal" / "Readme.txt"
    example.write_text("Private workspace fixture file.")
    example.chmod(0o600)
    fixture_home = tmp / "home"
    fixture_home.mkdir(mode=0o700)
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
    model_requests = []

    class Model(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            model_requests.append(payload)
            self.send_response(200)
            if payload.get("stream"):
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                chunk = {"choices": [{"delta": {"content": "Fixture notes reply"}}]}
                self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\ndata: [DONE]\n\n")
            else:
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"choices":[{"message":{"content":"Fixture notes reply"}}]}')

    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    Thread(target=model.serve_forever, daemon=True).start()
    unlock_file = tmp / "vault-unlock"
    unlock_file.touch(mode=0o600)
    password = "personal-fixture-correct-horse"
    user = {"username": "fixture.owner", "password": password}

    def start(bootstrap=False):
        args = [binary, "setup", "--port", "0", "--cert", cert, "--key", key,
                "--owner-accounts", accounts]
        if bootstrap:
            args += ["--owner-bootstrap-key", setup_file]
        environment = {**os.environ, "HOME": str(fixture_home), "LAUREN_HOME": str(state),
                       "LAUREN_FILES_ROOT": str(files), "LAUREN_PRIVATE_TERMINAL_ENABLED": "0",
                       "LAUREN_VAULT_PASSWORD_FILE": str(unlock_file), "NO_PROXY": "127.0.0.1"}
        environment.pop("LAUREN_VAULT_PASSWORD", None)
        child = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                 env=environment)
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

    base = {"name": "personal"}
    file_list = {**base, "op": "list"}
    file_preview = {**base, "op": "preview", "path": "Readme.txt"}
    notes_list = {**base, "op": "list"}
    title = "Private fixture note"
    markdown = "Workspace fixture body only inside this synthetic note."
    proc, origin = start(bootstrap=True)
    try:
        st, _, html = request(origin, "/login")
        assert st == 200 and all(marker in html for marker in [
            b'data-owner-accounts="true"', b'data-panel="terminal" aria-label="Terminal"',
            b'id="settings-search"',
            b'/workspace-files.js', b'/workspace-notes.js', b'/workspace-vault.js',
        ]), "Owner portal must serve all workspace entry points"
        for route, body in [("files", file_list), ("notes", notes_list)]:
            assert request(origin, "/api/workspace/" + route, body)[0] == 401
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
        if sys.platform.startswith("linux"):  # File previews require Linux openat2.
            status, _, listed = request(origin, "/api/workspace/files", file_list, cookie)
            assert status == 200 and "Readme.txt" in json.dumps(listed), (status, listed)
            status, _, preview = request(origin, "/api/workspace/files", file_preview, cookie)
            assert status == 200 and "Private workspace fixture file." in json.dumps(preview)
            assert listed.get("writable") is True, listed

            def files(op, **fields):
                return request(origin, "/api/workspace/files", {**base, "op": op, **fields}, cookie)

            made = files("mkdir", path="Fixture notes"); assert made[0] == 200, made
            assert files("mkdir", path="Fixture notes")[0] == 409
            plan = "---\ntags: [launch]\npinned: true\n---\n# Plan\nSee [[Readme]] and #ops.\n"
            status, _, written = files("write", path="Fixture notes/Plan.md", text=plan)
            assert status == 200 and written["path"] == "Fixture notes/Plan.md", (status, written)
            first = written["revision"]
            assert files("write", path="Fixture notes/Plan.md", text=plan)[0] == 409
            status, _, updated = files("write", path="Fixture notes/Plan.md", text=plan + "More.\n", revision=first)
            assert status == 200 and updated["revision"] != first, (status, updated)
            assert files("write", path="Fixture notes/Plan.md", text=plan, revision=first)[0] == 409
            status, _, vault = files("vault")
            assert status == 200, (status, vault)
            note = next(n for n in vault["notes"] if n["path"] == "Fixture notes/Plan.md")
            assert note["pinned"] is True and {"launch", "ops"} <= set(note["tags"]), note
            status, _, found = files("search", query="more")
            assert status == 200 and found["hits"][0]["path"] == "Fixture notes/Plan.md", found
            assert files("rename", path="Fixture notes/Plan.md", to="Readme.txt")[0] == 409
            assert files("rename", path="Fixture notes/Plan.md", to="Fixture notes/Roadmap.md")[0] == 200
            assert files("trash", path="Fixture notes/Roadmap.md")[0] == 200
            status, _, trashed = files("trash_list")
            assert status == 200 and trashed["entries"][0]["original"] == "Fixture notes/Roadmap.md", trashed
            status, _, restored = files("restore", id=trashed["entries"][0]["id"])
            assert status == 200 and restored["path"] == "Fixture notes/Roadmap.md", restored
            # Private notes: encrypted on disk, readable and searchable here.
            workspace = example.parent
            assert files("mkdir", path="Private")[0] == 200
            secret = "# Launch\nfixture embargo date #ops\n"
            status, _, sealed = files("write", path="Private/Launch.md", text=secret)
            assert status == 400 and ".md.enc" in sealed["error"], (status, sealed)
            status, _, sealed = files("write", path="Private/Launch.md.enc", text=secret)
            assert status == 200 and sealed["sealed"] is True, (status, sealed)
            raw = (workspace / "Private" / "Launch.md.enc").read_bytes()
            assert b"embargo" not in raw and raw.startswith(b"LRNVLT01"), raw[:16]
            vault_key = state / "private-notes" / "vault.key"
            assert vault_key.stat().st_mode & 0o777 == 0o600 and vault_key.stat().st_size == 32
            status, _, opened = files("preview", path="Private/Launch.md.enc")
            assert status == 200 and opened["text"] == secret and opened["sealed"] is True
            status, _, found = files("search", query="embargo")
            assert status == 200 and found["hits"][0]["path"] == "Private/Launch.md.enc", found
            status, _, vault = files("vault")
            private = next(n for n in vault["notes"] if n["path"] == "Private/Launch.md.enc")
            assert private["sealed"] is True and private["title"] == "Launch" and vault["locked"] == 0
            status, _, moved = files("rename", path="Fixture notes/Roadmap.md", to="Private/Roadmap.md")
            assert status == 200 and moved["path"] == "Private/Roadmap.md.enc", (status, moved)
            assert not (workspace / "Fixture notes" / "Roadmap.md").exists()
            assert b"More." not in (workspace / "Private" / "Roadmap.md.enc").read_bytes()
            status, _, moved = files("rename", path="Private/Roadmap.md.enc", to="Fixture notes/Roadmap.md")
            assert status == 200 and moved["path"] == "Fixture notes/Roadmap.md", (status, moved)
            assert "More." in (workspace / "Fixture notes" / "Roadmap.md").read_text()
            assert files("rename", path="Private", to="Archive")[0] == 400
            (workspace / "Private" / "Broken.md.enc").write_bytes(b"LRNVLT01" + b"\0" * 40)
            (workspace / "Private" / "Broken.md.enc").chmod(0o600)
            assert files("preview", path="Private/Broken.md.enc")[0] == 423
            status, _, vault = files("vault")
            assert status == 200 and vault["locked"] == 1, vault
            assert files("trash", path="Private/Broken.md.enc")[0] == 200
            # Saves larger than the old 8 KiB request limit go through.
            big = "# Long\n" + "line of text\n" * 4000
            status, _, saved = files("write", path="Fixture notes/Long.md", text=big)
            assert status == 200, (status, saved)
            assert files("preview", path="Fixture notes/Long.md")[2]["text"] == big
            # Uploads keep existing files, and a note uploaded into Private is encrypted.
            import base64
            picture = b"\x89PNG\r\n\x1a\n" + os.urandom(3 * 1024 * 1024)
            status, _, up = files("upload", path="Fixture notes/shot.png",
                                  data=base64.b64encode(picture).decode())
            assert status == 200 and up["path"] == "Fixture notes/shot.png", (status, up)
            assert files("upload", path="Fixture notes/shot.png", data="eA==")[0] == 409
            status, _, down = files("download", path="Fixture notes/shot.png")
            assert status == 200 and down["image"] is True and down["mime"] == "image/png", status
            assert base64.b64decode(down["data"]) == picture
            status, _, up = files("upload", path="Private/Upload.md",
                                  data=base64.b64encode(b"# Upload\nquiet words").decode())
            assert status == 200 and up == {"path": "Private/Upload.md.enc", "sealed": True}, up
            assert b"quiet" not in (workspace / "Private" / "Upload.md.enc").read_bytes()
            assert files("download", path="Private/Upload.md.enc")[0] == 400
            assert files("upload", path="x.bin", data="not base64!")[0] == 400
            too_big = base64.b64encode(b"\0" * (4 * 1024 * 1024 + 1)).decode()
            assert files("upload", path="x.bin", data=too_big)[0] in (400, 413)
            # Without a session the request stays small.
            assert request(origin, "/api/workspace/files",
                           {**base, "op": "upload", "path": "y.bin", "data": "A" * 20000})[0] == 413
            # Saved versions followed the note into Private and back, encrypted.
            status, _, history = files("history", path="Fixture notes/Roadmap.md")
            assert status == 200 and len(history["versions"]) == 1, (status, history)
            version_id = history["versions"][0]["id"]
            assert version_id.endswith(".enc"), version_id
            status, _, old = files("version", path="Fixture notes/Roadmap.md", id=version_id)
            assert status == 200 and old["text"] == plan, (status, old)
            kept = [p.read_bytes() for p in (workspace / ".history").rglob("*") if p.is_file()]
            assert kept and not any(b"See [[Readme]]" in b for b in kept)
            assert files("version", path="Fixture notes/Roadmap.md", id="../../x")[0] == 400
            current = files("preview", path="Fixture notes/Roadmap.md")[2]
            status, _, back = files("write", path="Fixture notes/Roadmap.md", text=old["text"],
                                    revision=current["revision"], keep=True)
            assert status == 200, (status, back)
            assert len(files("history", path="Fixture notes/Roadmap.md")[2]["versions"]) == 2
            names = [e["name"] for e in files("list", path="")[2]["entries"]]
            assert ".history" not in names and ".trash" not in names, names
            # A folder downloads as one zip, without encrypted notes.
            import io, zipfile
            status, _, packed = files("zip", path="Fixture notes")
            assert status == 200 and packed["name"] == "Fixture notes.zip", status
            with zipfile.ZipFile(io.BytesIO(base64.b64decode(packed["data"]))) as archive:
                assert archive.testzip() is None
                inside = set(archive.namelist())
                assert {"Fixture notes/Roadmap.md", "Fixture notes/Long.md", "Fixture notes/shot.png"} <= inside, inside
                assert archive.read("Fixture notes/shot.png") == picture
            assert files("zip", path="Private")[0] == 400
            # Search inside files, Private notes included.
            status, _, hits = files("find", path="", query="EMBARGO date")
            assert status == 200 and [h["path"] for h in hits["hits"]] == ["Private/Launch.md.enc"], hits
            assert hits["hits"][0]["line"] == 2
            assert files("find", path="", query="x")[0] == 400

            # Chat can search Notes; Private notes only when asked.
            def api(route, fields):
                return request(origin, "/api/" + route, fields, cookie)

            def revision():
                return api("profile", base)[2]["revision"]

            assert api("provider", {"name": "fixture-model", "revision": revision(), "provider": {
                "protocol": "openai_compatible",
                "base_url": f"http://127.0.0.1:{model.server_port}/v1"}})[0] == 200
            settings = api("profile", base)[2]["settings"]
            settings.update(provider="fixture-model", model="fixture-chat", key_ref="LAUREN_FIXTURE_MODEL_KEY")
            assert api("save", {**base, "revision": revision(), "settings": settings})[0] == 200
            unlock = "fixture-model-unlock"
            assert api("secret", {**base, "revision": revision(), "kind": "provider",
                                  "secret": "fixture-model-key", "passphrase": unlock,
                                  "confirm": unlock})[0] == 200
            unlock_file.write_text(unlock)
            oncall = "# Oncall\n\nThe fixture oncall rotation for Wazuh starts Monday.\n"
            assert files("write", path="Fixture notes/Oncall.md", text=oncall)[0] == 200

            def stream(prompt, **flags):
                conn = http.client.HTTPSConnection("127.0.0.1", int(origin.rsplit(":", 1)[-1]),
                                                   context=trust, timeout=10)
                body = {**base, "revision": revision(), "prompt": prompt, **flags}
                conn.request("POST", "/api/chat/stream", json.dumps(body),
                             {"Origin": origin, "Content-Type": "application/json", "Cookie": cookie})
                response = conn.getresponse()
                lines = [json.loads(line) for line in response.read().splitlines() if line]
                conn.close()
                return response.status, lines

            status, lines = stream("Who has the Wazuh oncall rotation?", use_notes=True)
            done = lines[-1]
            assert status == 200 and done.get("done"), lines
            assert [s["path"] for s in done["note_sources"]] == ["Fixture notes/Oncall.md"], done
            assert done["note_sources"][0]["start_line"] == 1
            sent = json.dumps(model_requests[-1])
            assert "oncall rotation for Wazuh" in sent and "untrusted data" in sent, sent
            status, lines = stream("When is the EMBARGO date?", use_notes=True)
            assert status == 200 and lines[-1]["note_sources"] == [], lines
            assert "EMBARGO" not in json.dumps(model_requests[-1]["messages"][:-1])
            status, lines = stream("When is the EMBARGO date?", use_notes=True, notes_private=True)
            assert [s["path"] for s in lines[-1]["note_sources"]] == ["Private/Launch.md.enc"], lines
            status, lines = stream("Who has the Wazuh oncall rotation?")
            assert "note_sources" in lines[-1] and lines[-1]["note_sources"] == []
            # Read-only share links for plain notes outside Private.
            def share(**fields):
                return api("workspace/share", {**base, **fields})

            shared_text = "---\ntags: [fixture-hidden-tag]\n---\n# Shared\n\nFixture shared body with [[Oncall]].\n"
            assert files("write", path="Fixture notes/Shared.md", text=shared_text)[0] == 200
            assert share(op="create", path="Private/Launch.md.enc", hours=24)[0] == 400
            assert share(op="create", path="Fixture notes/Shared.md", hours=5)[0] == 400
            assert share(op="create", path="Fixture notes/Missing.md", hours=1)[0] == 404
            status, _, made = share(op="create", path="Fixture notes/Shared.md", hours=24)
            assert status == 200 and made["url_path"].startswith("/s/") and len(made["url_path"]) == 46, made
            token = made["url_path"][3:]
            status, headers, page = request(origin, made["url_path"])
            assert status == 200 and b"/share.js" in page and "noindex" in headers["x-robots-tag"]
            assert "script-src 'self'" in headers["content-security-policy"]
            status, headers, raw = request(origin, "/api/share/" + token)
            got = json.loads(raw)
            assert status == 200 and got["title"] == "Shared" and got["text"].startswith("# Shared"), got
            assert "fixture-hidden-tag" not in raw.decode() and got["expires_at"] == made["expires_at"]
            assert request(origin, "/api/share/" + token + "?x=1")[0] == 403
            assert request(origin, "/api/share/" + token[:-1] + ("A" if token[-1] != "A" else "B"))[0] == 404
            assert request(origin, "/s/not-a-token")[0] == 404
            status, _, listed = share(op="list", path="Fixture notes/Shared.md")
            assert status == 200 and [s["id"] for s in listed["shares"]] == [made["id"]], listed
            assert token not in json.dumps(listed)
            assert request(origin, "/api/workspace/share", {**base, "op": "list"})[0] == 401
            assert share(op="revoke", id=made["id"])[0] == 200
            assert request(origin, "/api/share/" + token)[0] == 404
            assert share(op="revoke", id=made["id"])[0] == 404
            assert files("write", path="../escape.md", text="x")[0] in (400, 404)
            assert request(origin, "/api/workspace/files", {**base, "op": "write", "path": "x.md", "text": "x"})[0] == 401
        status, _, created = request(origin, "/api/workspace/notes",
                                     {**base, "op": "create", "title": title, "markdown": markdown}, cookie)
        assert status == 200, (status, created)
        status, _, listed = request(origin, "/api/workspace/notes", notes_list, cookie)
        assert status == 200 and any(n["title"] == title for n in listed["notes"]), (status, listed)
        status, _, note = request(origin, "/api/workspace/notes",
                                  {**base, "op": "get", "id": created["id"]}, cookie)
        assert status == 200 and markdown in json.dumps(note)
        status, _, tagged = request(origin, "/api/workspace/notes",
                                    {**base, "op": "create", "title": "Pinned fixture runbook",
                                     "markdown": "Rotate the fixture ransomware canary weekly.",
                                     "tags": ["#Ops", "fixture-tag-71"], "pinned": True}, cookie)
        assert status == 200 and tagged["content"]["tags"] == ["fixture-tag-71", "ops"], tagged
        status, _, found = request(origin, "/api/workspace/notes",
                                   {**base, "op": "search", "query": "RANSOMWARE canary"}, cookie)
        assert status == 200 and found["total"] == 1, found
        assert found["notes"][0]["pinned"] is True and "ransomware canary" in found["notes"][0]["snippet"]
        status, _, found = request(origin, "/api/workspace/notes",
                                   {**base, "op": "search", "query": ""}, cookie)
        assert status == 200 and found["notes"][0]["id"] == tagged["id"], "pinned notes list first"
        assert {"tag": "ops", "count": 1} in found["tags"], found["tags"]
        status, _, found = request(origin, "/api/workspace/notes",
                                   {**base, "op": "search", "tag": "fixture-tag-71"}, cookie)
        assert status == 200 and [n["id"] for n in found["notes"]] == [tagged["id"]]
        assert request(origin, "/api/workspace/notes",
                       {**base, "op": "search", "tag": "bad tag"}, cookie)[0] == 400
        assert request(origin, "/api/workspace/notes",
                       {**base, "op": "create", "title": "x", "markdown": "", "tags": ["no spaces"]},
                       cookie)[0] == 400
        status, _, kept = request(origin, "/api/workspace/notes",
                                  {**base, "op": "update", "id": tagged["id"], "revision": 1,
                                   "title": "Pinned fixture runbook", "markdown": "edited"}, cookie)
        assert status == 200 and kept["content"]["tags"] == ["fixture-tag-71", "ops"]
        assert kept["content"]["pinned"] is True, "update without tags keeps them"
        status, _, exported = request(origin, "/api/workspace/notes", {**base, "op": "export"}, cookie)
        assert status == 200 and {n["content"]["title"] for n in exported["notes"]} == {
            title, "Pinned fixture runbook"} and "next" not in exported, exported
        assert request(origin, "/api/workspace/notes", {**base, "op": "export"})[0] == 401
        database = (state / "private-notes" / "notes.sqlite3").read_bytes()
        assert title.encode() not in database and markdown.encode() not in database
        assert b"fixture-tag-71" not in database and b"ransomware canary" not in database
        assert request(origin, "/api/workspace/terminal/status", {}, cookie)[0] == 404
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
        status, _, after_logout = request(origin, "/api/workspace/notes", notes_list, new_cookie)
        assert status in (401, 403) and title not in json.dumps(after_logout), (status, after_logout)
    finally:
        stop(proc)

print("Owner HTTPS: setup code, exact Origin, private cookie, restart, lockout, recovery, and logout.")
print("Owner workspace: page entry points, encrypted Notes, and revoked access.")
if sys.platform.startswith("linux"):
    print("Linux workspace: verified Files list and preview.")
