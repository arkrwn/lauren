#!/usr/bin/env python3
"""Check the local A2A CLI with a disposable synthetic model provider."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import selectors
import subprocess
import sys
import tempfile
import threading
import time
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

binary = str(Path(sys.argv[1]).resolve())
hits = []
cancel_started = threading.Event()
cancel_release = threading.Event()


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        hits.append((self.path, self.headers.get("Authorization"), body))
        if body["messages"][-1]["content"] == "Cancel this synthetic summary":
            cancel_started.set()
            cancel_release.wait(10)
        out = b'{"choices":[{"message":{"content":"synthetic reply"}}]}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        try:
            self.wfile.write(out)
        except (BrokenPipeError, ConnectionResetError):
            # The local stop already dropped this HTTP request.
            pass


async def exercise_official_sdk(origin, token):
    """Optional independent peer: python -m pip install a2a-sdk==1.4.0."""
    import asyncio
    from importlib.metadata import version

    import httpx
    from a2a.client import ClientConfig, create_client
    from a2a.helpers import new_text_message
    from a2a.types import CancelTaskRequest, GetTaskRequest, Role, SendMessageConfiguration, SendMessageRequest, TaskState

    assert version("a2a-sdk") == "1.4.0", "install the pinned optional SDK to run this check"
    headers = {"Authorization": "Bearer " + token}
    async with httpx.AsyncClient(headers=headers, trust_env=False) as http:
        client = await create_client(
            origin,
            client_config=ClientConfig(httpx_client=http, streaming=False),
            resolver_http_kwargs={"headers": headers},
        )
        try:
            async def submit(text, task=False):
                req = SendMessageRequest(
                    message=new_text_message(text, role=Role.ROLE_USER),
                    configuration=SendMessageConfiguration(return_immediately=task),
                )
                [event] = [event async for event in client.send_message(req)]
                return event

            direct = await submit("SDK direct summary")
            assert direct.HasField("message") and direct.message.parts[0].text == "synthetic reply"
            event = await submit("SDK asynchronous summary", task=True)
            assert event.HasField("task")
            for _ in range(60):
                task = await client.get_task(GetTaskRequest(id=event.task.id))
                if task.status.state == TaskState.TASK_STATE_COMPLETED:
                    break
                await asyncio.sleep(0.05)
            else:
                raise AssertionError("SDK task did not complete")
            assert not task.history and task.artifacts[0].parts[0].text == "synthetic reply"

            cancel_release.clear()
            cancel_started.clear()
            event = await submit("Cancel this synthetic summary", task=True)
            assert await asyncio.to_thread(cancel_started.wait, 5)
            try:
                canceled = await client.cancel_task(CancelTaskRequest(id=event.task.id))
                assert canceled.status.state == TaskState.TASK_STATE_CANCELED
            finally:
                cancel_release.set()
        finally:
            await client.close()
    print("Official a2a-sdk 1.4.0: native authenticated discovery, direct and task send, GetTask, and CancelTask passed.")


with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server, tempfile.TemporaryDirectory() as tmp:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = Path(tmp, "config.toml")
    config.write_text(f"""[providers.fixture]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:{server.server_port}/v1"
