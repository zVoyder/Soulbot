import copy
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import build_qwen_runtime_bundle as b

DATA = Path(__file__).resolve().parent / "locks"


class Tests(unittest.TestCase):
    def test_real_metadata_shapes_and_exact_offline_locks(self):
        for kind, files in [("asr", 96), ("tts", 89)]:
            p = DATA / f"windows-cp313-{kind}-wheel-candidates.json"
            m = b.read_manifest(p, b.digest(p))
            lock = b.wheel_lock(m)
            self.assertEqual(len(lock.splitlines()), files)
            self.assertNotIn("https://", lock)
            self.assertIn("torch==2.11.0+cpu --hash=sha256:", lock)
            self.assertIn("sox==1.5.0 --hash=sha256:", lock)

    def test_rejects_size_hash_and_excess(self):
        good = hashlib.sha256(b"valid").hexdigest()
        with tempfile.TemporaryDirectory() as tmp:
            for i, blob in enumerate([b"short"[:-1], b"validtoo", b"bogus"]):
                with self.assertRaises(ValueError):
                    b.transfer(io.BytesIO(blob), Path(tmp)/str(i), 5, good)
            b.transfer(io.BytesIO(b"valid"), Path(tmp)/"ok", 5, good)

    def test_malicious_origin_and_redirect_fails(self):
        wheel = "good-1-py3-none-any.whl"
        for bad in ["http://files.pythonhosted.org/" + wheel, "https://files.pythonhosted.org.evil/" + wheel,
                    "https://x@files.pythonhosted.org/" + wheel, "https://files.pythonhosted.org:444/" + wheel,
                    "https://files.pythonhosted.org/../" + wheel, "https://files.pythonhosted.org/%2e%2e/" + wheel,
                    "https://files.pythonhosted.org/" + wheel + "?token=secret"]:
            with self.assertRaises(ValueError):
                b.StrictRedirect(wheel, {"files.pythonhosted.org"}).redirect_request(None,None,302,None,None,bad)

    def test_rejected_manifest_mutations_even_if_digest_recomputed(self):
        p = DATA/"windows-cp313-tts-wheel-candidates.json"
        m = json.loads(p.read_bytes())
        def url(x): x["assets"][0]["url"]="https://evil.invalid/"+x["assets"][0]["filename"]
        def duplicate(x): x["assets"].append(x["assets"][0])
        def collision(x): x["assets"][0]["filename"]="../source.whl"
        def missing_sox(x): x["assets"]=[a for a in x["assets"] if a["project"]!="sox"]
        with tempfile.TemporaryDirectory() as tmp:
            f=Path(tmp)/"metadata.json"
            for edit in (url,duplicate,collision,missing_sox):
                modified=copy.deepcopy(m)
                edit(modified)
                f.write_text(json.dumps(modified))
                with self.assertRaises(ValueError): b.read_manifest(f,b.digest(f))
            f.write_bytes(p.read_bytes())
            with self.assertRaises(ValueError): b.read_manifest(f,"0"*64)

    def test_local_sox_hash_verified_without_network(self):
        f=Path("/tmp/soulbot-qwen-runtime-audit/wheels")/b.SOX[0]
        item=dict(project="sox",filename=b.SOX[0],bytes=b.SOX[1],sha256=b.SOX[2])
        with tempfile.TemporaryDirectory() as tmp, patch.object(b.urllib.request,"build_opener", side_effect=AssertionError("no network")):
            b.materialize(item,Path(tmp),f)
            self.assertEqual(b.digest(Path(tmp)/f.name),b.SOX[2])

    def test_deterministic_bundle_rejects_stage_tampering(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            stage=root/"stage"
            stage.mkdir()
            f=stage/"python.exe"
            f.write_bytes(b"fixture only")
            manifest=stage/"runtime-manifest.json"
            manifest.write_text(json.dumps({"files":[dict(path=f.name,bytes=12,sha256=b.digest(f))]}))
            one,two=root/"one.zip",root/"two.zip"
            b.bundle(stage,one)
            b.bundle(stage,two)
            self.assertEqual(b.digest(one),b.digest(two))
            with zipfile.ZipFile(one) as z:
                self.assertEqual(z.read("python.exe"),b"fixture only")
            f.write_bytes(b"tampered")
            with self.assertRaises(ValueError): b.bundle(stage,root/"tampered.zip")

if __name__=="__main__":
    unittest.main()
