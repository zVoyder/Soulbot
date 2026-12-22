#!/usr/bin/env python3
"""Release-builder only: materialize a reviewed Windows CPU Qwen candidate."""
import argparse
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
import zipfile

TARGET = "x86_64-pc-windows-msvc"
PROVIDERS = {"qwen-asr", "qwen-tts"}
PYTHON_SHA = "90b4e5b9898b72d744650524bff92377c367f44bd5fbd09e3148656c080ad907"
PYTHON_SIZE = 10_964_839
HEX = re.compile(r"[0-9a-f]{64}\Z")
NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*\Z")
VERSION = re.compile(r"[0-9][0-9A-Za-z.+!_]*\Z")
WHEEL = re.compile(r"[0-9A-Za-z_+.-]{1,180}\.whl\Z")
SOX = ("sox-1.5.0-py3-none-any.whl", 40_128, "334a51501f6a26c97392b26e78cc28dab6b2439a9606c73bd5b94dcfae977a77")
TORCH = {"torch": "ed70d4a4fc9f8b826c02fa1a9800a83820fb2fa6ae607680b53390f9ef394d85", "torchaudio": "fa0c22f58f60c3537b7d28ed2501e0995acb2a65d9af2708f21edaad67186cd8"}
HOSTS = {"files.pythonhosted.org", "download-r2.pytorch.org", "download.pytorch.org"}
MAX_ASSET = 512 * 1024**2
MAX_TOTAL = 2 * 1024**3


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def safe_url(url, filename, hosts):
    try:
        p = urllib.parse.urlsplit(url)
        return (p.scheme == "https" and p.hostname in hosts and p.port in {None, 443}
                and p.username is None and p.password is None and not p.query and not p.fragment
                and all(x not in {"", ".", ".."} and re.fullmatch(r"[A-Za-z0-9+._-]+", x)
                        for x in urllib.parse.unquote(p.path).split("/")[1:])
                and urllib.parse.unquote(p.path).rsplit("/", 1)[-1] == filename)
    except ValueError:
        return False


def unique_dict(items):
    out = {}
    for k, v in items:
        if k in out:
            raise ValueError("Duplicate metadata key.")
        out[k] = v
    return out


def read_manifest(path, sha):
    if not HEX.fullmatch(sha) or path.stat().st_size > 2 * 1024**2:
        raise ValueError("Untrusted metadata pin or size.")
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != sha:
        raise ValueError("Exact wheel metadata pin mismatch.")
    m = json.loads(raw, object_pairs_hook=unique_dict)
    if set(m) != {"schemaVersion", "target", "abi", "provider", "testedNative", "assets"}:
        raise ValueError("Unexpected metadata fields.")
    if m["schemaVersion"] != 1 or m["target"] != TARGET or m["abi"] != "cp313" or m["provider"] not in PROVIDERS:
        raise ValueError("Metadata target/provider mismatch.")
    assets = m["assets"]
    if not isinstance(assets, list) or not 1 <= len(assets) <= 128:
        raise ValueError("Invalid wheel count.")
    seen, files = set(), set()
    for item in assets:
        n, f, b, h = (item[k] for k in ("project", "filename", "bytes", "sha256"))
        if not NAME.fullmatch(n) or not WHEEL.fullmatch(f) or type(b) is not int or not 0 < b <= MAX_ASSET or not HEX.fullmatch(h):
            raise ValueError("Invalid wheel identity.")
        if n in seen or f.casefold() in files:
            raise ValueError("Duplicate wheel.")
        seen.add(n)
        files.add(f.casefold())
        if n == "sox":
            if set(item) != {"project", "version", "filename", "bytes", "sha256", "sourceBuildRequired"} or item["sourceBuildRequired"] is not True or (f, b, h) != SOX or item["version"] != "1.5.0":
                raise ValueError("Invalid audited local SoX pin.")
        elif n in TORCH:
            if set(item) != {"project", "url", "filename", "bytes", "sha256"} or h != TORCH[n] or f != f"{n}-2.11.0+cpu-cp313-cp313-win_amd64.whl" or not safe_url(item["url"], f, HOSTS - {"files.pythonhosted.org"}):
                raise ValueError("Expected exact official CPU Torch wheel.")
            item["version"] = "2.11.0+cpu"
        elif set(item) != {"project", "version", "url", "filename", "bytes", "sha256"} or not VERSION.fullmatch(item["version"]) or not safe_url(item["url"], f, {"files.pythonhosted.org"}):
            raise ValueError("Expected one hash-pinned PyPI wheel.")
        if not f.startswith(f"{n.replace('-', '_')}-{item['version']}-"):
            raise ValueError("Wheel identity differs from the pinned lock.")
    if sum(a["bytes"] for a in assets) > MAX_TOTAL or not {"sox", "torch", "torchaudio", m["provider"]} <= seen or (PROVIDERS - {m["provider"]}) & seen:
        raise ValueError("Incomplete or oversized isolated runtime.")
    return m


