/** Check the preview's generated pages and local navigation without external requests. */
import assert from 'node:assert/strict';
import { readFile, access } from 'node:fs/promises';
import { pages } from './guides.mjs';
const root = new URL('./website/', import.meta.url);
const homepage = await readFile(new URL('index.html', root), 'utf8');
const stylesheet = homepage.match(/href="(styles\.css[^\"]*)"/)[1];
let links = 0;
for (const path of ['index.html', ...pages.map(page => `guides/${page.slug}.html`)]) {
  const url = new URL(path, root);
  const html = await readFile(url, 'utf8');
  assert.ok(html.includes('href="' + (path === 'index.html' ? '' : '../') + stylesheet + '"'), path + ': use the same stylesheet version');
  assert.equal((html.match(/<h1\b/g) || []).length, 1, `${path}: one primary heading`);
  assert.match(html, /name="robots" content="noindex,nofollow"/, `${path}: preview stays noindex`);
  assert.doesNotMatch(html, /\u2014/, `${path}: no em dashes`);
  assert.doesNotMatch(html, /pre-wave-pending|compass-side-arrow-pending/, `${path}: held-back captures must stay unused`);
  assert.doesNotMatch(html, /website-screenshot-originals|codex-clipboard-|crop-manifest/, `${path}: private source captures must not be linked`);
  assert.equal((html.match(/rel="canonical"/g) || []).length, 1, `${path}: one canonical URL`);
  assert.match(html, /property="og:url" content="https:\/\/ahjephson\.dev\/star-rupture-overlay\//);
  assert.match(html, /name="twitter:card" content="summary_large_image"/);
  assert.doesNotMatch(html, /\b(?:PTB|PTR|public test (?:branch|realm|region))\b/i, path + ": use stable Update 3 wording");
  const schema = JSON.parse(html.match(/<script type="application\/ld\+json">(.*?)<\/script>/s)[1]);
  assert.equal(schema['@context'], 'https://schema.org');
  assert.ok(schema['@graph'].some(item => item['@type'] === (path === 'index.html' ? 'SoftwareApplication' : 'BreadcrumbList')));
  const imageLinks = [...html.matchAll(/<a\b[^>]*href="(?:\.\.\/)?assets\/[^"]+\.(?:png|webp|jpe?g)"[^>]*>/g)];
  if (imageLinks.length) {
    assert.equal((html.match(/<dialog class="screenshot-dialog"/g) || []).length, 1);
    for (const [link] of imageLinks) assert.match(link, /\bdata-screenshot\b/);
  }
  for (const [image] of html.matchAll(/<img\b[^>]*>/g)) {
    assert.match(image, /\bwidth="\d+"/, `${path}: reserve image width`);
    assert.match(image, /\bheight="\d+"/, `${path}: reserve image height`);
  }
  if (path.startsWith('guides/')) {
    const sidebar = html.match(/<nav aria-label="Player guides">([\s\S]*?)<\/nav>/)?.[1];
    const current = [...(sidebar ?? '').matchAll(/href="([^"]+)" aria-current="page"/g)];
    assert.equal(current.length, 1, `${path}: one current guide in the sidebar`);
    assert.equal(current[0][1], path.slice('guides/'.length));
  }
  const ids = [...html.matchAll(/\bid="([^"]+)"/g)].map(match => match[1]);
  assert.equal(ids.length, new Set(ids).size, `${path}: IDs must be unique`);
  for (const [, value] of html.matchAll(/(?:href|src|poster)="([^"]+)"/g)) {
    if (/^https?:/.test(value)) continue;
    const target = new URL(value, url);
    if (target.pathname.endsWith('/')) target.pathname += 'index.html';
    await access(target);
    if (target.hash) {
      const content = await readFile(target, 'utf8');
      assert.ok(content.includes(`id="${target.hash.slice(1)}"`), `${path}: missing anchor ${value}`);
    }
    links++;
  }
}
const home = await readFile(new URL('index.html', root), 'utf8');
const groupIds = ['wave', 'gameplay-info', 'navigation'];
assert.deepEqual([...home.matchAll(/class="feature-group" href="#([^"]+)"/g)].map(match => match[1]), groupIds);
assert.deepEqual([...home.matchAll(/class="wrap section feature-group-detail" aria-labelledby="([^"]+)"/g)].map(match => match[1]), groupIds);
assert.ok(home.indexOf('id="features"') < home.indexOf('id="get-started"'));
assert.ok(home.indexOf('id="get-started"') < home.indexOf('id="wave"'));
assert.ok(home.indexOf('id="rail-tooltip"') < home.indexOf('id="navigation"'));
assert.ok(home.indexOf('id="minimap"') > home.indexOf('id="navigation"'));
assert.match(home, /Pin up to three sets of requirements to your HUD from the Codex and Recipe Station/);
const publicSite = 'https://ahjephson.dev/star-rupture-overlay/';
const latestNotes = publicSite + 'releases/latest';
const downloads = await readFile(new URL('guides/downloads.html', root), 'utf8');
assert.ok(home.includes('href="guides/downloads.html#update-2"'));
assert.doesNotMatch(home, /starrupture-overlay-v1\.0\.0-windows-x64\.zip/);
assert.ok(downloads.includes('href="' + publicSite + 'downloads/starrupture-overlay-v1.0.0-windows-x64.zip">Download for Update 2'));
assert.ok(downloads.includes('href="https://github.com/ahjephson/star-rupture-overlay/releases/tag/v1.0.0">See what’s changed in 1.0.0'));
assert.ok(downloads.includes('href="' + publicSite + 'downloads/latest.zip">Download portable ZIP'));
assert.ok(downloads.includes('href="https://github.com/ahjephson/star-rupture-overlay/releases">Browse the full release history'));
assert.ok(home.includes('href="' + publicSite + 'downloads/latest.zip">Download portable ZIP'));
assert.ok(home.includes('href="' + latestNotes + '">See what’s changed ↗'));
const install = await readFile(new URL('guides/install.html', root), 'utf8');
const primaryStoreLink = '<a class="button primary" data-store-app href="https://apps.microsoft.com/detail/9NH3C15FBCF4">Get it from Microsoft Store';
for (const page of [home, downloads, install]) {
  assert.ok(page.includes(primaryStoreLink), 'Microsoft Store is the primary install option');
  assert.ok(page.includes('data-store-web hidden>View Store listing in browser'), 'The Store has a browser fallback');
}
assert.ok(install.includes('href="' + latestNotes + '">latest overlay release'));
for (const guide of ['install', 'features', 'settings', 'help']) {
  const html = await readFile(new URL(`guides/${guide}.html`, root), 'utf8');
  const article = html.match(/<article class="guide-prose">([\s\S]*?)<\/article>/)?.[1];
  assert.ok(article, `${guide}: main guide content exists`);
  assert.doesNotMatch(article, /\bUpdate [23]\b|href="update-two\.html"/i, `${guide}: keep version-specific instructions out of the current guide`);
  assert.ok(html.includes('href="update-two.html">Update 2 instructions</a>'), `${guide}: link to the legacy guide from the sidebar`);
}
const settings = await readFile(new URL('guides/settings.html', root), 'utf8');
const settingHeadings = [...settings.matchAll(/<h3\b[^>]*>(.*?)<\/h3>/gs)];
assert.ok(settingHeadings.length > 0, 'Settings guide has option headings');
for (const [index, [, heading]] of settingHeadings.entries()) {
  assert.equal([...heading.matchAll(/class="inline-badge"/g)].length, 1, 'Settings option heading ' + (index + 1) + ' must have one version badge');
}
const legacy = await readFile(new URL('guides/update-two.html', root), 'utf8');
assert.ok(downloads.includes('href="update-two.html">Update 2 instructions'));
assert.ok(legacy.includes('Hotfix 0.3.5') && legacy.includes('starrupture-overlay-v1.0.0-windows-x64.zip'));
assert.ok(legacy.includes('href="install.html#checksum"') && legacy.includes('Alt+X'));
assert.doesNotMatch(home, /latest\.json|latest-release-links/);
assert.doesNotMatch(home, /class="inline-badge"/, "Feature version badges belong in the guides");
assert.doesNotMatch(home, /v1\.1\.0-update3\.1|UPDATE 3 PREVIEW|UPDATE 3 PRE-RELEASE/);
const codexTabs = [...home.matchAll(/<input type="radio" name="codex-tab" id="codex-tab-([a-z]+)"( checked)?>/g)];
assert.deepEqual(codexTabs.map(match => match[1]), ['production', 'buildings', 'interiors', 'equipment', 'corporations']);
assert.deepEqual(codexTabs.filter(match => match[2]).map(match => match[1]), ['production']);
for (const [, tab] of codexTabs) {
  assert.ok(home.includes(`<label for="codex-tab-${tab}">`));
  assert.ok(home.includes(`id="codex-slide-${tab}"`));
  const image = tab === 'corporations' ? 'corporations-level-max' : tab;
  assert.ok(home.includes(`src="assets/codex/${image}.webp"`));
}
assert.match(home, /restores your pins after restarts/);
assert.match(home, /Compass close-up with a Personal Marker flag and a distance of 41 metres/);
assert.match(home, /Separate close-up of the cyan ARRIVED cue/);
assert.match(home, /src="assets\/compass-factory.png"/);
assert.match(home, /src="assets\/v1-6-0\/minimap-zipline.png"/);
assert.match(home, /src="assets\/compass-clear.png"/);
assert.equal((home.match(/class="timer-stage"/g) || []).length, 8, 'Use the same gallery styling for six timer stages and two Monolith examples');
for (const stage of ['STABLE','PRE-WAVE','APPROACHING','INCINERATING','COOLING','GROWBACK']) {
  assert.ok(home.includes(`alt="${stage} timer stage,`), `Missing actual timer capture: ${stage}`);
}
console.log(`Checked ${pages.length + 1} pages and ${links} local links/assets: headings, IDs, anchors, noindex, version distinctions and Codex carousel passed.`);
