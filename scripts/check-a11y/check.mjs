// Accessibility check of the running site in a real browser: WCAG 2.1, levels A and AA (ACCESSIBILITY.md).
//
//   cd scripts/check-a11y && npm install        # once: axe-core and playwright-core (dev only)
//   node scripts/check-a11y/check.mjs [--base http://127.0.0.1:3018] [--page /platform/claims] [--json report.json]
//
// It needs Chrome or Edge installed (it downloads no browser). If nothing answers at --base, it starts the release
// server (target/release/meridian_medical[.exe], built by scripts/build.sh) and stops it at the end.
//
// Every route of src/app.rs (plus one address that does not exist, for the 404 page) opens on a desktop (1280 x 800)
// and on a phone (390 x 844), with "reduce motion" on so nothing is half faded in. Nothing leaves this computer: every
// request to another site is noted down and blocked.
//
// Fails (exit 1) when, in any page:
//   - axe-core finds a WCAG 2.0 or 2.1 error of level A or AA;
//   - the page scrolls sideways at 320 px wide, which is also a 1280 px window at 400 % zoom (WCAG 1.4.10);
//   - it asks for something from another site, or a script of the page stops with an error.
// And with the keyboard alone (WCAG 2.1.1, 2.1.2, 2.4.3): the site's phone menu and the platform's phone navigation
// open with Enter, close with Escape and give the focus back; the platform's lock screen takes the focus and keeps it;
// "Skip to content" is the first stop of Tab; the 3D spine has a text alternative and a pause button (it starts paused
// with "reduce motion"); and nothing reacts to the mouse without a link or a button that the keyboard can reach.
//
// axe's "best practice" rules are listed without failing. A tool finds only part of the problems: what people have to
// try by hand is in ACCESSIBILITY.md.
import { spawn } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { chromium } from 'playwright-core';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const { values } = parseArgs({ options: { base: { type: 'string', default: 'http://127.0.0.1:3018' }, page: { type: 'string' }, json: { type: 'string' } } });
const BASE = values.base.replace(/\/$/, '');
const ORIGIN = new URL(BASE).origin;
const WCAG = ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'];
const axeSource = readFileSync(createRequire(import.meta.url).resolve('axe-core/axe.min.js'), 'utf8');
const axeVersion = JSON.parse(readFileSync(createRequire(import.meta.url).resolve('axe-core/package.json'), 'utf8')).version;
const VIEWS = {
  desktop: { viewport: { width: 1280, height: 800 } },
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true },
};

