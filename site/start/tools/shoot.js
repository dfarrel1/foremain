// shoot.js OUT URL [w,h,scheme ...]: full pictures of a page
const { chromium, webkit } = require(process.env.PW || 'playwright');
(async () => {
  const [out, url, ...sizes] = process.argv.slice(2);
  const kind = process.env.BROWSER === 'webkit' ? webkit : chromium;
  const b = await kind.launch();
  for (const s of sizes) {
    const [w, h, scheme, full] = s.split(',');
    const p = await b.newPage({ viewport: { width: +w, height: +h }, colorScheme: scheme || 'light' });
    p.on('pageerror', e => console.log('error', e.message));
    await p.goto(url); await p.waitForTimeout(2500);
    const over = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    if (over > 0) console.log(s, 'too wide by', over);
    await p.screenshot({ path: `${out}-${w}-${scheme || 'light'}.png`, fullPage: full === 'full' });
    await p.close();
  }
  await b.close();
})();
