# Privacy and optional cloud services

Soulbot is a local-first personal desktop voice companion. Its local operation
does not require a Soulbot-hosted conversation service. It can optionally
connect to third-party model providers chosen and configured by the user.

## Sign in with ChatGPT

This integration is implemented in the 0.1.13 source candidate; the public 0.1.8 beta does not offer Sign in with ChatGPT. The candidate installer is not publicly distributed. The optional integration is for one person's own local Soulbot desktop
session. It is not a shared chatbot, hosted service, Discord group provider,
or bridge allowing other users to invoke someone else's ChatGPT subscription.
Each eligible user signs into their own account through OpenAI and is subject
to the [Sign in with ChatGPT Terms](https://openai.com/policies/sign-in-with-chatgpt-terms/).
The integration does not grant API credits, remove plan limits, or authorize
sharing credentials. Sign in with ChatGPT is unavailable for Discord
inference. It must not be used by another process or person as a proxy to
the signed-in user's plan.

Before enabling this provider, the app must disclose its data processing and
obtain the user's consent. When enabled for desktop requests, Soulbot sends
the text needed for the selected feature to OpenAI: the current request
(including recognized speech and conversation text), relevant conversation
history and any enabled relevant memory or character instructions. OpenAI
uses these inputs to generate a response, make a contextual intervention
decision or interpret transcription as configured. Soulbot keeps the account
authorization in protected local credential storage and does not ask users to
paste passwords or expose tokens. Local speech transcription/synthesis is
not itself a transfer to OpenAI; optional third-party speech/model providers
are separate choices. The provider may be disconnected by signing out.

See OpenAI's [Privacy Policy](https://openai.com/policies/privacy-policy/) and
[Sign in with ChatGPT Terms](https://openai.com/policies/sign-in-with-chatgpt-terms/)
for OpenAI's own handling of data, eligibility, applicable usage limits and
terms. Soulbot is independent of OpenAI; there is no endorsement implied.

## Other providers, conversations and memory

A configured API-key cloud provider receives relevant conversation context
for authorized requests under that provider's own terms and privacy policy.
Local-only mode keeps configured local inference on the user's device.
Selecting a cloud provider or enabling automatic fallback can change which
third party receives authorized text. Do not select providers whose handling
of the data you have not accepted.

Discord is an independent service. Only consented participant audio and
approved context may be processed by Soulbot. The personal desktop and
room memory remain separated according to consent and identity boundaries;
an owner's explicitly linked private memory is not a public room transcript.

In the 0.1.13 source, `/consent` offers one on/off choice covering disclosed transcription, local archives, private memory, names and authorized cloud text. `/memory clear` separately confirms deletion of the invoking Discord account's own active companion memories, including linked Discord-origin extracts and its own voice archive in the current server. It does not erase other accounts or desktop-origin notes. Desktop memory and history have separate owner controls.
Do not enable cloud processing of other peoples' conversations without their
informed permission. Review the actual provider settings and applicable
retention controls before recording or transmitting private discussions.

Please do not include credentials, conversation transcripts or private
memory exports in bug reports or public source-control history. Review
and redact any diagnostic logs before sharing them.
