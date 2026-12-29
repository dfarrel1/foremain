// wk.js OUT URL: the page in WebKit and Chromium, four sizes, whole, plus the play and the clicks
const { chromium, webkit, devices } = require(process.env.PW || 'playwright');
(async () => {
  const [out, url] = process.argv.slice(2);
  for (const [n, kind] of [['webkit', webkit], ['chromium', chromium]]) {
    const b = await kind.launch();
    for (const [s, w, h, scheme] of [['wl', 1280, 800, 'light'], ['wd', 1280, 800, 'dark'], ['pl', 390, 844, 'light'], ['pd', 390, 844, 'dark']]) {
      const p = await b.newPage({ viewport: { width: w, height: h }, colorScheme: scheme, hasTouch: w < 500 });
      const errs = []; p.on('pageerror', e => errs.push(e.message)); p.on('requestfailed', r => errs.push('missing ' + r.url().slice(-40)));
      await p.goto(url); await p.waitForTimeout(700); if (s[0] === 'p') await p.screenshot({ path: `${out}/${n}-${s}-first.png` });
      await p.waitForSelector('.take', { timeout: 40000 }); await p.waitForTimeout(700);
      if (s[1] === 'l') await p.screenshot({ path: `${out}/${n}-${s}-choose.png` });
      const says = await p.textContent('#play .says');
      await p.click('.take >> nth=1'); await p.waitForTimeout(600); const after = await p.textContent('#play .now');
      await p.evaluate(async () => { document.querySelectorAll('img').forEach(i => i.loading = 'eager'); await Promise.all([...document.images].map(i => i.complete || new Promise(r => { i.onload = i.onerror = r; }))); });
      const os = {}; for (const o of ['win', 'linux', 'mac']) { await p.click(`.pick button[data-os=${o}]`); os[o] = await p.evaluate(() => [...document.querySelectorAll('a[download]')].filter(a => a.offsetParent).map(a => a.getAttribute('href')).join()); }
      await p.click('details.get > summary');
      const r = await p.evaluate(() => ({ broken: [...document.images].filter(i => !i.naturalWidth).length, over: document.documentElement.scrollWidth - innerWidth,
        cut: [...document.querySelectorAll('.draw')].filter(d => d.scrollWidth > d.clientWidth + 1 || d.scrollHeight > d.clientHeight + 1).length,
        small: [...document.querySelectorAll('button, .btn, summary')].filter(e => e.offsetParent && e.getBoundingClientRect().height < 43.5).map(e => e.textContent.slice(0, 20)),
        dek: Math.round(document.querySelector('.play').getBoundingClientRect().top + scrollY) }));
      await p.click('details.get > summary');
      await p.evaluate(() => scrollTo(0, 0)); await p.waitForTimeout(200); await p.screenshot({ path: `${out}/${n}-${s}-whole.png`, fullPage: true });
      console.log(n, s, JSON.stringify({ says, after: after.slice(0, 80), os, ...r, errs }));
      await p.close();
    }
    await b.close();
  }
})().catch(e => { console.log('FAILED', e.message.slice(0, 400)); process.exit(1); });
