# Release checklist

Do not publish an incomplete placeholder as Soulbot's first release. The requested release is an installable Windows build, with English UI, documentation, release notes, and download portal.

## Product gates

- Talk on Windows without Discord; select audio devices and show mic/activity states. Test an actual mic and speakers, starting, interruption, Stop, and no mic activity when idle.
- Discord is optional. Verify join, leave, follow, per-account speaker attribution, consent and revocation, and a real two-person voice round-trip in an approved test channel.
- Character editor: name, avatar, Soul, Memory, model and voice; scoped memory review/deletion and safe optional Discord identity sync where the official API supports it.
- Downloadable, cancellable starter choices for text models, transcription and neural speech, with licenses and integrity verification and no Windows TTS dependency. Test language detection and at least Italian/English in the actual app.
- A new addressed question takes precedence; incidental talk must not erase the previous answer. Provide optional, restrained participation in group calls. Inference is lazy and released on exit; verify idle and stop states.

## Packaging and updates

- Build the Windows installer on a Windows runner. Do a clean install and uninstall and test file/credential handling. No API credentials, personal memory, model weights, or developer files in the installer or distribution repository.
- Prefer the established [Tauri 2 updater](https://v2.tauri.app/plugin/updater/) with the fixed HTTPS Cloudflare distribution feed. Use HTTPS and signature verification with a pinned updater public key. Keep Windows Authenticode signing/publisher checks separate from the updater signature. Keep private signing keys in protected build secrets, not the repo or installer. Do not waive signing or offer a bypass. No paid certificates or services without the owner's authorization.
- Update within the same channel, reject corrupted or unexpected packages, and never install while the microphone or a Discord session is active. Notify that a verified update is ready and install on exit/when idle, with an explicit restart option. Test N -> N+1, an offline check, a failed download, integrity rejection and no update during a conversation.

## Cloudflare distribution and Pages

- Keep zVoyder/Soulbot private unless explicitly instructed otherwise. The requested public [Cloudflare Pages](https://developers.cloudflare.com/pages/) portal should be static, with a matching Windows installer download, quick start, system requirements, privacy behavior and release notes.
- Use the existing Cloudflare account, with a dedicated private R2 bucket and public Worker for the verified installer and signed manifest if R2 is enabled. Do not create another repository or activate billing without authorization. Publish only the intended portal/build artifacts and release notes, never the private development history. Desktop clients must not embed GitHub credentials. If the owner restricts distribution to private testers, use an authorized private distribution plan instead.
- Publish the installer and matching update metadata together. Only make the download button active after verifying the exact Windows file, release notes and update feed. Until then, the preview must plainly state that the release is unavailable.
