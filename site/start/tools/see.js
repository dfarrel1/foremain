const { chromium, webkit } = require(process.env.PW);
(async () => {
  const [out, url] = process.argv.slice(2);
  for (const [n, kind] of [['chromium', chromium], ['webkit', webkit]]) {
    const b = await kind.launch();
    for (const [s, w, h, scheme] of [['w', 1280, 800, 'light'], ['p', 390, 844, 'dark']]) {
      const p = await b.newPage({ viewport: { width: w, height: h }, colorScheme: scheme });
      const errs = []; p.on('pageerror', e => errs.push(e.message)); p.on('requestfailed', r => errs.push('missing ' + r.url().slice(-40)));
      const main = n === 'chromium'; const shot = async (name, full) => { if (main) await p.screenshot({ path: `${out}/${s}-${name}.png`, fullPage: !!full }); };
      await p.goto(url); await p.waitForTimeout(3200); await shot('first');
      await p.waitForSelector('.take', { timeout: 30000 }); await p.waitForTimeout(900);
      const says = await p.textContent('#play .says');
      const play = await p.evaluate(() => { const r = document.querySelector('.take').getBoundingClientRect(), q = document.querySelector('.play').getBoundingClientRect(); return { button: r.bottom + scrollY, top: q.top + scrollY, end: q.bottom + scrollY }; });
      if (s === 'p') await p.evaluate(() => document.querySelector('.play').scrollIntoView()); await shot('choose');
      await p.click('.take >> nth=1'); await p.waitForTimeout(900); await shot('picked');
      const after = await p.textContent('#play .now');
      await p.click('#again'); await p.waitForTimeout(700); const fresh = await p.textContent('#play .says');
      await p.waitForSelector('.take', { timeout: 30000 });
      await p.evaluate(async () => { document.querySelectorAll('img').forEach(i => i.loading = 'eager'); await Promise.all([...document.images].map(i => i.complete || new Promise(r => { i.onload = i.onerror = r; }))); });
      const broken = await p.evaluate(() => [...document.images].filter(i => !i.naturalWidth).map(i => i.src.slice(-30)));
      const small = await p.evaluate(() => [...document.querySelectorAll('button, .btn, summary')].filter(e => e.offsetParent && e.getBoundingClientRect().height < 43.5).map(e => e.textContent.slice(0, 20)));
      const over = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth);
      await p.evaluate(() => scrollTo(0, 0)); await p.click('.pick button[data-os=mac]'); await shot('whole', true);
      console.log(n, s, JSON.stringify({ says, after, fresh, play, over, broken, small, errs }));
      await p.close();
    }
    await b.close();
  }
})();
