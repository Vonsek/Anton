// Real phone layout, isolated API fixtures, no accounts or live server.
// Run with Playwright available on NODE_PATH: node scripts/phone-live.cjs
'use strict';
const { chromium, webkit } = require('playwright');
const assert = require('node:assert/strict');
const path = require('node:path');
const root = path.resolve(__dirname, '..');
const {readFileSync} = require('node:fs');

async function phone(browser, language = 'sv') {
  const page = await browser.newPage({
    locale: language, viewport: {width: 390, height: 844},
    isMobile: true, hasTouch: true, reducedMotion: 'reduce',
  });
  const errors = [], receipts = [];
  page.on('pageerror', e => errors.push(e.message));
  const now = Date.now();
  const state = {
    first_name: 'Alex', jarvis_team: 'home', needs: [], feed: [],
    resources: {mode:'balanced', paused_heavy:false, cpu_temp_label:'saknar mätvärde'},
    teams: [{id:'home', name:'Anton', jarvis:true, launched:true},
      {id:'one', name:'Project', launched:true, status:'idle', unread:0}],
    jarvis: Array.from({length:60}, (_,i) => ({
      id:String(i), from:'Anton', to:'user', text:'Example number ' + i + ' with some extra words', at:now-60000+i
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
    if (url.pathname === '/') {
      const words = readFileSync(path.join(root, 'locales/translations.json'), 'utf8');
      const body = readFileSync(path.join(root, file), 'utf8').replace('{{WORDS}}', () => words);
      return route.fulfill({contentType:'text/html; charset=utf-8', body});
    }
    if (file) return route.fulfill({path:path.join(root, file)});
    if (url.pathname === '/api/state') return route.fulfill({json:state});
    if (url.pathname === '/api/team') return route.fulfill({json:{
      id:'one', name:'Project', members:[{name:'Builder',id:'code',status:'working'}],
      perms:[], messages:[], tasks:[{n:7,who:'Builder',title:'Example',status:'inprogress'}],
      goal:{done:2,total:9,review:1,working:1,planned:5,percent:22},
      roadmap:{title:'Atlas', done:1,total:2,milestones:[{
        title:'Launch', acceptance:'Two checks',done:1,tasks:[
          {title:'One',number:1,team:'Project',status:'done',tested_revision:'a'.repeat(40),running:true},
          {title:'Two',number:2,team:'Project',status:'in_progress'}
        ]
      }]}
    }});
    if (url.pathname === '/api/read') {
      receipts.push(route.request().postDataJSON());
      return route.fulfill({json:{ok:true}});
    }
    return route.fulfill({status:404, json:{error:'No fixture for ' + url.pathname}});
  });
  await page.goto('https://anton.test/');
  await page.waitForSelector('.start[data-team="jarvis"]');
  return {page, state, errors, receipts};
}

async function retryDisplayedFailure(browser) {
  const {page, state, errors} = await phone(browser);
  const old = 1776000000123;
  const sent = [];
  state.needs.push({kind:'fix', team:'one', team_name:'Project', member:'code', member_name:'Builder', detail:'First failure', at:old});
  await page.route('**/api/retry', route => {
    sent.push(route.request().postDataJSON());
    return route.fulfill({status:400, json:{error:'Already changed'}});
  });
  await page.evaluate(() => poll());
  const retry = page.locator('[data-a="retry"]');
  await retry.waitFor({timeout:3000});
  state.needs[0].at = old + 15;
  state.needs[0].detail = 'Second failure';
  await retry.tap();
  await page.locator('#toast').filter({hasText:'Already changed'}).waitFor({timeout:3000});
  assert.deepEqual(sent, [{member:'code',at:old}], 'a late retry must identify the displayed error');
  await page.evaluate(() => poll());
  await page.getByText('Second failure').waitFor({timeout:3000});
  const request = page.waitForRequest('**/api/retry');
  await retry.tap();
  assert.deepEqual((await request).postDataJSON(), {member:'code',at:old+15});
  assert.deepEqual(errors, []);
  await page.close();
}

async function oneApprovalAtATime(browser) {
  const {page, errors} = await phone(browser, 'en');
  const decisions = [];
  let release;
  const waiting = new Promise(resolve => { release = resolve; });
  let pending = true;
  await page.route('**/api/team?*', route => route.fulfill({json:{
    id:'one', name:'Project', members:[], tasks:[], messages:[],
    perms:pending ? [{id:'notice',member:'developer',tool:'Review'}] : [],
  }}));
  await page.route('**/api/decide', async route => {
    decisions.push(route.request().postDataJSON());
    if (decisions.length === 1) {
      await waiting;
      return route.fulfill({status:503, json:{error:'No acknowledgement'}});
    }
    pending = false;
    return route.fulfill({json:{ok:true}});
  });
  await page.click('[data-a="open"][data-team="one"]');
  const allow = page.locator('[data-a="decide"][data-allow="1"]');
  const deny = page.locator('[data-a="decide"][data-allow="0"]');
  const request = page.waitForRequest('**/api/decide');
  await allow.tap();
  await request;
  try {
    await page.evaluate(() => pollTeam());
    assert.equal(await allow.isDisabled(), true, 'a pending decision could be repeated');
    assert.equal(await deny.isDisabled(), true, 'the opposite decision was still available');
    await deny.evaluate(button => button.click());
    assert.equal(decisions.length, 1);
  } finally { release(); }
  await page.locator('#toast').filter({hasText:'No acknowledgement'}).waitFor({timeout:3000});
  assert.equal(await deny.isEnabled(), true, 'a rejected action must allow a retry');
  await deny.tap();
  await deny.waitFor({state:'detached', timeout:1800});
  assert.deepEqual(decisions, [{id:'notice',allow:true},{id:'notice',allow:false}]);
  assert.deepEqual(errors, []);
  await page.close();
}

async function startOnlyOnce(browser) {
  const {page, state, errors} = await phone(browser, 'en');
  state.teams[1].launched = false;
  const starts = [];
  let release;
  const waiting = new Promise(resolve => { release = resolve; });
  await page.route('**/api/team?*', route => route.fulfill({json:{
    id:'one', name:'Project', members:[], tasks:[], messages:[], perms:[],
  }}));
  await page.route('**/api/start', async route => {
    starts.push(route.request().postDataJSON());
    await waiting;
    state.teams[1].launched = true;
    return route.fulfill({json:{ok:true}});
  });
  await page.evaluate(() => poll());
  await page.click('[data-a="open"][data-team="one"]');
  const start = page.locator('[data-a="start"]');
  const request = page.waitForRequest('**/api/start');
  await start.tap();
  await request;
  try {
    await page.evaluate(() => poll());
    assert.equal(await start.isDisabled(), true, 'waiting for launch still permits another launch');
    await start.evaluate(button => button.click());
  } finally { release(); }
  await start.waitFor({state:'detached', timeout:2000});
  assert.deepEqual(starts, [{team:'one'}]);
  assert.deepEqual(errors, []);
  await page.close();
}

async function stopEveryWorkingMember(browser) {
  const {page, state, errors} = await phone(browser, 'en');
  const attempts = [];
  state.teams[1].working = 2;
  await page.route('**/api/team?*', route => route.fulfill({json:{
    id:'one', name:'Project', tasks:[], perms:[], messages:[],
    members:[
      {id:'first', name:'One', status:'working'},
      {id:'second', name:'Two', status:'working'},
      {id:'idle', name:'Three', status:'idle'},
    ],
  }}));
  await page.route('**/api/interrupt', async route => {
    const {member} = route.request().postDataJSON();
    attempts.push(member);
    if (member === 'first') return route.fulfill({status:409, json:{error:'Could not stop One'}});
    return route.fulfill({json:{ok:true}});
  });
  await page.evaluate(() => poll());
  await page.click('[data-a="open"][data-team="one"]');
  await page.locator('[data-a="stop-agent"]').first().waitFor({timeout:2500});
  await page.locator('[data-a="stop"]').tap();
  await page.locator('#toast').filter({hasText:'Could not stop One'}).waitFor({timeout:3000});
  assert.deepEqual(attempts.sort(), ['first','second'], 'one refusal blocked another stop');
  assert.deepEqual(errors, []);
  await page.close();
}

async function stalledDeliveryReleasesEditor(browser) {
  const {page, errors} = await phone(browser, 'en');
  await page.click('.start[data-team="jarvis"]');
  await page.locator('#in-jarvis').fill('Still here');
  const outcome = await page.evaluate(async () => {
    const originalFetch = window.fetch;
    const schedule = window.setTimeout;
    const delays = [], attempts = [];
    // Accelerate the network deadline, leaving animation and UI timers alone.
    window.setTimeout = (fn, delay, ...args) => {
      if (delay >= 5000) { delays.push(delay); delay = 40; }
      return schedule(fn, delay, ...args);
    };
    window.fetch = (url, opts) => {
      if (url !== '/api/say') return originalFetch(url, opts);
      attempts.push(opts.headers['Idempotency-Key']);
      if (attempts.length > 1) return Promise.resolve(Response.json({ok:true}));
      return new Promise((_, reject) => {
        opts.signal?.addEventListener('abort', () => reject(new DOMException('Deadline', 'AbortError')), {once:true});
      });
    };
    const result = await Promise.race([
      send('jarvis').then(() => 'returned'),
      new Promise(resolve => schedule(() => resolve('stuck'), 1100)),
    ]);
    const locked = document.querySelector('.send').disabled;
    const draft = document.querySelector('#in-jarvis').value;
    const error = document.querySelector('#toast').textContent;
    if (result === 'returned') await send('jarvis');
    return {result, locked, draft, error, attempts, delays};
  });
  assert.equal(outcome.result, 'returned', 'an unanswered send left the editor locked');
  assert.equal(outcome.locked, false);
  assert.equal(outcome.draft, 'Still here');
  assert.match(outcome.error, /check the conversation/i);
  assert.ok(outcome.delays.every(ms => ms <= 30000));
  assert.equal(outcome.attempts.length, 2);
  assert.equal(outcome.attempts[0], outcome.attempts[1]);
  assert.equal(await page.locator('#in-jarvis').inputValue(), '');
  assert.deepEqual(errors, []);
  await page.close();
}

async function explicitRetryAfterLostAcknowledgment(browser) {
  const {page, errors} = await phone(browser, 'en');
  const deliveries = new Map(), attempts = [];
  await page.route('**/api/say', async route => {
    const key = await route.request().headerValue('Idempotency-Key');
    attempts.push(key);
    if (!deliveries.has(key)) deliveries.set(key, route.request().postDataJSON());
    if (attempts.length === 1 || attempts.length === 4) return route.abort('failed');
    return route.fulfill({json:{ok:true}});
  });
  await page.click('.start[data-team="jarvis"]');
  const editor = page.locator('#in-jarvis');
  const send = async text => {
    await editor.fill(text);
    await page.locator('.send').tap();
    await page.waitForFunction(() => !document.querySelector('.send')?.disabled, null, {timeout:3000});
  };
  await send('Continue');
  await page.locator('#toast.err').waitFor({state:'attached',timeout:3000});
  assert.equal(await editor.inputValue(), 'Continue');
  assert.equal(attempts.length, 1, 'a lost response must not trigger an automatic retry');
  assert.ok(attempts[0], 'no stable ID for a retry');
  await send('Continue');
  await page.waitForFunction(() => document.querySelector('#in-jarvis').value === '', null, {timeout:3000});
  assert.equal(attempts[0], attempts[1], 'manual retry could repeat an accepted request');
  await send('Continue');
  assert.notEqual(attempts[1], attempts[2], 'fresh message with identical text must still send');
  await send('First idea');
  await page.locator('#toast.err').waitFor({state:'attached',timeout:3000});
  await send('Second idea');
  assert.notEqual(attempts[3], attempts[4], 'edited text inherited an earlier ticket');
  assert.equal(deliveries.size, 4);
  assert.deepEqual(errors, []);
  await page.close();
}

async function deliveredBeforeDisconnect(browser) {
  const {page, errors} = await phone(browser, 'en');
  const requests = [];
  let release;
  const waiting = new Promise(resolve => { release = resolve; });
  await page.route('**/api/say', async route => {
    requests.push(route.request().postDataJSON());
    await waiting;
    await route.fulfill({json:{ok:true}});
  });
  await page.click('.start[data-team="jarvis"]');
  const message = page.locator('#in-jarvis');
  await message.fill('Once only');
  const sending = page.waitForRequest('**/api/say');
  const send = page.locator('.send');
  await send.click();
  await sending;
  const disabled = await send.isDisabled();
  await page.route('**/api/state', route => route.fulfill({status:503, json:{error:'offline'}}));
  release();
  await page.locator('#conn').filter({hasText:'Offline'}).waitFor({state:'attached', timeout:4000});
  assert.equal(await message.inputValue(), '', 'a confirmed post was left in the editor after a refresh failure');
  assert.equal(disabled, true, 'send button stayed active while waiting for confirmation');
  assert.equal(await send.isDisabled(), false, 'a successful post left the editor locked');
  await send.click();
  await page.waitForFunction(() => document.querySelector('#toast').className.includes('show'), null, {timeout:3000});
  assert.deepEqual(requests,[{text:'Once only'}]);
  assert.deepEqual(errors,[]);
  await page.close();
}

async function cancelDelayedMic(browser) {
  const {page, errors} = await phone(browser, 'en');
  const sent = [];
  await page.route('**/api/voice*', route => {
    sent.push(route.request().url());
    return route.fulfill({json:{text:'discard'}});
  });
  await page.click('.start[data-team="jarvis"]');
  await page.evaluate(() => {
    const testMic = {stopped:0, requests:0};
    window.testMic = testMic;
    Object.defineProperty(navigator,'mediaDevices',{configurable:true, value:{
      getUserMedia() {
        testMic.requests++;
        return new Promise(resolve => {
          testMic.allow = () => resolve({getTracks:() => [{stop:() => testMic.stopped++}]});
        });
      }
    }});
  });
  const button = page.locator('.mic');
  await button.dispatchEvent('pointerdown', {pointerId:2, pointerType:'touch'});
  await button.dispatchEvent('pointerup', {pointerId:2, pointerType:'touch'});
  await page.evaluate(() => window.testMic.allow());
  await page.waitForFunction(() => window.testMic.stopped === 1, null, {timeout:3000});
  assert.equal(await page.evaluate(() => window.testMic.requests), 1);
  assert.equal(await button.evaluate(el => el.classList.contains('rec')), false);
  assert.deepEqual(sent, []);
  assert.deepEqual(errors, []);
  await page.close();
}

async function slowUpload(browser) {
  const {page, errors} = await phone(browser, 'en');
  let acknowledge;
  const waiting = new Promise(resolve => { acknowledge = resolve; });
  const requests = [];
  await page.route('**/api/upload?*', async route => {
    await waiting;
    await route.fulfill({json:{ok:true, path:'store/blue.txt', name:'blue.txt'}});
  });
  await page.route('**/api/say', async route => {
    requests.push(route.request().postDataJSON());
    await route.fulfill({json:{ok:true}});
  });
  await page.click('.start[data-team="jarvis"]');
  const box = page.locator('#in-jarvis');
  await box.fill('Read the file');
  const chooser = page.waitForEvent('filechooser');
  await page.locator('.att').click();
  const upload = page.waitForRequest('**/api/upload?*');
  await (await chooser).setFiles({name:'blue.txt', mimeType:'text/plain', buffer:Buffer.from('fixture')});
  await upload;
  const send = page.locator('.send');
  try {
    assert.equal(await send.isDisabled(), true, 'the send button allowed an incomplete upload');
    assert.equal(await page.getByRole('status').filter({hasText:'Uploading'}).count(), 1);
    await box.fill('Read the full file');
    assert.equal(requests.length, 0);
  } finally { acknowledge(); }
  await page.locator('.chip').getByText('blue.txt').waitFor({timeout:4000});
  assert.equal(await box.inputValue(), 'Read the full file');
  await send.click();
  await page.waitForFunction(() => document.getElementById('in-jarvis').value === '', undefined, {timeout:4000});
  assert.deepEqual(requests,[{text:'Read the full file', files:['store/blue.txt']}]);
  assert.deepEqual(errors,[]);
  await page.close();
}

async function liveDraft(browser) {
  const {page, state, errors, receipts} = await phone(browser);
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
  state.teams[0].unread = 1;
  state.jarvis.push({id:'arrival', from:'Anton', to:'user', at:Date.now(), text:'Live while typing'});
  await page.waitForFunction(() => document.querySelector('#thread')?.textContent.includes('Live while typing'),
    null, {timeout:8000});
  assert.deepEqual(await box.evaluate(el => [
    document.activeElement === el, el.dataset.hasKeyboard, el.value,
    el.selectionStart, el.selectionEnd, document.querySelector('#thread').scrollTop > 0
  ]), [true, 'yes', 'Keep this private draft', 5, 9, true]);
  const anchor = page.locator('#thread .msg[data-id="' + before.id + '"]');
  const top = await anchor.evaluate(row => row.getBoundingClientRect().top);
  assert.ok(Math.abs(top - before.y) < 2, 'a new row displaced the message being read');
  assert.deepEqual(receipts, [{team:'home',through:'59'}], 'a reply was read before it was shown');
  const ack = page.waitForRequest(request => new URL(request.url()).pathname === '/api/read', {timeout:4000});
  await page.locator('#thread').evaluate(thread => { thread.scrollTop = thread.scrollHeight; });
  assert.deepEqual((await ack).postDataJSON(), {team:'home', through:'arrival'});
  assert.deepEqual(errors, []);
  await page.close();
}

async function interruptedHistory(browser) {
  const {page, state, errors, receipts} = await phone(browser, 'en');
  const log = Array.from({length:120}, (_, i) => ({
    id:'entry-' + i, from:'Anton', to:'user', text:'Older message ' + i, at:55,
  }));
  state.jarvis = log.slice(-40);
  await page.evaluate(() => poll());
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const requests = [];
  await page.route('**/api/history?*', async route => {
    const until = new URL(route.request().url()).searchParams.get('until');
    requests.push(until);
    if (requests.length === 1) {
      await gate;
      return route.fulfill({status:503, json:{error:'History interrupted'}});
    }
    const end = log.findIndex(row => row.id === until) + 1;
    return route.fulfill({json:{team:'home',messages:log.slice(Math.max(0, end - 60),end)}});
  });
  await page.locator('.start[data-team="jarvis"]').click();
  const box = page.locator('#in-jarvis');
  await box.fill('Keep this draft');
  await page.waitForLoadState('networkidle');
  const read = [{team:'home',through:'entry-119'}];
  assert.deepEqual(receipts, read);
  const thread = page.locator('#thread');
  const earlier = page.getByRole('button', {name:'Earlier messages'});
  await thread.evaluate(t => { t.scrollTop = 0; });
  const pending = page.waitForRequest('**/api/history?*');
  await earlier.click();
  await pending;
  let keptRows;
  try {
    state.jarvis = [...state.jarvis.slice(1), {id:'arrival',from:'Anton',to:'user',text:'Unread',at:56}];
    state.teams[0].unread = 1;
    await page.evaluate(() => poll());
    keptRows = await thread.locator('.msg').count();
  } finally { release(); }
  await page.getByText('History interrupted').waitFor({timeout:3000});
  await page.evaluate(() => poll());
  await page.waitForLoadState('networkidle');
  const after = await thread.evaluate(t => t.scrollTop);
  assert.deepEqual({after, keptRows, receipts}, {after:0, keptRows:40, receipts:read},
    'a failed history request must keep the reading position and leave new replies unread');
  assert.equal(await box.inputValue(), 'Keep this draft');
  await earlier.click();
  await thread.locator('.msg[data-id="entry-22"]').waitFor({timeout:3000});
  assert.deepEqual(requests,['entry-80','entry-81']);
  assert.deepEqual(receipts, read);
  assert.deepEqual(errors, []);
  await page.close();
}

async function identicalDraftAfterReplacement(browser) {
  const {page, state, errors} = await phone(browser, 'en');
  const sent = id => ({id, from:'user', to:'lead', text:'Continue', at:55});
  state.jarvis = [sent('old'), ...state.jarvis.slice(1,40)];
  await page.evaluate(() => poll());
  const attempts = [];
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  await page.route('**/api/say', async route => {
    attempts.push(await route.request().headerValue('Idempotency-Key'));
    assert.deepEqual(route.request().postDataJSON(), {text:'Continue'});
    if (attempts.length === 1) await gate;
    return route.fulfill({json:{ok:true}});
  });
  await page.click('.start[data-team="jarvis"]');
  const editor = page.locator('#in-jarvis');
  const send = page.locator('.send');
  const old = page.locator('#thread .msg[data-id="old"]');
  const replacement = page.locator('#thread .msg[data-id="replacement"]');
  assert.equal(await old.count(), 1);
  await editor.fill('Continue');
  const started = page.waitForRequest('**/api/say');
  await send.click();
  await started;
  try {
    await editor.fill('');
    await editor.fill('Continue');
    state.jarvis = [...state.jarvis.slice(1), sent('replacement')];
    await page.evaluate(() => poll());
    assert.equal(await old.count(), 0);
    assert.equal(await replacement.count(), 1);
    assert.equal(await send.isDisabled(), true);
    assert.equal(await editor.inputValue(), 'Continue');
  } finally { release(); }
  await page.waitForFunction(() => !document.querySelector('.send').disabled, null, {timeout:3000});
  assert.equal(await editor.inputValue(), 'Continue', 'acknowledgement cleared a newly typed identical draft');
  await send.click();
  await page.waitForFunction(() => document.querySelector('#in-jarvis').value === '', null, {timeout:3000});
  assert.equal(attempts.length, 2);
  assert.ok(attempts.every(Boolean));
  assert.notEqual(attempts[0], attempts[1], 'identical new send reused an accepted ticket');
  assert.deepEqual(errors, []);
  await page.close();
}

async function liveRoadmapPosition(browser) {
  const {page, errors} = await phone(browser, 'en');
  const milestones = ['Design','Build','Verify'].map((title, phase) => ({
    title, acceptance:'Check each step', done:4,
    tasks:Array.from({length:8}, (_, i) => ({
      id:'step-' + phase + '-' + i, team:i % 2 ? 'Hill' : 'River',
      number:phase * 4 + Math.floor(i / 2) + 1, title:title + ' item ' + i,
      owner:'Builder', status:i < 4 ? 'done' : 'in_progress',
      tested_revision:i < 2 ? 'd'.repeat(40) : null, running:i === 0,
    })),
  }));
  milestones[2].tasks[7].status = 'missing';
  const detail = {
    id:'one', name:'River', members:[], perms:[], messages:[],
    tasks:[
      {n:2, title:'Recently edited completion', status:'done', who:'Builder'},
      ...[3,4,7,8,11,12].map(n => ({n, title:'Active work ' + n, status:'inprogress', who:'Builder'})),
    ],
    goal:{done:6, total:12, planned:0, review:0, working:6, percent:50},
    roadmap:{title:'Cross-project delivery', done:12, total:24, milestones},
  };
  await page.route('**/api/team?*', route => route.fulfill({json:detail}));
  await page.click('[data-a="open"][data-team="one"]');
  await page.click('[data-a="goal"]');
  const map = page.locator('.goalmap');
  await map.waitFor({timeout:3000});
  assert.match(await map.locator('.progress').textContent(), /6\/12/);
  assert.match(await map.locator('.milestones > small').textContent(), /12\/24/);
  assert.equal(await map.locator('.milestones article').count(), 24);
  assert.equal(await map.locator('.milestones article').filter({hasText:'Verified by tests'}).count(), 6);
  assert.equal(await map.locator('.milestones article').filter({hasText:'Running on Windows'}).count(), 3);
  assert.equal(await map.locator('.milestones article').filter({hasText:'Unavailable'}).count(), 1);
  const step = i => map.locator('.milestones article').filter({hasText:'Design item ' + i}).textContent();
  assert.match(await step(0), /Marked as done.*Verified by tests.*Running on Windows/);
  assert.match(await step(1), /Marked as done.*Verified by tests.*Deployment unconfirmed/);
  assert.match(await step(2), /Marked as done.*Not verified.*Deployment unconfirmed/);
  assert.match(await step(4), /Working.*Not verified.*Deployment unconfirmed/);
  const done = map.locator('section.stage').filter({hasText:'Recently edited completion'});
  assert.equal(await map.locator('section.stage').filter({hasText:'Active work'}).locator('article').count(), 6);
  assert.equal(await map.getByText('Showing only completed tasks updated in the last 24 hours').count(), 1);
  assert.equal(await done.locator('h3 span').textContent(), '6', 'the heading must cover the whole board');
  assert.equal(await done.locator('article').count(), 1, 'only one completed task was updated recently');
  assert.equal(await done.locator('small').first().textContent(),
    'Showing only completed tasks updated in the last 24 hours',
    'a recent edit to an old task is not a recent completion');
  const marker = map.locator('.milestones article').filter({hasText:'Build item 3'});
  const before = await marker.evaluate(row => {
    const area = row.closest('.goalmap');
    area.scrollTop += row.getBoundingClientRect().top - area.getBoundingClientRect().top + 12;
    return row.getBoundingClientRect().top;
  });
  assert.ok(await map.evaluate(area => area.scrollTop > 600));
  milestones[0].acceptance = 'This criterion became longer while I was reading another milestone. '.repeat(5);
  milestones[1].tasks[3].owner = 'Reviewer';
  await page.evaluate(() => pollTeam());
  assert.match(await marker.textContent(), /Hill #6 · Reviewer/);
  const after = await marker.evaluate(row => row.getBoundingClientRect().top);
  assert.ok(Math.abs(after - before) < 2, 'a roadmap refresh moved the active row from ' + before + ' to ' + after);
  assert.deepEqual(errors, []);
  await page.close();
}

async function interruptedUploads(browser) {
  for (const reason of ['offline','pagehide']) {
    const {page, errors} = await phone(browser, 'en');
    const sent = [];
    await page.route('**/api/say', route => {
      sent.push(route.request().postDataJSON());
      return route.fulfill({json:{ok:true}});
    });
    await page.click('.start[data-team="jarvis"]');
    await page.evaluate(() => {
      const original = window.fetch;
      window.fileTransfers = {names:[], cancelled:0};
      window.fetch = (url, opts) => {
        if (!url.startsWith('/api/upload?')) return original(url, opts);
        const name = opts.body.name;
        const log = window.fileTransfers;
        log.names.push(name);
        if (log.names.length !== 2) return Promise.resolve(Response.json({ok:true, path:'store/' + name, name}));
        return new Promise((_, reject) => {
          opts.signal.addEventListener('abort', () => {
            log.cancelled++;
            reject(new DOMException('Interrupted', 'AbortError'));
          }, {once:true});
        });
      };
    });
    const choose = async names => {
      const chooser = page.waitForEvent('filechooser');
      await page.locator('.att').click();
      await (await chooser).setFiles(names.map(name => ({name, mimeType:'text/plain', buffer:Buffer.from('fixture')})));
    };
    const editor = page.locator('#in-jarvis');
    await editor.fill('Read the files');
    await choose(['ready.txt','pending.txt','queued.txt']);
    await page.waitForFunction(() => window.fileTransfers.names.length === 2, null, {timeout:3000});
    assert.equal(await page.locator('.send').isDisabled(), true);
    assert.equal(await page.locator('.upload-state').count(), 1);
    await editor.fill('Keep this draft');
    await page.locator('body').dispatchEvent(reason);
    const interrupted = await page.evaluate(() => ({
      ...window.fileTransfers, locked: document.querySelector('.send').disabled,
      spinner: !!document.querySelector('.upload-state'),
    }));
    assert.deepEqual(interrupted, {names:['ready.txt','pending.txt'],cancelled:1,locked:false,spinner:false},
      reason + ' left uploads locked or continued a suspended batch');
    assert.equal(await editor.inputValue(), 'Keep this draft');
    assert.equal(await page.locator('.chip').count(), 1);
    assert.deepEqual(sent, []);
    await page.locator('body').dispatchEvent(reason === 'offline' ? 'online' : 'pageshow');
    await choose(['pending.txt','queued.txt']);
    await page.waitForFunction(() => !document.querySelector('.send').disabled, null, {timeout:3000});
    await page.locator('.send').click();
    await page.waitForFunction(() => document.getElementById('in-jarvis').value === '', null, {timeout:3000});
    assert.deepEqual(sent, [{text:'Keep this draft',files:['store/ready.txt','store/pending.txt','store/queued.txt']}]);
    assert.deepEqual(errors, []);
    await page.close();
  }
}

async function interruptedRecording(browser) {
  for (const reason of ['offline','pagehide']) {
    const {page, errors} = await phone(browser, 'en');
    const sent = [];
    await page.route('**/api/say', route => {
      sent.push(route.request().postDataJSON());
      return route.fulfill({json:{ok:true}});
    });
    await page.click('.start[data-team="jarvis"]');
    await page.evaluate(() => {
      const mic = window.syntheticMic = {stopped:0, transcribed:0, cancelled:0};
      Object.defineProperty(navigator, 'mediaDevices', {configurable:true, value:{
        getUserMedia: async () => ({getTracks:() => [{stop:() => mic.stopped++}]}),
      }});
      window.AudioContext = class {
        constructor() { this.sampleRate = 16000; }
        createMediaStreamSource() { return {connect() {}}; }
        createScriptProcessor() { return {connect() {},disconnect() {}}; }
        close() {}
      };
      const original = window.fetch;
      window.fetch = (url, opts) => {
        if (url !== '/api/voice') return original(url, opts);
        mic.transcribed++;
        if (!mic.stall) return Promise.resolve(Response.json({text:'New recording'}));
        return new Promise((resolve, reject) => {
          mic.finish = () => resolve(Response.json({text:'Discard this'}));
          opts.signal.addEventListener('abort', () => {
            mic.cancelled++;
            reject(new DOMException('Interrupted', 'AbortError'));
          }, {once:true});
        });
      };
    });
    const editor = page.locator('#in-jarvis');
    await editor.fill('Separate typed draft');
    const button = page.locator('.mic');
    const press = async () => {
      await button.dispatchEvent('pointerdown', {pointerId:5, pointerType:'touch'});
      await page.waitForFunction(() => !!rec, null, {timeout:3000});
      await page.evaluate(() => {
        rec.t0 -= 750;
        rec.proc.onaudioprocess({inputBuffer:{getChannelData:() => new Float32Array(12000).fill(.1)}});
      });
    };
    const release = () => button.dispatchEvent('pointerup', {pointerId:5, pointerType:'touch'});
    await press();
    await page.locator('body').dispatchEvent(reason);
    assert.deepEqual(await page.evaluate(() => [window.syntheticMic.stopped,!!rec]), [1,false],
      reason + ' left a microphone active');
    await release();
    assert.equal(await page.evaluate(() => window.syntheticMic.transcribed), 0);
    const resume = () => page.locator('body').dispatchEvent(reason === 'offline' ? 'online' : 'pageshow');
    await resume();
    await page.evaluate(() => { window.syntheticMic.stall = true; });
    await press();
    await release();
    assert.equal(await page.locator('.mic.busy').count(), 1);
    await page.locator('body').dispatchEvent(reason);
    assert.equal(await page.evaluate(() => window.syntheticMic.cancelled), 1, reason + ' left transcription running');
    assert.equal(await page.locator('.mic.busy').count(), 0);
    await resume();
    await page.evaluate(() => { window.syntheticMic.finish(); window.syntheticMic.stall = false; });
    await press();
    await release();
    await page.waitForFunction(() => !document.querySelector('.mic.busy'), null, {timeout:3000});
    assert.deepEqual(sent, [{text:'New recording'}]);
    assert.equal(await editor.inputValue(), 'Separate typed draft');
    assert.deepEqual(errors, []);
    await page.close();
  }
}

async function retryAfterReload(browser) {
  const {page, state, errors} = await phone(browser,'en');
  const text = 'Prepare my private outline';
  const line = id => ({id, from:'user', to:'Anton', text, at:55});
  const deliveries = new Map(), attempts = [];
  await page.route('**/api/say', async route => {
    const ticket = await route.request().headerValue('Idempotency-Key');
    attempts.push(ticket);
    const body = route.request().postDataJSON();
    if (!deliveries.has(ticket)) {
      const row = {...line('owner-' + deliveries.size), text:body.text};
      deliveries.set(ticket, row);
      state.jarvis.push(row);
    }
    if ([1, 4, 6].includes(attempts.length)) return route.abort('failed');
    return route.fulfill({json:{ok:true,message_id:deliveries.get(ticket).id}});
  });
  const open = () => page.click('.start[data-team="jarvis"]');
  const editor = page.locator('#in-jarvis');
  const send = async value => {
    await editor.fill(value);
    await page.locator('.send').click();
    await page.waitForFunction(() => !document.querySelector('.send').disabled, null, {timeout:3000});
  };
  await open();
  await send(text);
  assert.equal(await editor.inputValue(), text);
  assert.ok(attempts[0]);
  const stored = await page.evaluate(() => JSON.stringify([window.localStorage, window.sessionStorage]));
  assert.ok(!stored.includes(text) && !stored.includes('{{KEY}}'), 'retry cache exposed private content');
  // Another device sends the same words before the original tab reopens.
  state.jarvis.push(line('other-device'));
  await page.reload();
  await open();
  assert.equal(attempts.length, 1, 'reloading must not resubmit a pending action');
  await send(text);
  assert.equal(deliveries.size, 1, 'a lost response followed by reload woke a second owner task');
  assert.equal(attempts[0], attempts[1]);
  assert.equal(await page.evaluate(() => JSON.stringify(window.sessionStorage).includes('anton.pending.')), false);
  assert.equal(await editor.inputValue(), '');
  const own = page.locator('#thread .msg[data-id="owner-0"]');
  const other = page.locator('#thread .msg[data-id="other-device"]');
  assert.match(await own.locator('small').textContent(), /Sent/);
  assert.doesNotMatch(await other.locator('small').textContent(), /Sent/);
  await page.reload();
  await open();
  await send(text);
  assert.notEqual(attempts[2], attempts[1], 'an accepted ticket survived the next reload');
  await send('Old draft');
  await page.reload();
  await open();
  await send('Adjusted draft');
  assert.notEqual(attempts[3], attempts[4], 'a changed draft inherited a pending ticket');
  assert.equal(deliveries.size, 4);
  // Storage is optional. A denied read or removal must not break same-page
  // retries or turn an accepted message into a sendable duplicate.
  await page.evaluate(() => {
    Object.defineProperty(window, 'sessionStorage', {get() { throw new DOMException('Denied', 'SecurityError'); }});
  });
  await send('Without storage');
  await send('Without storage');
  assert.equal(attempts[5], attempts[6]);
  assert.equal(deliveries.size, 5);
  assert.equal(await editor.inputValue(), '');
  assert.deepEqual(errors, []);
  await page.close();
}

async function independentReloadTickets(browser) {
  const {page, state, errors} = await phone(browser, 'en');
  const text = 'Twin request';
  const attempts = [], messages = [];
  await page.route('**/api/team?*', route => route.fulfill({json:{
    id:'one', name:'Project', members:[], perms:[], messages,
  }}));
  await page.route('**/api/say', async route => {
    const {team} = route.request().postDataJSON();
    const id = team || 'personal';
    const ticket = await route.request().headerValue('Idempotency-Key');
    attempts.push({id,ticket});
    if (attempts.length <= 2) {
      const log = team ? messages : state.jarvis;
      log.push({id:'mine-' + id, from:'user', to:'lead', text, at:1});
      log.push({id:'other-' + id, from:'user', to:'lead', text, at:1});
      return route.abort('failed');
    }
    return route.fulfill({json:{ok:true,message_id:'mine-' + id}});
  });
  const post = async (project, verify) => {
    const selector = project ? '[data-a="open"][data-team="one"]' : '.start[data-team="jarvis"]';
    await page.click(selector, {timeout:4000});
    const editor = page.locator('.compose textarea');
    await editor.fill(text);
    await page.locator('.send').click();
    await page.waitForFunction(() => !document.querySelector('.send').disabled, null, {timeout:4000});
    assert.equal(await editor.inputValue(), verify ? '' : text);
    if (verify) {
      const expected = project ? 'one' : 'personal';
      await page.locator('.msg[data-id="mine-' + expected + '"] small')
        .filter({hasText:'Sent'}).waitFor({timeout:4000});
      assert.equal(await page.locator('.msg.me small').filter({hasText:'Sent'}).count(), 1);
    }
    await page.click('[data-a="back"]');
  };
  await post(true, false);
  await post(false, false);
  await page.reload();
  await post(false, true);
  await post(true, true);
  assert.deepEqual(attempts.map(a => a.id), ['one','personal','personal','one']);
  assert.ok(attempts.every(a => a.ticket));
  assert.deepEqual(attempts[0], attempts[3]);
  assert.deepEqual(attempts[1], attempts[2]);
  assert.notEqual(attempts[0].ticket, attempts[1].ticket);
  assert.deepEqual(errors, []);
  await page.close();
}

async function attachmentRetryAfterReload(browser) {
  const {page, errors} = await phone(browser, 'en');
  const files = new Map(), posts = new Map(), uploads = [], sends = [];
  const name = 'personal-note.txt', text = 'Read my attachment';
  let contents;
  await page.route('**/api/upload?*', async route => {
    const id = await route.request().headerValue('X-Anton-Upload-ID');
    const key = id || 'legacy-' + uploads.length;
    uploads.push(id);
    const previous = files.get(key);
    if (previous && previous.contents !== contents) {
      return route.fulfill({status:409, json:{error:'Upload ID already used'}});
    }
    const path = previous?.path || 'private/store/' + files.size + '-' + name;
    files.set(key, {path, contents});
    if (uploads.length === 1) return route.abort('failed');
    return route.fulfill({json:{ok:true, path, name, upload_id:id}});
  });
  await page.route('**/api/say', async route => {
    const ticket = await route.request().headerValue('Idempotency-Key');
    const body = route.request().postDataJSON();
    sends.push(ticket);
    if (posts.has(ticket)) assert.deepEqual(posts.get(ticket), body);
    posts.set(ticket, body);
    if (sends.length === 1 || sends.length === 3) return route.abort('failed');
    return route.fulfill({json:{ok:true, message_id:'owner-' + posts.size}});
  });
  const choose = async data => {
    contents = data;
    await page.reload();
    await page.click('.start[data-team="jarvis"]');
    const chooser = page.waitForEvent('filechooser');
    await page.locator('.att').click();
    await (await chooser).setFiles({name, mimeType:'text/plain', buffer:Buffer.from(contents)});
    await page.waitForFunction(() => document.querySelector('#toast.err, .chip'), null, {timeout:4000});
    await page.waitForFunction(() => !document.querySelector('.send').disabled, null, {timeout:4000});
  };
  const submit = async () => {
    assert.equal(await page.locator('.chip').count(), 1);
    await page.locator('#in-jarvis').fill(text);
    await page.locator('.send').click();
    await page.waitForFunction(() => !document.querySelector('.send').disabled, null, {timeout:4000});
  };
  await choose('draft-A');
  assert.equal(await page.locator('.chip').count(), 0);
  await choose('draft-A');
  assert.equal(files.size, 1, 'a lost upload acknowledgement stored the same attachment twice');
  assert.match(uploads[0], /^[0-9a-f]{32}$/);
  await submit();
  const cached = await page.evaluate(() => JSON.stringify([window.localStorage, window.sessionStorage]));
  for (const privateValue of [name, text, 'private/store', 'draft-A', '{{KEY}}']) {
    assert.ok(!cached.includes(privateValue), 'attachment retry persisted private data');
  }
  await choose('draft-A');
  await submit();
  assert.equal(files.size, 1);
  assert.equal(posts.size, 1, 'a reopened attachment repeated an accepted task');
  assert.equal(sends[0], sends[1]);
  assert.equal(await page.locator('.chip').count(), 0);
  await choose('draft-A');
  await submit();
  assert.notEqual(uploads[2], uploads[3], 'an accepted file was reused for a new message');
  await choose('draft-B');
  await submit();
  assert.notEqual(uploads[3], uploads[4], 'same file name and length hid a content change');
  assert.equal(files.size, 3);
  assert.equal(posts.size, 3);
  assert.deepEqual(errors, []);
  await page.close();
}

async function pageThroughHistory(browser) {
  const {page, state, errors, receipts} = await phone(browser, 'en');
  const all = Array.from({length:159}, (_, i) => ({
    id:'msg-' + i, from:'Anton', to:'user', text:'History entry ' + i, at:55,
  }));
  state.jarvis = all.slice(-40);
  await page.evaluate(() => poll());
  const requests = [];
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  await page.route('**/api/history?*', async route => {
    const query = new URL(route.request().url()).searchParams;
    assert.equal(query.get('team'), 'home');
    const end = all.findIndex(row => row.id === query.get('until')) + 1;
    requests.push(end);
    if (requests.length === 1) await gate;
    return route.fulfill({json:{team:'home',messages:all.slice(Math.max(0, end - 60),end)}});
  });
  await page.locator('.start[data-team="jarvis"]').click();
  await page.locator('#in-jarvis').fill('Keep the draft');
  await page.waitForLoadState('networkidle');
  assert.deepEqual(receipts, [{team:'home',through:'msg-158'}], 'the initially visible reply should be read');
  const earlier = page.getByRole('button', {name:'Earlier messages'});
  const next = page.getByRole('button', {name:'Newer messages'});
  const latest = page.getByRole('button', {name:'Latest message'});
  const row = i => page.locator('#thread .msg[data-id="msg-' + i + '"]');
  assert.equal(await earlier.count(), 1, 'no path to earlier messages beyond the live window');
  const first = page.waitForRequest('**/api/history?*');
  await earlier.click();
  await first;
  try {
    await page.evaluate(() => poll());
    assert.deepEqual(requests,[120]);
  } finally { release(); }
  await row(60).waitFor({timeout:3000});
  assert.equal(await row(119).count(),1);
  assert.equal(await page.locator('#thread .msg').count(),60);
  assert.equal(await row(119).evaluate(node => {
    const t = node.closest('#thread').getBoundingClientRect();
    const r = node.getBoundingClientRect();
    return r.top < t.bottom && r.bottom > t.top;
  }), true, 'the page boundary moved out of sight');
  state.teams[0].unread = 1;
  state.jarvis = [...state.jarvis.slice(1), {id:'fresh',from:'Anton',to:'user',text:'New reply',at:56}];
  await page.evaluate(() => poll());
  await earlier.click();
  await row(1).waitFor({timeout:3000});
  await earlier.click();
  await row(0).waitFor({timeout:3000});
  assert.equal(await earlier.count(), 0);
  assert.deepEqual(requests,[120,61,2]);
  assert.deepEqual(receipts, [{team:'home',through:'msg-158'}], 'browsing history acknowledged a new live reply');
  await next.click();
  await row(60).waitFor({timeout:3000});
  assert.deepEqual(requests,[120,61,2,61]);
  assert.equal(await page.locator('#in-jarvis').inputValue(), 'Keep the draft');
  await latest.click();
  await page.locator('#thread .msg[data-id="fresh"]').waitFor({timeout:3000});
  await page.waitForLoadState('networkidle');
  assert.deepEqual(receipts, [{team:'home',through:'msg-158'},{team:'home',through:'fresh'}]);
  assert.equal(await page.locator('#in-jarvis').inputValue(), 'Keep the draft');
  assert.deepEqual(errors, []);
  await page.close();
}

async function historyFromSearch(browser) {
  const {page, state, errors, receipts} = await phone(browser, 'en');
  state.teams[0].unread = 1;
  await page.route('**/api/search?*', route => route.fulfill({json:{hits:[
    {team:'jarvis',team_name:'Anton',from:'Anton',text:'Needle excerpt',id:'older',at:10}
  ]}}));
  await page.route('**/api/history?*', route => {
    const query = new URL(route.request().url()).searchParams;
    assert.equal(query.get('team'), 'home');
    assert.equal(query.get('until'), 'older');
    return route.fulfill({json:{team:'home',messages:[
      {id:'preceding',from:'user',to:'Anton',text:'Old question',at:9},
      {id:'older',from:'Anton',to:'user',text:'Needle in its original context',at:10}
    ]}});
  });
  await page.fill('#in-jarvis', 'My private draft');
  await page.fill('#search', 'Needle');
  await page.getByText('Needle excerpt').click({timeout:4000});
  await page.waitForSelector('#thread .msg', {timeout:4000});
  const selected = page.locator('#thread .msg[data-id="older"]');
  assert.equal(await selected.count(), 1, 'search clicked through to the newest messages');
  assert.ok(await selected.isVisible());
  assert.match(await selected.textContent(), /Needle in its original context/);
  assert.match(await page.locator('#thread').textContent(), /Old question/);
  assert.deepEqual(receipts, [], 'an old result cleared a new reply');
  assert.equal(await page.locator('#in-jarvis').inputValue(), 'My private draft');
  await page.getByRole('button', {name:'Latest message'}).click({timeout:4000});
  await page.waitForSelector('#thread [data-id="59"]', {timeout:4000});
  await page.waitForLoadState('networkidle');
  assert.deepEqual(receipts, [{team:'home',through:'59'}]);
  assert.equal(await page.locator('#in-jarvis').inputValue(), 'My private draft');
  assert.deepEqual(errors, []);
  await page.close();
}

async function searchOrder(browser) {
  const {page, errors} = await phone(browser, 'en');
  let release;
  const slow = new Promise(resolve => { release = resolve; });
  await page.route('**/api/search?*', async route => {
    const term = new URL(route.request().url()).searchParams.get('q');
    if (term === 'earlier') await slow;
    if (term === 'failure') return route.fulfill({status:503, json:{error:'Search offline'}});
    return route.fulfill({json:{hits:[{team:'one', team_name:'Example', from:'Lead',
      text:term + ' result', at:Date.now(), id:'hit'}]}});
  });
  const box = page.locator('#search');
  const sent = page.waitForRequest('**/api/search?q=earlier');
  await box.fill('earlier');
  await sent;
  await box.fill('current');
  await page.getByText('current result').waitFor({timeout:4000});
  const finished = page.waitForResponse('**/api/search?q=earlier');
  release();
  await finished;
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await page.getByText('current result').count(), 1, 'a stale request replaced the current search');
  await box.fill('failure');
  assert.equal(await page.getByText('current result').count(), 0, 'old hits stayed under a different term');
  await page.getByText('Search offline').waitFor({timeout:4000});
  assert.equal(await page.locator('.calm').getByText(/No matches/).count(), 0, 'an error was shown as no matches');
  await page.click('[data-a="clear-search"]');
  assert.equal(await box.inputValue(), '');
  assert.deepEqual(errors, []);
  await page.close();
}

async function customTeamLead(browser) {
  const {page, errors, receipts} = await phone(browser, 'en');
  const at = Date.now();
  await page.route('**/api/team?*', route => route.fulfill({json:{
    id:'one', name:'Project', members:[{name:'Riley', id:'mgr', status:'idle', lead:true}],
    tasks:[], perms:[], messages:[
      {id:'m1', from:'user', to:'Riley', text:'My project message', at},
      {id:'m2', from:'Riley', to:'team', text:'Internal response', at},
      {id:'m3', from:'Riley', to:'user', text:'Owner response', at},
      {id:'m4', from:'user', to:'lead', text:'Older project message', at}
    ]
  }}));
  await page.click('[data-a="open"][data-team="one"]');
  await page.locator('#thread .msg[data-id="m3"]').waitFor({timeout:4000});
  assert.equal(await page.locator('#thread .msg[data-id="m1"]').count(), 1, 'a named lead hid the owner message');
  assert.equal(await page.locator('#thread .msg[data-id="m4"]').count(), 1);
  assert.equal(await page.locator('#thread .msg[data-id="m2"]').count(), 0);
  await page.waitForLoadState('networkidle');
  assert.deepEqual(receipts, [{team:'one', through:'m3'}]);
  assert.deepEqual(errors, []);
  await page.close();
}

async function languages(browser) {
  const {page, state, errors} = await phone(browser, 'en-US');
  const selector = page.locator('#language');
  assert.equal(await selector.count(), 1, 'phone language selector is missing');
  assert.equal(await selector.locator('option').count(), 21);
  assert.equal(await page.locator('[data-a="pause-heavy"]').textContent(), 'Pause heavy work');
  const draft = page.locator('#in-jarvis');
  await draft.fill('My original text');
  for (const [id, send, dir] of [
    ['en','Send','ltr'], ['sv','Skicka','ltr'], ['ar','إرسال','rtl'], ['ja','送信','ltr']
  ]) {
    await selector.selectOption(id);
    assert.deepEqual(await page.evaluate(() => [document.documentElement.lang,document.documentElement.dir]), [id,dir]);
    assert.equal(await page.locator('.send').getAttribute('aria-label'), send);
    assert.equal(await draft.inputValue(), 'My original text');
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, id);
  }
  await page.setViewportSize({width:320,height:568});
  for (const id of await selector.locator('option').evaluateAll(options => options.map(o => o.value))) {
    await selector.selectOption(id);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'overflow in ' + id);
    const chat = await page.locator('#main').textContent();
    if (id !== 'sv') assert.doesNotMatch(chat, /Pausa allt tungt|Andra trådar|Resurskö|saknar mätvärde/);
  }
  await selector.selectOption('ja');
  await page.reload();
  await page.waitForSelector('.start[data-team="jarvis"]');
  assert.equal(await selector.inputValue(), 'ja');
  await selector.selectOption('sv');
  state.needs = [{kind:'approve', team_name:'Studio', perm:{id:'ask',tool:'Example',member:'Lead'}}];
  await page.waitForSelector('[data-a="decide"]');
  assert.deepEqual(await page.locator('[data-a="decide"]').allTextContents(), ['Neka','Tillåt']);
  await selector.selectOption('en');
  assert.deepEqual(await page.locator('[data-a="decide"]').allTextContents(), ['Deny','Allow']);
  await page.click('.start[data-team="jarvis"]');
  await page.waitForSelector('#thread .msg');
  assert.equal(await page.locator('[data-a="message"]').first().textContent(), 'Reply');
  assert.ok((await page.locator('#thread').textContent()).includes('Example number 0 with some extra words'));
  await page.click('[data-a="back"]');
  await page.click('[data-a="open"][data-team="one"]');
  await page.waitForSelector('#thread .calm');
  await page.click('[data-a="goal"]');
  const goal = await page.locator('.goalmap').textContent();
  for (const item of ['22%', 'Verified by tests', 'Running on Windows', 'Marked as done', 'In review']) {
    assert.ok(goal.includes(item), 'project detail did not include ' + item);
  }
  assert.doesNotMatch(goal, /Hela projekttavlan|Ej tilldelad|Drift ej bekräftad|Går inte/);
  await page.click('[data-a="goal-back"]');
  assert.match(await page.locator('[data-a="stop-agent"]').textContent(), /Stop agent/);
  await page.click('[data-a="graph"]');
  assert.equal(await page.locator('[data-a="zin"]').getAttribute('aria-label'), 'Zoom in');
  await page.click('.agrow');
  const panel = await page.locator('.graphbody').textContent();
  for (const item of ['#7 Example', 'Working', 'No tool calls yet', 'No messages yet']) {
    assert.ok(panel.includes(item), 'agent panel missing ' + item);
  }
  assert.doesNotMatch(panel, /Uppgift|Ingen aktiv|Senaste|verktygsanrop/);
  assert.deepEqual(errors, []);
  await page.close();
}

