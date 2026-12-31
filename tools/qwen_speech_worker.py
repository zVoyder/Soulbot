#!/usr/bin/env python3
"""Experimental Soulbot managed Qwen speech worker. No weights or networking."""

import argparse
import base64
import binascii
import contextlib
import io
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import sys
import wave

PROTOCOL = 1
MAX_REQUEST = 2_100_000
MAX_RESPONSE = 7_000_000
MAX_INPUT_FRAMES = 30 * 16_000
MAX_OUTPUT_BYTES = 4_000_000
REQUEST_ID = re.compile(r"[A-Za-z0-9._-]{1,80}\Z")
TTS_LANGUAGES = {
    "Chinese", "English", "Japanese", "Korean", "German",
    "French", "Russian", "Portuguese", "Spanish", "Italian",
}
ASR_LANGUAGES = TTS_LANGUAGES | {
    "Cantonese", "Arabic", "Indonesian", "Thai", "Vietnamese", "Turkish",
    "Hindi", "Malay", "Dutch", "Swedish", "Danish", "Finnish", "Polish",
    "Czech", "Filipino", "Persian", "Greek", "Hungarian", "Macedonian", "Romanian",
}
TTS_VOICES = {
    "Vivian", "Serena", "Uncle_Fu", "Dylan", "Eric", "Ryan", "Aiden",
    "Ono_Anna", "Sohee",
}


class InvalidRequest(Exception):
    pass


def object_without_duplicate_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise InvalidRequest
        result[key] = value
    return result


def reject_nonfinite_json(_):
    raise InvalidRequest


def read_frame(stream):
    header = stream.read(4)
    if not header:
        return None
    if len(header) != 4:
        raise InvalidRequest
    size, = struct.unpack("<I", header)
    if not 0 < size <= MAX_REQUEST:
        raise InvalidRequest
    payload = stream.read(size)
    if len(payload) != size:
        raise InvalidRequest
    try:
        body = json.loads(
            payload, object_pairs_hook=object_without_duplicate_keys, parse_constant=reject_nonfinite_json
        )
    except (UnicodeError, ValueError, RecursionError):
        raise InvalidRequest from None
    if not isinstance(body, dict):
        raise InvalidRequest
    return body


def write_frame(stream, data):
    payload = json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")
    if len(payload) > MAX_RESPONSE:
        raise InvalidRequest
    stream.write(struct.pack("<I", len(payload)))
    stream.write(payload)
    stream.flush()


def checked_audio(encoded):
    if not isinstance(encoded, str) or len(encoded) > MAX_REQUEST:
        raise InvalidRequest
    try:
        payload = base64.b64decode(encoded, validate=True)
        if len(payload) < 44 or len(payload) > MAX_INPUT_FRAMES * 2 + 4096:
            raise InvalidRequest
        if payload[:4] != b"RIFF" or payload[8:12] != b"WAVE" or struct.unpack_from("<I", payload, 4)[0] != len(payload) - 8:
            raise InvalidRequest
        with wave.open(io.BytesIO(payload), "rb") as wav:
            size = wav.getnframes()
            if not (320 <= size <= MAX_INPUT_FRAMES) or wav.getframerate() != 16000:
                raise InvalidRequest
            if (wav.getnchannels(), wav.getsampwidth(), wav.getcomptype()) != (1, 2, "NONE"):
                raise InvalidRequest
            raw = wav.readframes(size)
            if len(raw) != size * 2:
                raise InvalidRequest
        return raw
    except (ValueError, wave.Error, EOFError, binascii.Error):
        raise InvalidRequest from None


def checked_reference(encoded):
    """Owner-approved local WAV reference; no path, URL, or executable input."""
    if not isinstance(encoded, str) or len(encoded) > MAX_REQUEST:
        raise InvalidRequest
    try:
        payload = base64.b64decode(encoded, validate=True)
        if not 44 <= len(payload) <= 1_500_000 or payload[:4] != b"RIFF" or payload[8:12] != b"WAVE" or struct.unpack_from("<I",payload,4)[0] != len(payload)-8:
            raise InvalidRequest
        with wave.open(io.BytesIO(payload), "rb") as wav:
            rate,frames=wav.getframerate(),wav.getnframes()
            if rate not in (16000,24000) or not rate*3 <= frames <= rate*30:
                raise InvalidRequest
            if (wav.getnchannels(),wav.getsampwidth(),wav.getcomptype()) != (1,2,"NONE"):
                raise InvalidRequest
            raw=wav.readframes(frames)
            if len(raw)!=frames*2:
                raise InvalidRequest
        return raw,rate
    except (ValueError,wave.Error,EOFError,binascii.Error):
        raise InvalidRequest from None


