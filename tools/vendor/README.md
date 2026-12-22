# Reviewed build-only vendor input

`sox-1.5.0-py3-none-any.whl` is the 40,128-byte BSD-3-Clause Python wrapper from [python-sox](https://github.com/rabitt/pysox). The original license is included in `sox-1.5.0.dist-info/licenses/LICENSE` inside the wheel. The audited upstream source distribution SHA-256 is `12c7be5bb1f548d891fe11e82c08cf5f1a1d74e225298f60082e5aeb2469ada0` (python-sox 1.5.0 from PyPI). Built offline with Python 3.12, setuptools 84.2.1, wheel 0.48.0, and `SOURCE_DATE_EPOCH=1710892800`. The output SHA-256 is `334a51501f6a26c97392b26e78cc28dab6b2439a9606c73bd5b94dcfae977a77`.

This wrapper does not contain the separate native SoX program. It is an input to the isolated, hash-checked Qwen speech runtime bundler, not an instruction to install system Python or SoX. Preserve the license if redistributing the wheel.
