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
  const [previous, next] = guideNav.querySelectorAll('[data-guide-scroll]');
  const compact = matchMedia('(max-width: 800px)');

  function updateGuideButtons() {
    previous.disabled = links.scrollLeft <= 1;
    next.disabled = links.scrollLeft + links.clientWidth >= links.scrollWidth - 1;
  }

  for (const button of [previous, next]) {
    button.addEventListener('click', () => {
      links.scrollBy({ left: Number(button.dataset.guideScroll) * links.clientWidth * 0.8 });
    });
  }
  links.addEventListener('scroll', updateGuideButtons, { passive: true });

  new ResizeObserver(() => {
    root.style.setProperty('--guide-nav-height', guideNav.offsetHeight + 'px');
    previous.hidden = next.hidden = !compact.matches;
    updateGuideButtons();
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

const screenshotDialog = document.querySelector('.screenshot-dialog');
if (screenshotDialog && typeof screenshotDialog.showModal === 'function') {
  const title = screenshotDialog.querySelector('h4');
  const image = screenshotDialog.querySelector('img');
  const imageViewport = screenshotDialog.querySelector('.screenshot-image');
  const zoom = screenshotDialog.querySelector('.screenshot-zoom');

  function setActualSize(enabled) {
    imageViewport.classList.toggle('is-enlarged', enabled);
    imageViewport.tabIndex = enabled ? 0 : -1;
    zoom.setAttribute('aria-pressed', String(enabled));
    if (!enabled) imageViewport.scrollTo(0, 0);
  }

  function showScreenshot(heading, source, alt) {
    title.textContent = heading;
    image.alt = alt;
    image.src = source;
    screenshotDialog.showModal();
    setActualSize(false);
  }

  zoom.addEventListener('click', () => setActualSize(zoom.getAttribute('aria-pressed') === 'false'));
  for (const button of document.querySelectorAll('.codex-open-screenshot')) {
    const slide = button.closest('.codex-slide');
    const screenshot = slide.querySelector('img');
    button.addEventListener('click', () => {
      showScreenshot(slide.querySelector('h4').textContent, screenshot.src, screenshot.alt);
    });
    button.hidden = false;
  }

  for (const link of document.querySelectorAll('a[data-screenshot]')) {
    link.setAttribute('aria-haspopup', 'dialog');
    link.addEventListener('click', event => {
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      showScreenshot(link.dataset.screenshot, link.href, link.dataset.screenshot);
    });
  }
}