/** The routes of src/app.rs, so a new page is checked without touching this file. */
function routes() {
  const app = readFileSync(path.join(ROOT, 'src', 'app.rs'), 'utf8');
  const out = [];
  const parent = app.match(/<ParentRoute path=path!\("([^"]+)"\)[\s\S]*?<\/ParentRoute>/);
  const outside = parent ? app.replace(parent[0], '') : app;
  for (const m of outside.matchAll(/<Route path=path!\("([^"]*)"\)/g)) out.push(m[1]);
  if (parent) for (const m of parent[0].matchAll(/<Route path=path!\("([^"]*)"\)/g)) out.push(m[1] ? `${parent[1]}/${m[1]}` : parent[1]);
  out.push('/this-page-does-not-exist'); // the 404 page
  return out;
}
let pages = routes();
if (values.page) pages = pages.filter((p) => p === values.page);
if (!pages.length) {
  console.error(`No route ${values.page} in src/app.rs.`);
  process.exit(2);
}

async function up() {
  try {
    await fetch(BASE + '/', { signal: AbortSignal.timeout(1500) });
    return true;
  } catch {
    return false;
  }
}
/** Starts the release server when nothing answers at --base. */
async function server() {
  if (await up()) return null;
  const exe = path.join(ROOT, 'target', 'release', process.platform === 'win32' ? 'meridian_medical.exe' : 'meridian_medical');
  if (!existsSync(exe)) {
    console.error(`Nothing answers at ${BASE} and ${path.relative(ROOT, exe)} does not exist: run bash scripts/build.sh first.`);
    process.exit(2);
  }
  const child = spawn(exe, [], { cwd: ROOT, env: { ...process.env, MERIDIAN_ADDR: new URL(BASE).host }, stdio: 'ignore' });
  for (let i = 0; i < 50 && !(await up()); i++) await new Promise((r) => setTimeout(r, 200));
  if (!(await up())) {
    child.kill();
    console.error(`The server did not start at ${BASE}.`);
    process.exit(2);
  }
  return child;
}

async function launch() {
  for (const channel of ['chrome', 'msedge']) {
    try {
      return await chromium.launch({ channel, headless: true });
    } catch {
      // try the next one
    }
  }
  console.error('check-a11y needs Chrome or Edge installed.');
  process.exit(2);
}

const errors = [];
const advice = new Map();
const report = {};
const counts = { pagesWithErrors: new Set(), byRule: new Map() };

/** A page of the running site, hydrated. */
async function open(browser, p, options) {
  const context = await browser.newContext({ reducedMotion: 'reduce', ...options });
  const page = await context.newPage();
  const outside = new Set();
  const broken = [];
  await page.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (!url.protocol.startsWith('http') || url.origin === ORIGIN) return route.continue();
    outside.add(url.hostname);
    return route.abort();
  });
  page.on('pageerror', (e) => broken.push(String(e).slice(0, 160)));
  await page.goto(BASE + p, { waitUntil: 'load' });
  // hydration (the WebAssembly bundle) and the 3D spine start after load
  await page.waitForTimeout(1500);
  return { context, page, outside, broken };
}

async function axe(page, where, pagePath) {
  await page.evaluate(axeSource);
  const result = await page.evaluate((tags) => globalThis.axe.run(document, { runOnly: tags, resultTypes: ['violations'] }), [...WCAG, 'best-practice']);
  for (const v of result.violations) {
    const wcag = v.tags.some((t) => WCAG.includes(t));
    const what = `${v.id} (${v.help})`;
    (report[where] ??= []).push({ id: v.id, wcag, nodes: v.nodes.map((n) => ({ target: n.target.join(' '), html: n.html.slice(0, 200), data: n.any?.[0]?.data })) });
    if (wcag) {
      errors.push(`${where}: ${what}, ${v.nodes.length} element(s): ${v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' · ')}`);
      counts.pagesWithErrors.add(pagePath);
      if (!counts.byRule.has(v.id)) counts.byRule.set(v.id, new Set());
      counts.byRule.get(v.id).add(pagePath);
    } else {
      if (!advice.has(what)) advice.set(what, new Set());
      advice.get(what).add(where);
    }
  }
}

/** Controls that react to a click but cannot be reached with Tab (WCAG 2.1.1). */
async function unreachable(page) {
  return page.evaluate(() => {
    const out = [];
    for (const e of document.querySelectorAll('[onclick], div, span, li, svg, canvas, td, tr')) {
      const s = getComputedStyle(e);
      if (s.cursor !== 'pointer' || e.closest('a,button,label,summary,[tabindex],input,select,textarea')) continue;
      // a card or a row whose action is also on a button or link inside it
      if (e.querySelector('a[href],button,input,select,textarea,[tabindex="0"]')) continue;
      if (e.parentElement && getComputedStyle(e.parentElement).cursor === 'pointer') continue;
      const r = e.getBoundingClientRect();
      if (!r.width || !r.height) continue;
      out.push(`${e.tagName.toLowerCase()}${e.className && typeof e.className === 'string' ? '.' + e.className.trim().split(/\s+/).slice(0, 3).join('.') : ''}`);
    }
    return out;
  });
}