class StrictRedirect(urllib.request.HTTPRedirectHandler):
    def __init__(self, filename, hosts):
        self.filename, self.hosts = filename, hosts

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not safe_url(newurl, self.filename, self.hosts):
            raise ValueError("Unapproved wheel redirect.")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def transfer(reader, temp, length, sha):
    hasher, size = hashlib.sha256(), 0
    with temp.open("xb") as dst:
        while True:
            block = reader.read(min(1 << 20, length - size + 1))
            if not block:
                break
            size += len(block)
            if size > length:
                raise ValueError("Pinned wheel is larger than expected.")
            hasher.update(block)
            dst.write(block)
    if size != length or hasher.hexdigest() != sha:
        raise ValueError("Pinned wheel size or checksum mismatch.")


def materialize(item, out, sox, offline_cache=None):
    f, n, size, sha = (item[k] for k in ("filename", "project", "bytes", "sha256"))
    dst = out / f
    local = sox if n == "sox" else (offline_cache / f if offline_cache else None)
    if local is not None and (n == "sox" or local.exists()):
        if local.is_symlink() or not local.is_file():
            raise ValueError("A local pinned wheel must be a regular file.")
        with local.open("rb") as source:
            transfer(source, dst, size, sha)
        return
    hosts = HOSTS - {"files.pythonhosted.org"} if n in TORCH else {"files.pythonhosted.org"}
    opener = urllib.request.build_opener(StrictRedirect(f, hosts))
    req = urllib.request.Request(item["url"], headers={"Accept-Encoding": "identity", "User-Agent": "Soulbot release builder"})
    with opener.open(req, timeout=30) as response:
        if response.status != 200 or not safe_url(response.url, f, hosts) or response.headers.get("Content-Encoding", "identity") != "identity":
            raise ValueError(f"Unexpected response for {f}.")
        declared = response.headers.get("Content-Length")
        if declared is not None and int(declared) != size:
            raise ValueError(f"Unexpected server content size for {f}.")
        transfer(response, dst, size, sha)


def acquire(item, out, sox, cache, cache_downloads=False):
    f = item["filename"]
    for attempt in range(3):
        try:
            materialize(item, out, sox, cache)
            break
        except (urllib.error.URLError, TimeoutError, ConnectionError):
            # Only discard the builder-owned partial path, never a cache input.
            (out / f).unlink(missing_ok=True)
            if attempt == 2:
                raise
            time.sleep(1 + attempt)
    path = out / f
    if cache_downloads and item["project"] != "sox":
        cached = cache / f
        if not cached.exists():
            try:
                os.link(path, cached)
            except FileExistsError:
                pass
            except OSError:
                # Cache must be in the same workspace/filesystem for atomic hard-link.
                raise ValueError("Could not populate the local verified wheel cache.") from None
    print(f"Verified {f} ({item['bytes']} B)", flush=True)


def wheel_lock(meta):
    return "".join(f"{a['project']}=={a['version']} --hash=sha256:{a['sha256']}\n"
                   for a in sorted(meta["assets"], key=lambda a: a["project"]))


