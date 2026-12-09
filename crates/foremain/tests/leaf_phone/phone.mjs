// The person's side of tests/leaf_phone_e2e.rs: a phone browser opens the
// address `foremain leaf open --phone` printed, answers the page and sends.
//
//   node phone.mjs <phone url> <loopback port> <out dir>
//
// FOREMAIN_PLAYWRIGHT names a directory whose node_modules holds playwright.
// The phone's HTTPS origin does not resolve in a test, so every request to
// it is forwarded to `open`'s loopback listener, as the tailnet's HTTPS front
// end does for /leaf/ (docs/foreleaf.md 2.4). Prints one JSON line.

import { createRequire } from 'node:module';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [url, port, out] = process.argv.slice(2);
const require = createRequire(join(process.env.FOREMAIN_PLAYWRIGHT, 'index.js'));
const { chromium, devices } = require('playwright');

const NOTE = 'hold the migration until Monday';
const origin = new URL(url).origin;
const browser = await chromium.launch();
const context = await browser.newContext({ ...devices['Pixel 7'] });
const forwarded = [];
await context.route(
  (u) => u.origin === origin,
  async (route) => {
    const req = route.request();
    const u = new URL(req.url());
    forwarded.push(`${req.method()} ${u.pathname}`);
    const headers = { ...req.headers() };
    delete headers.host;
    const res = await fetch(`http://127.0.0.1:${port}${u.pathname}${u.search}`, {
      method: req.method(),
      headers,
      body: req.postDataBuffer() ?? undefined,
    });
    await route.fulfill({
      status: res.status,
      headers: Object.fromEntries(res.headers),
      body: Buffer.from(await res.arrayBuffer()),
    });
  },
);

const page = await context.newPage();
await page.goto(url);
// The viewer frames the page with scripts on and no same origin (2.4).
const frame = page.locator('iframe').first();
await frame.waitFor();
const sandbox = (await frame.getAttribute('sandbox')) ?? '';
const leaf = page.frameLocator('iframe').first();

const shown = await leaf.locator('[data-leaf-bind="/steps/0/name"]').innerText();
await leaf.locator('[data-leaf-control="approve"]').getByText('change', { exact: true }).tap();
const notes = leaf.locator('[data-leaf-control="notes"]').locator('textarea, input');
await notes.fill(NOTE);
const fits = await leaf
  .locator('html')
  .evaluate(() => document.documentElement.scrollWidth <= window.innerWidth);
await page.screenshot({ path: join(out, 'phone-before-send.png'), fullPage: true });
const tapped_at_ms = Date.now();
await leaf
  .locator('[data-leaf-control="send"]')
  .locator('button, input[type="submit"]')
  .tap();
await page.waitForTimeout(500);
await page.screenshot({ path: join(out, 'phone-after-send.png'), fullPage: true });

const result = {
  tapped_at_ms,
  sandbox,
  shown,
  fits,
  viewport: page.viewportSize(),
  forwarded,
  note: NOTE,
};
writeFileSync(join(out, 'phone.json'), JSON.stringify(result, null, 2));
console.log(JSON.stringify(result));
await browser.close();