async function checkPage(browser, p) {
  for (const [view, options] of Object.entries(VIEWS)) {
    const where = `${p} (${view})`;
    const { context, page, outside, broken } = await open(browser, p, options);
    try {
      await axe(page, where, p);
      for (const e of broken) errors.push(`${where}: a script stops with an error: ${e}`);
      if (view === 'desktop') {
        for (const h of outside) errors.push(`${p}: asks for something from another site (${h}).`);
        const clicky = await unreachable(page);
        if (clicky.length) errors.push(`${p}: ${clicky.length} element(s) react to the mouse but not to Tab: ${clicky.slice(0, 3).join(' · ')}`);
      } else {
        await page.setViewportSize({ width: 320, height: 640 });
        await page.waitForTimeout(300);
        const wide = await page.evaluate(() => document.documentElement.scrollWidth);
        if (wide > 320) {
          errors.push(`${p}: at 320 px wide the page scrolls sideways (${wide} px).`);
          counts.pagesWithErrors.add(p);
          if (!counts.byRule.has('reflow-320')) counts.byRule.set('reflow-320', new Set());
          counts.byRule.get('reflow-320').add(p);
        }
      }
    } catch (e) {
      errors.push(`${where}: could not be checked: ${String(e).slice(0, 200)}`);
    }
    await context.close();
  }
}

/** What axe cannot see: the menus, the lock screen and the 3D spine with the keyboard alone. */
async function checkKeyboard(browser) {
  const fail = (what) => errors.push(`keyboard: ${what}`);
  const press = async (page, key) => {
    await page.keyboard.press(key);
    await page.waitForTimeout(250);
  };
  const focusedIs = (loc) => loc.evaluate((e) => e === document.activeElement);

  // the site's phone menu
  {
    const { context, page } = await open(browser, '/', VIEWS.phone);
    const button = page.locator('header button[aria-controls="site-menu"]');
    if (!(await button.count())) fail('the phone menu button of the site has no aria-controls="site-menu".');
    else {
      await button.focus();
      await press(page, 'Enter');
      const menu = page.locator('#site-menu');
      if (!(await menu.isVisible()) || (await button.getAttribute('aria-expanded')) !== 'true') fail('the phone menu of the site does not open with Enter.');
      await axe(page, '/ (phone, menu open)', '/');
      await press(page, 'Tab');
      if (!(await menu.evaluate((e) => e.contains(document.activeElement)))) fail('Tab does not go into the open phone menu of the site.');
      await press(page, 'Escape');
      if (await menu.isVisible()) fail('the phone menu of the site does not close with Escape.');
      if (!(await focusedIs(button))) fail('when the phone menu of the site closes, the focus does not go back to its button.');
    }
    await context.close();
  }

  // the platform's phone navigation (a dialog)
  {
    const { context, page } = await open(browser, '/platform', VIEWS.phone);
    const button = page.locator('button[aria-controls="platform-nav"]');
    if (!(await button.count())) fail('the platform navigation button has no aria-controls="platform-nav".');
    else {
      await button.focus();
      await press(page, 'Enter');
      const drawer = page.locator('#platform-nav');
      if (!(await drawer.isVisible())) fail('the platform navigation does not open with Enter.');
      else {
        if (!(await drawer.evaluate((e) => e.contains(document.activeElement)))) fail('when the platform navigation opens, the focus does not go into it.');
        await axe(page, '/platform (phone, navigation open)', '/platform');
        await press(page, 'Escape');
        if (await drawer.isVisible()) fail('the platform navigation does not close with Escape.');
        if (!(await focusedIs(button))) fail('when the platform navigation closes, the focus does not go back to its button.');
      }
    }
    await context.close();
  }

  // the platform's lock screen
  {
    const { context, page } = await open(browser, '/platform', VIEWS.desktop);
    await page.locator('button[aria-label="Lock screen"]').focus();
    await press(page, 'Enter');
    const dialog = page.locator('[role="dialog"][aria-label="Session locked"]');
    if (!(await dialog.isVisible())) fail('the lock screen does not open with Enter.');
    else {
      if (!(await dialog.evaluate((e) => e.contains(document.activeElement)))) fail('the lock screen does not take the focus.');
      await press(page, 'Tab');
      await press(page, 'Tab');
      if (!(await dialog.evaluate((e) => e.contains(document.activeElement)))) fail('Tab leaves the lock screen (the page behind it is still reachable).');
      await axe(page, '/platform (desktop, locked)', '/platform');
      await page.keyboard.press('Enter');
      await page.waitForTimeout(250);
    }
    await context.close();
  }

  // "Skip to content" is the first stop of Tab, and it moves the focus to the page's <main> (WCAG 2.4.1)
  for (const p of ['/', '/platform']) {
    const { context, page } = await open(browser, p, VIEWS.desktop);
    await press(page, 'Tab');
    const first = await page.evaluate(() => [document.activeElement?.textContent?.trim(), document.activeElement?.getAttribute('href')].join(' '));
    if (first !== 'Skip to content #main') fail(`${p}: the first stop of Tab is not "Skip to content" (${first}).`);
    else {
      await press(page, 'Enter');
      if (!(await page.evaluate(() => document.activeElement?.id === 'main'))) fail(`${p}: "Skip to content" does not move the focus to <main id="main">.`);
    }
    await context.close();
  }

  // the 3D spine: a text alternative, and a button that pauses the rotation (WCAG 1.1.1, 2.2.2)
  for (const reducedMotion of ['no-preference', 'reduce']) {
    const context = await browser.newContext({ ...VIEWS.desktop, reducedMotion });
    const page = await context.newPage();
    await page.route('**/*', (route) => (new URL(route.request().url()).origin === ORIGIN ? route.continue() : route.abort()));
    await page.goto(BASE + '/', { waitUntil: 'load' });
    await page.waitForTimeout(1500);
    const ok = await page.evaluate(() => {
      const c = document.querySelector('canvas');
      if (!c) return 'no canvas';
      const holder = c.closest('[role="img"]');
      if (!holder?.getAttribute('aria-label') && c.getAttribute('aria-hidden') !== 'true') return 'the canvas has no text alternative';
      return '';
    });
    if (ok) fail(`3D spine: ${ok}.`);
    const button = page.getByRole('button', { name: /(Pause|Play) rotation/ });
    if (!(await button.count())) fail('3D spine: no "Pause rotation" button.');
    else {
      const want = reducedMotion === 'reduce' ? 'Play rotation' : 'Pause rotation';
      const label = (await button.textContent())?.trim();
      if (label !== want) fail(`3D spine: with reduce motion "${reducedMotion}" the button says "${label}", not "${want}".`);
      await button.focus();
      await press(page, 'Enter');
      const after = (await button.textContent())?.trim();
      if (after === label) fail('3D spine: the pause button does not react to Enter.');
    }
    await context.close();
  }
}

const child = await server();
const browser = await launch();
const queue = [...pages];
await Promise.all(
  Array.from({ length: 4 }, async () => {
    for (let p = queue.shift(); p; p = queue.shift()) await checkPage(browser, p);
  }),
);
if (!values.page) await checkKeyboard(browser);
await browser.close();
child?.kill();
if (values.json) writeFileSync(path.resolve(values.json), JSON.stringify(report, null, 1));

console.log(`Accessibility of ${BASE} (axe-core ${axeVersion}, WCAG 2.1 A and AA): ${pages.length} pages, desktop and phone · ${counts.pagesWithErrors.size} page(s) with a WCAG error · ${errors.length} error(s).`);
if (counts.byRule.size) console.log('\nPages per WCAG rule:\n  ' + [...counts.byRule].map(([k, v]) => `${k}: ${v.size}`).join('\n  '));
if (advice.size) console.log('\nBest practice (not WCAG errors):\n  ' + [...advice].map(([k, v]) => `${k}: ${v.size}, e.g. ${[...v][0]}`).join('\n  '));
if (errors.length) console.log('\nErrors:\n  ' + errors.sort().join('\n  '));
process.exit(errors.length ? 1 : 0);
