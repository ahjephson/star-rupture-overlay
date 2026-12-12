// A browser can identify Windows, but cannot reliably tell whether Store is installed.
if (/^Win/i.test(navigator.userAgentData?.platform || navigator.platform)) {
  for (const link of document.querySelectorAll('[data-store-app]')) {
    link.href = 'ms-windows-store://pdp/?ProductId=' + new URL(link.href).pathname.split('/').at(-1);
  }
  for (const link of document.querySelectorAll('[data-store-web]')) {
    link.hidden = false;
  }
}

const root = document.documentElement;
const header = document.querySelector('.site-header');
const sectionLinks = new Map(
  [...header.querySelectorAll('nav a[href^="#"]')].map(link => [link.hash.slice(1), link]),
);
const headings = [...document.querySelectorAll('main h2[id]')]
  .filter(heading => sectionLinks.has(heading.id));

let currentLink = null;
let frame = 0;

function updateCurrentSection() {
  frame = 0;
  const lead = Math.min(88, window.innerHeight * 0.12);
  const threshold = header.getBoundingClientRect().bottom + lead;
  let nextLink = null;
  for (const heading of headings) {
    if (heading.getBoundingClientRect().top > threshold) break;
    nextLink = sectionLinks.get(heading.id);
  }

  if (currentLink === nextLink) return;
  currentLink?.removeAttribute('aria-current');
  nextLink?.setAttribute('aria-current', 'location');
  currentLink = nextLink;
}

function queueSectionUpdate() {
  if (!frame) frame = requestAnimationFrame(updateCurrentSection);
}

function updateHeaderHeight() {
  root.style.setProperty('--site-header-height', header.offsetHeight + 'px');
  if (headings.length) queueSectionUpdate();
}

updateHeaderHeight();
new ResizeObserver(updateHeaderHeight).observe(header);

const guideNav = document.querySelector('.guide-nav');
if (guideNav) {
  const links = guideNav.querySelector('nav');
  const currentPage = links.querySelector('[aria-current="page"]');

  new ResizeObserver(() => {
    root.style.setProperty('--guide-nav-height', guideNav.offsetHeight + 'px');
    if (!currentPage || links.scrollWidth <= links.clientWidth) return;

    const item = currentPage.getBoundingClientRect();
    const visible = links.getBoundingClientRect();
    if (item.left < visible.left) links.scrollLeft += item.left - visible.left;
    if (item.right > visible.right) links.scrollLeft += item.right - visible.right;
  }).observe(guideNav);
}

if (headings.length) {
  window.addEventListener('scroll', queueSectionUpdate, { passive: true });
  window.addEventListener('resize', queueSectionUpdate);
  window.addEventListener('pageshow', queueSectionUpdate);
}
