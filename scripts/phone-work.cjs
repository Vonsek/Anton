// What Anton does right now, on the phone: the moving pictures, the card in the chat and the team.
// No accounts and no live server. Run with Playwright on NODE_PATH: node scripts/phone-work.cjs [folder for pictures]
'use strict';
const {chromium, webkit} = require('playwright');
const assert = require('node:assert/strict');
const path = require('node:path');
const {readFileSync} = require('node:fs');
const root = path.resolve(__dirname, '..'), folder = process.argv[2];
const read = file => readFileSync(path.join(root, file));
const assets = {
  '/glod.js':'crates/jarvis-app/mobile/glod.js', '/scenes.js':'crates/jarvis-app/mobile/scenes.js',
  '/glod-mask.png':'assets/glod-mask.png', '/glod-poster.png':'assets/glod-poster.png',
  '/f/text.ttf':'assets/fonts/Manrope-400.ttf', '/f/display.ttf':'assets/fonts/Manrope-500.ttf',
  '/f/bold.ttf':'assets/fonts/Manrope-650.ttf', '/f/serif.ttf':'assets/fonts/instrumentserif.ttf',
};
const KEYS = {read:['Reading {object}','main.rs'], search:['Searching the files'], edit:['Editing {object}','main.rs'], test:['Running tests'], build:['Building the program'], web:['Searching the web'], thinking:['Thinking…'], waiting:['Waiting for your OK']};
const step = (kind, at, failed = false) => ({kind, key:KEYS[kind][0], object:KEYS[kind][1] ?? null, at, failed});
// The computer's clock. It is not always the same as the phone's.
let ahead = 0, down = false;
const clock = () => Date.now() + ahead;
function live(kind, recent, member = 'Anton') {
  const at = clock() - 134000;
  return {...step(kind), member, waiting:kind === 'waiting', started_at:at, updated_at:clock(), steps:recent.length, steps_more:false, recent:recent.map(([k, failed], i) => step(k, at + i * 1000, failed))};
}

