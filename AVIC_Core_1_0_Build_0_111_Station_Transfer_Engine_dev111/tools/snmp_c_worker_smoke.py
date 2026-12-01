#!/usr/bin/env python3
from __future__ import annotations
import json, struct, subprocess, sys, uuid

def read_exact(stream, size):
    result=bytearray()
    while len(result)<size:
        part=stream.read(size-len(result))
        if not part: raise RuntimeError("SNMP Worker closed stdout during IPC frame")
        result.extend(part)
    return bytes(result)

def exchange(process, sequence, kind, payload, scope):
    request={"contract":"avic.driver.ipc","version":1,"message_id":str(uuid.uuid4()),"sequence":sequence,**scope,"kind":kind,"payload":payload}
    body=json.dumps(request,separators=(",",":")).encode()
    process.stdin.write(struct.pack(">I",len(body))+body)
    process.stdin.flush()
    size=struct.unpack(">I",read_exact(process.stdout,4))[0]
    if not 0<size<=1024*1024: raise RuntimeError("invalid SNMP Worker IPC frame")
    return json.loads(read_exact(process.stdout,size))

def main():
    if len(sys.argv)!=2: raise SystemExit("usage: snmp_c_worker_smoke.py PATH_TO_WORKER")
    process=subprocess.Popen([sys.argv[1]],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,bufsize=0)
    scope={"installation_id":"ci-installation","project_id":"ci-project","station_id":"ci-station","artifact_id":"ci-snmp-artifact","session_id":str(uuid.uuid4()),"driver_instance_id":"ci-snmp-driver","worker_id":str(uuid.uuid4()),"generation":1,"epoch":1,"control_revision":1}
    try:
        ready=exchange(process,1,"initialize",{"handshake_version":1,"driver_id":"snmp"},scope)
        if ready.get("kind")!="ready": raise RuntimeError(f"READY failed: {ready!r}")
        configured=exchange(process,2,"configure",{"remote_host":"192.0.2.10","credential_profile":"secretstore://snmp/site-a"},scope)
        if configured.get("kind")!="configured": raise RuntimeError(f"configure failed: {configured!r}")
        heartbeat=exchange(process,3,"heartbeat",{"nonce":"ci"},scope)
        if heartbeat.get("kind")!="heartbeat_ack": raise RuntimeError(f"heartbeat failed: {heartbeat!r}")
        stale=dict(scope);stale["epoch"]=2
        request={"contract":"avic.driver.ipc","version":1,"message_id":str(uuid.uuid4()),"sequence":4,**stale,"kind":"heartbeat","payload":{"nonce":"stale"}}
        body=json.dumps(request,separators=(",",":")).encode()
        process.stdin.write(struct.pack(">I",len(body))+body);process.stdin.flush();process.stdin.close()
        code=process.wait(timeout=5)
        if code!=3: raise RuntimeError(f"stale epoch was not fenced; worker exit={code}")
        print("SNMP C Worker READY/configure/heartbeat/stale-epoch fencing passed")
        return 0
    finally:
        if process.poll() is None: process.kill();process.wait(timeout=5)
if __name__=="__main__": raise SystemExit(main())
