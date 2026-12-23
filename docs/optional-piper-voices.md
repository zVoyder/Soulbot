# Additional optional Piper voices

All four entries are direct, opt-in downloads from the pinned upstream Piper voice repository, revision `97f2183611472245675bc257b5849a85ad0e853e`. They are not bundled, auto-installed, or promoted over current defaults. Each download includes the upstream exact `MODEL_CARD`; the installer already validates all byte counts and SHA-256 values before making a package available. The upstream model card and the training dataset license are distinct from the Piper engine's GPL license. Keep applicable attribution/notices with redistributed models. No claim is made about perceived quality or Windows timing until real playback is qualified.

- **Riccardo**: Italian, single speaker, 16 kHz, extra-low model, 28.1 MB. Trained from scratch using the M-AILABS Speech Dataset. The model card links to the dataset terms; the original copyright/license is reproduced below from the [upstream Rhasspy Larynx license record](https://github.com/rhasspy/larynx/blob/master/licenses/m-ailabs.txt). Preserve this notice if redistributing the voice separately and do not imply endorsement.
- **Bryce**: US English, single speaker, 22.05 kHz, medium, 63.5 MB. MODEL_CARD records public-domain dataset and creator Bryce Beattie's own voice and training. Attribution: https://brycebeattie.com/files/tts/.
- **Northern English Male**: UK English, single speaker, 22.05 kHz, medium, 63.2 MB. Dataset [OpenSLR SLR83](https://www.openslr.org/83/), [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/); pinned model card records CC0 base and requires Piper >=1.5. Credit the original dataset and retain the same license for adapted voice artifacts. Existing staged Piper source is v1.9.1.
- **LJ Speech High**: US English female, single speaker, 22.05 kHz, high, 114.2 MB. [LJ Speech Dataset](https://keithito.com/LJ-Speech-Dataset/) public domain; trained from scratch as stated in the upstream model card, attribution to Keith Ito/LJ Speech and Bryce Beattie. This is a quality variant of the existing medium voice, not another speaker.

## M-AILABS dataset license notice

Copyright (c) 2017-2019 by the original creators @ M-AILABS with the following license:

Redistribution and use in any form, including any commercial use, with or without modification are permitted provided that the following conditions are met:

Redistributions of source data must retain the above copyright notice, this list of conditions and the following disclaimer.
Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products derived from this downloaded data, source-code or binary-code without specific prior written permission.

THIS DATA IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS “AS IS” AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE and/or DATA, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
