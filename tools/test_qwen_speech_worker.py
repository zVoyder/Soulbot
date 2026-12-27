#!/usr/bin/env python3
"""Protocol and input boundary tests; no real inference or hardware needed."""

import base64
import io
import json
import struct
import unittest
import wave

import qwen_speech_worker as worker


class FakeProvider:
    def __init__(self, kind, profile="1.7b"):
        self.kind = kind
        self.profile = profile
        self.calls = []

    def warm(self):
        self.calls.append(("warm",))

    def transcribe(self, audio, language, context=""):
        self.calls.append(("transcribe", len(audio), language, context) if context else ("transcribe", len(audio), language))
        return "Ciao!"

    def synthesize(self, text, language, speaker, instruct):
        self.calls.append(("synthesize", text, language, speaker, instruct))
        return "fixture"
    def clone_synthesize(self,text,language,reference,rate,transcript):
        self.calls.append(("clone",text,language,len(reference),rate,transcript))
        return "fixture"


def fixture(rate=16000, frames=800):
    buf = io.BytesIO()
    with wave.open(buf, "wb") as stream:
        stream.setnchannels(1)
        stream.setsampwidth(2)
        stream.setframerate(rate)
        stream.writeframes(b"\x01\x00" * frames)
    return base64.b64encode(buf.getvalue()).decode("ascii")


class SpeechWorkerTests(unittest.TestCase):
    def test_base_voice_clone_is_explicit_and_bounded(self):
        base=FakeProvider("tts","1.7b-base")
        normal=FakeProvider("tts","1.7b")
        request=self.request("clone_synthesize",text="Ciao",language="Auto",reference=fixture(frames=48000),transcript="Testo letto.")
        self.assertTrue(worker.dispatch(request,base)["ok"])
        self.assertEqual(base.calls,[("clone","Ciao","Auto",96000,16000,"Testo letto.")])
        self.assertFalse(worker.dispatch(request,normal)["ok"])
        self.assertFalse(worker.dispatch({**request,"reference":fixture(frames=12000)},base)["ok"])
        self.assertFalse(worker.dispatch({**request,"reference":fixture(rate=48000,frames=144000)},base)["ok"])
        self.assertTrue(worker.dispatch({**request,"transcript":None},base)["ok"])
    def request(self, op, **options):
        return dict(version=1, request_id="turn-1", generation=3, op=op, **options)

    def test_asr_frames_with_verified_mono_wave_and_italian_hint(self):
        provider = FakeProvider("asr")
        request_bytes = io.BytesIO()
        out = io.BytesIO()
        worker.write_frame(request_bytes, self.request("warm"))
        worker.write_frame(request_bytes, self.request("transcribe", audio=fixture(), language="Italian"))
        request_bytes.seek(0)
        self.assertEqual(worker.serve(request_bytes, out, provider), 0)
        out.seek(0)
        self.assertEqual(worker.read_frame(out)["ready"], True)
        result = worker.read_frame(out)
        self.assertEqual((result["request_id"], result["generation"], result["transcript"]), ("turn-1", 3, "Ciao!"))
        self.assertEqual(provider.calls, [("warm",), ("transcribe", 1600, "Italian")])
        self.assertIsNone(worker.read_frame(out))

    def test_name_context_is_optional_bounded_and_forwarded(self):
        provider=FakeProvider("asr")
        self.assertTrue(worker.dispatch(self.request("warm"),provider)["asr_context"])
        self.assertTrue(worker.dispatch(self.request("transcribe",audio=fixture(),language="Italian",context="Souly Rossi, Denis"),provider)["ok"])
        self.assertEqual(provider.calls[-1],("transcribe",1600,"Italian","Souly Rossi, Denis"))
        for bad in ["@everyone","<script>","a"*341, "line\nbreak"]:
            self.assertFalse(worker.dispatch(self.request("transcribe",audio=fixture(),language="Italian",context=bad),provider)["ok"])
    def test_asr_rejects_bad_audio_or_unknown_request_keys(self):
        provider = FakeProvider("asr")
        for bad in ["not base64", fixture(rate=8000), fixture(frames=10), fixture(frames=480001)]:
            response = worker.dispatch(self.request("transcribe", audio=bad, language=None), provider)
            self.assertEqual(response["error"], "invalid-request")
        response = worker.dispatch(self.request("transcribe", audio=fixture(), language=None, path="/bad"), provider)
        self.assertEqual(response["error"], "invalid-request")
        self.assertEqual(provider.calls, [])

    def test_tts_has_preset_speaker_and_no_clone_or_arbitrary_paths(self):
        provider = FakeProvider("tts")
        response = worker.dispatch(self.request("synthesize", text="Prova voice.", language="Auto", speaker="Serena", instruct="Warm"), provider)
        self.assertTrue(response["ok"])
        self.assertEqual(provider.calls, [("synthesize", "Prova voice.", "Auto", "Serena", "Warm")])
        for rejected in [
            self.request("synthesize", text="Prova.", language="Italian", speaker="invented", instruct=None),
            self.request("synthesize", text="Prova.", language="Italian", speaker="Serena", instruct=None, ref_audio="bad"),
        ]:
            self.assertEqual(worker.dispatch(rejected, provider)["error"], "invalid-request")
        lighter = FakeProvider("tts", "0.6b")
        response = worker.dispatch(self.request("synthesize", text="Prova.", language="Italian", speaker="Ryan", instruct="Warm"), lighter)
        self.assertEqual(response["error"], "invalid-request")
        self.assertEqual(lighter.calls, [])
        response = worker.dispatch(self.request("synthesize", text="Prova.", language="Italian", speaker="Ryan", instruct=None), lighter)
        self.assertTrue(response["ok"])

    def test_protocol_rejects_oversize_or_truncated_frames(self):
        provider = FakeProvider("asr")
        for data in [b"123", struct.pack("<I", worker.MAX_REQUEST + 1), struct.pack("<I", 10) + b"{}"]:
            original = io.BytesIO(data)
            out = io.BytesIO()
            self.assertEqual(worker.serve(original, out, provider), 2)
            self.assertEqual(out.getvalue(), b"")
        self.assertEqual(provider.calls, [])

    def test_protocol_rejects_duplicate_keys_and_nonfinite_json(self):
        provider = FakeProvider("asr")
        for data in [b'{"version":1,"version":2}', b'{"value":NaN}']:
            original = io.BytesIO(struct.pack("<I", len(data)) + data)
            self.assertEqual(worker.serve(original, io.BytesIO(), provider), 2)
        self.assertEqual(provider.calls, [])

    def test_backend_exception_does_not_disclose_path_or_text(self):
        class Failing(FakeProvider):
            def warm(self):
                raise RuntimeError("C:/very-private/model and confidential text")
        result = worker.dispatch(self.request("warm"), Failing("asr"))
        self.assertEqual(result["error"], "provider-failed")
        self.assertNotIn("confidential", json.dumps(result))


if __name__ == "__main__":
    unittest.main()
