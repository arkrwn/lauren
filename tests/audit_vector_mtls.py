#!/usr/bin/env python3
"""Integration test: local Vector -> verified mutual TLS -> JSONL SIEM handoff."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

def openssl(*args, cwd):
    subprocess.run(["openssl",*args],cwd=cwd,check=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)

def make_ca(sw, name):
    openssl("req","-x509","-newkey","ec","-pkeyopt","ec_paramgen_curve:P-256","-nodes",
            "-days","1","-subj",f"/CN={name}","-addext","basicConstraints=critical,CA:TRUE",
            "-keyout",name+".key","-out",name+".pem",cwd=sw)

def make_leaf(sw, name, ca, san, purpose):
    openssl("req","-new","-newkey","ec","-pkeyopt","ec_paramgen_curve:P-256","-nodes",
            "-subj",f"/CN={san}","-keyout",name+".key","-out",name+".csr",cwd=sw)
    ext=sw/(name+".ext")
    ext.write_text(f"basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage={purpose}\nsubjectAltName=DNS:{san}\n")
    openssl("x509","-req","-in",name+".csr","-CA",ca+".pem","-CAkey",ca+".key",
            "-CAcreateserial","-days","1","-extfile",ext.name,"-out",name+".pem",cwd=sw)

def until(predicate, seconds):
    end=time.monotonic()+seconds
    while time.monotonic()<end:
        if predicate():
            return True
        time.sleep(0.12)
    return bool(predicate())

def main():
    tool=Path(sys.argv[1]).resolve(strict=True)
    sample=Path(__file__).resolve().parents[1]/"examples"/"siem"
    actual_record=json.loads(Path(sys.argv[2]).read_text()) if len(sys.argv)>2 else None
    old_umask=os.umask(0o077)
    try:
        with tempfile.TemporaryDirectory(prefix="lauren-vector-qa-") as temp:
            root=Path(temp).resolve()
            for name in ("server-ca","client-ca","untrusted-ca"):
                make_ca(root,name)
            make_leaf(root,"siem-server","server-ca","localhost","serverAuth")
            make_leaf(root,"lauren-client","client-ca","fixture-shipper","clientAuth")
            make_leaf(root,"untrusted-client","untrusted-ca","foreign-shipper","clientAuth")
            with socket.socket() as reservation:
                reservation.bind(("127.0.0.1",0))
                port=reservation.getsockname()[1]

            processes=[]
            def start(name, tpl):
                config=root/(name+".toml")
                config.write_text(tpl)
                subprocess.run([str(tool),"validate","--no-environment",str(config)],check=True,capture_output=True)
                log=root/(name+".stderr")
                with log.open("wb") as lf:
                    process=subprocess.Popen([str(tool),"--config",str(config)],stdin=subprocess.DEVNULL,
                        stderr=lf,stdout=lf,env={**os.environ,"VECTOR_LOG":"info","VECTOR_THREADS":"2"})
                processes.append(process)
                return process,log

            receive=(sample/"vector-lauren-collector.toml").read_text()
            receive=receive.replace("/var/lib/vector-lauren-collector",str(root/"receiver-state"))
            receive=receive.replace("10.0.0.20:7443",f"127.0.0.1:{port}")
            receive=receive.replace("/etc/vector/pki/lauren-client-ca.pem",str(root/"client-ca.pem"))
            receive=receive.replace("/etc/vector/pki/",str(root)+"/")
            receive=receive.replace("/var/log/vector-lauren/for-siem-%Y-%m-%d.jsonl",str(root/"received.jsonl"))
            (root/"receiver-state").mkdir()

            def ship(name, host, cert="lauren-client", plaintext=False):
                edge=(sample/"vector-lauren-edge.toml").read_text()
                state=root/(name+"-state")
                state.mkdir()
                log=root/(name+".jsonl")
                log.write_text(json.dumps(actual_record if name=="actual" else {
                    "schema":"lauren.audit.v1", "service":"lauren", "source":"portal",
                    "event_id":name, "ts":"2026-01-02T03:04:05.000Z",
                    "request_id":"mTLS-test", "instance":"fixture", "action":"rbac.group.save",
                    "stage":"result","outcome":"success","status_code":200,"actor_kind":"owner_account",
                    "suspect_extra_field":"must not reach the collector",
                })+"\n")
                edge=edge.replace("/var/lib/vector-lauren-edge",str(state))
                edge=edge.replace("/var/log/lauren-audit/events.jsonl",str(log))
                edge=edge.replace("siem-collector.example.invalid:7443",f"{host}:{port}")
                edge=edge.replace('"/etc/vector/pki/siem-server-ca.pem"',json.dumps(str(root/"server-ca.pem")))
                edge=edge.replace("/etc/vector/pki/lauren-client",str(root/cert))
                if plaintext:
                    edge=edge.replace("https://","http://").replace("tls.enabled = true","tls.enabled = false")
                start(name,edge)

            def ready():
                try:
                    with socket.create_connection(("127.0.0.1",port),timeout=0.15): return True
                except OSError:
                    return False
            def received():
                p=root/"received.jsonl"
                return [json.loads(line) for line in p.read_text().splitlines() if line] if p.exists() else []

            try:
                receiver, receiver_log=start("receiver",receive)
                assert until(ready,7),receiver_log.read_text()[-4500:]
                ship("passed","localhost")
                assert until(lambda: any(row["event_id"]=="passed" for row in received()),15), (
                    (root/"passed.stderr").read_text()[-4000:],receiver_log.read_text()[-1500:])
                if actual_record is not None:
                    ship("actual","localhost")
                    assert until(lambda: any(row["event_id"]==actual_record["event_id"] for row in received()),12)
                    delivered=next(row for row in received() if row["event_id"]==actual_record["event_id"])
                    # Vector may omit JSON nulls when converting LogEvent fields.
                    assert {k:v for k,v in delivered.items() if v is not None} == {
                        k:v for k,v in actual_record.items() if v is not None
                    }, (sorted(delivered), sorted(actual_record), sorted(k for k in actual_record if delivered.get(k)!=actual_record[k]))
                ship("untrusted","localhost","untrusted-client")
                ship("wrong-host","127.0.0.1")
                ship("plaintext","localhost",plaintext=True)
                for name in ("untrusted","wrong-host","plaintext"):
                    err=root/(name+".stderr")
                    assert until(lambda: any(w in err.read_text(errors="replace").lower()
                        for w in ("healthcheck failed","certificate verify failed","connection refused","tls handshake",
                                  "connection reset","request failed","connection error")),9), err.read_text()[-3500:]
                expected=["passed"]+([actual_record["event_id"]] if actual_record is not None else [])
                assert [r["event_id"] for r in received()] == expected
                assert "suspect_extra_field" not in received()[0]
                assert receiver.poll() is None
            finally:
                for process in reversed(processes):
                    if process.poll() is None: process.terminate()
                for process in processes:
                    try: process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill(); process.wait()
    finally:
        os.umask(old_umask)
    print("PASS: actual Vector mTLS ingest, received schema, client CA gate, hostname verification, plaintext denial and field filtering.")

if __name__=="__main__":
    main()
