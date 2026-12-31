"""Prepare the pinned DFN3 source in an OUT-OF-TREE staging directory.
No download, install, execution or modification of the supplied archive.
Python 3.9+; use a fresh staging directory, then cargo build --locked.
"""
import argparse
import hashlib
from pathlib import Path, PurePosixPath
import shutil
import tarfile

SOURCE_SHA = "0f9a219d06c404bc4200f228e7e224f108cbbca04d7227a6de7d2ce974c2f579"
SOURCE_SIZE = 103725322
MODEL_SHA = "c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616"
MODEL_SIZE = 7983136
ROOT = "DeepFilterNet-0.5.6"

def check(path, expected, size):
    if path.stat().st_size != size:
        raise ValueError(f"Incorrect size for {path.name}")
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != expected:
        raise ValueError(f"SHA256 mismatch for {path.name}")

def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"Unexpected upstream patch context: {old}")
    return text.replace(old, new)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("stage", type=Path)
    args = parser.parse_args()
    check(args.archive, SOURCE_SHA, SOURCE_SIZE)
    stage = args.stage.resolve()
    stage.mkdir(parents=True, exist_ok=False)
    with tarfile.open(args.archive, "r:gz") as archive:
        for member in archive:
            parts = PurePosixPath(member.name).parts
            if len(parts) < 2 or parts[0] != ROOT:
                continue
            relative = "/".join(parts[1:])
            if not (relative.startswith("libDF/") or relative in {
                "README.md", "models/DeepFilterNet3_onnx.tar.gz",
            }):
                continue
            if member.isdir():
                continue
            if not member.isfile() or any(p in {"..", "."} for p in parts):
                raise ValueError("Unexpected archive member")
            target = stage.joinpath(*parts)
            target.parent.mkdir(parents=True, exist_ok=True)
            with archive.extractfile(member) as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst)

    upstream = stage / ROOT
    check(upstream / "models/DeepFilterNet3_onnx.tar.gz", MODEL_SHA, MODEL_SIZE)
    cargo = upstream / "libDF" / "Cargo.toml"
    content = cargo.read_text(encoding="utf-8")
    # Discard unused optional training dependencies, nothing in the tract
    # inference graph. The original source is preserved in the checked archive.
    for line in [
        '  "dep:hdf5",\n',
        'hdf5-static = ["hdf5?/static"]\n',
        'hdf5 = { optional = true, git = "https://github.com/aldanor/hdf5-rust.git", rev = "26046fb" }\n',
    ]:
        content = replace_once(content, line, "")
    cargo.write_text(content, encoding="utf-8")
    tract = upstream / "libDF" / "src" / "tract.rs"
    content = tract.read_text(encoding="utf-8")
    content = replace_once(
        content,
        "        if rms < 1e-7 {\n            enh.fill(0.);\n            return Ok(-15.);\n        }",
        "        // Preserve the rolling STFT and model history through digital silence.\n"
        "        // Skipping silent frames would truncate the delayed speech tail.\n"
        "        let _ = rms;",
    )
    tract.write_text(content, encoding="utf-8")
    worker = stage / "worker"
    worker.mkdir()
    source = Path(__file__).resolve().parent
    for name in ("Cargo.toml", "Cargo.lock", "worker.rs"):
        shutil.copyfile(source / name, worker / name)
    print(f"Prepared verified source and model in {stage}")
    print(f"Run cargo build --manifest-path {worker / 'Cargo.toml'} --release --locked")

if __name__ == "__main__":
    main()
