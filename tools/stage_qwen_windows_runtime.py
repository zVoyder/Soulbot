#!/usr/bin/env python3
"""Release-builder only: stage an optional managed, offline Windows speech runtime."""

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

PINNED = {
    "qwen-asr": {"qwen-asr": "0.0.6", "transformers": "4.57.6"},
    "qwen-tts": {"qwen-tts": "0.1.1", "transformers": "4.57.3"},
}
ALLOWED_LOCK = re.compile(r"([a-zA-Z0-9_-]+)==([a-zA-Z0-9.+!_-]+) --hash=sha256:([a-fA-F0-9]{64})\Z")
DIGEST = re.compile(r"[a-fA-F0-9]{64}\Z")
WINDOWS_NAMES = {"con", "prn", "aux", "nul"} | {f"{p}{i}" for p in ("com", "lpt") for i in range(1, 10)}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


EXACT_RUNTIME_PATHS = {
    "packages/sklearn/.libs",
    "packages/sklearn/.libs/msvcp140.dll",
    "packages/sklearn/.libs/vcomp140.dll",
    "packages/setuptools/script (dev).tmpl",
    "packages/setuptools/_vendor/.lock",
    "packages/setuptools/_vendor/jaraco/text/Lorem ipsum.txt",
    "packages/setuptools/command/launcher manifest.xml",
}

def safe_relative(name):
    if name in EXACT_RUNTIME_PATHS:
        return True
    parts = name.split("/")
    return (
        1 <= len(parts) <= 16 and len(name) <= 512 and not name.startswith("/")
        and all(
            1 <= len(part) <= 128
            and not part.startswith(".") and not part.endswith(".")
            and re.fullmatch(r"[A-Za-z0-9._+-]+", part)
            and part.split(".")[0].casefold() not in WINDOWS_NAMES
            for part in parts
        )
    )


