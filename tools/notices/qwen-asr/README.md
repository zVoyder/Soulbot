# Supplemental Windows ASR package notices

The 94-wheel sealed ASR runtime contains the original package metadata; these
supplement the packages whose Windows wheels did not include detectable
dist-info license text. Copy this directory under installed `notices/` for the
public candidate without modifying the sealed runtime.

- Cython 3.3.2: COPYING and LICENSE extracted from official PyPI sdist,
  SHA256 e789d9fd939b74fb8c572fc2b689e3b14bd141ba95243693a546064c8179a1d3.
- tokenizers 0.22.2: LICENSE extracted from official PyPI sdist,
  SHA256 473b83b915e547aa366d1eee11806deaf419e17be16310ac0a14077f1e28f917.
- gradio_client 2.5.0: official gradio-app/gradio tag
  `gradio_client@2.5.0`, LICENSE blob 261eeb9e9f8b2b4b0d119366dda99c6fd7d35c64.
- dyNET38 2.2: PyPI declares Apache-2.0; the maintainer's official repository
  taishi-i/dynet LICENSE.txt blob 28ab340231181519b0f7cbd44885e2bfcdd10279
  (no versioned 2.2 tag confirmed). Review any separately incorporated
  dependencies before distributing the native wheel.
- soynlp 0.0.493: PyPI metadata says GPLv3, but the upstream project's LICENSE
  committed immediately before this release on 19 August 2019 is LGPLv3:
  https://github.com/lovit/soynlp/blob/c08c50ca2de24757d01a352da2c33acde70da763/LICENSE
  (blob 1b3ceba77055e02cbb5ecb4cf462c558e4d85220). Include both LGPL and
  incorporated GPL text, preserve all original source and notices, and permit
  replacement and debugging of the library as required. The exact upstream
  soynlp source distribution is:
  https://files.pythonhosted.org/packages/7d/05/fb3f0c9248e60a0224e77198c31517b93b92d6060873b641caf474d42993/soynlp-0.0.493.tar.gz
  SHA256 4b20b825edbcadb9ebd494de54d8ca50b0ee317fe58d090e8b509d733422136a.
  Preserve and provide this source separately, accompanying the release with
  corresponding licenses and installation/replacement instructions. The PyPI
  classifier and source LICENSE discrepancy warrants release-owner review.
  The source archive does not include that LICENSE itself, hence copy it
  separately.

This is supplemental evidence, not a legal opinion or a complete license
clearance. The app uses an external Python ASR runtime; do not combine or
relicense third-party sources as Soulbot's own. Do not publish private app
source without the owner's authorization. If a library cannot be distributed
safely, remove it only after independent runtime requalification.
