# DFN3 local worker protocol v1

The transport is exclusively inherited binary stdin/stdout pipes, never a
socket or audio file. Little-endian IEEE754 f32 mono PCM at 48,000 Hz, with
480 samples per 10 ms frame, no timestamps or audio-device permissions. The
host validates a trusted executable digest + fixed upstream model digest in an
app-owned installation directory before launch. The worker accepts exactly
one absolute local model pathname. It does not read the user's environment,
make API requests, or access the microphone. Log audio neither to stderr nor
to a file. Host stderr is null.

* Ready from worker: 8 exact bytes `53 44 46 4e 01 00 00 00` after model initialization.
* Process from host: `01 nn`, where nn is 1–4, then nn × 480 × 4 bytes, contiguous
  in capture order. Response: `01 nn`, then equally many bytes.
* Reset: host sends `02 00`; worker reloads pristine model state and responds
  `02 00`. Caller must independently discard queued output and downstream state.
* Stop: `03 00`; clean exit, no response. EOF at a command boundary is clean.
  Invalid/partial command, malformed batch, non-finite audio or model errors
  invalidate the entire process. Never resynchronize a corrupted stream.

No duplicate PCM output, no simultaneous requests on the same worker, no
unbounded queues. Host limits the batch to 4, waits at most 30 ms per request
and checks a cancellation token every 2 ms. Start/reset have a 3 s handshake
deadline; offload **all** startup/hash checks and frame transport to a DSP
task rather than the audio callback. Retire the exact child on a failure; stale
output cannot be accepted by a replacement. A raw fallback is a new path:
discard the 30 ms of delayed state, reset VAD/resampler/talking-state and do not
replay already-processed samples. Host must cap active stream slots and retire
idle ones. No cross-user state; retire/reset after consent, companion, mute,
discontinuity or route change. Do not send audio from an unconsenting source.

Frame content is clipped to [-1,1]; NaN/Inf invalidates the process. The model
introduces a fixed 1,440-sample (30ms) group delay plus frame acquisition and
processing. Do not hide this with inferred timestamps; either align using the
known delay or preserve the audio sample order. Emit trailing delayed samples
only by processing explicit silence *within the same authorized session*;
never flush previous audio across sessions. This filter is not echo
cancellation, semantic VAD, ASR or a voice identity mechanism.