[profiles.personal]
provider = "fixture"
model = "fixture-a2a"
soul = "Synthetic fixed A2A persona"
api_key_env = "LAUREN_A2A_FIXTURE_PROVIDER_KEY"
[profiles.work]
provider = "fixture"
model = "other-profile"
soul = "Excluded workspace persona"
""")
    token = "a1" * 32
    tokenfile = Path(tmp, "token")
    tokenfile.write_text(token + "\n")
    env = dict(os.environ, LAUREN_HOME=tmp, LAUREN_A2A_FIXTURE_PROVIDER_KEY="fixture-model-key",
               NO_PROXY="127.0.0.1,localhost")
    cmd = [binary, "a2a", "personal", "--token-file", str(tokenfile), "--config", str(config), "--port", "0"]
    tokenfile.chmod(0o644)
    bad = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=5)
    assert bad.returncode and "owner-only" in bad.stderr and token not in bad.stderr
    tokenfile.chmod(0o600)
    cmd.append("--tasks")

    with subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as p:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(p.stdout, selectors.EVENT_READ)
                assert selector.select(8), "A2A did not announce a local listener"
            address = urlsplit(p.stdout.readline().strip())
            assert address.scheme == "http" and address.hostname == "127.0.0.1" and address.port
            assert address.path == "/a2a/v1"
            origin = f"http://{address.netloc}"
            opener = build_opener(ProxyHandler({}))

            def call(path, payload=None, bearer=True, **overrides):
                headers = {"Content-Type": "application/json", "A2A-Version": "1.0"}
                if bearer:
                    headers["Authorization"] = "Bearer " + token
                headers.update(overrides)
                data = json.dumps(payload).encode() if payload is not None else None
                request = Request(origin + path, data=data, headers=headers)
                try:
                    response = opener.open(request, timeout=5)
                except HTTPError as failure:
                    response = failure
                with response:
                    return response.status, json.load(response)

            card_route = "/.well-known/agent-card.json"
            assert call(card_route, bearer=False)[0] == 401
            status, card = call(card_route)
            assert status == 200 and card["capabilities"]["streaming"] is False
            assert card["supportedInterfaces"] == [{
                "url": address.geturl(), "protocolBinding": "JSONRPC", "protocolVersion": "1.0"
            }]
            assert "fixture-model-key" not in json.dumps(card)
            assert "Excluded workspace persona" not in json.dumps(card)
            message = {"messageId": uuid4().hex, "role": "ROLE_USER", "parts": [{"text": "Synthetic A2A prompt"}]}
            request = {"jsonrpc": "2.0", "id": "probe", "method": "SendMessage", "params": {"message": message}}
            rpc = address.path
            assert call(rpc, request, bearer=False)[0] == 401
            assert call(rpc, request, Origin="http://localhost")[0] == 403
            assert call(rpc, request, Host="invalid.example")[0] == 403
            assert call(rpc, request, **{"A2A-Version": "0.3"})[1]["error"]["code"] == -32009
            assert call(rpc, dict(request, params={"message": dict(message, contextId="other")}))[1]["error"]["code"] == -32602
            assert call(rpc, dict(request, method="SendStreamingMessage"))[1]["error"]["code"] == -32004
            assert not hits
            status, reply = call(rpc, request)
            assert status == 200 and reply["id"] == "probe"
            result = reply["result"]["message"]
            assert result["role"] == "ROLE_AGENT" and result["parts"] == [{"text": "synthetic reply"}]
            assert re.fullmatch(r"[0-9a-f]{32}", result["contextId"])
            assert "taskId" not in result and "task" not in reply["result"]
            assert call(rpc, request)[1]["error"]["code"] == -32000
            (path, key, body), = hits
            assert path == "/v1/chat/completions" and key == "Bearer fixture-model-key"
            assert body["model"] == "fixture-a2a" and not body.get("tools")
            assert [part["content"] for part in body["messages"] if part["role"] != "system"] == ["Synthetic A2A prompt"]
            assert "Excluded workspace persona" not in json.dumps(body)

            def task_rpc(method, **params):
                return {"jsonrpc": "2.0", "id": "task-fixture", "method": method, "params": params}

            def submit(text):
                msg = {"messageId": uuid4().hex, "role": "ROLE_USER", "parts": [{"text": text}]}
                return call(rpc, task_rpc("SendMessage", message=msg,
                                          configuration={"returnImmediately": True}))[1]["result"]["task"]

            cancel_task = submit("Cancel this synthetic summary")
            cid = cancel_task["id"]
            assert cancel_task["status"]["state"] == "TASK_STATE_WORKING"
            assert cancel_started.wait(5), "fixture did not receive the cancellable turn"
            assert call(rpc, task_rpc("GetTask", id=cid), bearer=False)[0] == 401
            assert call(rpc, task_rpc("CancelTask", id=cid),
                        Authorization="Bearer " + "e4" * 32)[0] == 401
            assert call(rpc, task_rpc("GetTask", id=uuid4().hex))[1]["error"]["code"] == -32001
            before = call(rpc, task_rpc("GetTask", id=cid, historyLength=3))[1]["result"]
            assert before["status"] == {"state": "TASK_STATE_WORKING"} and "history" not in before
            after = call(rpc, task_rpc("CancelTask", id=cid))[1]["result"]
            assert after["status"] == {"state": "TASK_STATE_CANCELED"}
            assert call(rpc, task_rpc("CancelTask", id=cid))[1]["error"]["code"] == -32002
            cancel_release.set()
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                msg = {"messageId": uuid4().hex, "role": "ROLE_USER",
                       "parts": [{"text": "Complete this synthetic summary"}]}
                response = call(rpc, task_rpc("SendMessage", message=msg,
                                               configuration={"returnImmediately": True}))[1]
                if "result" in response:
                    break
                assert response["error"]["code"] == -32000
                time.sleep(0.04)
            else:
                raise AssertionError("cancellation did not release model turn")
            accepted = response["result"]["task"]
            tid = accepted["id"]
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                done = call(rpc, task_rpc("GetTask", id=tid))[1]["result"]
                if done["status"]["state"] == "TASK_STATE_COMPLETED":
                    break
                time.sleep(0.04)
            else:
                raise AssertionError("task did not finish")
            assert done["contextId"] == accepted["contextId"] and "history" not in done
            assert done["artifacts"][0]["parts"] == [{"text": "synthetic reply"}]
            assert "fixture-model-key" not in json.dumps(done)
            assert call(rpc, task_rpc("GetTask", id=cid))[1]["result"]["status"]["state"] == "TASK_STATE_CANCELED"
            assert len(hits) == 3, "GetTask/CancelTask must not cause another model call"
            assert all(not request.get("tools") for _, _, request in hits)
            if os.environ.get("LAUREN_TEST_A2A_SDK") == "1":
                import asyncio
                asyncio.run(exercise_official_sdk(origin, token))
                assert len(hits) == 6 and all(not item.get("tools") for _, _, item in hits)
        finally:
            cancel_release.set()
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=5)
            server.shutdown()
print("A2A: token file permissions, local discovery, text round-trip, replay, profile isolation, scoped poll and cancellation passed.")