async function open(browser, {language = 'sv', colorScheme = 'dark', reducedMotion = 'no-preference', width = 390, height = 844} = {}) {
  const page = await browser.newPage({locale:language, viewport:{width, height}, deviceScaleFactor:2, isMobile:true, hasTouch:true, colorScheme, reducedMotion});
  const errors = [], now = clock();
  page.on('pageerror', e => errors.push(e.message));
  const last = (text, from = 'Anton') => ({from, text, at:now - 200000});
  const mine = live('test', [['search'], ['read'], ['read'], ['edit'], ['test', true], ['edit'], ['test']]);
  const state = {
    first_name:'Alex', jarvis_team:'home', needs:[], feed:[], resources:null,
    teams:[
      {id:'home', name:'Anton', jarvis:true, launched:true, status:'idle'},
      {id:'one', name:'Fixa exportknappen', thread:true, launched:true, status:'working', working:1, lead_busy:true, live:{...mine, recent:undefined}, last:last('Exportknappen gör ingenting.', 'user')},
      {id:'two', name:'Pris på nya däck', thread:true, launched:true, status:'working', working:1, lead_busy:true, live:live('web', [['web']]), last:last('Jag letar.')},
      {id:'crew', name:'Webbshop', launched:true, status:'working', working:3, members:5, live:live('edit', [['edit']], 'engine'), last:last('Tre delar byggs samtidigt.', 'lead')},
    ],
    jarvis:[{id:'1', from:'user', to:'Anton', text:'Hej!', at:now - 900000}, {id:'2', from:'Anton', to:'user', text:'Hej! Tre arbeten pågår.', at:now - 800000}],
  };
  const teams = {
    one:{id:'one', name:'Fixa exportknappen', launched:true, status:'working', live:mine, last_turn:null, members:[{id:'a', name:'Anton', lead:true, status:'working', scene:'test'}], perms:[], tasks:[], logs:[],
      messages:[{id:'m1', from:'user', to:'Anton', text:'Exportknappen gör ingenting i Safari. Kan du fixa det?', at:now - 134000}]},
    crew:{id:'crew', name:'Webbshop', launched:true, status:'working', live:live('edit', [['edit']], 'engine'), last_turn:null, perms:[], logs:[],
      members:[['lead','idle','rest',''],['engine','working','edit','Ändrar: frame.rs'],['netcode','working','test','Kör kommando: cargo test'],['menu','waiting','wait','Väntar på ditt OK'],['reviewer','working','read','Läser: net.rs']]
        .map(([name, status, scene, activity], i) => ({id:name, name, lead:!i, status, scene, activity, at:now})),
      tasks:[{n:4, who:'engine', title:'Bildtakt', status:'inprogress'}, {n:5, who:'netcode', title:'Nätkod', status:'inprogress'}, {n:3, who:'reviewer', title:'Meny', status:'review'}, {n:1, who:'engine', title:'Ljud', status:'done'}],
      messages:[{id:'c1', from:'lead', to:'user', text:'Jag har delat upp arbetet. Tre delar byggs samtidigt.', at:now - 60000}]},
  };
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    assert.equal(url.origin, 'https://anton.test');
    if (url.pathname === '/') return route.fulfill({contentType:'text/html; charset=utf-8', body:String(read('crates/jarvis-app/mobile/index.html')).replace('{{WORDS}}', () => String(read('locales/translations.json')))});
    if (assets[url.pathname]) return route.fulfill({path:path.join(root, assets[url.pathname])});
    if (url.pathname === '/api/state') return down ? route.abort() : route.fulfill({json:{...state, now:clock()}});
    if (url.pathname === '/api/team') return down ? route.abort() : route.fulfill({json:teams[url.searchParams.get('id') || url.searchParams.get('team')] || Object.values(teams)[0]});
    return route.fulfill({json:{ok:true}});
  });
  down = false;
  await page.goto('https://anton.test/');
  await page.waitForSelector('.chat-row[data-team="one"]');
  return {page, state, teams, errors};
}
// How much of a picture is drawn, and how much of it is not as it was a moment ago. The browser may
// draw edges in two ways, so only what is clearly another colour counts.
const pixels = (page, selector, wait = 0) => page.locator(selector).first().evaluate(async (_, [selector, wait]) => {
  const look = () => { const c = document.querySelector(selector); return c.getContext('2d').getImageData(0, 0, c.width, c.height).data; };
  const before = look(); if (wait) await new Promise(done => setTimeout(done, wait));
  const after = look(); let seen = 0, moved = 0;
  for (let i = 0; i < after.length; i += 4) { if (after[i + 3] > 40) seen++; if ([0, 1, 2, 3].some(k => Math.abs(after[i + k] - before[i + k]) > 70)) moved++; }
  return {seen, moved};
}, [selector, wait]);
const shot = async (page, name) => { if (folder) await page.screenshot({path:path.join(folder, name + '.png')}); };
// Animations without an end, such as the ring round the step that is being done.
const endless = page => page.evaluate(() => document.getAnimations().filter(a => a.effect?.getComputedTiming().iterations === Infinity && a.effect.target.closest('.work,.crew,.graphbody')).length);
const fits = page => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth);

