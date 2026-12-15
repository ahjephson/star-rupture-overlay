/** Generate the local user guides with the product page's shared header and footer. */
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { pages } from './guides.mjs';
import { withSEO } from './seo.mjs';
const root = new URL('./website/', import.meta.url);
const index = await readFile(new URL('index.html', root), 'utf8');
await writeFile(new URL('index.html', root), withSEO(index, 'index.html'));
const header = index.match(/  <header[\s\S]*?<\/header>/)[0].replace('href="./"', 'href="../"').replace('src="assets/', 'src="../assets/').replaceAll('href="#', 'href="../#').replace('href="guides/install.html"', 'href="install.html" aria-current="page"');
const footer = index.match(/  <footer[\s\S]*?<\/footer>/)[0].replaceAll('href="guides/', 'href="');
const stylesheet = index.match(/href="(styles\.css[^"]*)"/)[1];
const navigation = index.match(/src="(navigation\.js[^"]*)"/)[1];
const screenshotDialog = index.match(/<dialog class="screenshot-dialog"[\s\S]*?<\/dialog>/)[0];
await mkdir(new URL('guides/', root), { recursive: true });
for (const page of pages) {
  const nav = pages.filter(item => item.nav).map(item => {
    const current = item.slug === page.slug ? ' aria-current="page"' : '';
    return `<a href="${item.slug}.html"${current}>${item.nav}</a>`;
  }).join('');
  const html = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="robots" content="noindex,nofollow"><meta name="theme-color" content="#111519"><meta name="description" content="${page.description}"><title>${page.title} | StarRupture Overlay</title><link rel="icon" href="../assets/overlay-mark.png"><link rel="stylesheet" href="../${stylesheet}"><script src="../${navigation}" defer></script></head>
<body><a class="skip" href="#main">Skip to content</a>
${header}
<main id="main" class="wrap guide-layout"><aside class="guide-nav"><p class="eyebrow">PLAYER GUIDES</p><div class="guide-nav-strip"><button type="button" data-guide-scroll="-1" aria-label="Previous guide links" hidden>‹</button><nav aria-label="Player guides">${nav}</nav><button type="button" data-guide-scroll="1" aria-label="More guide links" hidden>›</button></div><a class="text-link" href="../#get-started">Choose a download ↗</a></aside><article class="guide-prose"><p class="guide-breadcrumb"><a href="../">StarRupture Overlay</a> / ${page.title}</p><p class="eyebrow">${page.eyebrow}</p><h1>${page.title}</h1><p class="guide-intro">${page.description}</p>${page.body}</article></main>
${page.body.includes('data-screenshot=') ? screenshotDialog : ''}
${footer}</body></html>`;
  await writeFile(new URL(`guides/${page.slug}.html`, root), withSEO(html, `guides/${page.slug}.html`));
}
console.log(`Built ${pages.length} player guides. Preview remains noindex.`);
