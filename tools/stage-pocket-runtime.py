#!/usr/bin/env python3
"""Stage exact already-acquired official Pocket TTS Windows runtime; no downloads."""
import argparse
import hashlib
from pathlib import Path
import zipfile
import shutil
import tempfile

ROOT=Path(__file__).resolve().parents[1]
ARCHIVE_SHA="98753041f2e65744b989776f87bccb93f1f574a08afe1890c5427ec94cd6309c"
PREFIX="pocket-tts-3.3.0-x86_64-pc-windows-msvc/"
EXPECTED={
    "LICENSE":(1046,"36516aefdc84c5d5a1e7485425913a22dbda69eb1930c5e84d6ae4972b5194b9"),
    "pocket-tts.exe":(22080000,"813cabfc2f8fc7a4e5310deda6025426b3164610dd9f3c3098a6078e5cc1895a"),
}
def sha(p):
    with p.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive",type=Path);parser.add_argument("stage",type=Path);args=parser.parse_args()
    archive=args.archive.resolve(strict=True);stage=args.stage.absolute()
    if archive.stat().st_size!=7914990 or sha(archive)!=ARCHIVE_SHA:
        raise ValueError("Unrecognized official runtime archive")
    if stage.exists() or stage.is_symlink():raise ValueError("Choose a new staging directory")
    with tempfile.TemporaryDirectory(prefix="soulbot-pocket-",dir=stage.parent) as tmp:
        target=Path(tmp)/"runtime";target.mkdir()
        with zipfile.ZipFile(archive) as z:
            names=z.namelist()
            if len(names)!=3 or set(names)!={PREFIX,*(PREFIX+n for n in EXPECTED)}:raise ValueError("Unexpected ZIP layout")
            for name,(size,digest) in EXPECTED.items():
                entry=z.getinfo(PREFIX+name)
                if entry.file_size!=size or entry.is_dir() or (entry.external_attr>>16)&0o170000==0o120000:raise ValueError("Unexpected ZIP entry")
                with z.open(entry) as src,(target/name).open("xb") as dst:shutil.copyfileobj(src,dst,1024*1024)
                if sha(target/name)!=digest:raise ValueError("Runtime file checksum mismatch")
        shutil.copyfile(ROOT/"engines/pocket-tts/NOTICE",target/"NOTICE")
        target.rename(stage)
        print(f"Verified optional runtime staged at {stage}; no model weights included")
if __name__=="__main__":main()