async function card(browser, engine, options, name) {
  const {page, state, teams, errors} = await open(browser, options);
  const calm = options.reducedMotion === 'reduce';
  await page.waitForTimeout(700);
  assert.ok((await pixels(page, '.chat-row[data-team="one"] canvas')).seen > 100, 'the list has no picture');
  await shot(page, name + '-lista');
  await page.click('.chat-row[data-team="one"]');
  await page.locator('.work strong').filter({hasText:'Kör tester'}).waitFor({timeout:15000});
  await page.waitForTimeout(700);
  const drawn = await pixels(page, '.work canvas', 400);
  assert.ok(drawn.seen > 1000, 'the card has no picture');
  if (calm) assert.ok(drawn.moved < 20, 'the picture moves although less motion was asked for');
  else assert.ok(drawn.moved > 100, 'the picture stands still');
  assert.equal(await endless(page), calm ? 0 : 1, 'only the step that is being done has a ring, and none with less motion');
  assert.match(await page.locator('.work time').textContent(), /^\u20662 min\u2069$/);
  assert.equal(await page.locator('.signs .sign').count(), 4, 'the latest four signs, and steps of the same kind in a row are one');
  assert.equal(await page.locator('.signs .sign.failed').count(), 1);
  assert.ok((await page.locator('.work').boundingBox()).height <= 64, 'the closed card is too large');
  await shot(page, name + '-kort');
  await page.click('.work button');
  await page.locator('.steplist b').filter({hasText:'Ändrar main.rs'}).first().waitFor({timeout:15000});
  assert.equal(await page.locator('.steplist > span').count(), 7);
  await shot(page, name + '-steg');
  // Nothing heard for a while: the words say so and the picture is weaker.
  teams.one.live = {...teams.one.live, updated_at:clock() - 125000};
  await page.evaluate(() => pollTeam());
  await page.locator('.work.still .said').filter({hasText:/Inget nytt på .2 min/}).waitFor({timeout:15000});
  await page.waitForTimeout(700);
  assert.ok((await pixels(page, '.work canvas', 400)).moved < 20, 'the picture moves although nothing has been heard');
  assert.equal(await endless(page), 0, 'the ring turns although nothing has been heard');
  await page.click('.work button');
  await page.locator('.work.still:not(.open)').waitFor();
  const cut = await page.locator('.work .said span').evaluate(el => el.scrollWidth - el.clientWidth);
  assert.ok(cut <= 0, 'the words for the silence are cut by ' + cut);
  await shot(page, name + '-tyst');
  await page.click('.work button');
  // The next step comes with the next answer from the computer, and the list stays open.
  teams.one.live = live('build', [['search'], ['read'], ['build']]);
  await page.evaluate(() => pollTeam());
  await page.locator('.work strong').filter({hasText:'Bygger programmet'}).waitFor({timeout:15000});
  assert.equal(await page.locator('.work.still').count(), 0);
  assert.equal(await page.locator('.steplist > span').count(), 3);
  // A long turn: only the latest steps are sent, and the card opens at its beginning.
  await page.click('.work button');
  teams.one.live = {...live('read', [...Array(12)].map((_, i) => [i % 2 ? 'read' : 'search'])), steps:40, steps_more:true};
  await page.evaluate(() => pollTeam());
  await page.locator('.work .said').filter({hasText:/Steg 40 · .2 min.\+/}).waitFor({timeout:15000});
  await page.click('.work button');
  await page.locator('.steplist > span').filter({hasText:'+28 till'}).waitFor();
  assert.ok(await page.evaluate(() => document.querySelector('.work').getBoundingClientRect().top >= document.querySelector('#thread').getBoundingClientRect().top - 1), 'the card opened with its picture out of view');
  // The next step leaves it there.
  teams.one.live = {...live('read', [...Array(12)].map((_, i) => [i % 2 ? 'read' : 'search'])), steps:41, steps_more:true};
  await page.evaluate(() => pollTeam());
  await page.locator('.work .said').filter({hasText:/Steg 41/}).waitFor({timeout:15000});
  assert.ok(await page.evaluate(() => document.querySelector('.work').getBoundingClientRect().top >= document.querySelector('#thread').getBoundingClientRect().top - 1), 'the open card moved out of view at the next step');
  await page.click('.work button');
  // Large text: the words come before the signs.
  await page.evaluate(() => { document.documentElement.style.fontSize = '26px'; });
  assert.ok(await page.locator('.work strong').evaluate(el => el.clientWidth) >= 110, 'large text leaves no room for the words');
  await shot(page, name + '-stor-text');
  await page.evaluate(() => { document.documentElement.style.fontSize = ''; });
  // Without a connection nothing new comes, and the card must not go on as if work did.
  teams.one.live = live('test', [['read'], ['test']]);
  await page.evaluate(() => pollTeam());
  await page.locator('.work:not(.still)').waitFor({timeout:15000});
  down = true;
  await page.evaluate(() => { window.syncWork(window.workSince(0) + 70000); return poll(); });
  await page.locator('.work.still').waitFor({timeout:15000});
  down = false;
  await page.evaluate(() => poll());
  await page.locator('.work:not(.still)').waitFor({timeout:15000});
  teams.one.live = null; teams.one.status = 'idle';
  Object.assign(state.teams[1], {live:null, status:'idle', working:0, lead_busy:false});
  teams.one.last_turn = {started_at:clock() - 200000, ended_at:clock() - 80000, steps:7, end:'done'};
  teams.one.messages.push({id:'m2', from:'Anton', to:'user', text:'Nu fungerar exportknappen i Safari.', at:clock()});
  await page.evaluate(() => poll());
  await page.evaluate(() => pollTeam());
  await page.locator('.worked').filter({hasText:/Arbetade .2 min., 7 steg/}).waitFor({timeout:15000});
  const mark = () => page.locator('.worked .sign').getAttribute('style');
  assert.match(await mark(), /--green/);
  assert.equal(await page.locator('.work').count(), 0);
  await shot(page, name + '-klart');
  teams.one.last_turn.end = 'fault';
  await page.evaluate(() => pollTeam());
  await page.locator('.worked .sign[style*="--red"]').waitFor({timeout:15000});
  assert.ok(await fits(page), 'the page can be scrolled sideways');
  assert.deepEqual(errors, []);
  await page.close();
  console.log(engine, name, 'card passed');
}

