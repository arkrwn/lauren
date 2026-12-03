import platform
import atexit
import hashlib, http.server, json, os, pathlib, re, shutil, signal, ssl, subprocess, sys, threading, time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

root, source, archive = map(lambda arg: pathlib.Path(arg).resolve(), sys.argv[1:])
home = root / "home"
workspace = home / "first-project"
home.mkdir(mode=0o700)
workspace.mkdir()
env = {k:v for k,v in os.environ.items() if not any(k.upper().startswith(p) for p in ("LAUREN_", "OPENROUTER_", "OPENAI_", "ANTHROPIC_")) and "PROXY" not in k.upper()}
env.update(HOME=str(home), PATH="/usr/bin:/bin:/usr/sbin:/sbin", TERM="xterm-256color")
fake_key = "fixture-provider-local-only"
fake_pass = "test-only-passphrase-123"
fake_bot = "999:fixtureOnlyNotAToken"
settings = home / ".lauren/lauren.toml"
password_file = home / ".lauren/service-unlock"
capture = []
proxy = []
model_list = []

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        model_list.append((self.path, self.headers.get("Authorization")))
        if self.path != "/v1/models" or self.headers.get("Authorization") != "Bearer " + fake_key:
            self.send_error(401)
            return
        b = json.dumps({"data":[{"id":"fixture-v2"},{"id":"fixture-v1"},{"id":"fixture-v1"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)
    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        capture.append((self.path, self.headers.get("Authorization"), data))
        b = json.dumps({"choices":[{"message":{"content":"Fixture response " + data["model"]}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)
    def do_CONNECT(self):
        proxy.append(self.path)
        self.send_error(502, "Fixture has no external network")

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
origin = "http://127.0.0.1:" + str(server.server_port)
env.update(HTTPS_PROXY=origin, HTTP_PROXY=origin, NO_PROXY="127.0.0.1")
os_name = {"Darwin":"macos", "Linux":"linux"}[platform.system()]
arch = {"arm64":"aarch64", "aarch64":"aarch64", "x86_64":"x86_64"}[platform.machine()]
real_name = f"lauren-v0.1.0-{os_name}-{arch}.tar.gz"
assets = root / "assets"
assets.mkdir()
shutil.copyfile(archive, assets / real_name)
(assets / "SHA256SUMS").write_text(hashlib.sha256(archive.read_bytes()).hexdigest() + "  " + real_name + "\n")
downloader = root / "curl"
downloader.write_text("""#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
  case "$1" in
    https://github.com/arkrwn/lauren/releases/download/v0.1.0/*) asset=${1##*/}; shift;;
    -o) out=$2; shift 2;;
    *) shift;;
  esac
done
case "$asset" in "$FIXTURE_NAME"|SHA256SUMS) ;; *) exit 90;; esac
cp "$FIXTURE_ASSETS/$asset" "$out"
""")
downloader.chmod(0o700)
installer = subprocess.run(["/bin/sh", str(source/"install.sh")], env=dict(env, PATH=str(root)+":"+env["PATH"], FIXTURE_ASSETS=str(assets), FIXTURE_NAME=real_name), cwd=workspace, capture_output=True, text=True, timeout=20, check=True)
bin = home / ".local/bin/lauren"
assert bin.exists() and settings.exists(), installer
assert all((home/".lauren/profiles/personal"/d).is_dir() for d in ("memory","knowledge","skills"))
assert shutil.which("lauren", path=env["PATH"]) is None
assert f'Next: "{bin}" setup' in installer.stdout
print("INSTALL PASS (real installer and candidate; download substituted); bare command is absent from fresh PATH; installer gives full path", flush=True)

initial = settings.read_bytes()
(workspace/"lauren.toml").write_text("invalid project settings; must not shadow the initialized home")
portal = subprocess.Popen([str(bin),"setup","--port","0"],cwd=workspace,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
def cleanup_portal():
    if portal.poll() is None:
        portal.terminate()
        try:
            portal.wait(timeout=6)
        except subprocess.TimeoutExpired:
            portal.kill()
            portal.wait()
atexit.register(cleanup_portal)
try:
    line=portal.stdout.readline()
    found=re.search(r"(https://127\.0\.0\.1:\d+)/#([0-9a-f]{64})",line)
    assert found, line
    portal_origin,token=found.groups()
    context=ssl.create_default_context(cafile=str(home/".lauren/portal-tls/cert.pem"))
    def api(route,data):
        req=Request(portal_origin+"/api/"+route,data=json.dumps(data).encode(),headers={
            "Origin":portal_origin,"Authorization":"Bearer "+token,"Content-Type":"application/json"})
        with urlopen(req,timeout=10,context=context) as result: return json.load(result)
    def current():
        return api("profile",{"name":"personal"})
    assert b"Profiles" in urlopen(portal_origin,timeout=5,context=context).read()
    assert api("profiles", {})["offer_setup"] is True, "a release install must offer onboarding"
    p=current()
    assert settings.read_bytes()==initial and p["settings"]["model"]=="openrouter/free"
    assert p["provider_key_missing"]
    try:
        api("setup/model", {"name":"personal", "revision":p["revision"],
           "provider":"openrouter", "model":"openrouter/free"})
    except HTTPError as exc:
        assert exc.code == 400 and b"Enter an API key" in exc.read()
    else:
        raise AssertionError("model setup allowed a missing required provider key")
    assert settings.read_bytes()==initial
    api("provider",{"revision":p["revision"],"name":"fixture","provider":{
         "protocol":"openai_compatible","base_url":origin+"/v1"}})
    def edit_profile(**values):
        p=current()
        p["settings"].update(values)
        api("save",{"name":"personal","revision":p["revision"],"settings":p["settings"]})
    def secret(kind,value,confirm=""):
        api("secret",{"name":"personal","revision":current()["revision"],
            "kind":kind,"secret":value,"passphrase":fake_pass,"confirm":confirm})
    edit_profile(provider="fixture",model="fixture-v1",key_ref="LAUREN_FIXTURE_API_KEY")
    assert not api("profiles", {}).get("offer_setup"), "configured profiles must not be interrupted"
    api("create",{"name":"work","revision":current()["revision"]})
    secret("provider",fake_key,fake_pass)
    def status_for_models(data):
        try:
            api("models",data)
        except HTTPError as error:
            return error.code
        return 200
    assert status_for_models({"name":"personal","revision":"stale","passphrase":fake_pass}) == 409
    assert status_for_models({"name":"personal","revision":current()["revision"],"passphrase":"wrong-password"}) == 400
    assert not model_list, "bad requests must not call the provider"
    models = api("models",{"name":"personal","revision":current()["revision"],"passphrase":fake_pass})
    assert models["models"] == ["fixture-v1","fixture-v2"]
    assert model_list == [("/v1/models","Bearer "+fake_key)]
    assert fake_key not in json.dumps(models)
    assert not capture, "model list must not start an inference turn"
    assert (home/".lauren/secrets.vault").exists()
    assert fake_key.encode() not in settings.read_bytes()
except BaseException:
    portal.terminate()
    portal.wait(timeout=6)
    server.shutdown()
    raise

password_file.touch(mode=0o600)
password_file.write_text(fake_pass+"\n")
gateway_env=dict(env,LAUREN_VAULT_PASSWORD_FILE=str(password_file))
print("FIRST USE PASS: portal opened the home profile, saved a custom provider and encrypted its key",flush=True)

def cli(args, text=None, vars=gateway_env):
    return subprocess.run([str(bin),*args],cwd=workspace,env=vars,input=text,capture_output=True,text=True,timeout=12)
blocked=cli(["run"])
assert blocked.returncode!=0 and "no chat account configured" in blocked.stderr, blocked
assert "use lauren chat" in blocked.stderr
print("GATEWAY GUARD PASS: without a platform, run explains the terminal-chat path",flush=True)
doc=home/".lauren/profiles/personal/knowledge"/"onboarding.md"
doc.write_text("Atlas knowledge fixture is Harbor-192.\n")
doc.chmod(0o600)
first=cli(["chat"],"/remember Atlas memory fixture is Pine-826.\nWhat is the Atlas knowledge?\n/quit\n")
assert first.returncode==0 and "Saved memory #" in first.stdout and "Fixture response fixture-v1" in first.stdout,first
assert capture[0][0]=="/v1/chat/completions" and capture[0][1]=="Bearer "+fake_key
assert "Harbor-192" in json.dumps(capture[0][2])
print("FIRST SAVED CHAT PASS; model received matching Markdown and note saved",flush=True)

def gateway():
    return subprocess.Popen([str(bin),"run"],cwd=workspace,env=gateway_env,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
def await_connect(previous, p):
    until=time.monotonic()+8
    while len(proxy)==previous and time.monotonic()<until and p.poll() is None: time.sleep(.05)
    assert len(proxy)>previous and proxy[-1]=="api.telegram.org:443" and p.poll() is None
def stop(p):
    if p.poll() is None:
        p.send_signal(signal.SIGINT)
    try:
        output = p.communicate(timeout=8)
    except subprocess.TimeoutExpired:
        p.kill()
        p.communicate()
        raise
    assert p.returncode == 0, output
edit_profile(telegram=True,telegram_key="LAUREN_TELEGRAM_BOT_TOKEN",telegram_users="1717")
secret("telegram",fake_bot)
process=gateway()
try:
    await_connect(0,process)
    duplicate=cli(["run"])
    assert duplicate.returncode!=0 and "installation in use" in duplicate.stderr,duplicate
    edit_profile(model="fixture-v2")
finally:
    stop(process)
before=len(proxy)
process=gateway()
try:
    await_connect(before,process)
    second=cli(["chat"],"What is the Atlas memory?\n/quit\n")
    assert second.returncode==0 and "Fixture response fixture-v2" in second.stdout,second
    assert capture[-1][1]=="Bearer "+fake_key and "Pine-826" in json.dumps(capture[-1][2])
finally:
    stop(process)
assert fake_bot.encode() not in settings.read_bytes() and fake_pass.encode() not in settings.read_bytes()
print("CHANGE + RESTART PASS: edited saved model while daemon active, clean Ctrl+C, restarted, adapter retried, fresh terminal chat used new model and kept memory",flush=True)
print("LIMIT: public download, live upstream generation and real Telegram delivery were not exercised by the isolated harness",flush=True)
server.shutdown()
portal.send_signal(signal.SIGINT)
assert portal.wait(timeout=6)==0