def check_lock(lock, provider, device):
    locked = {}
    for line in lock.read_text("utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        match = ALLOWED_LOCK.fullmatch(line)
        if not match:
            raise ValueError("Expected one exact hash-pinned distribution per lock line; no URLs or pip options.")
        name, version, _ = match.groups()
        name = re.sub(r"[-_.]+", "-", name.lower())
        if name in locked:
            raise ValueError("Duplicate runtime dependency in lock.")
        locked[name] = version
    for name, version in PINNED[provider].items():
        if locked.get(name) != version:
            raise ValueError(f"Expected {name}=={version} in the isolated {provider} lock.")
    opposite = "qwen-asr" if provider == "qwen-tts" else "qwen-tts"
    if opposite in locked or not all(name in locked for name in ("torch", "numpy", "sox")):
        raise ValueError("The lock mixes ASR/TTS or is missing required runtime components.")
    if provider == "qwen-tts" and locked.get("torchaudio") != locked["torch"]:
        raise ValueError("TTS requires a torchaudio wheel matching the exact Torch version.")
    if device == "cpu" and "+cpu" not in locked["torch"]:
        raise ValueError("Use an explicit official Windows CPU Torch wheel in this profile.")
    return locked


def extract_python(archive, output, expected_sha):
    if not DIGEST.fullmatch(expected_sha) or digest(archive) != expected_sha.lower():
        raise ValueError("Python embeddable archive checksum mismatch.")
    seen = set()
    with zipfile.ZipFile(archive) as z:
        if sum(i.file_size for i in z.infolist()) > 50_000_000 or len(z.infolist()) > 128:
            raise ValueError("Unexpected embeddable archive size or layout.")
        for item in z.infolist():
            name = item.filename.rstrip("/")
            normalized = name.casefold()
            if not safe_relative(name) or normalized in seen or (item.external_attr >> 16) & 0o170000 == 0o120000:
                raise ValueError("Unsafe runtime archive entry.")
            seen.add(normalized)
            path = output.joinpath(*PurePosixPath(name).parts)
            if item.is_dir():
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                with z.open(item) as source, path.open("xb") as destination:
                    shutil.copyfileobj(source, destination)
    if not (output / "python.exe").is_file() or not (output / "python313.zip").is_file():
        raise ValueError("Expected official CPython 3.13 Windows x64 embeddable files.")


def install_wheels(wheelhouse, lock, target):
    help_env = {"PIP_CONFIG_FILE": os.devnull, "PIP_DISABLE_PIP_VERSION_CHECK": "1", "PIP_NO_INDEX": "1"}
    for key in ("SystemRoot", "WINDIR", "TMP", "TEMP", "TMPDIR"):
        if key in os.environ:
            help_env[key] = os.environ[key]
    subprocess.run([
        sys.executable, "-I", "-m", "pip", "--disable-pip-version-check", "install",
        "--no-index", "--find-links", str(wheelhouse), "--require-hashes", "--no-compile",
        "--only-binary", ":all:", "--no-deps", "--target", str(target),
        "--platform", "win_amd64", "--python-version", "3.13", "--implementation", "cp", "--abi", "cp313",
        "-r", str(lock),
    ], env=help_env, check=True, timeout=900)


def remove_documented_tooling_only(root):
    files = [
        "packages/scipy/io/tests/data/Transparent Busy.ani",
        "packages/numpy/f2py/tests/src/assumed_shape/.f2py_f2cmap",
        "packages/numpy/f2py/tests/src/f2cmap/.f2py_f2cmap",
        "packages/gradio/.dockerignore",
        "packages/gradio/templates/node/build/node_modules/.package-lock.json",
        "packages/gradio/templates/node/build/node_modules/http-proxy/.auto-changelog",
        "packages/gradio/templates/node/build/node_modules/http-proxy/.gitattributes",
        "packages/gradio/templates/node/build/node_modules/requires-port/.npmignore",
        "packages/gradio/templates/node/build/node_modules/requires-port/.travis.yml",
    ]
    removed = []
    for rel in files:
        f = root / rel
        if f.is_symlink():
            raise ValueError("Unexpected symlink at audited discard path.")
        if f.is_file():
            f.unlink()
            removed.append(rel)
    for package in ("fastapi", "typer"):
        tools = root / "packages" / package / ".agents"
        if tools.exists() or tools.is_symlink():
            if tools.is_symlink() or not tools.is_dir():
                raise ValueError("Unexpected package tooling directory.")
            for f in sorted(tools.rglob("*")):
                if f.is_symlink() or (f.is_file() and f.suffix not in {".json", ".md"}):
                    raise ValueError("Unexpected dependency content under tooling directory.")
                if f.is_file():
                    removed.append(f.relative_to(root).as_posix())
            shutil.rmtree(tools)
    if removed:
        (root / "audited-omissions.json").write_text(json.dumps(sorted(removed), indent=2) + "\n", encoding="ascii")


def write_manifest(root, provider, device):
    file_list = []
    seen = set()
    for path in sorted(root.rglob("*")):
        rel = path.relative_to(root).as_posix()
        key = rel.casefold()
        if not safe_relative(rel) or path.is_symlink() or key in seen:
            raise ValueError(f"Unsafe path in runtime output: {rel}")
        seen.add(key)
        if path.is_file():
            file_list.append({"path": rel, "bytes": path.stat().st_size, "sha256": digest(path)})
        elif not path.is_dir():
            raise ValueError("Runtime contains a non-regular file.")
    manifest = root / "runtime-manifest.json"
    manifest.write_text(json.dumps({
        "schemaVersion": 1, "target": "x86_64-pc-windows-msvc",
        "provider": provider, "device": device, "python": "python.exe",
        "script": "qwen_speech_worker.py", "files": file_list,
    }, indent=2) + "\n", encoding="utf-8", newline="\n")
    return digest(manifest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--provider", choices=sorted(PINNED), required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), required=True)
    parser.add_argument("--python-zip", type=Path, required=True)
    parser.add_argument("--python-sha256", required=True)
    parser.add_argument("--wheelhouse", type=Path, required=True)
    parser.add_argument("--lock", type=Path, required=True)
    parser.add_argument("--destination", type=Path, required=True)
    args = parser.parse_args()
    dest = args.destination.absolute()
    if dest.exists() or dest.is_symlink() or not dest.parent.is_dir():
        parser.error("Destination must be a new directory under an existing build workspace.")
    factory = Path(__file__).resolve().parent
    check_lock(args.lock, args.provider, args.device)
    with tempfile.TemporaryDirectory(prefix=".qwen-stage-", dir=dest.parent) as stage:
        root = Path(stage).resolve() / "runtime"
        root.mkdir()
        extract_python(args.python_zip, root, args.python_sha256)
        install_wheels(args.wheelhouse.resolve(), args.lock.resolve(), root / "packages")
        # Isolated CPython import roots. No global site directories, PYTHONPATH or
        # sitecustomize activation. Wheels needing a native startup probe must
        # pass the clean Windows dependency check before trusting this manifest.
        (root / "python313._pth").write_text("python313.zip\n.\npackages\n", encoding="ascii")
        shutil.copyfile(factory / "qwen_speech_worker.py", root / "qwen_speech_worker.py")
        remove_documented_tooling_only(root)
        lock_sha = write_manifest(root, args.provider, args.device)
        if dest.exists() or dest.is_symlink():
            raise ValueError("Destination became occupied.")
        root.rename(dest)
    print(f"Prepared candidate manifest sha256={lock_sha}; not trusted until Windows offline import/inference passes.")


if __name__ == "__main__":
    main()
