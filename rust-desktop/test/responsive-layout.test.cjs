'use strict';
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const root=path.join(__dirname,'..');
const html=fs.readFileSync(path.join(root,'web','index.html'),'utf8');
const css=fs.readFileSync(path.join(root,'web','styles.css'),'utf8');
const config=JSON.parse(fs.readFileSync(path.join(root,'tauri.conf.json'),'utf8'));
test('full viewport frame and independent scroll panes supersede the centered max-width shell',()=>{
  assert.match(css,/height:100vh;height:100dvh;min-height:0;max-width:none/);
  assert.match(css,/grid-template-columns:var\(--rail-expanded\) minmax\(0,1fr\)/);
  assert.match(css,/\.shell\[data-nav-mode="collapsed"\]\s*\{\s*grid-template-columns:var\(--rail-compact\) minmax\(0,1fr\)/);
  assert.match(css,/\.sidebar-content \.workspace-nav\{flex:0 1 auto;min-height:0;overflow:auto/);
  assert.match(css,/\.sidebar-content \.sidebar-footer\{position:static;flex:0 0 auto/);
});
test('Talk stage fills the remaining pane and anchors the presence between symmetric rows',()=>{
  assert.match(html,/<div class="talk-bottom">\s*<div class="talk-actions"/);
  assert.match(css,/#screen-talk \.talk-stage \{[\s\S]*?grid-template-rows:minmax\(108px,1fr\) auto minmax\(108px,1fr\)/);
  assert.match(css,/#screen-talk \.talk-presence \{align-self:center/);
  assert.match(css,/#screen-talk \.talk-bottom \{align-self:end/);
});
test('Discord uses the provided transparent local image; remote images remain excluded',()=>{
  assert.match(html,/data-screen="discord"[^>]*>\s*<img[^>]*src="\.\/assets\/discord-logo.png"/);
  assert.match(config.app.security.csp,/img-src 'self' data:;/);
  const bytes=fs.readFileSync(path.join(root,'web','assets','discord-logo.png'));
  assert.equal(bytes.subarray(1,4).toString(),'PNG');
  assert.equal(bytes.readUInt32BE(16),512);
  assert.equal(bytes.readUInt32BE(20),512);
  assert.equal(bytes[25],6); // RGBA
});


test('Settings is a navigation section; bottom profile has no separate gear or workspace pill',()=>{
  assert.match(html,/<button[^>]+data-screen="settings"[^>]+aria-controls="screen-settings"/);
  assert.match(html,/<section id="screen-settings" class="workspace-pane"/);
  assert.doesNotMatch(html,/Local workspace/);
  const footer=html.match(/<footer class="sidebar-footer"[\s\S]*?<\/footer>/)[0];
  assert.doesNotMatch(footer,/id="open-settings"/);
  assert.match(footer,/id="local-profile"/);
});


test('live captions are inside the central presence, not a separate panel below Talk',()=>{
  const stage=html.slice(html.indexOf('class="talk-presence"'),html.indexOf('class="talk-bottom"'));
  assert.match(stage,/id="talk-captions-panel" class="caption-flow"/);
  assert.match(stage,/id="caption-scroll"[^>]+tabindex="0"/);
  assert.match(css,/\.caption-scroll\{[\s\S]*?overflow:auto;[\s\S]*?mask-image:linear-gradient/);
  assert.match(css,/\.caption-entries li\{[\s\S]*?animation:caption-arrival/);
  assert.doesNotMatch(html,/<section class="transcript talk-captions-panel"/);
});


test('Talk has exactly the call toggle and mute, with captions always present and no framing card',()=>{
  const controls=html.slice(html.indexOf('class="talk-actions"'),html.indexOf('id="talk-advanced"'));
  assert.equal((controls.match(/<button\b/g)||[]).length,2);
  assert.match(controls,/id="talk"/);
  assert.match(controls,/id="mute-mic"/);
  assert.doesNotMatch(controls,/toggle-captions|id="stop"/);
  assert.match(css,/#screen-talk \.talk-stage \{background:var\(--frame\);border:0;border-radius:0;box-shadow:none;/);
});

test('clone reference checkbox is sized separately from text-input controls',()=>{
  const html=require('node:fs').readFileSync(require('node:path').join(__dirname,'..','web','index.html'),'utf8');
  const css=require('node:fs').readFileSync(require('node:path').join(__dirname,'..','web','styles.css'),'utf8');
  assert.match(html,/class="clone-detail-check"><input id="clone-reference-detail" type="checkbox">/);
  assert.match(css,/#clone-detail-option \.clone-detail-check\s*\{[^}]*display:flex;[^}]*align-items:center;/);
  assert.match(css,/#clone-detail-option input\[type="checkbox"\]\s*\{[^}]*width:16px;[^}]*flex:0 0 16px;/);
});

test('compact rail has no manual toggle and places the brand on the shared centered icon axis',()=>{
  assert.doesNotMatch(html,/id="sidebar-toggle"|class="sidebar-toolbar"/);
  assert.match(css,/\.shell\[data-nav-mode="collapsed"\] \.masthead\s*\{\s*display:block;justify-self:stretch;width:100%;padding:0;/);
  assert.match(css,/\.shell\[data-nav-mode="collapsed"\] \.masthead \.brand\s*\{\s*position:absolute;inset:0;display:block;width:auto/);
  assert.match(css,/\.shell\[data-nav-mode="collapsed"\] \.masthead \.mark\s*\{\s*position:absolute;left:50%;top:50%;transform:translate\(-50%,-50%\)/);
  assert.match(css,/\.shell\[data-nav-mode="collapsed"\] \.nav-button\{grid-template-columns:22px 0;justify-content:center;column-gap:0;/);
});

test('all visible companion headings and navigation use Companion terminology without renaming internal IDs',()=>{
  assert.match(html,/data-screen="characters"[^>]*aria-label="Companions"/);
  assert.match(html,/<h2 id="library-title">Companion Library<\/h2>/);
  assert.match(html,/New companion/);
  assert.doesNotMatch(html,/<[^>]+aria-label="[^"]*\bcharacters?\b[^"]*"/i);
});

test('model metadata stays inside centered speaker heading, never steals message width',()=>{
  assert.match(css,/\.caption-entries li>\.caption-heading\{grid-column:1;grid-row:1;display:grid;grid-template-columns:minmax\(0,1fr\) minmax\(0,max-content\) minmax\(0,1fr\);align-items:center/);
  assert.match(css,/\.caption-entries \.caption-heading>\.role\{grid-column:2;grid-row:1;/);
  assert.match(css,/\.caption-entries li>\.caption-message\{grid-column:1;grid-row:2;width:min\(100%,720px\);min-width:0;text-align:center/);
  assert.match(css,/\.caption-entries \.caption-model::before\{[^}]*position:absolute;left:0;top:50%;transform:translateY\(-50%\);width:4px;height:4px/);
  assert.match(css,/\.caption-entries \.caption-heading>\.role\{[^}]*line-height:1rem/);
  assert.match(css,/\.caption-entries \.caption-heading>\.caption-model\{[^}]*padding-left:8px;[^}]*line-height:1rem/);
  assert.doesNotMatch(css,/\.caption-entries li\[data-model="true"\][^{]*\{[^}]*padding-right/);
});

test('live transcript restores upper fade even before the list overflows',()=>{
  assert.match(css,/#screen-talk \.caption-scroll\[data-follow="true"\]\{[^}]*mask-image:linear-gradient\(to bottom,transparent 0%,#000 29%,#000 100%\)/);
  assert.match(css,/\.caption-scroll\[data-at-top="true"\]\[data-follow="false"\]\{mask-image:linear-gradient\(to bottom,#000 0%,#000 86%,transparent 100%\)/);
});

test('procedural aura and mascot use one centered square even in a short viewport',()=>{
  assert.match(css,/#screen-talk \.voice-orb\{display:block;position:relative;aspect-ratio:1 \/ 1;height:auto;min-height:0;align-self:center;justify-self:center;/);
  assert.match(css,/#screen-talk \.voice-orb \.talk-avatar\{position:absolute;top:50%;left:50%;transform:translate\(-50%,-50%\);/);
  assert.match(css,/\.voice-glow::before\{background:conic-gradient/);
  assert.match(css,/animation:aura-fluid-spin 9s linear infinite/);
  assert.match(css,/prefers-reduced-motion:reduce\)\{#screen-talk \.voice-glow::before,#screen-talk \.voice-glow::after\{animation:none/);
});
