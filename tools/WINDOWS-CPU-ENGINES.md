# Windows x64 CPU engines (release candidate)

This is developer staging, not an installer and not a release verification. It
does not download models, start engine processes, or change Windows settings.
Use a fresh destination in an existing directory:

```powershell
py -3 tools/stage-windows-cpu-engines.py .\cpu-engine-stage
```

| Runtime | Pinned upstream | Source of archive SHA-256 |
|---|---|---|
| Whisper | ggml-org/whisper.cpp b5907, `whisper-bin-x64.zip` (non-BLAS, non-CUDA) | [GitHub assets](https://github.com/ggml-org/whisper.cpp/releases/expanded_assets/b5907) |
| llama-server | ggml-org/llama.cpp b13171, `llama-b13171-bin-win-cpu-x64.zip` | [GitHub assets](https://github.com/ggml-org/llama.cpp/releases/expanded_assets/b13171) |

Preserve the complete bundle structure, including sibling DLLs; never point
Soulbot at an EXE extracted in isolation. Keep the two projects in separate
directories to avoid mixing their ggml DLL builds. For redistribution, retain
the [Whisper license](https://github.com/ggml-org/whisper.cpp/blob/b5907/LICENSE),
the [llama.cpp license](https://github.com/ggml-org/llama.cpp/blob/b13171/LICENSE),
and audit the staged binary/DLL dependencies and their notices before
publishing. Publisher archive hashes establish integrity relative to the
published release, not Windows Authenticode signing. Test on a clean Windows x64
system including ordinary VC++ runtime and managed Windows policy constraints.

The [Whisper CLI](https://github.com/ggml-org/whisper.cpp/blob/b5907/examples/cli/cli.cpp)
supports `-m -f -l -otxt -of -nt -np`. The [llama-server docs](https://github.com/ggml-org/llama.cpp/blob/b13171/tools/server/README.md)
document the loopback server and API used by Soulbot, including
`--api-key-file` and `--no-webui`. Contract checks against upstream sources are
not proof that either Windows executable starts on a target machine.

## Piper (not included in the staging script)

Use the [official libpiper source](https://github.com/OHF-Voice/piper1-gpl/tree/f75591b90419460f8ae6414389ebe313b6cfbe73)
at v1.9.1, commit `f75591b90419460f8ae6414389ebe313b6cfbe73`. With a clean
checkout at that exact commit, follow [the pinned upstream build instructions](https://github.com/OHF-Voice/piper1-gpl/blob/v1.9.1/libpiper/README.md):

```powershell
cmake -S .\libpiper -B .\piper-build -A x64 -DCMAKE_BUILD_TYPE=Release "-DCMAKE_INSTALL_PREFIX=$PWD/piper-stage"
cmake --build .\piper-build --config Release
cmake --install .\piper-build --config Release
```

Set `SOULBOT_PIPER_BIN` to the absolute path of
`piper-stage\bin\piper_exe.exe`. Retain the sibling DLLs and
`espeak-ng-data` folder. This is a staged install prefix inside the checkout,
not a machine installer. Upstream CMake downloads and builds eSpeak NG and
verifies its pinned Microsoft ONNX Runtime package; preserve its dependencies,
source and notices if distributing. Run a model-backed test using text on stdin
with `-m <voice.onnx> -c <voice.onnx.json> -f <output.wav>`, then validate the WAV.

The official [v1.9.1 release assets](https://github.com/OHF-Voice/piper1-gpl/releases/expanded_assets/v1.9.1)
contain a Windows x64 Python wheel, not a standalone Windows executable. The
wheel SHA-256 is `0bd30481bbdddb5f1f4744986fed02951e73b994c03685070dd0f379f8525e54`;
using it needs separately pinned Python and dependencies. Soulbot's native
configuration expects a Windows executable, not a wheel or Python module.
Keep the archived Piper 1.2.0 EXE out of the release
([upstream Windows 11 failure report](https://github.com/OHF-Voice/piper1-gpl/issues/260)).

Do not ship Piper in the public installer until applicable GPL-3.0-or-later,
eSpeak NG, and ONNX Runtime notices and corresponding source provision are
reviewed. Voice model licenses are separate and must also be reviewed.
