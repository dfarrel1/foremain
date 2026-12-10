// The phone's side of tests/drive_phone_e2e.rs: a Pixel 7 profile with a
// paired device key opens the phone page and drives a session on the
// account-holding computer (design 42.5).
//
//   node phone.mjs <mode> <origin> <loopback port> <device key> <sync dir>
//
// FOREMAIN_PLAYWRIGHT names a directory whose node_modules holds playwright.
// The origin does not resolve in a test, so every request to it is
// forwarded to serve's loopback port, as the tailnet's HTTPS front end does.
// Holder steps are synchronised through files in <sync dir>. Prints one
// JSON line per finding; the test asserts on them.
import { createRequire } from 'node:module';
import { existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [mode, origin, port, key, sync] = process.argv.slice(2);
const require = createRequire(join(process.env.FOREMAIN_PLAYWRIGHT, 'index.js'));
const { chromium, devices } = require('playwright');
const say = (o) => console.log(JSON.stringify(o));
const waitFile = async (f, ms) => {
  const end = Date.now() + ms;
  while (!existsSync(join(sync, f))) {
    if (Date.now() > end) throw new Error(`no ${f} from the holder within ${ms} ms`);
    await new Promise((r) => setTimeout(r, 200));
  }
};

const browser = await chromium.launch();
const context = await browser.newContext({ ...devices['Pixel 7'] });
await context.addInitScript((k) => localStorage.setItem('foremain.device', k), key);
await context.route(
  (u) => u.origin === origin,
  async (route) => {
    const req = route.request();
    const u = new URL(req.url());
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
const banner = () => page.locator('#banner').innerText();
const fresh = () =>
  page.waitForFunction(() => /updated/.test(document.querySelector('#banner')?.textContent ?? ''), null, {
    timeout: 15000,
  });
const tab = (t) => page.locator(`nav button[data-tab="${t}"]`).tap();
const post = async (path, act) => {
  const [res] = await Promise.all([
    page.waitForResponse((r) => r.url().endsWith(path) && r.request().method() === 'POST', { timeout: 15000 }),
    act(),
  ]);
  return { status: res.status(), body: await res.text() };
};
// Waits up to `ms` for a Bus line naming `sid` that contains `what`.
const busLine = async (sid, what, ms) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    await page.reload();
    await fresh();
    await tab('bus');
    const line = (await page.locator('#bus-lines').innerText())
      .split('\n')
      .find((l) => l.includes(sid) && l.includes(what));
    if (line) return line;
    await page.waitForTimeout(1000);
  }
  return null;
};
const start = async () => {
  await tab('sessions');
  await page.locator('#drive').waitFor({ state: 'visible', timeout: 15000 });
  await page.locator('#drive-brief').selectOption('work');
  const r = await post('/api/drive/start', () => page.locator('#drive button[type="submit"]').tap());
  const m = /started (d-[0-9a-f]+)/.exec(r.body);
  say({ started: m && m[1], start: r });
  if (m) writeFileSync(join(sync, 'started'), m[1]);
  return m && m[1];
};

try {
  await page.goto(`${origin}/`);
  await fresh();
  if (mode === 'stop-on-bus') {
    // #249: the holder stops the phone's session; the phone sees it end.
    const sid = await start();
    await waitFile('stopped', 60000);
    say({ stop_line: sid && (await busLine(sid, 'stopped', 30000)) });
  } else if (mode === 'post-bare-id') {
    // #250: "to session" takes the id the phone was shown.
    await tab('bus');
    await page.locator('#post-to').fill('d-0123456789ab');
    await page.locator('#post-msg').fill('from the phone to a bare session id');
    const r = await post('/api/bus', () => page.locator('#post button[type="submit"]').tap());
    say({ post: r });
    await page.waitForTimeout(6000); // one refresh after the answer
    say({ banner_after_refresh: await banner() });
  } else if (mode === 'send-and-stop') {
    // #248: the driven session's card has a message box, Send and Stop.
    const sid = await start();
    await tab('sessions');
    const card = page.locator(`[data-drive-session="${sid}"]`);
    await card.waitFor({ state: 'visible', timeout: 20000 });
    await card.getByLabel('Message to the session').fill('also run the widget tests');
    say({ send: await post('/api/drive/send', () => card.getByRole('button', { name: 'Send' }).tap()) });
    writeFileSync(join(sync, 'sent'), '');
    await waitFile('resumed', 60000);
    await tab('sessions');
    say({ stop: await post('/api/drive/stop', () => card.getByRole('button', { name: 'Stop' }).tap()) });
    say({ stop_line: await busLine(sid, 'stopped', 30000) });
  } else {
    throw new Error(`unknown mode ${mode}`);
  }
} catch (e) {
  say({ error: String(e) });
}
await browser.close();
