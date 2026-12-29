// Paired web companion, synthetic Windows responses and a fresh page per race.
// Run with Playwright available on NODE_PATH: node scripts/phone-history.cjs
'use strict';
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const path = require('node:path');
const {chromium, webkit} = require('playwright');

const root = path.resolve(__dirname, '..');
const read = file => readFileSync(path.join(root, file), 'utf8');
const html = read('crates/jarvis-app/mobile/index.html').replace('{{WORDS}}', () => read('locales/translations.json'));
const hit = (team, id) => ({team, team_name:team, id, from:'Lead', text:'Example ' + id, at:1});

async function fixture(page) {
  const host = {
    status:200, hits:[hit('one','archive'), hit('two','retained')],
    state:{jarvis_team:'home', jarvis:[], needs:[], feed:[],
      teams:[{id:'home',name:'Anton',jarvis:true,launched:true},
        {id:'one',name:'First',launched:true}, {id:'two',name:'Second',launched:true}]},
  };
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    assert.equal(url.origin, 'https://anton.test');
    if (url.pathname === '/') return route.fulfill({contentType:'text/html; charset=utf-8',body:html});
    if (url.pathname === '/glod.js') return route.fulfill({contentType:'text/javascript',body:''});
    if (url.pathname === '/api/state') return host.status === 200
      ? route.fulfill({json:host.state}) : route.fulfill({status:host.status,body:'Unavailable'});
    if (url.pathname === '/api/team') {
      const id = url.searchParams.get('id');
      return route.fulfill({json:{id,name:id,messages:[],members:[],perms:[]}});
    }
    if (url.pathname === '/api/search') return route.fulfill({json:{hits:host.hits}});
    if (url.pathname === '/api/read') return route.fulfill({json:{ok:true}});
    return route.fulfill({status:404});
  });
  await page.goto('https://anton.test/');
  await page.locator('#search').waitFor();
  return host;
}

async function hold(page, pattern, result) {
  const requested = page.waitForRequest(pattern);
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  await page.route(pattern, async route => {
    await gate;
    return route.fulfill(result);
  }, {times:1});
  return {
    requested,
    async finish() {
      const response = page.waitForResponse(pattern);
      release();
      await (await response).finished();
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    },
  };
}

async function searchRace(page, host, action) {
  const slow = await hold(page, '**/api/search?q=Example', action === 'replace'
    ? {status:503,json:{error:'Earlier search failed'}} : {json:{hits:host.hits}});
  await page.fill('#search','Example');
  await slow.requested;
  if (action === 'replace') {
    host.hits = [hit('two','current')];
    await page.fill('#search','current');
    await page.locator('[data-anchor="current"]').waitFor();
  } else {
    if (action === 'remove') host.state.teams.splice(1,1);
    else host.status = 401;
    await page.evaluate(() => poll());
  }
  await slow.finish();
  assert.equal(await page.locator('[data-anchor="archive"]').count(),0,'search exposed a result for a disconnected chat');
  if (action === 'replace') {
    assert.equal(await page.locator('[data-anchor="current"]').count(),1);
    assert.equal(await page.locator('[role="alert"]').count(),0);
  } else if (action === 'remove') {
    assert.equal(await page.locator('[data-anchor="retained"]').count(),1,'a separate project lost its matching result');
    assert.equal(await page.inputValue('#search'),'Example');
    host.state.teams.pop();
    await page.evaluate(() => poll());
    assert.equal(await page.locator('[data-anchor="retained"]').count(),0,'removed project remained in displayed hits');
  }
}

async function historyRace(page, host, action) {
  const direct = action === 'direct';
  const team = direct ? 'home' : 'one';
  if (direct) host.hits = [hit('jarvis','archive')];
  const slow = await hold(page,'**/api/history?*',{json:{team,messages:[
    {id:'archive',from:'lead',to:'user',text:'Old project reply',at:1},
  ]}});
  await page.fill('#search','Example');
  await page.locator('[data-anchor="archive"]').click();
  await slow.requested;
  if (action === 'reopen') {
    await page.click('[data-a="back"]');
    await page.click('[data-team="two"]');
    await page.click('[data-a="back"]');
    await page.click('[data-team="one"]');
  } else {
    if (action === 'direct') {
      host.state.jarvis_team = null;
      host.state.teams.shift();
    } else if (action === 'remove') host.state.teams.splice(1,1);
    else host.status = action === 'offline' ? 503 : 403;
    await page.evaluate(() => poll());
  }
  await slow.finish();
  const old = page.locator('.msg[data-id="archive"]');
  assert.equal(await old.count(),action === 'offline' ? 1 : 0,'history settled into the wrong conversation or session');
  assert.equal(await page.locator('#thread').getByText('Loading…').count(),0,'history spinner did not settle');
  if (action === 'offline') {
    host.status = 401;
    await page.evaluate(() => poll());
    assert.equal(await old.count(),0,'ended pairing retained displayed history');
  }
}

async function main() {
  const failures = [];
  for (const engine of [chromium, webkit]) {
    const browser = await engine.launch(engine === chromium ? {channel:'chrome',chromiumSandbox:true} : {});
    try {
      for (const [run,actions] of [[searchRace,['replace','remove','disconnect']],
        [historyRace,['reopen','remove','direct','disconnect','offline']]]) {
        for (const action of actions) {
          const label = [engine.name(),run.name,action].join(' ');
          const page = await browser.newPage({locale:'en',viewport:{width:375,height:812},isMobile:true,hasTouch:true,reducedMotion:'reduce'});
          page.setDefaultTimeout(4000);
          const errors = [];
          page.on('pageerror', e => errors.push(e.message));
          try {
            await run(page,await fixture(page),action);
            assert.deepEqual(errors,[]);
            console.log(label,'passed');
          } catch (error) {
            failures.push(label);
            console.error(label,error.message);
          } finally { await page.close(); }
        }
      }
    } finally { await browser.close(); }
  }
  assert.deepEqual(failures,[]);
}
main().catch(error => { console.error(error); process.exitCode = 1; });
