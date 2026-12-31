#!/usr/bin/env python3
"""Stage pinned ggml Windows binaries without installing or running them."""

import argparse
import hashlib
import shutil
import tempfile
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

ARCHIVES = (
    ("whisper", "whisper.cpp", "b5907", "whisper-bin-x64.zip",
     "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
     "whisper-cli.exe"),
    ("llama", "llama.cpp", "b13171", "llama-b13171-bin-win-cpu-x64.zip",
     "5d91f747a77f5418ba825ec7f6b7a51c31fdbada720a51ad6ba3c3982525fbef",
     "llama-server.exe"),
)
ASR_CPU_ARCHIVE = ("llama-asr", "llama.cpp", "b13638", "llama-b13638-bin-win-cpu-x64.zip",
     "a95433848762a7c73f20f34df741c4b537e4b4b64b7807c09fd927f0ff731079", "llama-server.exe")
ASR_VULKAN_ARCHIVE = ("llama-asr-vulkan", "llama.cpp", "b13638", "llama-b13638-bin-win-vulkan-x64.zip",
     "3fcf65cb3fcf67e4d8f5aef195891af0b5f789bd2da34deddda16f36cd773b05", "llama-server.exe")
VULKAN_ARCHIVE = ("llama-vulkan", "llama.cpp", "b13171", "llama-b13171-bin-win-vulkan-x64.zip",
     "71436f810fce3195ce5f90603184cc14da31f5401c60d1624ef8c723ff74a0cd", "llama-server.exe")
MAX_ZIP = 160 * 1024**2
MAX_UNPACKED = 512 * 1024**2


def fetch(url, archive, expected):
    digest = hashlib.sha256()
    received = 0
    with urllib.request.urlopen(url, timeout=30) as source, archive.open("xb") as target:
        if not source.geturl().startswith("https://"):
            raise ValueError("Upstream redirected to a non-HTTPS URL")
        for chunk in iter(lambda: source.read(1024**2), b""):
            received += len(chunk)
            if received > MAX_ZIP:
                raise ValueError("Upstream archive exceeds the download limit")
            digest.update(chunk)
            target.write(chunk)
    if digest.hexdigest() != expected:
        raise ValueError(f"SHA-256 mismatch: {url}")


def unpack(archive, target, binary):
    found = []
    seen = set()
    with zipfile.ZipFile(archive) as z:
        entries = z.infolist()
        if len(entries) > 1024 or sum(i.file_size for i in entries) > MAX_UNPACKED:
            raise ValueError("Archive exceeds extraction bounds")
        for entry in entries:
            relative = PurePosixPath(entry.filename)
            if (not relative.parts or relative.is_absolute() or
                any(p in {".", ".."} or "\\" in p or ":" in p or
                    p.endswith((".", " ")) or PurePosixPath(p).name != p
                    for p in relative.parts) or
                    (entry.external_attr >> 16) & 0o170000 == 0o120000):
                raise ValueError(f"Unsafe archive member: {entry.filename!r}")
            key = str(relative).casefold()
            if key in seen:
                raise ValueError(f"Duplicate archive member: {entry.filename!r}")
            seen.add(key)
            filepath = target.joinpath(*relative.parts)
            if entry.is_dir():
                filepath.mkdir(parents=True, exist_ok=True)
            else:
                filepath.parent.mkdir(parents=True, exist_ok=True)
                with z.open(entry) as source, filepath.open("xb") as output:
                    shutil.copyfileobj(source, output, length=1024**2)
                if filepath.name.casefold() == binary:
                    found.append(filepath.relative_to(target))
    if len(found) != 1:
        raise ValueError(f"Expected exactly one {binary}; got {len(found)}")
    return found[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="new directory under an existing directory")
    parser.add_argument("--vulkan", action="store_true", help="Stage the optional pinned official GPU runtime in addition to the CPU fallback.")
    args = parser.parse_args()
    requested = args.destination.absolute()
    dest = requested.parent.resolve(strict=True) / requested.name
    if dest.exists() or dest.is_symlink():
        parser.error("destination already exists; choose a fresh directory")
    with tempfile.TemporaryDirectory(prefix=".engines-", dir=dest.parent) as tmp:
        work = Path(tmp)
        staged = work / "staged"
        paths = []
        for slug, project, tag, asset, expected, binary in ARCHIVES + (ASR_CPU_ARCHIVE,) + ((VULKAN_ARCHIVE,ASR_VULKAN_ARCHIVE) if args.vulkan else ()):
            source = f"https://github.com/ggml-org/{project}/releases/download/{tag}/{asset}"
            archive = work / asset
            fetch(source, archive, expected)
            location = unpack(archive, staged / slug, binary)
            paths.append((slug.upper(), location))
        # Reserve the destination, never replacing an existing name.
        dest.mkdir()
        for key, path in paths:
            slug = key.lower()
            (staged / slug).rename(dest / slug)
            print(f"SOULBOT_{key}_BIN={dest / slug / path}")
    print("Piper is not staged here. Use the pinned libpiper source build in the release notes.")


if __name__ == "__main__":
    main()
