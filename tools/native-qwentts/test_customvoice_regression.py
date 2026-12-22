"""Real local synthetic IPC, pin-preserving named profile. No clone model is loaded."""
import array
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import time
import wave

root=Path(sys.argv[1]).resolve()
exe=root/"cached-base"/"soulbot-qwentts-sidecar"
model=root/"qwen-talker-0.6b-customvoice-Q4_K_M.gguf"
codec=root/"qwen-tokenizer-12hz-Q4_K_M.gguf"
pins={model:"b3a7e6613d80f8a703c06267fc1e94d48ce91932ab82ab6e31c50f4ca4868e1e",codec:"cf3788b4d50aaa665fb6e57c170396aae03a3555fea52d2b5d0cda902d658039"}
for name,want in pins.items():
    with name.open("rb") as f: assert hashlib.file_digest(f,"sha256").hexdigest()==want
args=[str(exe),"custom",str(model),str(codec),"CPU"]
env={"LD_LIBRARY_PATH":str(root/"build"),"PATH":"/nonexistent","OMP_NUM_THREADS":"4"}
def open_sidecar():
    child=subprocess.Popen(args,env=env,cwd=root,stdin=subprocess.PIPE,stdout=subprocess.PIPE)
    return child
def frame(child):
    header=child.stdout.read(4)
    assert len(header)==4,("early end",child.poll())
    n=struct.unpack("<I",header)[0]; assert 9<=n<=48_009
    data=child.stdout.read(n); assert len(data)==n
    return data[0],int.from_bytes(data[1:9],"little"),data[9:]
def send(child,obj):
    body=json.dumps(obj,ensure_ascii=False).encode() if not isinstance(obj,bytes) else obj
    child.stdin.write(struct.pack("<I",len(body))+body);child.stdin.flush()
text="Ciao, questa è una breve prova della voce locale."
def say(id): return dict(id=id,op="speak",speaker="ryan",language="italian",text=text)
with open_sidecar() as p:
    tag,id,data=frame(p); assert (tag,id)==(1,0) and json.loads(data)=={"protocol":1,"encoding":"pcm16le","rate":24000,"channels":1}
    send(p,{**say(1),"path":"https://invalid.example/voice.wav"}); assert frame(p)==(4,1,b"invalid-request")
    send(p,b'{"id":2,"id":8,"op":"speak","text":"hello","speaker":"Ryan"}'); assert frame(p)==(4,2,b"invalid-request")
    send(p,{**say(3),"speaker":"unknown"}); assert frame(p)==(4,3,b"invalid-speaker")
    send(p,b"{*}"); assert frame(p)==(4,0,b"invalid-json")
    t=time.monotonic(); send(p,say(4)); tag,id,data=frame(p)
    assert tag==2 and id==4 and len(data)>0 and len(data)%2==0
    first=time.monotonic()-t
    p.kill(); p.wait(timeout=10); assert p.returncode<0
    print("kill active request and restart",round(first,4),p.returncode,flush=True)
with open_sidecar() as p:
    assert frame(p)[:2]==(1,0)
    t=time.monotonic();send(p,say(5)); audio=bytearray(); timeline=[]
    while True:
        tag,id,data=frame(p);assert id==5
        if tag==3:break
        assert tag==2 and len(data)>0 and len(data)%2==0
        timeline.append((time.monotonic()-t,len(data)))
        audio.extend(data)
    total=time.monotonic()-t
    assert len(timeline)>1 and timeline[0][0]+0.25<timeline[-1][0]
    pcm=array.array("h");pcm.frombytes(audio);peak=max(abs(x) for x in pcm);assert peak>100
    out=root/"cached-base"/"customvoice-regression-it.wav"
    with wave.open(str(out),"wb") as wav:
        wav.setnchannels(1);wav.setsampwidth(2);wav.setframerate(24000);wav.writeframes(audio)
    p.stdin.close();assert p.wait(timeout=10)==0
    print("sidecar real",dict(first=round(timeline[0][0],5),total=round(total,5),chunks=len(timeline),audioSeconds=len(audio)/48000,peak=peak,sha256=hashlib.sha256(out.read_bytes()).hexdigest()),flush=True)
with open_sidecar() as p:
    assert frame(p)[:2]==(1,0)
    p.stdin.write(struct.pack("<I",3_000_001));p.stdin.flush()
    assert frame(p)==(4,0,b"invalid-frame") and p.wait(timeout=10)==65
print("bounded JSON validation, bad inputs, real stream, cancellation/restart and oversized frame rejection passed")
