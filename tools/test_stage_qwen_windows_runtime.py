"""Builder contract tests: synthetic ZIP only; no global installs or wheels executed."""
import tempfile
from pathlib import Path
import unittest
import zipfile
import stage_qwen_windows_runtime as stage


class StageTests(unittest.TestCase):
    def test_pinned_zip_and_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            z = root / "runtime.zip"
            with zipfile.ZipFile(z, "w") as archive:
                archive.writestr("python.exe", b"fixture")
                archive.writestr("python313.zip", b"fixture")
                archive.writestr("python313._pth", b"fixture")
            out = root / "out"
            out.mkdir()
            with self.assertRaises(ValueError):
                stage.extract_python(z, out, "0" * 64)
            stage.extract_python(z, out, stage.digest(z))
            (out / "qwen_speech_worker.py").write_text("# fixture")
            sha = stage.write_manifest(out, "qwen-asr", "cpu")
            self.assertEqual(sha, stage.digest(out / "runtime-manifest.json"))

    def test_lock_rejects_remote_mixed_or_missing_distributions(self):
        with tempfile.TemporaryDirectory() as tmp:
            lock = Path(tmp) / "lock.txt"
            rows = [
                "qwen-tts==0.1.1",
                "transformers==4.57.3",
                "torch==2.9.1+cpu",
                "torchaudio==2.9.1+cpu",
                "numpy==1.0",
                "sox==1.5.0",
            ]
            hashed = "".join(row + " --hash=sha256:" + "0" * 64 + "\n" for row in rows)
            lock.write_text(hashed)
            self.assertEqual(stage.check_lock(lock, "qwen-tts", "cpu")["sox"], "1.5.0")
            for extra in ["--extra-index-url https://bad.invalid\n", "qwen-asr==0.0.6 --hash=sha256:"+"0"*64+"\n"]:
                lock.write_text(hashed + extra)
                with self.assertRaises(ValueError):
                    stage.check_lock(lock, "qwen-tts", "cpu")
            with self.assertRaises(ValueError):
                stage.check_lock(lock, "qwen-asr", "cpu")

    def test_wheel_plus_paths_and_windows_restrictions(self):
        for good in ("torch-2.11.0+cpu.dist-info/METADATA", "torch/include/c10/util/C++17.h"):
            self.assertTrue(stage.safe_relative(good), good)
        for bad in ("../x", "x/CON+suffix/../y", "NUL.+x", "C:/x", "x/y:ads",
                    "x\\y", "x/\0y", "x./y", "/x", "x//y"):
            self.assertFalse(stage.safe_relative(bad), repr(bad))

    def test_traversal_device_and_duplicate_zip_entries_are_rejected(self):
        for unsafe in ("../outside.exe", "folder/../outside.exe", "folder//outside.exe", "NUL.exe", "python.EXE"):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                z = root / "runtime.zip"
                with zipfile.ZipFile(z, "w") as file:
                    file.writestr("python.exe", b"fixture")
                    file.writestr(unsafe, b"bad")
                out = root / "out"
                out.mkdir()
                with self.assertRaises(ValueError):
                    stage.extract_python(z, out, stage.digest(z))
                self.assertFalse((root / "outside.exe").exists())


if __name__ == "__main__":
    unittest.main()
