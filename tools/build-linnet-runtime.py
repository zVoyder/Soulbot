#!/usr/bin/env python3
"""Build a private stdio Linnet runtime from a pinned, local upstream archive.

Does not fetch anything, install the app, bundle weights, or qualify Windows.
Use only the exact binary that passes audio, timing and cancellation QA.
"""
import argparse
import hashlib
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
UPSTREAM_SHA = "29ea2e453c2d0e06e8ca48db335f9d029258ad2e2143577241ab783457d2fe34"
UPSTREAM_TOP = "LinnetTTS-0.3.0"
def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file,"sha256").hexdigest()
def unpack(archive, target):
    if archive.stat().st_size>8*1024**2 or sha(archive)!=UPSTREAM_SHA:
        raise ValueError("Unrecognized upstream source archive")
    total=0;seen=set()
    with tarfile.open(archive, "r:gz") as source:
        for index,member in enumerate(source):
            path=PurePosixPath(member.name)
            if index>10000 or not path.parts or path.parts[0]!=UPSTREAM_TOP or path.is_absolute() or any(
                p in (".","..") or "\\" in p or ":" in p or p.endswith((".", " ")) for p in path.parts
            ) or not (member.isfile() or member.isdir()):
                raise ValueError("Unsafe upstream archive entry")
            # Only the required runtime source and redistribution notices.
            if len(path.parts)<2 or path.parts[1] not in ("runtime","LICENSE","NOTICE"):
                continue
            key=str(path).casefold()
            if key in seen: raise ValueError("Duplicate upstream archive entry")
            seen.add(key);total+=member.size
            if total>32*1024**2:raise ValueError("Upstream source exceeds extraction budget")
            dest=target.joinpath(*path.parts)
            if member.isdir():dest.mkdir(parents=True,exist_ok=True)
            else:
                dest.parent.mkdir(parents=True,exist_ok=True)
                with source.extractfile(member) as a,dest.open("xb") as b:shutil.copyfileobj(a,b)
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive",type=Path);parser.add_argument("stage",type=Path)
    parser.add_argument("--offline",action="store_true")
    args=parser.parse_args()
    stage=args.stage.absolute()
    if stage.exists() or stage.is_symlink():raise ValueError("Use a new staging directory")
    with tempfile.TemporaryDirectory(prefix="soulbot-linnet-") as tmp:
        tmp=Path(tmp);unpack(args.archive.resolve(strict=True),tmp)
        upstream=tmp/UPSTREAM_TOP
        runtime=upstream/"runtime"
        shutil.copyfile(ROOT/"engines/linnet/Cargo.lock",runtime/"Cargo.lock")
        shutil.copyfile(ROOT/"engines/linnet/soulbot_linnet.rs",runtime/"linnet-tts/examples/soulbot_linnet.rs")
        cmd=["cargo","build","--locked","--release","--example","soulbot_linnet"]
        if args.offline:cmd.append("--offline")
        subprocess.run(cmd,cwd=runtime,check=True)
        suffix=".exe" if __import__("os").name=="nt" else ""
        binary=runtime/"target/release/examples"/("soulbot_linnet"+suffix)
        stage.mkdir(parents=True)
        dest=stage/("soulbot-linnet"+suffix)
        shutil.copy2(binary,dest)
        for notice in ("LICENSE","NOTICE"):
            shutil.copyfile(upstream/notice,stage/notice)
        print(f"Built {dest} SHA256={sha(dest)}; qualification still required")
if __name__=="__main__":main()
