# ChatGPT plan (0.1.13 local Windows source candidate)

Soulbot implements OpenAI's documented **Sign in with ChatGPT** flow for
eligible locally running personal apps. This provider is independent of the
OpenAI API-key provider, needs no API key or Codex credentials, and cannot
access existing ChatGPT chats or memories. The provider uses the signed-in
owner's allowance subject to account eligibility, plan limits and applicable
OpenAI terms. The currently distributed 0.1.8 beta does not include this
integration; the 0.1.13 Windows candidate is not distributed publicly.

## Personal desktop only

The integration is exclusively for the signed-in person's own local Soulbot
desktop session. It is not a shared or remotely hosted service. Sign in with
ChatGPT is not available for any Discord inference, conversations, memory
requests or context decisions. Other people, bots and applications cannot
trigger this owner's ChatGPT plan through Soulbot. Separately configured
API-key providers can be used for permitted Discord requests under their own
terms and the relevant consent and scope checks.

## Setup and data processing

1. Open Settings > AI providers > ChatGPT plan > Continue with ChatGPT.
2. Before enabling plan use, review the data-processing notice and grant
   consent for requests made by your personal desktop account. The system
   browser opens OpenAI's authorization page; select your eligible account.
   Soulbot verifies identity and permission separately.
3. Choose the supported model returned by the account's own catalogue. In
   Cloud Automatic, reorder enabled providers to set the desired priority.
   Requests are made sequentially; no parallel provider race is used.
   Providers independently enforce eligibility and consent.
4. Review usage and limits using Manage usage. Sign out to clear local secret
   account credentials. Remote revocation is attempted; if it is not confirmed,
   disconnect the app in ChatGPT settings. Local Only remains available.

When authorized, the current request (including speech recognized locally),
relevant authorized desktop conversation history, relevant enabled memory and
character instructions may be sent to OpenAI to produce the requested
response or contextual text interpretation. Local speech recognition and
synthesis remain separate from this integration. See the [Soulbot privacy
notice](../PRIVACY.md), [OpenAI Privacy Policy](https://openai.com/policies/privacy-policy/)
and [Sign in with ChatGPT Terms](https://openai.com/policies/sign-in-with-chatgpt-terms/).

This source candidate uses local dynamic client registration with a stable
opaque host ID, loopback callback, PKCE, state and nonce, RS256 identity
verification against the documented JWKS and protected Windows-user local
credential storage. Credentials are not sent to renderer storage or logs.
Inference requests use the documented Responses API with stream enabled and
store disabled. Cloud Automatic attempts eligible providers sequentially;
legacy raceFree preferences are ignored. It must not bypass a user's privacy,
provider eligibility, consent, or billing choices.

Relevant official guides:

- https://developers.openai.com/cookbook/articles/sign-in-with-chatgpt
- https://developers.openai.com/siwc/token-sharing-open-source/sign-in
- https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference
- https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations
- https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions
- https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites

The integration is independent of OpenAI; open source does not waive OpenAI's
eligibility, usage and privacy requirements. Do not promise unlimited, free
or universal access. The initial live account login and model inference remain
owner-only tests on the Windows device. Soulbot never manufactures or reuses
another application's login session.