def scalar_text(value, size):
    if not isinstance(value, str) or not 1 <= len(value) <= size or "\x00" in value or not value.strip():
        raise InvalidRequest
    return value


class Provider:
    """Lazily load only the app-selected local directory, never a remote model ID."""

    def __init__(self, kind, profile, model_dir, device):
        self.kind = kind
        self.profile = profile
        self.model_dir = model_dir
        self.device = device
        self.engine = None
        self.np = None
        self.clone_key = None
        self.clone_prompt = None

    def warm(self):
        if self.engine is not None:
            return
        import numpy as np
        import torch
        if self.device == "cuda" and not torch.cuda.is_available():
            raise RuntimeError("unsupported-device")
        dtype = torch.float32 if self.device == "cpu" else torch.float16
        if self.kind == "asr":
            from qwen_asr import Qwen3ASRModel as loader
        else:
            from qwen_tts import Qwen3TTSModel as loader
        self.engine = loader.from_pretrained(
            str(self.model_dir),
            device_map=self.device,
            dtype=dtype,
            attn_implementation="eager",
            local_files_only=True,
            trust_remote_code=False,
            use_safetensors=True,
        )
        self.np = np

    def transcribe(self, audio, language, context=""):
        self.warm()
        samples = self.np.frombuffer(audio, dtype="<i2").astype(self.np.float32) / 32768.0
        result = self.engine.transcribe(audio=(samples, 16000), language=language, context=context)
        text = result[0].text
        if not isinstance(text, str) or len(text) > 4000 or "\x00" in text:
            raise RuntimeError("invalid-transcript")
        return text.strip()

    def synthesize(self, text, language, speaker, instruct):
        self.warm()
        params = dict(text=text, language=language, speaker=speaker)
        if instruct is not None:
            params["instruct"] = instruct
        audio, rate = self.engine.generate_custom_voice(**params)
        return self.encode_audio(audio,rate)

    def clone_synthesize(self,text,language,reference,rate,transcript):
        self.warm()
        # Prepare once per warm worker; raw sample never written by the worker.
        # Changed reference or transcript necessarily rebuilds the prompt.
        key=hashlib.sha256(reference+str(rate).encode("ascii")+(transcript or "").encode("utf-8")).digest()
        if self.clone_key!=key:
            samples=self.np.frombuffer(reference,dtype="<i2").astype(self.np.float32)/32768.0
            self.clone_prompt=self.engine.create_voice_clone_prompt(
                ref_audio=(samples,rate),ref_text=transcript,
                x_vector_only_mode=transcript is None)
            self.clone_key=key
        audio,rate=self.engine.generate_voice_clone(text=text,language=language,voice_clone_prompt=self.clone_prompt)
        return self.encode_audio(audio,rate)

    def encode_audio(self,audio,rate):
        sample = self.np.asarray(audio[0])
        rate = int(rate)
        if sample.ndim != 1 or not 8_000 <= rate <= 48_000 or sample.size * 2 > MAX_OUTPUT_BYTES or not sample.size:
            raise RuntimeError("invalid-waveform")
        if not self.np.isfinite(sample).all():
            raise RuntimeError("invalid-waveform")
        pcm = self.np.rint(self.np.clip(sample, -1.0, 1.0) * 32768).clip(-32768, 32767).astype("<i2")
        stream = io.BytesIO()
        with wave.open(stream, "wb") as out:
            out.setnchannels(1)
            out.setsampwidth(2)
            out.setframerate(rate)
            out.writeframes(pcm.tobytes())
        return base64.b64encode(stream.getvalue()).decode("ascii")


