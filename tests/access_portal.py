"""TLS over a private socket, representing an already verified Access connector."""
import http.client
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

binary = str(Path(sys.argv[1]).resolve())
host = "bot.example.test"
origin = "https://" + host

with tempfile.TemporaryDirectory(prefix="la-access-") as directory:
    home = Path(directory)
    os.chmod(home, 0o700)
    env = dict(os.environ, LAUREN_HOME=str(home / "state"))
    cert, key = home / "cert.pem", home / "key.pem"
    subprocess.run(["openssl","req","-x509","-nodes","-newkey","ec","-pkeyopt",
                    "ec_paramgen_curve:prime256v1","-days","1","-subj","/CN="+host,
                    "-addext","subjectAltName=DNS:"+host,"-out",str(cert),"-keyout",str(key)],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    key.chmod(0o600)
    socket_path = home / "portal.sock"
    args = [binary,"setup","--access-socket",str(socket_path),"--access-origin",origin,
            "--cert",str(cert),"--key",str(key)]
    tls = ssl.create_default_context(cafile=str(cert))
    class LocalConnection(http.client.HTTPConnection):
        def connect(self):
            raw = socket.socket(socket.AF_UNIX)
            raw.settimeout(4)
            raw.connect(str(socket_path))
            self.sock = tls.wrap_socket(raw, server_hostname=host)
    def request(method, path="/", *, permitted=True, supplied_origin=origin, supplied_host=host):
        conn = LocalConnection(host,timeout=4)
        headers={"Host":supplied_host}
        if permitted:
            # The real signature validation is performed by the privileged connector.
            headers["Cf-Access-Jwt-Assertion"]="test.only.fixture"
        if method == "POST":
            headers.update({"Content-Type":"application/json","Origin":supplied_origin})
        try:
            # A rejected request can close after headers, before a second TLS
            # write. Only the allowed API call needs a JSON payload.
            valid_post = method == "POST" and permitted and supplied_origin == origin and supplied_host == host
            conn.request(method,path,body=b"{}" if valid_post else None,headers=headers)
            response=conn.getresponse()
            return response.status,response.read()
        finally:
            conn.close()
    public = home / "public"; public.mkdir(); public.chmod(0o755)
    unsafe = args.copy(); unsafe[unsafe.index(str(socket_path))] = str(public/"portal.sock")
    refused=subprocess.run(unsafe,env=env,capture_output=True,text=True,timeout=4)
    assert refused.returncode and "owner-only" in refused.stderr, refused.stderr
    aud = "0" * 64
    for extra, message in [
        (["--access-team", "example.cloudflareaccess.com"], "pass both --access-team and --access-aud"),
        (["--access-aud", aud], "pass both --access-team and --access-aud"),
        (["--access-team", "https://example.cloudflareaccess.com", "--access-aud", aud], "Access team domain"),
        (["--access-team", "example.cloudflareaccess.com", "--access-aud", "ABC"], "AUD"),
    ]:
        bad = subprocess.run(args + extra, env=env, capture_output=True, text=True, timeout=4)
        assert bad.returncode and message in bad.stderr, (extra, bad.stderr)
    assert not socket_path.exists()
    def cycle():
        p=subprocess.Popen(args,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
        try:
            for _ in range(80):
                if socket_path.exists() or p.poll() is not None: break
                time.sleep(.075)
            assert socket_path.is_socket() and socket_path.stat().st_mode & 0o077 == 0, p.stderr.read() if p.poll() is not None else "private socket missing"
            for method,path in [("GET","/"),("POST","/api/profiles")]:
                assert request(method,path,permitted=False)[0]==403
            callback="/?__cf_access_message=logged_out"
            code, html=request("GET",callback,permitted=False)
            assert code==200 and b"Signed out" in html and b"/app.js" not in html
            assert request("POST",callback,permitted=False)[0]==403
            assert request("GET","/api/profiles?__cf_access_message=logged_out",permitted=False)[0]==403
            assert request("GET",callback+"&next=https://other.example.test",permitted=False)[0]==403
            assert request("GET",callback,supplied_host="other.example.test")[0]==403
            assert request("POST","/api/profiles",supplied_origin="https://other.example.test")[0]==403
            assert request("GET",supplied_host="other.example.test")[0]==403
            code, html=request("GET")
            assert code==200 and b'data-access-proxy="true"' in html
            code, body=request("POST","/api/profiles")
            assert code==200 and "personal" in str(json.loads(body)), body
        finally:
            p.terminate()
            output,error=p.communicate(timeout=10)
        assert p.returncode==0,error
        assert output.strip()==origin and not re.search(r"[a-f0-9]{64}",output)
        assert not socket_path.exists()
    cycle()
    cycle()
print("Access socket: strict TLS, missing assertion and wrong-origin denied, owner access survives portal restart without a browser bearer.")