async function team(browser, engine, options, name) {
  const {page, teams, errors} = await open(browser, options);
  await page.click('.chat-row[data-team="crew"]');
  await page.locator('.crew button').nth(4).waitFor({state:'attached', timeout:15000});
  await page.waitForTimeout(700);
  assert.ok((await pixels(page, '.crew button:nth-child(2) canvas')).seen > 100, 'an agent has no picture');
  assert.ok(await fits(page), 'the page can be scrolled sideways');
  await shot(page, name + '-team');
  assert.ok((await page.locator('.crew').boundingBox()).height <= 76, 'the team takes too much of the page');
  // Something new about one agent leaves the others where the reader has them.
  const news = async (selector, side) => {
    const before = await page.locator(selector).evaluate((el, side) => { el[side] = 60; return el[side]; }, side);
    teams.crew.members[1].activity = 'Ändrar: ' + selector + '.rs';
    await page.evaluate(() => pollTeam());
    await page.locator('#main').filter({hasText:selector + '.rs'}).waitFor({timeout:15000});
    assert.equal(await page.locator(selector).evaluate((el, side) => el[side], side), before, selector + ' jumped');
    return before;
  };
  assert.equal(await news('.crew', 'scrollLeft'), 60);
  await page.locator('.crew button').nth(1).click();
  await page.locator('.agrow .tags span').filter({hasText:'#4'}).waitFor({timeout:15000});
  await page.waitForTimeout(500);
  assert.ok(await fits(page), 'the page can be scrolled sideways');
  assert.match(await page.locator('.pile').textContent(), /^1 av 4 klara$/);
  assert.equal(await page.locator('.aglist.one .cr-name').last().textContent(), 'reviewer', 'the one who checks comes after the others');
  await shot(page, name + '-karta');
  await news('.graphbody', 'scrollTop');
  // The one who only waits for the owner has no light on its way, and neither has somebody silent.
  assert.equal(await page.locator('.flow.on').count(), 2);
  for (const m of teams.crew.members) m.at = clock() - 120000;
  await page.evaluate(() => pollTeam());
  await page.locator('.agrow canvas[data-still]').nth(2).waitFor({timeout:15000});
  assert.equal(await page.locator('.flow.on').count(), 0);
  assert.equal(await page.locator('.agrow canvas[data-still]').count(), 3);
  assert.equal(await page.locator('.agrow .cr-prev').filter({hasText:/^Inget nytt på .\d min. · /}).count(), 3, 'the map does not say that nothing is new');
  assert.deepEqual(errors, []);
  await page.close();
  console.log(engine, name, 'team passed');
}

(async () => {
  const engines = [['chromium', chromium, {channel:'chrome', chromiumSandbox:true}], ['webkit', webkit, {}]];
  for (const [engine, kind, how] of engines) {
    const browser = await kind.launch(how);
    try {
      await card(browser, engine, {}, engine + '-mork');
      await card(browser, engine, {colorScheme:'light', reducedMotion:'reduce'}, engine + '-ljus-stilla');
      ahead = 3600000;
      await card(browser, engine, {width:320, height:568}, engine + '-liten');
      ahead = 0;
      await team(browser, engine, {}, engine + '-mork');
      await team(browser, engine, {colorScheme:'light', width:320, height:568}, engine + '-ljus-liten');
    } finally { await browser.close(); }
  }
})().catch(error => { console.error(error); process.exit(1); });