def dispatch(body, provider):
    ident = body.get("request_id")
    gen = body.get("generation")
    if not isinstance(ident, str) or not REQUEST_ID.fullmatch(ident) or type(gen) is not int or not 0 <= gen <= 2**53 - 1:
        raise InvalidRequest
    envelope = dict(version=PROTOCOL, request_id=ident, generation=gen)
    try:
        if type(body.get("version")) is not int or body["version"] != PROTOCOL:
            raise InvalidRequest
        operation = body.get("op")
        common = {"version", "request_id", "generation", "op"}
        if operation == "warm" and common == body.keys():
            provider.warm()
            response = {"ready": True, "asr_context": provider.kind == "asr"}
        elif operation == "transcribe" and provider.kind == "asr" and body.keys() in (common | {"audio", "language"}, common | {"audio", "language", "context"}):
            language = body["language"]
            if language is not None and (not isinstance(language, str) or language not in ASR_LANGUAGES):
                raise InvalidRequest
            audio = checked_audio(body["audio"])
            context = body.get("context", "")
            if not isinstance(context,str) or len(context)>340 or any(not(c.isalpha() or c in " ,-'’") for c in context):
                raise InvalidRequest
            if context:
                response = {"transcript": provider.transcribe(audio, language, context)}
            else:
                response = {"transcript": provider.transcribe(audio, language)}
        elif operation == "synthesize" and provider.kind == "tts" and provider.profile != "1.7b-base" and common | {"text", "language", "speaker", "instruct"} == body.keys():
            text = scalar_text(body["text"], 800)
            language = body["language"]
            speaker = body["speaker"]
            if not isinstance(language, str) or language not in (TTS_LANGUAGES | {"Auto"}) or not isinstance(speaker, str) or speaker not in TTS_VOICES:
                raise InvalidRequest
            instruct = body["instruct"]
            if instruct is not None:
                if provider.profile != "1.7b":
                    raise InvalidRequest
                instruct = scalar_text(instruct, 160)
            response = {"wav": provider.synthesize(text, language, speaker, instruct)}
        elif operation == "clone_synthesize" and provider.kind == "tts" and provider.profile == "1.7b-base" and common | {"text","language","reference","transcript"} == body.keys():
            text=scalar_text(body["text"],800)
            language=body["language"]
            transcript=body["transcript"]
            if not isinstance(language,str) or language not in (TTS_LANGUAGES | {"Auto"}):
                raise InvalidRequest
            if transcript is not None:
                transcript=scalar_text(transcript,1500)
            reference,rate=checked_reference(body["reference"])
            response={"wav":provider.clone_synthesize(text,language,reference,rate,transcript)}
        else:
            raise InvalidRequest
        return dict(envelope, ok=True, **response)
    except InvalidRequest:
        return dict(envelope, ok=False, error="invalid-request")
    except Exception:
        # Never echo third-party exceptions (they can contain local paths or input).
        return dict(envelope, ok=False, error="provider-failed")


def serve(reader, writer, provider):
    try:
        while True:
            body = read_frame(reader)
            if body is None:
                return 0
            with open(os.devnull, "w", encoding="utf-8") as sink, contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
                response = dispatch(body, provider)
            write_frame(writer, response)
    except (InvalidRequest, UnicodeError, BrokenPipeError):
        return 2


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kind", choices=("asr", "tts"), required=True)
    parser.add_argument("--profile", choices=("0.6b", "1.7b", "1.7b-base"), required=True)
    parser.add_argument("--model-dir", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), required=True)
    args = parser.parse_args()
    if not args.model_dir.is_absolute():
        return 2
    try:
        model_dir = args.model_dir.resolve(strict=True)
        if not model_dir.is_dir() or model_dir != args.model_dir:
            return 2
    except OSError:
        return 2
    os.environ.pop("HF_TOKEN", None)
    os.environ.pop("HUGGING_FACE_HUB_TOKEN", None)
    os.environ.update(
        HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1",
        HF_HUB_DISABLE_IMPLICIT_TOKEN="1", HF_HUB_DISABLE_PROGRESS_BARS="1",
    )
    return serve(sys.stdin.buffer, sys.stdout.buffer, Provider(args.kind, args.profile, model_dir, args.device))


if __name__ == "__main__":
    sys.exit(main())
