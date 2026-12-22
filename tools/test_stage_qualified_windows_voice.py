import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec=importlib.util.spec_from_file_location("stage_voice", Path(__file__).with_name("stage-qualified-windows-voice.py"))
stage=importlib.util.module_from_spec(spec);spec.loader.exec_module(stage)


class StageTests(unittest.TestCase):
    def manifest(self,root,names,extra):
        files=[]
        for name in sorted(names):
            target=root/name;target.parent.mkdir(parents=True,exist_ok=True);target.write_bytes(name.encode())
            files.append(dict(path=name,bytes=target.stat().st_size,sha256=stage.digest(target)))
        path=root/'inventory.json';path.write_text(json.dumps({**extra,'files':files}));return path,stage.digest(path)

    def test_isolated_native_trees_and_hash_mismatch(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);cpu=root/'cpu';cpu.mkdir();gpu=root/'gpu';gpu.mkdir()
            common=dict(schemaVersion=1,target='x86_64-pc-windows-msvc',qwenCommit=stage.QWEN,ggmlCommit=stage.GGML)
            cm,cs=self.manifest(cpu,stage.CPU_FILES,{**common,'kind':'cpu'})
            gm,gs=self.manifest(gpu,stage.GPU_FILES,{**common,'kind':'vulkan'})
            stage.native_stage(cpu,cm,cs,root/'out/engines/qwentts','cpu')
            stage.native_stage(gpu,gm,gs,root/'out/engines/qwentts-vulkan','vulkan')
            self.assertFalse((root/'out/engines/qwentts/ggml-vulkan.dll').exists())
            self.assertTrue((root/'out/engines/qwentts-vulkan/ggml-vulkan.dll').exists())
            (cpu/'qwen.dll').write_bytes(b'tampered')
            with self.assertRaises(ValueError): stage.native_stage(cpu,cm,cs,root/'other','cpu')

    def test_asr_copies_only_pinned_manifest_entries(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);src=root/'src';src.mkdir()
            m,sha=self.manifest(src,{'python.exe','qwen_speech_worker.py','packages/lib.dll'},dict(schemaVersion=1,target='x86_64-pc-windows-msvc',provider='qwen-asr',device='cpu',python='python.exe',script='qwen_speech_worker.py'))
            m.rename(src/'runtime-manifest.json');(src/'not-in-inventory').write_text('ignored')
            stage.asr_stage(src,sha,root/'out')
            self.assertEqual(stage.digest(root/'out/runtime-manifest.json'),sha)
            self.assertFalse((root/'out/not-in-inventory').exists())
            with self.assertRaises(ValueError):stage.asr_stage(src,'0'*64,root/'bad')


if __name__=='__main__':unittest.main()
