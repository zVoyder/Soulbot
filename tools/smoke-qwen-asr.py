#!/usr/bin/env python3
"""Qualify a local Qwen ASR runtime with one synthetic, non-identifying WAV.

No network, microphone or user audio. Use a disposable build-owned directory.
"""
import argparse
import array
import base64
import io
import json
import os
import queue
import re
import struct
import subprocess
import sys
import threading
import time
import tempfile
import unicodedata
import wave
from pathlib import Path


def pcm16k(path):
    with wave.open(str(path), "rb") as wav:
        channels, width, rate, count = wav.getnchannels(), wav.getsampwidth(), wav.getframerate(), wav.getnframes()
        if channels != 1 or width != 2 or rate not in (16000, 24000) or not rate // 10 <= count <= 30 * rate:
            raise ValueError("Expected a short synthetic mono PCM16 reference at 16 or 24 kHz.")
        samples = array.array("h", wav.readframes(count))
    if sys.byteorder != "little":
        samples.byteswap()
    if rate == 24000:
        # Linear interpolation for this speech smoke fixture only; the engine's
        # capture path supplies already-resampled 16 kHz audio in production.
        samples = array.array("h", ((samples[i * 3 // 2] + samples[min(i * 3 // 2 + 1, len(samples)-1)]) // 2
                                    if i % 2 else samples[i * 3 // 2] for i in range(len(samples)*2//3)))
    if sys.byteorder != "little":
        samples.byteswap()
    out = io.BytesIO()
    with wave.open(out, "wb") as wav:
        wav.setnchannels(1); wav.setsampwidth(2); wav.setframerate(16000); wav.writeframes(samples.tobytes())
    return out.getvalue()


def normalized(text):
    return " ".join(re.findall(r"\w+", unicodedata.normalize("NFC", text.casefold())))


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--python", type=Path, required=True)
    ap.add_argument("--worker", type=Path, required=True)
    ap.add_argument("--model", type=Path, required=True)
    ap.add_argument("--synthetic-wav", type=Path, required=True)
    ap.add_argument("--expected", required=True)
    ap.add_argument("--language", default="Italian")
    args = ap.parse_args()
    audio = base64.b64encode(pcm16k(args.synthetic_wav)).decode("ascii")
    scratch = tempfile.TemporaryDirectory(prefix="soulbot-qa-asr-")
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "SystemRoot", "WINDIR") if k in os.environ}
    env.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1", HF_HUB_DISABLE_IMPLICIT_TOKEN="1",
               HF_HOME=scratch.name, TORCH_HOME=scratch.name, TEMP=scratch.name, TMP=scratch.name, TMPDIR=scratch.name, HOME=scratch.name, USERPROFILE=scratch.name,
               USERNAME="soulbot-runtime", LOGNAME="soulbot-runtime",
               TORCHINDUCTOR_CACHE_DIR=str(Path(scratch.name)/"inductor"), TORCH_EXTENSIONS_DIR=str(Path(scratch.name)/"torch-extensions"),
               NUMBA_CACHE_DIR=str(Path(scratch.name)/"numba"), OMP_NUM_THREADS="4", MKL_NUM_THREADS="4")
    proc = subprocess.Popen([str(args.python.absolute()), "-I", "-u", "-B", str(args.worker.resolve()), "--kind", "asr", "--profile", "0.6b", "--model-dir", str(args.model.resolve()), "--device", "cpu"],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, cwd=scratch.name)
    results = queue.Queue(maxsize=1)
    def reader():
        try:
            while True:
                h = proc.stdout.read(4)
                if not h:
                    results.put(RuntimeError(f"Worker closed its output (exit {proc.poll()}).")); return
                if len(h) != 4: raise ValueError("Incomplete response header.")
                n, = struct.unpack("<I", h)
                if not 0 < n <= 7_000_000: raise ValueError("Response too large.")
                payload = proc.stdout.read(n)
                if len(payload) != n: raise ValueError("Incomplete response.")
                results.put(json.loads(payload))
        except Exception as error:
            results.put(error)
    threading.Thread(target=reader, daemon=True).start()
    def request(ident, op, **extra):
        body = json.dumps(dict(version=1, request_id=ident, generation=1, op=op, **extra)).encode("utf-8")
        start = time.perf_counter()
        proc.stdin.write(struct.pack("<I", len(body)) + body); proc.stdin.flush()
        result = results.get(timeout=180)
        if isinstance(result, Exception): raise result
        if result.get("request_id") != ident or result.get("generation") != 1 or result.get("ok") is not True:
            raise RuntimeError(f"{op} did not complete successfully.")
        print(json.dumps({"op": op, "seconds": round(time.perf_counter()-start, 3), "transcript": result.get("transcript")}, ensure_ascii=False), flush=True)
        return result
    try:
        if request("warm", "warm").get("ready") is not True: raise RuntimeError("Not ready.")
        for ident, language in (("explicit", args.language), ("auto", None)):
            text = request(ident, "transcribe", audio=audio, language=language).get("transcript")
            if not isinstance(text, str) or normalized(text) != normalized(args.expected):
                raise RuntimeError("The known synthetic phrase was not recognized exactly.")
        print("PASS known synthetic phrase in explicit and automatic language modes.")
    finally:
        proc.stdin.close()
        try: proc.wait(timeout=10)
        except subprocess.TimeoutExpired: proc.kill(); proc.wait()
        scratch.cleanup()

if __name__ == "__main__":
    main()
