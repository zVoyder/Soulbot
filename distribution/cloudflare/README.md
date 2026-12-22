# Soulbot distribution

The private source repository stays private. Use the existing Cloudflare account
for a static Pages portal and a dedicated private R2 bucket behind this public
read-only Worker. No second repository is needed. R2 availability must be
confirmed first; do not activate usage-based billing without the owner's approval.

The Worker binds only the dedicated release bucket as `RELEASES`; do not bind an
existing unrelated project bucket. Configure a confirmed HTTPS Worker URL, then
build the release with `tools/prepare-signed-release-config.py`, specifying that
exact `/updates/latest.json` endpoint and `/releases/` asset prefix. Never use a
sample domain or expose private signing material or development source.

Before setting latest:
1. Qualify and sign the exact Windows installer and verify signature/version,
   hashes, licensing and any corresponding source archive.
2. Upload uniquely versioned release files under `releases/`; do not overwrite
   immutable published objects. Verify full download and Range reads.
3. Upload the matching `updates/latest.json` only after all referenced artifacts
   are accessible. The manifest is served without caching.
4. Publish the Pages portal with the exact verified installer URL, release notes,
   and appropriate notices/corresponding source. Never link an incomplete build.
5. Verify the signed update on native Windows and preserve installed data/models.

The Worker permits GET/HEAD only, no listing, arbitrary paths or proxying. It
streams R2 objects, supports single byte ranges, and refuses mismatched metadata
during a release cutover. Configure no blanket public bucket access. Run
`node --test distribution/cloudflare/worker.test.mjs` locally before deploying.
Hosting and live signed updates are not qualified by these mock tests.

Cloudflare free allowances are account-wide and usage beyond them can incur
charges. See https://developers.cloudflare.com/r2/pricing/ and
https://developers.cloudflare.com/r2/get-started/. Set any available budget
alerts and retain only necessary versions; do not assume storage is unlimited.
