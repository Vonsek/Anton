// Real phone layout, isolated API fixtures, no accounts or live server.
// Run with Playwright available on NODE_PATH: node scripts/phone-live.cjs
'use strict';
const { chromium, webkit } = require('playwright');
const assert = require('node:assert/strict');
const path = require('node:path');
const root = path.resolve(__dirname, '..');

async function phone(browser, language = 'sv') {
  const page = await browser.newPage({
    locale: language, viewport: {width: 390, height: 844},
    isMobile: true, hasTouch: true, reducedMotion: 'reduce',
  });
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  const now = Date.now();
  const state = {
    first_name: 'Alex', jarvis_team: 'home', needs: [], feed: [],
    teams: [{id:'home', name:'Anton', jarvis:true, launched:true},
      {id:'one', name:'Project', launched:true, status:'idle', unread:0}],
    jarvis: Array.from({length:60}, (_,i) => ({
      id:String(i), from:'Anton', text:'Example number ' + i + ' with some extra words', at:now-60000+i
    }))
  };
  const assets = {
    '/':'crates/jarvis-app/mobile/index.html',
    '/glod.js':'crates/jarvis-app/mobile/glod.js',
    '/glod-mask.png':'assets/glod-mask.png', '/glod-poster.png':'assets/glod-poster.png',
    '/f/text.ttf':'assets/fonts/Manrope-400.ttf', '/f/display.ttf':'assets/fonts/Manrope-500.ttf',
    '/f/bold.ttf':'assets/fonts/Manrope-650.ttf', '/f/serif.ttf':'assets/fonts/instrumentserif.ttf'
  };
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    assert.equal(url.origin, 'https://anton.test');
    const file = assets[url.pathname];
    if (file) return route.fulfill({path:path.join(root, file)});
    if (url.pathname === '/api/state') return route.fulfill({json:state});
    if (url.pathname === '/api/read') return route.fulfill({json:{ok:true}});
    return route.fulfill({status:404, json:{error:'No fixture for ' + url.pathname}});
  });
  await page.goto('https://anton.test/');
  await page.waitForSelector('.start[data-team="jarvis"]');
  return {page, state, errors};
}

async function liveDraft(browser) {
  const {page, state, errors} = await phone(browser);
  await page.click('.start[data-team="jarvis"]');
  await page.waitForSelector('#thread .msg');
  // No initial read receipt or navigation may be in flight during the measurement.
  await page.waitForLoadState('networkidle');
  const box = page.locator('#in-jarvis');
  await box.fill('Keep this private draft');
  const before = await box.evaluate(el => {
    el.setSelectionRange(5, 9);
    el.dataset.hasKeyboard = 'yes';
    const thread = document.querySelector('#thread');
    thread.scrollTop = 480;
    const edge = thread.getBoundingClientRect().top;
    const anchor = [...thread.querySelectorAll('.msg[data-id]')].find(row => row.getBoundingClientRect().top > edge);
    return {scroll:thread.scrollTop, id:anchor.dataset.id, y:anchor.getBoundingClientRect().top};
  });
  assert.ok(before.scroll > 0);
  state.jarvis.push({id:'arrival', from:'Anton', at:Date.now(), text:'Live while typing'});
  await page.waitForFunction(() => document.querySelector('#thread')?.textContent.includes('Live while typing'),
    null, {timeout:8000});
  assert.deepEqual(await box.evaluate(el => [
    document.activeElement === el, el.dataset.hasKeyboard, el.value,
    el.selectionStart, el.selectionEnd, document.querySelector('#thread').scrollTop > 0
  ]), [true, 'yes', 'Keep this private draft', 5, 9, true]);
  const anchor = page.locator('#thread .msg[data-id="' + before.id + '"]');
  const top = await anchor.evaluate(row => row.getBoundingClientRect().top);
  assert.ok(Math.abs(top - before.y) < 2, 'a new row displaced the message being read');
  assert.deepEqual(errors, []);
  await page.close();
}

async function main() {
  for (const engine of [chromium, webkit]) {
    const browser = await engine.launch(engine === chromium ? {channel:'chrome', chromiumSandbox:true} : {});
    try {
      await liveDraft(browser);
      console.log(engine.name(), 'live updates kept the same focused input, draft and selection');
    } finally { await browser.close(); }
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });
