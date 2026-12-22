#!/usr/bin/env python3
"""Create a Tauri release overlay from the approved public updater key only.

Private key generation/storage and signing are deliberately separate. Never
supply a private key to this script. This does not publish or install anything.
"""
import argparse
import base64
import json
from pathlib import Path
import re

SEGMENT = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,99}\Z")


def approved_public_key(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size>4096:
        raise ValueError("Invalid updater public-key file.")
    text=path.read_text(encoding="ascii").strip()
    decoded=base64.b64decode(text,validate=True)
    lines=decoded.decode("ascii").splitlines()
    if len(lines)!=2 or not lines[0].lower().startswith("untrusted comment: minisign public key"):
        raise ValueError("Expected the Tauri minisign public key, not a private key.")
    key=base64.b64decode(lines[1],validate=True)
    if len(key)!=42:raise ValueError("Unexpected minisign public key length.")
    return text


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--public-key",type=Path,required=True)
    p.add_argument("--repository",required=True,help="Approved future public distribution owner/repo (no development source).")
    p.add_argument("--output",type=Path,required=True,help="Fresh file inside the isolated build directory.")
    a=p.parse_args()
    bits=a.repository.split("/")
    if len(bits)!=2 or not all(SEGMENT.fullmatch(b) for b in bits):p.error("Invalid GitHub distribution owner/repo.")
    if a.output.exists() or a.output.is_symlink():p.error("Choose a new output file.")
    key=approved_public_key(a.public_key)
    source=Path(__file__).resolve().parent.parent/'rust-desktop/tauri.qualified-speech.conf.json'
    data=json.loads(source.read_text(encoding="utf-8"))
    data['bundle']['createUpdaterArtifacts']=True
    data['plugins']={'updater':{'pubkey':key,'requireSignedVersion':True,
        'endpoints':[f'https://github.com/{a.repository}/releases/latest/download/latest.json'],
        'windows':{'installMode':'passive'}}}
    with a.output.open('x',encoding='utf-8',newline='\n') as f:json.dump(data,f,indent=2);f.write('\n')
    print(f"Created signed release overlay {a.output}; build with SOULBOT_RELEASE_REPOSITORY={a.repository} and protected signing credentials supplied separately.")

if __name__=='__main__':main()
