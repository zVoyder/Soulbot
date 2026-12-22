"""Synthetic ZIP/pip stage plumbing, no model or runtime execution."""
from pathlib import Path
import hashlib
import subprocess
import sys
import tempfile
import zipfile
import shutil
import importlib.util
import build_qwen_runtime_bundle as b

import unittest

class SyntheticStage(unittest.TestCase):
 def test_offline_stage(self):
  stage=Path(__file__).resolve().with_name("stage_qwen_windows_runtime.py")
  with tempfile.TemporaryDirectory() as tmp:
   root=Path(tmp)
   wh=root/"wheels"
   wh.mkdir()
   lines=[]
   for name,ver in {"qwen-tts":"0.1.1","transformers":"4.57.3","torch":"2.11.0+cpu","torchaudio":"2.11.0+cpu","numpy":"2.2.1","sox":"1.5.0"}.items():
    stem=name.replace("-","_")
    f=wh/f"{stem}-{ver}-py3-none-any.whl"
    info=f"{stem}-{ver}.dist-info"
    with zipfile.ZipFile(f,"w") as z:
     z.writestr(f"{stem}/__init__.py","# fixture, never run\n")
     z.writestr(f"{info}/METADATA",f"Metadata-Version: 2.1\nName: {name}\nVersion: {ver}\nLicense: MIT\n")
     z.writestr(f"{info}/licenses/LICENSE","Fixture")
     z.writestr(f"{info}/WHEEL","Wheel-Version: 1.0\nGenerator: fixture\nRoot-Is-Purelib: true\nTag: py3-none-any\n")
     z.writestr(f"{info}/RECORD","")
    lines.append(f"{name}=={ver} --hash=sha256:{b.digest(f)}\n")
   lock=root/"requirements.txt"
   lock.write_text("".join(lines))
   py=root/"python-embed-fixture.zip"
   with zipfile.ZipFile(py,"w") as z:
    z.writestr("python.exe",b"never executable")
    z.writestr("python313.zip",b"placeholder only")
   d=root/"staged"
   subprocess.run([sys.executable,"-I",str(stage),"--provider","qwen-tts","--device","cpu","--python-zip",str(py),"--python-sha256",b.digest(py),"--wheelhouse",str(wh),"--lock",str(lock),"--destination",str(d)],check=True)
   z=root/"runtime-fixture.zip"
   b.bundle(d,z)
   result=subprocess.check_output([sys.executable,str(Path(__file__).with_name("inventory_qwen_runtime_notices.py")),str(z)],text=True)
   import json
   audit=json.loads(result)
   assert audit["packageCount"]==6 and len(audit["needsManualReview"])==0
   assert not audit["distributionAuditComplete"]
   print("Synthetic six-wheel offline pip→manifest→ZIP→license inventory passed; no Windows/runtime inference.")

if __name__=="__main__":
 unittest.main()
