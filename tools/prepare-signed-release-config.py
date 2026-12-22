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
from urllib.parse import urlsplit

HOST = re.compile(r"[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?\Z")
PATH = re.compile(r"/[A-Za-z0-9_./-]*\Z")


def trusted_https(value):
    url = urlsplit(value)
    if (url.scheme != "https" or not HOST.fullmatch(url.netloc)
            or "." not in url.netloc or not PATH.fullmatch(url.path)
            or any(bit in (".", "..") for bit in url.path.split("/"))
            or url.query or url.fragment or value != url.geturl()):
        raise ValueError("Expected a canonical HTTPS origin and path.")
    return url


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
    p.add_argument("--endpoint",required=True,help="Approved HTTPS latest.json endpoint.")
    p.add_argument("--asset-prefix",required=True,help="Approved HTTPS directory for immutable installer assets.")
    p.add_argument("--output",type=Path,required=True,help="Fresh file inside the isolated build directory.")
    a=p.parse_args()
    try:
        endpoint=trusted_https(a.endpoint)
        prefix=trusted_https(a.asset_prefix)
    except ValueError as exc:
        p.error(str(exc))
    if (endpoint.netloc!=prefix.netloc or not endpoint.path.endswith("/latest.json")
            or not prefix.path.endswith("/") or prefix.path=="/"):
        p.error("Manifest and assets must use the same origin and a dedicated asset directory.")
    if a.output.exists() or a.output.is_symlink():p.error("Choose a new output file.")
    key=approved_public_key(a.public_key)
    source=Path(__file__).resolve().parent.parent/'rust-desktop/tauri.qualified-speech.conf.json'
    data=json.loads(source.read_text(encoding="utf-8"))
    data['bundle']['createUpdaterArtifacts']=True
    data['plugins']={'updater':{'pubkey':key,'requireSignedVersion':True,
        'endpoints':[a.endpoint],
        'windows':{'installMode':'passive'}}}
    with a.output.open('x',encoding='utf-8',newline='\n') as f:json.dump(data,f,indent=2);f.write('\n')
    print(f"Created signed release overlay {a.output}; build with SOULBOT_RELEASE_ENDPOINT={a.endpoint} and SOULBOT_RELEASE_ASSET_PREFIX={a.asset_prefix} and protected signing credentials supplied separately.")

if __name__=='__main__':main()
