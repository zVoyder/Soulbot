"""Real Base cache IPC and invalidation using a synthetic reference only."""
import array,hashlib,json,struct,subprocess,sys,time,wave
from pathlib import Path
root=Path(sys.argv[1]).resolve()
reference=Path(sys.argv[2]).resolve()
prefix=root/"cached-base"
model=root/"qwen-talker-1.7b-base-Q4_K_M.gguf"
codec=root/"qwen-tokenizer-12hz-Q4_K_M.gguf"
for file,size,want in [(model,1219245248,"ea393ebaf2167ea23ce9fc18b093822851358a950d7075cd47ab4f6ce23e887d"),(codec,254974752,"cf3788b4d50aaa665fb6e57c170396aae03a3555fea52d2b5d0cda902d658039"),(reference,169004,"3f3c08a0c942ed5d910e15c6cb3f5cc1d39f0e62ca198f35144dd3508cfbe213")]:
 with file.open("rb") as f:assert file.stat().st_size==size and hashlib.file_digest(f,"sha256").hexdigest()==want
with wave.open(str(reference),"rb") as w:
 assert (w.getnchannels(),w.getsampwidth(),w.getframerate(),w.getnframes())==(1,2,24000,84480)
 ref=w.readframes(w.getnframes()).hex()
args=[str(prefix/"soulbot-qwentts-sidecar"),"base",str(model),str(codec),"CPU"]
env={"LD_LIBRARY_PATH":str(root/"build"),"PATH":"/nonexistent","OMP_NUM_THREADS":"4"}
transcript="Ciao, questa è una breve prova della voce locale."
def child():
 return subprocess.Popen(args,env=env,cwd=prefix,stdin=subprocess.PIPE,stdout=subprocess.PIPE)
def recv(p):
 h=p.stdout.read(4); assert len(h)==4,p.poll()
 size=struct.unpack("<I",h)[0];assert 9<=size<=48009
 d=p.stdout.read(size);assert len(d)==size
 return d[0],int.from_bytes(d[1:9],"little"),d[9:]
def send(p,obj):
 data=json.dumps(obj,ensure_ascii=False,separators=(",",":")).encode() if not isinstance(obj,bytes) else obj
 p.stdin.write(struct.pack("<I",len(data))+data);p.stdin.flush()
def ready(p):
 f,id,d=recv(p)
 assert f==1 and id==0 and json.loads(d)["rate"]==24000
def speak(p,i,text="Ciao, questa è una nuova prova della voce locale."):
 send(p,dict(id=i,op="speak_clone",language="italian",text=text))
def prepare(p,i,with_text=True):
 data=dict(id=i,op="prepare",ref_pcm16le_hex=ref)
 if with_text:data["reference_text"]=transcript
 t=time.monotonic();send(p,data)
 assert recv(p)==(3,i,b""), "prepare must emit exactly DONE without PCM"
 elapsed=round(time.monotonic()-t,5);print("prepare",i,elapsed,"ICL" if with_text else "x-vector",flush=True)
 return elapsed
def run(p,i,name,text):
 t=time.monotonic();speak(p,i,text)
 buf=bytearray(); timeline=[]
 while True:
  tag,ident,data=recv(p);assert ident==i
  if tag==3:break
  assert tag==2 and data and not len(data)%2,(tag,data,ident)
  timeline.append((time.monotonic()-t,len(data)));buf.extend(data)
 total=time.monotonic()-t
 assert len(timeline)>1 and timeline[-1][0]>timeline[0][0]+0.25
 raw=array.array("h");raw.frombytes(buf);peak=max(map(abs,raw));assert peak>100
 wavefile=prefix/(name+".wav")
 assert not wavefile.exists()
 with wave.open(str(wavefile),"wb") as wav:
  wav.setnchannels(1);wav.setsampwidth(2);wav.setframerate(24000);wav.writeframes(buf)
 sound=len(buf)/48000
 d=dict(name=name,first=round(timeline[0][0],5),total=round(total,5),audioSeconds=sound,rtf=round(total/sound,4),chunks=len(timeline),peak=peak,sha256=hashlib.sha256(wavefile.read_bytes()).hexdigest(),timeline=timeline)
 print(json.dumps(d),flush=True)
 return d
with child() as p:
 ready(p)
 speak(p,1);assert recv(p)==(4,1,b"reference-not-prepared")
 send(p,dict(id=2,op="prepare",path="https://invalid.example/sample.wav"));assert recv(p)==(4,2,b"invalid-reference")
 prep=prepare(p,3)
 first=run(p,4,"cached-icl-1","Ciao, questa è una nuova prova della voce locale.")
 second=run(p,5,"cached-icl-2","Bene, la voce di prova resta locale anche nella seconda risposta.")
 # No second Prepare was sent; old state must not survive this broken replacement.
 send(p,dict(id=6,op="prepare",reference_text="x"*1501,ref_pcm16le_hex=ref));assert recv(p)==(4,6,b"invalid-reference")
 speak(p,7);assert recv(p)==(4,7,b"reference-not-prepared")
 xprep=prepare(p,8,False)
 t=time.monotonic();speak(p,9)
 tag,id,data=recv(p);assert tag==2 and id==9 and data
 xfirst=time.monotonic()-t
 p.kill();p.wait(timeout=10);assert p.returncode<0
 print("cached x-vector first",round(xfirst,5),"then canceled",p.returncode,flush=True)
with child() as p:
 ready(p)
 speak(p,10);assert recv(p)==(4,10,b"reference-not-prepared")
 send(p,dict(id=11,op="clear_reference"));assert recv(p)==(3,11,b"")
 p.stdin.close();assert p.wait(timeout=30)==0
(prefix/"cached-base-results.json").write_text(json.dumps(dict(icl_prep=prep,icl_first=first,icl_second=second,x_vector_prep=xprep,x_vector_first_then_cancel=xfirst,no_prepared_rejected=True,malformed_replacement_cleared=True,restart_lost_cache=True),indent=2)+"\n")
print("real cached clone prepare once/2 replies; malformed/no-prepared/clear/restart all passed")
