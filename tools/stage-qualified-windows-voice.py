#!/usr/bin/env python3
"""Copy reviewed Qwen runtime files into an isolated Windows release resource tree.

This is staging only: it does not qualify inference, install dependencies, sign
or publish a release. Feed only manifest pins recorded from the exact binaries
that passed native qualification. Source/redistribution notices remain required.
"""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import shutil
import stat
import tempfile

QWEN = "f7e9ad57e01b2fb6a3f55785d683e09a19cc0153"
GGML = "9b044a1dabb929ba14444fab3fdff5ddebe067ee"
CPU_FILES = {"soulbot-qwentts-sidecar.exe", "qwen.dll", "ggml.dll", "ggml-base.dll", "ggml-cpu.dll"}
GPU_FILES = CPU_FILES | {"ggml-vulkan.dll"}
REDIST = {"msvcp140.dll", "msvcp140_1.dll", "msvcp140_2.dll", "vcruntime140.dll", "vcruntime140_1.dll", "vcomp140.dll"}
MAX_NATIVE_BYTES = 100 * 1024**2
MAX_ASR_BYTES = 2 * 1024**3


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def safe_file(path):
    for component in [path, *path.parents]:
        info=component.lstat()
        if component.is_symlink() or getattr(info,"st_file_attributes",0)&0x400:
            raise ValueError(f"Redirected path: {component}")
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"Not a regular file: {path}")


def unique(items):
    result = {}
    for k,v in items:
        if k in result: raise ValueError("Duplicate manifest key.")
        result[k]=v
    return result


def read_manifest(path, expected):
    safe_file(path)
    if path.stat().st_size>12*1024**2 or digest(path)!=expected:
        raise ValueError("Manifest hash/size mismatch.")
    return json.loads(path.read_bytes(),object_pairs_hook=unique)


def copy_verified(source, target, records, maximum):
    total=0; seen=set()
    for entry in records:
        if set(entry)!={"path","bytes","sha256"}: raise ValueError("Unexpected inventory entry.")
        name=entry["path"]; path=PurePosixPath(name)
        if not path.parts or path.is_absolute() or any(p in (".","..") or "\\" in p or ":" in p or p.endswith(("."," ")) for p in path.parts):
            raise ValueError("Unsafe relative inventory path.")
        if name != path.as_posix() or name.casefold() in seen: raise ValueError("Duplicate or ambiguous path.")
        seen.add(name.casefold())
        n=entry["bytes"]
        if type(n) is not int or n<0: raise ValueError("Bad inventory size.")
        total+=n
        if total>maximum: raise ValueError("Input exceeds stage size cap.")
        original=source.joinpath(*path.parts); safe_file(original)
        if original.stat().st_size!=n or digest(original)!=entry["sha256"]:raise ValueError(f"Artifact mismatch: {name}")
        destination=target.joinpath(*path.parts);destination.parent.mkdir(parents=True,exist_ok=True)
        with original.open("rb") as i,destination.open("xb") as o:shutil.copyfileobj(i,o,1<<20)
        if digest(destination)!=entry["sha256"]:raise ValueError("Copied artifact failed integrity check.")
    return total


def native_stage(source, manifest, sha, dest, kind):
    data=read_manifest(manifest,sha)
    if data.get("schemaVersion")!=1 or data.get("target")!="x86_64-pc-windows-msvc" or data.get("kind")!=kind or data.get("qwenCommit")!=QWEN or data.get("ggmlCommit")!=GGML:
        raise ValueError("Unexpected pinned native build provenance.")
    required=GPU_FILES if kind=="vulkan" else CPU_FILES
    names={f["path"] for f in data["files"]}
    if not required<=names or names-(required|REDIST):raise ValueError("Missing or unexpected native runtime DLLs/executables.")
    # Notices and source provenance are independent release gates. They must
    # be provided explicitly to the final installer/distribution build.
    return copy_verified(source,dest,data["files"],MAX_NATIVE_BYTES)


def asr_stage(source, sha, dest):
    path=source/"runtime-manifest.json";data=read_manifest(path,sha)
    if data.get("schemaVersion")!=1 or data.get("target")!="x86_64-pc-windows-msvc" or data.get("provider")!="qwen-asr" or data.get("device")!="cpu" or data.get("python")!="python.exe" or data.get("script")!="qwen_speech_worker.py":
        raise ValueError("Unexpected ASR runtime manifest.")
    total=copy_verified(source,dest,data["files"],MAX_ASR_BYTES)
    shutil.copyfile(path,dest/"runtime-manifest.json")
    if digest(dest/"runtime-manifest.json")!=sha: raise ValueError("Copied manifest hash mismatch.")
    return total


def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("cpu-dir","cpu-manifest","asr-dir","output"):
        p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--cpu-manifest-sha256",required=True);p.add_argument("--asr-manifest-sha256",required=True)
    p.add_argument("--vulkan-dir",type=Path);p.add_argument("--vulkan-manifest",type=Path);p.add_argument("--vulkan-manifest-sha256")
    a=p.parse_args()
    if bool(a.vulkan_dir)!=bool(a.vulkan_manifest) or bool(a.vulkan_dir)!=bool(a.vulkan_manifest_sha256):p.error("Supply Vulkan directory, manifest and pin together.")
    out=a.output.absolute()
    if out.exists() or out.is_symlink():p.error("Choose a fresh staging directory.")
    with tempfile.TemporaryDirectory(dir=out.parent,prefix=".voice-resources-") as temp:
        root=Path(temp)/"resources";root.mkdir()
        total=native_stage(a.cpu_dir.absolute(),a.cpu_manifest.absolute(),a.cpu_manifest_sha256,root/"engines/qwentts","cpu")
        if a.vulkan_dir:total+=native_stage(a.vulkan_dir.absolute(),a.vulkan_manifest.absolute(),a.vulkan_manifest_sha256,root/"engines/qwentts-vulkan","vulkan")
        total+=asr_stage(a.asr_dir.absolute(),a.asr_manifest_sha256,root/"qwen/qwen-asr/cpu")
        if out.exists() or out.is_symlink():raise ValueError("Output became occupied.")
        root.rename(out)
    print(f"Staged {total} verified runtime bytes in {out}; no models, installation or publication.")

if __name__=="__main__":main()