async function main() {
  for (const engine of [chromium, webkit]) {
    const browser = await engine.launch(engine === chromium ? {channel:'chrome', chromiumSandbox:true} : {});
    try {
      await interruptedHistory(browser);
      console.log(engine.name(), 'unavailable history preserved reading position and unseen replies');
      await identicalDraftAfterReplacement(browser);
      console.log(engine.name(), 'identical drafts stayed separate across a rolling message window');
      await liveRoadmapPosition(browser);
      console.log(engine.name(), 'cross-project roadmap updates preserved the visible step');
      await interruptedUploads(browser);
      console.log(engine.name(), 'offline and suspended uploads released the draft and preserved accepted files');
      await interruptedRecording(browser);
      console.log(engine.name(), 'offline and suspended microphones discarded old audio and sent only the next recording');
      await retryAfterReload(browser);
      console.log(engine.name(), 'a deliberate retry after reload used the exact delivery receipt');
      await independentReloadTickets(browser);
      console.log(engine.name(), 'simultaneous personal and project retries kept independent delivery tickets');
      await attachmentRetryAfterReload(browser);
      console.log(engine.name(), 'interrupted uploads and deliveries reused a file only for an identical retry');
      await pageThroughHistory(browser);
      console.log(engine.name(), 'earlier pages preserved the draft and read position');
      await retryDisplayedFailure(browser);
      console.log(engine.name(), 'agent retry identified the displayed failure');
      await startOnlyOnce(browser);
      console.log(engine.name(), 'project start stayed locked across refreshes');
      await stopEveryWorkingMember(browser);
      console.log(engine.name(), 'stop reached every active member after one refused');
      await oneApprovalAtATime(browser);
      console.log(engine.name(), 'one decision per request, retry after a refused action');
      await stalledDeliveryReleasesEditor(browser);
      console.log(engine.name(), 'stalled delivery released the draft for a deliberate retry');
      await explicitRetryAfterLostAcknowledgment(browser);
      console.log(engine.name(), 'lost responses keep delivery IDs until a manual retry succeeds');
      await deliveredBeforeDisconnect(browser);
      console.log(engine.name(), 'confirmed delivery survived the next refresh failing');
      await cancelDelayedMic(browser);
      console.log(engine.name(), 'released late microphone permission without sending audio');
      await slowUpload(browser);
      console.log(engine.name(), 'partial sends blocked and typing preserved during uploads');
      await customTeamLead(browser);
      await historyFromSearch(browser);
      await searchOrder(browser);
      await languages(browser);
      console.log(engine.name(), 'language selection, persistence, approval labels, chat and right-to-left layout passed');
      await liveDraft(browser);
      console.log(engine.name(), 'live updates kept the same focused input, draft and selection');
    } finally { await browser.close(); }
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });
