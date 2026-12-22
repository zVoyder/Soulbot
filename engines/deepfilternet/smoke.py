"""Synthetic smoke test of the packaged single-stream DFN3 worker.
Do not pass conversation recordings or untrusted binaries to this program.
"""
import argparse
import math
from pathlib import Path
import struct
import subprocess
import threading
import time

def run(worker, model):
    def launch():
        p = subprocess.Popen([str(worker.resolve()), str(model.resolve())],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL)
        timer = threading.Timer(15, lambda: p.kill() if p.poll() is None else None)
        timer.daemon = True
        timer.start()
        return p, timer
    p, timer = launch()
    frame = struct.pack("<480f", *[.2 * math.sin(2 * math.pi * 400 * i / 48000)
                                 for i in range(480)])
    silence = bytes(1920)
    try:
        assert p.stdout.read(8) == b"SDFN\x01\0\0\0"
        def send(command, payload=b""):
            p.stdin.write(command + payload)
            p.stdin.flush()
            assert p.stdout.read(2) == command
            return p.stdout.read((command[1] * 1920) if command[0] == 1 else 0)
        first = send(b"\x01\x04", frame * 4)
        assert len(first) == 7680
        assert all(math.isfinite(x[0]) for x in struct.iter_unpack("<f", first))
        timings = []
        for _ in range(100):
            start = time.perf_counter()
            send(b"\x01\x02", frame * 2)
            timings.append((time.perf_counter()-start)*1000)
        send(b"\x02\0")
        assert send(b"\x01\x04", frame * 4) == first
        send(b"\x02\0")
        assert send(b"\x01\x04", silence * 4) == silence * 4
        p.stdin.write(b"\x03\0")
        p.stdin.flush()
        assert p.wait(timeout=3) == 0
        print("Batch, protocol, deterministic reset, silence, STOP: passed")
        print(f"2-frame IPC latency p95: {sorted(timings)[94]:.3f}ms")
    finally:
        timer.cancel()
        if p.poll() is None: p.kill()
        p.wait()
    for malformed in (b"\x01\x05", b"\x01\x01" + struct.pack("<f", float("nan")) * 480,
                      b"\x01\x01" + b"\0" * 10):
        p, timer = launch()
        try:
            assert p.stdout.read(8) == b"SDFN\x01\0\0\0"
            p.stdin.write(malformed)
            p.stdin.close()
            assert p.wait(timeout=3) != 0
            assert p.stdout.read() == b""
        finally:
            timer.cancel()
            if p.poll() is None: p.kill()
            p.wait()
    print("Malformed/partial/nonfinite input: rejected")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    parser.add_argument("model", type=Path)
    args = parser.parse_args()
    run(args.worker, args.model)