def bundle(staged, out):
    manifest = staged / "runtime-manifest.json"
    m = json.loads(manifest.read_bytes(), object_pairs_hook=unique_dict)
    expected = {x["path"]: x for x in m["files"]}
    if len(expected) != len(m["files"]):
        raise ValueError("Duplicate stage manifest path.")
    observed = set()
    with zipfile.ZipFile(out, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as z:
        for path in sorted(staged.rglob("*")):
            name = path.relative_to(staged).as_posix()
            meta = path.lstat()
            if path.is_symlink() or getattr(meta, "st_file_attributes", 0) & 0x400:
                raise ValueError("Unsafe special runtime entry.")
            if stat.S_ISDIR(meta.st_mode):
                continue
            if not stat.S_ISREG(meta.st_mode):
                raise ValueError("Non-regular runtime file.")
            if name != manifest.name:
                a = expected.get(name)
                if not a or meta.st_size != a["bytes"] or digest(path) != a["sha256"]:
                    raise ValueError("Stage differs from its file manifest.")
                observed.add(name)
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.create_system, info.external_attr = 3, 0o100644 << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            with path.open("rb") as source, z.open(info, "w", force_zip64=meta.st_size >= 2**31) as dest:
                shutil.copyfileobj(source, dest, 1 << 20)
        if observed != expected.keys():
            raise ValueError("Stage is missing declared runtime files.")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("metadata", "python-zip", "sox-wheel", "stage-builder", "output"):
        p.add_argument(f"--{name}", required=True, type=Path)
    p.add_argument("--metadata-sha256", required=True)
    p.add_argument("--wheel-cache", type=Path)
    p.add_argument("--populate-cache", action="store_true")
    p.add_argument("--fetch-only", action="store_true")
    p.add_argument("--retain-runtime", action="store_true", help="Retain the verified uncompressed runtime folder for NSIS bundling.")
    p.add_argument("--runtime-only", action="store_true", help="Retain the verified uncompressed runtime folder without a redundant ZIP.")
    a = p.parse_args()
    meta = read_manifest(a.metadata, a.metadata_sha256)
    if a.python_zip.is_symlink() or a.python_zip.stat().st_size != PYTHON_SIZE or digest(a.python_zip) != PYTHON_SHA:
        raise ValueError("Wrong pinned CPython 3.13.14 x64 embed archive.")
    if a.output.exists() or a.output.is_symlink():
        raise ValueError("Output must be a new directory.")
    if a.populate_cache and (a.wheel_cache is None or a.wheel_cache.is_symlink() or not a.wheel_cache.is_dir()):
        raise ValueError("Cache must be an existing local directory created for this build.")
    with tempfile.TemporaryDirectory(dir=a.output.absolute().parent, prefix=".qwen-candidate-") as tmp:
        stage = Path(tmp)
        wheelhouse = stage / "wheelhouse"
        wheelhouse.mkdir()
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            for _ in pool.map(lambda i: acquire(i, wheelhouse, a.sox_wheel, a.wheel_cache, a.populate_cache), meta["assets"]):
                pass
        lock = stage / "requirements.txt"
        lock.write_text(wheel_lock(meta), encoding="ascii", newline="\n")
        out = stage / "artifacts"
        out.mkdir()
        shutil.copyfile(lock, out / lock.name)
        shutil.copyfile(a.metadata, out / "exact-wheel-metadata.json")
        if a.fetch_only:
            wheelhouse.rename(out / wheelhouse.name)
        else:
            staged = stage / "runtime"
            env = {k: os.environ[k] for k in ("SYSTEMROOT", "SystemRoot", "WINDIR", "TMP", "TMPDIR", "TEMP") if k in os.environ}
            subprocess.run([sys.executable, "-I", str(a.stage_builder.resolve()), "--provider", meta["provider"], "--device", "cpu", "--python-zip", str(a.python_zip.resolve()), "--python-sha256", PYTHON_SHA, "--wheelhouse", str(wheelhouse), "--lock", str(lock), "--destination", str(staged)], env=env, check=True, timeout=1200)
            manifest = out / "runtime-manifest.json"
            shutil.copyfile(staged / manifest.name, manifest)
            recorded = [manifest]
            if not a.runtime_only:
                archive = out / f"{meta['provider']}-windows-x64-cpu-candidate.zip"
                bundle(staged, archive)
                recorded.append(archive)
            if a.retain_runtime or a.runtime_only:
                staged.rename(out / "runtime")
            (out / "SHA256SUMS").write_text("".join(f"{digest(f)}  {f.name}\n" for f in recorded), encoding="ascii")
        if a.output.exists() or a.output.is_symlink():
            raise ValueError("Output became occupied.")
        out.rename(a.output.absolute())
    print(f"Prepared {meta['provider']} candidate at {a.output}; no Windows import/inference claim.")


if __name__ == "__main__":
    main()
